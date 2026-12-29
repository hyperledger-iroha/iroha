#[test]
fn validate_static_state_dependent_rejects_native_amx_participant_leg_mismatch() {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let (key_pairs, topology) = bls_topology(4);
    let leader = &key_pairs[0];

    let first_dataspace = DataSpaceId::new(7);
    let second_dataspace = DataSpaceId::new(8);
    let mut world = World::new();
    insert_active_consensus_keys(&mut world, &key_pairs);
    let mut state = State::new_for_testing(world, Arc::clone(&kura), query);
    {
        let mut nexus = state.nexus_snapshot();
        nexus.enabled = true;
        nexus.lane_catalog = LaneCatalog::new(
            nonzero!(4_u32),
            vec![
                LaneConfig::default(),
                LaneConfig {
                    id: LaneId::new(2),
                    dataspace_id: first_dataspace,
                    alias: "first".to_owned(),
                    ..LaneConfig::default()
                },
                LaneConfig {
                    id: LaneId::new(3),
                    dataspace_id: second_dataspace,
                    alias: "second".to_owned(),
                    ..LaneConfig::default()
                },
            ],
        )
        .expect("lane catalog");
        nexus.lane_config =
            iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
        nexus.dataspace_catalog = DataSpaceCatalog::new(vec![
            DataSpaceMetadata::default(),
            DataSpaceMetadata {
                id: first_dataspace,
                alias: "acme".to_owned(),
                description: None,
                fault_tolerance: 1,
            },
            DataSpaceMetadata {
                id: second_dataspace,
                alias: "bank".to_owned(),
                description: None,
                fault_tolerance: 1,
            },
        ])
        .expect("dataspace catalog");
        state
            .set_nexus(nexus)
            .expect("pre-genesis native AMX test catalog must install atomically");
    }
    install_test_lane_manifests_for_keypairs(&state, &key_pairs);
    let _prev_hash = commit_block_with_applied_lane_predecessors(
        &state,
        &kura,
        &topology,
        leader.private_key(),
        &[
            (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            (LaneId::new(2), first_dataspace),
            (LaneId::new(3), second_dataspace),
        ],
    );

    let (authority, signer) = gen_account_in("context-check");
    let (time_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));
    let tx = TransactionBuilder::new_with_time_source(
        state.chain_id.clone(),
        authority,
        &time_source,
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([
        InstructionBox::from(Register::domain(Domain::new(
            DomainId::try_new("merchant", "acme").expect("domain id"),
        ))),
        InstructionBox::from(Register::domain(Domain::new(
            DomainId::try_new("treasury", "bank").expect("domain id"),
        ))),
    ])
    .sign(signer.private_key());
    let accepted_for_plan = AcceptedTransaction::new_unchecked(Cow::Owned(tx.clone()));
    let plan = {
        let view = state.view();
        test_queue::evaluate_policy_plan_with_nexus_and_world_at_block_height(
            &view.nexus,
            &accepted_for_plan,
            view.world(),
            u64::try_from(time_source.get_unix_time().as_millis()).unwrap_or(u64::MAX),
            2,
        )
        .expect("mixed dataspace write targets should build a native AMX plan")
    };
    assert!(matches!(plan, test_queue::RoutingPlan::NativeAmx(_)));
    let mut context =
        test_queue::execution_context_for_routing_plan(tx.hash_as_entrypoint(), &plan);
    let coordinator_lane = context.lane_id;
    let coordinator_dataspace = context.dataspace_id;
    let stale_participant = context
        .routing_plan_legs
        .iter_mut()
        .find(|leg| {
            leg.role == ExternalExecutionRouteRole::Participant
                && leg.dataspace_id == second_dataspace
        })
        .expect("native AMX context should include second dataspace participant");
    stale_participant.lane_id = LaneId::new(99);
    let mut ownership = sample_lane_payload_ownership_for_context(
        2,
        0,
        coordinator_lane,
        coordinator_dataspace,
        state
            .lane_incarnation_at_height(coordinator_lane, 2)
            .expect("native AMX coordinator incarnation at candidate height"),
        vec![0],
        vec![Hash::from(tx.hash_as_entrypoint())],
        topology.as_ref(),
    );
    bind_applied_lane_predecessor(&kura, &mut ownership);
    let execution_context = BlockExecutionContextBundle::new(vec![context])
        .with_lane_payload_ownerships(vec![ownership]);
    let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(tx));
    time_handle.advance(Duration::from_millis(1));

    let builder = BlockBuilder::new_with_time_source(vec![accepted], time_source.clone())
        .chain(0, state.view().latest_block().as_deref())
        .with_execution_context(Some(execution_context));
    let new_block = with_current_state_da_sidecars(builder, &state)
        .sign(leader.private_key())
        .unpack(|_| {});
    let signed: SignedBlock = new_block.into();

    let err = legacy_static_validation(&signed, &topology, &state, &time_source)
        .expect_err("stale Native AMX participant leg must be rejected");
    assert!(is_execution_context_invalid(
        &err,
        &["routing plan legs mismatch"],
    ));
}

#[test]
fn validate_static_state_dependent_rejects_stale_default_context_for_elastic_route() {
    let (state, kura, topology, leader, time_handle, time_source, tx, _plan) =
        elastic_routed_transaction_fixture("elastic-context");
    let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(tx.clone()));
    time_handle.advance(Duration::from_millis(1));

    let mut ownership = sample_lane_payload_ownership_for_context(
        2,
        0,
        LaneId::SINGLE,
        DataSpaceId::UNIVERSAL,
        state
            .lane_incarnation_at_height(LaneId::SINGLE, 2)
            .expect("default lane incarnation at candidate height"),
        vec![0],
        vec![Hash::from(tx.hash_as_entrypoint())],
        topology.as_ref(),
    );
    bind_applied_lane_predecessor(&kura, &mut ownership);
    let stale_default_context =
        BlockExecutionContextBundle::new(vec![ExternalExecutionContext::new(
            tx.hash_as_entrypoint(),
            LaneId::SINGLE,
            DataSpaceId::UNIVERSAL,
        )])
        .with_lane_payload_ownerships(vec![ownership]);
    let builder = BlockBuilder::new_with_time_source(vec![accepted], time_source.clone())
        .chain(0, state.view().latest_block().as_deref())
        .with_execution_context(Some(stale_default_context));
    let new_block = with_current_state_da_sidecars(builder, &state)
        .sign(leader.private_key())
        .unpack(|_| {});
    let signed: SignedBlock = new_block.into();

    let err = legacy_static_validation(&signed, &topology, &state, &time_source)
        .expect_err("elastic-routed transactions must reject stale default-lane context");
    assert!(
        is_execution_context_invalid(
            &err,
            &[
                "execution context routing mismatch at index 0",
                "expected lane 1 dataspace 0",
                "got lane 0 dataspace 0",
            ],
        ),
        "unexpected stale-default-route rejection: {err:?}"
    );
}

#[test]
fn validate_static_state_dependent_accepts_live_autoscale_elastic_context() {
    let (state, kura, topology, leader, time_handle, time_source, tx, plan) =
        elastic_routed_transaction_fixture("elastic-context-valid");
    time_handle.advance(Duration::from_millis(1));

    let coordinator = plan.coordinator_route();
    let lane_incarnation = state
        .lane_incarnation_at_height(coordinator.lane_id, 2)
        .expect("elastic lane incarnation at candidate height");
    let descriptor_validators = state.authoritative_lane_peer_ids_at_height(coordinator.lane_id, 2);
    let signed = signed_elastic_context_test_block(
        &state,
        &kura,
        &leader,
        &time_source,
        &tx,
        &plan,
        (lane_incarnation, &descriptor_validators),
    );

    legacy_static_validation(&signed, &topology, &state, &time_source)
        .expect("live autoscale elastic execution context must validate");
}

#[test]
fn validate_static_state_dependent_rejects_stale_geometry_da_proof_policy_hash() {
    let (state, kura, topology, leader) = single_validator_state_fixture("leader");
    let _prev_hash =
        commit_block_at_height(&state, &kura, &topology, leader.private_key(), 1, None, 1);

    let stale_lane = LaneId::new(1);
    let stale_geometry_catalog = LaneCatalog::new(
        nonzero!(2_u32),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: stale_lane,
                alias: "stale-proof-policy".to_owned(),
                ..LaneConfig::default()
            },
        ],
    )
    .expect("stale derived geometry catalog");
    {
        let mut nexus = state.nexus.write();
        nexus.enabled = true;
        nexus.lane_catalog = LaneCatalog::default();
        nexus.lane_config =
            iroha_config::parameters::actual::LaneConfig::from_catalog(&stale_geometry_catalog);
    }

    let stale_policies = crate::da::proof_policy_bundle(&state.nexus_snapshot().lane_config);
    let expected_policy_hash = crate::da::active_proof_policy_bundle_hash(&state.nexus_snapshot());
    let stale_policy_hash = Some(HashOf::new(&stale_policies));
    assert_ne!(
        stale_policy_hash,
        Some(expected_policy_hash),
        "stale derived geometry must produce a distinct DA proof-policy hash"
    );

    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));
    let new_block = BlockBuilder::new_with_time_source(Vec::new(), time_source.clone())
        .chain(0, state.view().latest_block().as_deref())
        .with_da_proof_policies(Some(stale_policies))
        .sign(leader.private_key())
        .unpack(|_| {});
    let signed: SignedBlock = new_block.into();

    let err = legacy_static_validation(&signed, &topology, &state, &time_source)
        .expect_err("stale derived geometry must not satisfy DA proof-policy hash validation");

    assert!(matches!(
        err,
        BlockValidationError::ProofPolicyHashMismatch { expected, actual }
            if expected == expected_policy_hash && actual == stale_policy_hash
    ));
}

#[test]
fn validate_da_sidecars_rejects_missing_or_substituted_policy_body() {
    for remove_body in [true, false] {
        let signer = checked_keypair_with_algorithm(Algorithm::BlsNormal);
        let mut block: SignedBlock = BlockBuilder::new(Vec::new())
            .chain(0, None)
            .sign(signer.private_key())
            .unpack(|_| {})
            .into();
        let signed_header = block.header();
        let expected_present = if remove_body {
            assert!(block.da_proof_policies().is_some());
            block.set_da_proof_policies(None);
            false
        } else {
            let mut substituted = block
                .da_proof_policies()
                .expect("builder must attach default policies")
                .clone();
            substituted.policies[0].alias.push_str("-substituted");
            block.set_da_proof_policies(Some(substituted));
            true
        };
        block.replace_header_for_testing(signed_header);

        let error = ValidBlock::validate_da_sidecar_hashes(&block)
            .expect_err("missing or substituted DA proof policy body must reject");
        assert!(matches!(
            error,
            BlockValidationError::DaProofPolicySidecarHashMismatch { expected, actual }
                if expected.is_some() == expected_present && actual.is_some()
        ));
    }
}

#[test]
fn validate_static_state_dependent_rejects_future_created_autoscale_da_policy_hash() {
    let (state, kura, topology, leader) = single_validator_state_fixture("leader");
    let _prev_hash =
        commit_block_at_height(&state, &kura, &topology, leader.private_key(), 1, None, 1);

    let future_created_lane = LaneId::new(1);
    install_future_created_autoscale_lane(&state, future_created_lane, 7);
    let candidate_height = 2;
    let nexus = state.nexus_snapshot();
    let expected_policy_hash =
        crate::da::active_proof_policy_bundle_hash_at_height(&nexus, candidate_height);
    let heightless_policies = crate::da::active_proof_policy_bundle(&nexus);
    assert!(
        heightless_policies
            .policies
            .iter()
            .any(|policy| policy.lane_id == future_created_lane),
        "fixture requires the heightless policy snapshot to include the future-created lane"
    );
    let heightless_policy_hash = Some(HashOf::new(&heightless_policies));
    assert_ne!(
        heightless_policy_hash,
        Some(expected_policy_hash),
        "height-aware block policy hash must exclude the not-yet-created autoscale lane"
    );

    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(2));
    let new_block = BlockBuilder::new_with_time_source(Vec::new(), time_source.clone())
        .chain(0, state.view().latest_block().as_deref())
        .with_da_proof_policies(Some(heightless_policies))
        .sign(leader.private_key())
        .unpack(|_| {});
    let signed: SignedBlock = new_block.into();
    assert_eq!(signed.header().height().get(), candidate_height);

    let err = legacy_static_validation(&signed, &topology, &state, &time_source)
        .expect_err("heightless future-created autoscale policy hash must be rejected");

    assert!(matches!(
        err,
        BlockValidationError::ProofPolicyHashMismatch { expected, actual }
            if expected == expected_policy_hash && actual == heightless_policy_hash
    ));
}

#[test]
fn validate_static_state_dependent_accepts_height_aware_da_policy_hash() {
    let (state, kura, topology, leader) = single_validator_state_fixture("leader");
    let _prev_hash =
        commit_block_at_height(&state, &kura, &topology, leader.private_key(), 1, None, 1);

    let future_created_lane = LaneId::new(1);
    install_future_created_autoscale_lane(&state, future_created_lane, 7);
    let candidate_height = 2;
    let nexus = state.nexus_snapshot();
    let height_aware_policies =
        crate::da::active_proof_policy_bundle_at_height(&nexus, candidate_height);
    assert!(
        height_aware_policies
            .policies
            .iter()
            .all(|policy| policy.lane_id != future_created_lane),
        "policy snapshot before creation height must exclude the autoscale lane"
    );
    let expected_policy_hash = Some(HashOf::new(&height_aware_policies));

    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(2));
    let builder = BlockBuilder::new_with_time_source(Vec::new(), time_source.clone())
        .chain(0, state.view().latest_block().as_deref())
        .with_da_proof_policies(Some(height_aware_policies));
    let new_block = with_current_state_da_sidecars(builder, &state)
        .sign(leader.private_key())
        .unpack(|_| {});
    let signed: SignedBlock = new_block.into();
    assert_eq!(signed.header().height().get(), candidate_height);
    assert_eq!(
        signed.header().da_proof_policies_hash(),
        expected_policy_hash
    );

    legacy_static_validation(&signed, &topology, &state, &time_source)
        .expect("height-aware DA policy hash must validate before autoscale lane creation");
}

#[test]
fn validate_static_state_dependent_rejects_elastic_context_when_nexus_disabled() {
    let (state, kura, topology, leader, time_handle, time_source, tx, plan) =
        elastic_routed_transaction_fixture("elastic-context-disabled");
    let coordinator = plan.coordinator_route();
    let lane_incarnation = state
        .lane_incarnation_at_height(coordinator.lane_id, 2)
        .expect("elastic lane incarnation before disabling Nexus");
    let descriptor_validators = state.authoritative_lane_peer_ids_at_height(coordinator.lane_id, 2);

    {
        let mut nexus = state.nexus.write();
        nexus.enabled = false;
    }
    assert_eq!(
        crate::state::consensus_lane_dataspace_at_height(
            plan.coordinator_route().lane_id,
            &state.nexus_snapshot(),
            2,
        ),
        None,
        "disabled Nexus must not retain a catalogued elastic route"
    );
    time_handle.advance(Duration::from_millis(1));

    let signed = signed_elastic_context_test_block(
        &state,
        &kura,
        &leader,
        &time_source,
        &tx,
        &plan,
        (lane_incarnation, &descriptor_validators),
    );

    let err = legacy_static_validation(&signed, &topology, &state, &time_source)
        .expect_err("disabled Nexus must reject stale elastic execution context");
    assert!(
        is_execution_context_invalid(
            &err,
            &["lane payload ownership 0 does not target the active proposal-height lane route",],
        ),
        "unexpected disabled-Nexus rejection: {err:?}"
    );
}

#[test]
fn validate_static_state_dependent_rejects_elastic_context_when_range_corrupt() {
    let (state, kura, topology, leader, time_handle, time_source, tx, plan) =
        elastic_routed_transaction_fixture("elastic-context-corrupt");
    let coordinator = plan.coordinator_route();
    let lane_incarnation = state
        .lane_incarnation_at_height(coordinator.lane_id, 2)
        .expect("elastic lane incarnation before corrupting the active range");

    {
        let mut nexus = state.nexus.write();
        let mut lanes = nexus.lane_catalog.lanes().to_vec();
        lanes.push(LaneConfig {
            id: LaneId::new(2),
            alias: "manual-lane-inside-elastic-range".to_owned(),
            ..LaneConfig::default()
        });
        nexus.lane_catalog =
            LaneCatalog::new(nonzero!(3_u32), lanes).expect("corrupted lane catalog");
        nexus.lane_config =
            iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
    }
    time_handle.advance(Duration::from_millis(1));

    let signed = signed_elastic_context_test_block(
        &state,
        &kura,
        &leader,
        &time_source,
        &tx,
        &plan,
        (lane_incarnation, topology.as_ref()),
    );

    let err = legacy_static_validation(&signed, &topology, &state, &time_source)
        .expect_err("corrupted active elastic range must reject stale elastic execution context");
    assert!(
        is_execution_context_invalid(&err, &["routing mismatch", "expected lane 0", "got lane 1"],),
        "unexpected corrupt-range rejection: {err:?}"
    );
}

#[test]
fn validate_static_snapshot_rejects_missing_previous_roster_evidence_after_height_two() {
    let (state, kura, topology, leader) = single_validator_state_fixture("leader");

    let genesis_hash =
        commit_block_at_height(&state, &kura, &topology, leader.private_key(), 1, None, 1);
    let prev_hash = commit_block_at_height(
        &state,
        &kura,
        &topology,
        leader.private_key(),
        2,
        Some(genesis_hash),
        2,
    );

    let candidate = ValidBlock::new_dummy_and_modify_header(leader.private_key(), |header| {
        header.set_height(nonzero!(3_u64));
        header.set_prev_block_hash(Some(prev_hash));
        header.creation_time_ms = 3;
    });
    let signed: SignedBlock = candidate.into();
    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(3));
    let err = {
        match legacy_static_validation(&signed, &topology, &state, &time_source) {
            Ok(_) => panic!("height > 2 blocks must carry previous-roster evidence"),
            Err(err) => err,
        }
    };
    assert!(matches!(
        err,
        BlockValidationError::PreviousRosterEvidenceInvalid(ref message)
            if message.contains("missing required previous-roster evidence")
    ));

    ValidBlock::validate_previous_roster_evidence(&signed, 3, Some(prev_hash), false)
        .expect("v2 height context supersedes missing legacy in-block roster evidence");
}

#[test]
fn validate_and_record_transactions_skip_stateless_matches_full() {
    let chain_id = ChainId::from("00000000-0000-0000-0000-000000000000");
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("valid domain");
    let account = Account::new(alice_id.clone()).build(&alice_id);
    let domain = Domain::new(domain_id).build(&alice_id);
    let world = World::with([domain], [account], []);
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new(world, kura, query_handle);
    let (max_clock_drift, tx_limits) = {
        let state_view = state.world.view();
        let params = state_view.parameters();
        (params.sumeragi().max_clock_drift(), params.transaction())
    };

    let tx = TransactionBuilder::new(
        chain_id.clone(),
        alice_id,
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "test".to_string())])
    .sign(alice_keypair.private_key());
    let crypto_cfg = state.crypto();
    let tx = AcceptedTransaction::accept(
        tx,
        &chain_id,
        max_clock_drift,
        tx_limits,
        crypto_cfg.as_ref(),
    )
    .expect("valid tx");

    let new_block = BlockBuilder::new(vec![tx.clone()])
        .chain(0, state.view().latest_block().as_deref())
        .sign(alice_keypair.private_key())
        .unpack(|_| {});

    let mut full_block: SignedBlock = new_block.clone().into();
    let mut state_block = state.block(full_block.header());
    ValidBlock::validate_and_record_transactions(&mut full_block, &mut state_block, None, false)
        .expect("full validation should attach transaction results");
    let full_results: Vec<_> = full_block
        .results()
        .map(|result| result.as_ref().is_ok())
        .collect();
    drop(state_block);

    let mut skip_block: SignedBlock = new_block.into();
    let mut state_block = state.block(skip_block.header());
    ValidBlock::validate_and_record_transactions(&mut skip_block, &mut state_block, None, true)
        .expect("skip-stateless validation should attach transaction results");
    let skip_results: Vec<_> = skip_block
        .results()
        .map(|result| result.as_ref().is_ok())
        .collect();

    assert_eq!(full_results, skip_results);
}

#[test]
fn validate_keep_voting_block_rejects_unknown_da_lane() {
    let (state, topology, leader) = keep_voting_single_validator_fixture();
    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));

    let record = test_da_commitment_record(LaneId::new(7), 1, 1, [0xAA, 0xBB, 0xCC, 0xEE, 0x11]);
    let bundle = DaCommitmentBundle::new(vec![record]);
    let signed = signed_da_commitment_test_block(&state, &leader, &time_source, bundle);

    let err = reject_at_block_time(
        signed,
        &topology,
        &state,
        "expected DA commitment bundle rejection",
    );
    assert!(
        matches!(
            err.as_ref(),
            BlockValidationError::DaCommitmentBundle(DaCommitmentValidationError::ProofPolicy(
                crate::da::DaProofPolicyError::UnknownLane { .. }
            ))
        ),
        "expected unknown DA lane rejection, got {err:?}"
    );
}

#[test]
fn validate_keep_voting_block_rejects_all_stale_geometry_da_lanes() {
    for commitment in [true, false] {
        let (state, topology, leader) = keep_voting_single_validator_fixture();
        let stale_lane = LaneId::new(1);
        let stale_geometry_catalog = LaneCatalog::new(
            nonzero!(2_u32),
            vec![
                LaneConfig::default(),
                LaneConfig {
                    id: stale_lane,
                    alias: if commitment {
                        "stale-da-commitment"
                    } else {
                        "stale-da-pin-intent"
                    }
                    .to_owned(),
                    ..LaneConfig::default()
                },
            ],
        )
        .expect("stale derived geometry catalog");
        {
            let mut nexus = state.nexus.write();
            nexus.enabled = true;
            nexus.lane_catalog = LaneCatalog::default();
            nexus.lane_config =
                iroha_config::parameters::actual::LaneConfig::from_catalog(&stale_geometry_catalog);
        }

        let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));
        let signed = if commitment {
            let record =
                test_da_commitment_record(stale_lane, 1, 1, [0xAA, 0xBB, 0xCC, 0xEE, 0x11]);
            signed_da_commitment_test_block(
                &state,
                &leader,
                &time_source,
                DaCommitmentBundle::new(vec![record]),
            )
        } else {
            let intent = DaPinIntent::new(
                stale_lane,
                1,
                1,
                StorageTicketId::new([0xAA; 32]),
                ManifestDigest::new([0xBB; 32]),
            );
            signed_da_pin_intent_test_block(
                &state,
                &leader,
                &time_source,
                DaPinIntentBundle::new(vec![intent]),
            )
        };

        let error = reject_at_block_time(
            signed,
            &topology,
            &state,
            "expected stale-geometry DA sidecar rejection",
        );
        let unknown_lane = if commitment {
            matches!(
                error.as_ref(),
                BlockValidationError::DaCommitmentBundle(
                    DaCommitmentValidationError::ProofPolicy(
                        crate::da::DaProofPolicyError::UnknownLane { lane }
                    )
                ) if *lane == stale_lane
            )
        } else {
            matches!(
                error.as_ref(),
                BlockValidationError::DaPinIntentBundle(
                    DaPinIntentValidationError::UnknownLane { lane }
                ) if *lane == stale_lane
            )
        };
        assert!(
            unknown_lane,
            "unexpected stale-geometry rejection: {error:?}"
        );
    }
}

#[test]
fn validate_keep_voting_block_rejects_future_created_autoscale_da_pin_intent_lane() {
    let (state, topology, leader) = keep_voting_single_validator_fixture();

    let future_created_lane = LaneId::new(1);
    let mut elastic_lane = LaneConfig {
        id: future_created_lane,
        alias: "elastic-lane-1".to_owned(),
        ..LaneConfig::default()
    };
    elastic_lane
        .metadata
        .insert("autoscale.managed".to_owned(), "true".to_owned());
    elastic_lane
        .metadata
        .insert("autoscale.created_height".to_owned(), "7".to_owned());
    crate::state::attach_synthetic_autoscale_committee_for_test(&mut elastic_lane);
    {
        let mut nexus = state.nexus.write();
        nexus.enabled = true;
        nexus.autoscale.enabled = true;
        nexus.autoscale.min_lanes = nonzero!(1_u32);
        nexus.autoscale.max_lanes = nonzero!(3_u32);
        nexus.lane_catalog =
            LaneCatalog::new(nonzero!(2_u32), vec![LaneConfig::default(), elastic_lane])
                .expect("future-created autoscale lane catalog");
        nexus.lane_config =
            iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
    }

    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));
    let intent = DaPinIntent::new(
        future_created_lane,
        1,
        1,
        StorageTicketId::new([0xBC; 32]),
        ManifestDigest::new([0xBD; 32]),
    );
    let signed = signed_da_pin_intent_test_block(
        &state,
        &leader,
        &time_source,
        DaPinIntentBundle::new(vec![intent]),
    );
    assert!(
        signed.header().height().get() < 7,
        "fixture block must precede the autoscale lane creation height"
    );

    let err = reject_at_block_time(
        signed,
        &topology,
        &state,
        "expected future-created autoscale DA pin-intent rejection",
    );
    assert!(matches!(
        err.as_ref(),
        BlockValidationError::DaPinIntentBundle(DaPinIntentValidationError::UnknownLane {
            lane
        }) if *lane == future_created_lane
    ));
}

#[test]
fn validate_keep_voting_block_rejects_duplicate_da_commitment_identities() {
    for duplicate_manifest in [true, false] {
        let (state, topology, leader) = keep_voting_single_validator_fixture();
        let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));
        let tags = if duplicate_manifest {
            [
                [0xC1, 0xBB, 0xC1, 0xC1, 0xC1],
                [0xC2, 0xBB, 0xC2, 0xC2, 0xC2],
            ]
        } else {
            [
                [0xC1, 0xC1, 0xC1, 0xDD, 0xC1],
                [0xC2, 0xC2, 0xC2, 0xDD, 0xC2],
            ]
        };
        let bundle = DaCommitmentBundle::new(vec![
            test_da_commitment_record(LaneId::new(0), 1, 1, tags[0]),
            test_da_commitment_record(LaneId::new(0), 1, 2, tags[1]),
        ]);
        let signed = signed_da_commitment_test_block(&state, &leader, &time_source, bundle);
        let error = reject_at_block_time(
            signed,
            &topology,
            &state,
            "expected duplicate DA commitment identity rejection",
        );

        let matches_identity = if duplicate_manifest {
            matches!(
                error.as_ref(),
                BlockValidationError::DaCommitmentBundle(
                    DaCommitmentValidationError::DuplicateManifest { lane }
                ) if *lane == LaneId::new(0)
            )
        } else {
            matches!(
                error.as_ref(),
                BlockValidationError::DaCommitmentBundle(
                    DaCommitmentValidationError::DuplicateStorageTicket {
                        lane,
                        epoch: 1,
                        sequence: 2
                    }
                ) if *lane == LaneId::new(0)
            )
        };
        assert!(
            matches_identity,
            "unexpected duplicate identity error: {error:?}"
        );
    }
}

#[test]
fn validate_keep_voting_block_rejects_da_commitment_hash_mismatch() {
    let (state, topology, leader) = keep_voting_single_validator_fixture();
    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));

    let record = test_da_commitment_record(LaneId::new(0), 1, 1, [0xAA, 0xBB, 0xCC, 0xDD, 0xEE]);
    let bundle = DaCommitmentBundle::new(vec![record]);
    let expected = bundle.merkle_commitment();
    let forged = Some(HashOf::<DaCommitmentBundle>::from_untyped_unchecked(
        Hash::prehashed([0xFA; 32]),
    ));
    let chained = BlockBuilder::new_with_time_source(Vec::new(), time_source.clone())
        .chain(0, state.view().latest_block().as_deref())
        .with_da_commitments(Some(bundle));
    let mut chained = with_current_state_da_sidecars(chained, &state);
    chained.0.header.set_da_commitments_hash(forged);
    let signed: SignedBlock = chained.sign(leader.private_key()).unpack(|_| {}).into();

    let err = reject_at_block_time(
        signed,
        &topology,
        &state,
        "expected DA commitment hash mismatch rejection",
    );
    assert!(matches!(
        err.as_ref(),
        BlockValidationError::DaCommitmentHashMismatch { expected: seen_expected, actual }
            if *seen_expected == expected && *actual == forged
    ));
}

#[test]
fn validate_keep_voting_block_rejects_da_pin_intent_hash_mismatch() {
    let (state, topology, leader) = keep_voting_single_validator_fixture();
    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));

    let intent = DaPinIntent::new(
        LaneId::new(0),
        1,
        1,
        StorageTicketId::new([0xAA; 32]),
        ManifestDigest::new([0xBB; 32]),
    );
    let bundle = DaPinIntentBundle::new(vec![intent]);
    let expected = bundle.merkle_commitment();
    let forged = Some(HashOf::<DaPinIntentBundle>::from_untyped_unchecked(
        Hash::prehashed([0xFB; 32]),
    ));
    let mut chained = BlockBuilder::new_with_time_source(Vec::new(), time_source.clone())
        .chain(0, state.view().latest_block().as_deref())
        .with_da_pin_intents(Some(bundle));
    chained.0.header.set_da_pin_intents_hash(forged);
    assert_ne!(expected, forged, "fixture forged hash must differ");
    let signature = BlockSignature::new(
        0,
        checked_block_signature(leader.private_key(), chained.0.header.hash()),
    );
    let signed = SignedBlock::presigned_with_payload(
        signature,
        BlockPayload {
            header: chained.0.header,
            transactions: Vec::new(),
            external_entrypoints: Vec::new(),
            execution_context: chained.0.execution_context,
            da_commitments: chained.0.da_commitments,
            da_proof_policies: chained.0.da_proof_policies,
            da_pin_intents: chained.0.da_pin_intents,
            previous_roster_evidence: chained.0.previous_roster_evidence,
            npos_consensus_effects: chained.0.npos_consensus_effects,
        },
    );

    let err = reject_at_block_time(
        signed,
        &topology,
        &state,
        "expected DA pin-intent hash mismatch rejection",
    );
    match err.as_ref() {
        BlockValidationError::DaPinIntentHashMismatch {
            expected: seen_expected,
            actual,
        } if *seen_expected == expected && *actual == forged => {}
        other => panic!("expected DA pin-intent hash mismatch, got {other:?}"),
    }
}

#[test]
fn validate_keep_voting_block_rejects_duplicate_da_pin_intent_ticket() {
    let (state, topology, leader) = keep_voting_single_validator_fixture();
    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));

    let first = DaPinIntent::new(
        LaneId::new(0),
        1,
        1,
        StorageTicketId::new([0xAA; 32]),
        ManifestDigest::new([0xB1; 32]),
    );
    let duplicate_ticket = DaPinIntent::new(
        LaneId::new(0),
        1,
        2,
        StorageTicketId::new([0xAA; 32]),
        ManifestDigest::new([0xB2; 32]),
    );
    let bundle = DaPinIntentBundle::new(vec![first, duplicate_ticket]);
    let signed = signed_da_pin_intent_test_block(&state, &leader, &time_source, bundle);

    let err = reject_at_block_time(
        signed,
        &topology,
        &state,
        "expected DA pin-intent duplicate-ticket rejection",
    );
    assert!(
        matches!(
            err.as_ref(),
            BlockValidationError::DaPinIntentBundle(
                DaPinIntentValidationError::DuplicateStorageTicket {
                    lane,
                    epoch: 1,
                    sequence: 2
                }
            ) if *lane == LaneId::new(0)
        ),
        "unexpected duplicate-ticket error: {err:?}"
    );
}

#[test]
fn validate_keep_voting_block_rejects_committed_da_pin_intent_identity_reuse() {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let topology = Topology::new(vec![PeerId::new(leader.public_key().clone())]);

    let mut world = World::new();
    insert_consensus_key(
        &mut world,
        "validator",
        &leader,
        0,
        None,
        ConsensusKeyStatus::Active,
    );
    let committed_intent = DaPinIntent::new(
        LaneId::new(0),
        1,
        1,
        StorageTicketId::new([0xA1; 32]),
        ManifestDigest::new([0xB1; 32]),
    );
    let committed_with_location = iroha_data_model::da::pin_intent::DaPinIntentWithLocation {
        intent: committed_intent.clone(),
        location: iroha_data_model::da::commitment::DaCommitmentLocation {
            block_height: 1,
            index_in_bundle: 0,
        },
    };
    world
        .da_pin_intents_by_ticket
        .insert(committed_intent.storage_ticket, committed_with_location);
    world.da_pin_intents_by_manifest.insert(
        committed_intent.manifest_hash,
        committed_intent.storage_ticket,
    );
    world.da_pin_intents_by_lane_epoch.insert(
        (
            committed_intent.lane_id,
            committed_intent.epoch,
            committed_intent.sequence,
        ),
        committed_intent.storage_ticket,
    );
    let state = State::new_for_testing(world, Arc::clone(&kura), query);
    let _prev_hash =
        commit_block_at_height(&state, &kura, &topology, leader.private_key(), 1, None, 0);

    let validate_candidate = |intent: DaPinIntent, now: Duration| -> Box<BlockValidationError> {
        let (_handle, time_source) = TimeSource::new_mock(now);
        let signed: SignedBlock =
            BlockBuilder::new_with_time_source(Vec::new(), time_source.clone())
                .chain(0, state.view().latest_block().as_deref())
                .with_da_pin_intents(Some(DaPinIntentBundle::new(vec![intent])))
                .sign(leader.private_key())
                .unpack(|_| {})
                .into();
        reject_at_block_time(
            signed,
            &topology,
            &state,
            "expected DA pin-intent committed identity rejection",
        )
    };

    let duplicate_ticket = DaPinIntent::new(
        LaneId::new(0),
        1,
        2,
        committed_intent.storage_ticket,
        ManifestDigest::new([0xB2; 32]),
    );
    let err = validate_candidate(duplicate_ticket, Duration::from_millis(2));
    assert!(
        matches!(
            err.as_ref(),
            BlockValidationError::DaPinIntentBundle(
                DaPinIntentValidationError::DuplicateStorageTicket {
                    lane,
                    epoch: 1,
                    sequence: 2
                }
            ) if *lane == LaneId::new(0)
        ),
        "unexpected committed ticket reuse error: {err:?}"
    );

    let duplicate_manifest = DaPinIntent::new(
        LaneId::new(0),
        1,
        3,
        StorageTicketId::new([0xA3; 32]),
        committed_intent.manifest_hash,
    );
    let err = validate_candidate(duplicate_manifest, Duration::from_millis(3));
    assert!(
        matches!(
            err.as_ref(),
            BlockValidationError::DaPinIntentBundle(
                DaPinIntentValidationError::DuplicateManifest {
                    lane,
                    epoch: 1,
                    sequence: 3
                }
            ) if *lane == LaneId::new(0)
        ),
        "unexpected committed manifest reuse error: {err:?}"
    );
}

#[test]
fn validate_keep_voting_block_rejects_unsupported_da_pin_intent_version() {
    let (state, topology, leader) = keep_voting_single_validator_fixture();
    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));

    let intent = DaPinIntent::new(
        LaneId::new(0),
        1,
        1,
        StorageTicketId::new([0xAA; 32]),
        ManifestDigest::new([0xBB; 32]),
    );
    let mut bundle = DaPinIntentBundle::new(vec![intent]);
    bundle.version = DaPinIntentBundle::VERSION_V1 + 1;
    let signed = signed_da_pin_intent_test_block(&state, &leader, &time_source, bundle);

    let err = reject_at_block_time(
        signed,
        &topology,
        &state,
        "expected DA pin-intent version rejection",
    );
    assert!(matches!(
        err.as_ref(),
        BlockValidationError::DaPinIntentBundle(
            DaPinIntentValidationError::UnsupportedVersion { version }
        ) if *version == DaPinIntentBundle::VERSION_V1 + 1
    ));
}

#[test]
fn validate_keep_voting_block_rejects_da_cursor_regression() {
    let (state, topology, leader) = keep_voting_single_validator_fixture();
    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(2));

    let advance = test_da_commitment_record(LaneId::new(0), 2, 3, [0xAB, 0xBC, 0xCD, 0xEF, 0x12]);
    state
        .ensure_da_indexes_hydrated()
        .expect("DA indexes hydrate for cursor regression test");
    {
        let shard_id = state.nexus_snapshot().lane_config.shard_id(advance.lane_id);
        state
            .da_shard_cursors
            .write()
            .advance(shard_id, &advance, 1)
            .expect("initial cursor advance");
    }
    {
        let cursors = state.da_shard_cursor_index();
        let cursor = cursors.get(0).expect("cursor seeded");
        assert_eq!((cursor.epoch, cursor.sequence), (2, 3));
    }

    let regression =
        test_da_commitment_record(LaneId::new(0), 2, 2, [0xAA, 0xBB, 0xCC, 0xEE, 0x13]);
    let bundle = DaCommitmentBundle::new(vec![regression]);
    let signed = signed_da_commitment_test_block(&state, &leader, &time_source, bundle);

    let err = reject_at_block_time(
        signed,
        &topology,
        &state,
        "expected DA shard cursor regression rejection",
    );
    assert!(
        matches!(
            err.as_ref(),
            BlockValidationError::DaShardCursor(DaShardCursorError::Regression { .. })
        ),
        "unexpected error: {err:?}"
    );
}

#[test]
fn validate_keep_voting_block_rejects_expired_consensus_keys() {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let proxy_tail = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let topology = Topology::new(vec![
        PeerId::new(leader.public_key().clone()),
        PeerId::new(proxy_tail.public_key().clone()),
    ]);

    let mut params = Parameters::default();
    params.sumeragi.key_overlap_grace_blocks = 0;
    params.sumeragi.key_expiry_grace_blocks = 0;

    let mut world = World::new();
    world.parameters = Cell::new(params);
    insert_consensus_key(
        &mut world,
        "leader-expired",
        &leader,
        0,
        None,
        ConsensusKeyStatus::Active,
    );
    insert_consensus_key(
        &mut world,
        "proxy-expired",
        &proxy_tail,
        0,
        Some(1),
        ConsensusKeyStatus::Active,
    );
    let state = State::new(world, Arc::clone(&kura), query);

    let _prev_hash =
        commit_block_at_height(&state, &kura, &topology, leader.private_key(), 1, None, 0);

    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(2));
    let prev_block = state.view().latest_block().expect("previous block");
    let mut signed: SignedBlock =
        BlockBuilder::new_with_time_source(Vec::new(), time_source.clone())
            .chain(0, Some(prev_block.as_ref()))
            .sign(leader.private_key())
            .unpack(|_| {})
            .into();
    let block_hash = signed.hash();
    let proxy_idx = topology
        .position(proxy_tail.public_key())
        .expect("proxy tail in topology");
    signed
        .add_signature(BlockSignature::new(
            proxy_idx as u64,
            checked_block_signature(proxy_tail.private_key(), block_hash),
        ))
        .expect("proxy tail signature");
    assert_eq!(signed.external_transactions().count(), 0);
    let err = keep_voting_rejection(
        signed,
        &topology,
        &state,
        &time_source,
        "expected expired consensus key rejection",
    );
    assert!(matches!(
        err.as_ref(),
        BlockValidationError::SignatureVerification(
            SignatureVerificationError::InactiveConsensusKey
        )
    ));
}

#[test]
fn validate_keep_voting_block_allows_overlap_grace_window() {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let proxy_tail = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let topology = Topology::new(vec![
        PeerId::new(leader.public_key().clone()),
        PeerId::new(proxy_tail.public_key().clone()),
    ]);

    let mut params = Parameters::default();
    params.sumeragi.key_overlap_grace_blocks = 1;
    params.sumeragi.key_expiry_grace_blocks = 0;

    let mut world = World::new();
    world.parameters = Cell::new(params);
    insert_consensus_key(
        &mut world,
        "leader-overlap",
        &leader,
        0,
        None,
        ConsensusKeyStatus::Active,
    );
    insert_consensus_key(
        &mut world,
        "proxy-overlap",
        &proxy_tail,
        0,
        Some(2),
        ConsensusKeyStatus::Retiring,
    );
    let state = State::new(world, Arc::clone(&kura), query);

    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(2));
    let _prev_hash =
        commit_block_at_height(&state, &kura, &topology, leader.private_key(), 1, None, 0);
    let (authority, signer) = gen_account_in("overlap-grace");
    let transaction =
        timed_log_transaction_builder(&state.chain_id, authority, &time_source, "overlap-grace")
            .sign(signer.private_key());
    let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(transaction));
    let prev_block = state.view().latest_block().expect("previous block");
    let builder = BlockBuilder::new_with_time_source(vec![accepted], time_source.clone())
        .chain(0, Some(prev_block.as_ref()));
    let mut signed: SignedBlock = with_current_state_da_sidecars(builder, &state)
        .sign(leader.private_key())
        .unpack(|_| {})
        .into();
    let block_hash = signed.hash();
    let proxy_idx = topology
        .position(proxy_tail.public_key())
        .expect("proxy tail in topology");
    signed
        .add_signature(BlockSignature::new(
            proxy_idx as u64,
            checked_block_signature(proxy_tail.private_key(), block_hash),
        ))
        .expect("proxy tail signature");
    assert_eq!(signed.external_transactions().count(), 1);
    assert_keep_voting_accepts(
        signed,
        &topology,
        &state,
        &time_source,
        "overlap grace should permit signatures at expiry height",
    );
}

#[test]
fn validate_keep_voting_block_rejects_missing_proxy_tail_key() {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let proxy_tail = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let topology = Topology::new(vec![
        PeerId::new(leader.public_key().clone()),
        PeerId::new(proxy_tail.public_key().clone()),
    ]);

    let mut params = Parameters::default();
    params.sumeragi.key_overlap_grace_blocks = 0;
    params.sumeragi.key_expiry_grace_blocks = 0;

    let mut world = World::new();
    world.parameters = Cell::new(params);
    insert_consensus_key(
        &mut world,
        "leader-only",
        &leader,
        0,
        None,
        ConsensusKeyStatus::Active,
    );
    // Deliberately omit the proxy-tail consensus key to exercise the missing-key path.
    let state = State::new(world, Arc::clone(&kura), query);

    let prev_hash =
        commit_block_at_height(&state, &kura, &topology, leader.private_key(), 1, None, 0);

    let mut candidate = ValidBlock::new_dummy_and_modify_header(leader.private_key(), |header| {
        header.set_height(nonzero!(2_u64));
        header.set_prev_block_hash(Some(prev_hash));
        header.creation_time_ms = 1;
    });
    candidate.sign(&proxy_tail, &topology);
    let signed = with_current_state_confidential_features(
        candidate.into(),
        &state,
        &[(0, leader.private_key()), (1, proxy_tail.private_key())],
    );

    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(2));
    let err = keep_voting_rejection(
        signed,
        &topology,
        &state,
        &time_source,
        "expected missing proxy-tail consensus key rejection",
    );
    assert!(matches!(
        err.as_ref(),
        BlockValidationError::SignatureVerification(
            SignatureVerificationError::InactiveConsensusKey
        )
    ));
}

fn assert_signature_rejection_reason(error: SignatureVerificationError, expected: Reason) {
    assert_eq!(map_sig_err_to_reason(&error), expected);
}

fn assert_block_rejection_reason(error: BlockValidationError, expected: Reason) {
    assert_eq!(map_block_err_to_reason(&error), expected);
}

#[test]
fn maps_signature_verification_errors() {
    assert_signature_rejection_reason(
        SignatureVerificationError::NotEnoughSignatures {
            votes_count: 1,
            min_votes_for_commit: 2,
        },
        Reason::InsufficientBlockSignatures,
    );
    assert_signature_rejection_reason(
        SignatureVerificationError::UnknownSignatory,
        Reason::UnknownBlockSignatory,
    );
    assert_signature_rejection_reason(
        SignatureVerificationError::DuplicateSignature { signer: 0 },
        Reason::InvalidBlockSignature,
    );
    assert_signature_rejection_reason(
        SignatureVerificationError::UnknownSignature,
        Reason::InvalidBlockSignature,
    );
    assert_signature_rejection_reason(
        SignatureVerificationError::MissingPop,
        Reason::InvalidBlockSignature,
    );
    assert_signature_rejection_reason(
        SignatureVerificationError::ProxyTailMissing,
        Reason::ProxyTailSignatureMissing,
    );
    assert_signature_rejection_reason(
        SignatureVerificationError::LeaderMissing,
        Reason::LeaderSignatureMissing,
    );
    assert_signature_rejection_reason(
        SignatureVerificationError::Other,
        Reason::OtherSignatureError,
    );
}

/// Check quorum requirement when proxy tail is missing.
#[test]
fn signature_verification_rejects_insufficient_quorum_without_proxy_tail() {
    let (key_pairs, topology) = bls_topology(7);

    let mut block = ValidBlock::new_dummy(key_pairs[0].private_key());
    let block_hash = block.as_ref().hash();
    key_pairs
        .iter()
        .enumerate()
        // Include only peers in validator set
        .take(topology.min_votes_for_commit())
        // Skip leader since already singed
        .skip(1)
        .filter(|(i, _)| *i != 4) // Skip proxy tail
        .map(|(i, key_pair)| {
            BlockSignature::new(
                i as u64,
                checked_block_signature(key_pair.private_key(), block_hash),
            )
        })
        .try_for_each(|signature| block.add_signature(signature, &topology))
        .expect("Failed to add signatures");

    let err = block.commit(&topology).unpack(|_| {}).unwrap_err().1;
    assert_eq!(
        err.as_ref(),
        &BlockValidationError::SignatureVerification(
            SignatureVerificationError::NotEnoughSignatures {
                votes_count: topology.min_votes_for_commit() - 1,
                min_votes_for_commit: topology.min_votes_for_commit(),
            }
        )
    );
}

#[test]
fn maps_block_validation_errors() {
    assert_block_rejection_reason(
        BlockValidationError::MerkleRootMismatch,
        Reason::MerkleRootMismatch,
    );
    assert_block_rejection_reason(BlockValidationError::EmptyBlock, Reason::EmptyBlock);
    assert_block_rejection_reason(
        BlockValidationError::DuplicateTransactions,
        Reason::TransactionValidationFailed,
    );
    assert_block_rejection_reason(
        BlockValidationError::SignatureVerification(SignatureVerificationError::LeaderMissing),
        Reason::LeaderSignatureMissing,
    );
    let chain_mismatch =
        BlockValidationError::TransactionAccept(AcceptTransactionFail::ChainIdMismatch(Mismatch {
            expected: "chain_a".parse().unwrap(),
            actual: "chain_b".parse().unwrap(),
        }));
    assert_block_rejection_reason(chain_mismatch, Reason::TransactionValidationFailed);
    let tx_limit = BlockValidationError::TransactionAccept(
        AcceptTransactionFail::TransactionLimit(TransactionLimitError {
            reason: "too big".into(),
        }),
    );
    assert_block_rejection_reason(tx_limit, Reason::TransactionValidationFailed);
    assert_block_rejection_reason(
        BlockValidationError::InvalidGenesis(InvalidGenesisError::ContainsErrors),
        Reason::InvalidGenesis,
    );
    assert_block_rejection_reason(
        BlockValidationError::ConfidentialFeaturesMismatch {
            expected: None,
            actual: None,
        },
        Reason::ConfidentialFeatureDigestMismatch,
    );
    let policy_err = BlockValidationError::ProofPolicyHashMismatch {
        expected: HashOf::from_untyped_unchecked(Hash::prehashed([1; Hash::LENGTH])),
        actual: None,
    };
    assert_block_rejection_reason(policy_err, Reason::DaProofPolicyMismatch);
    assert_block_rejection_reason(
        BlockValidationError::V2FinalityAuthorityInvalid(
            "certificate does not bind the canonical execution".to_owned(),
        ),
        Reason::ConsensusBlockRejection,
    );
    assert_block_rejection_reason(
        BlockValidationError::SnapshotBootstrapParentInvalid(
            "snapshot parent body is unexpectedly available".to_owned(),
        ),
        Reason::ConsensusBlockRejection,
    );
}

#[test]
fn maps_transaction_future_error() {
    assert_block_rejection_reason(
        BlockValidationError::TransactionInTheFuture,
        Reason::TransactionInTheFuture,
    );
}

#[test]
fn empty_block_rejected_during_validation() {
    let (state, topology, leader_private, prev_committed) = committed_blank_state_fixture();
    let prev_hash = prev_committed.as_ref().hash();

    // Candidate block with no overlays (should be rejected).
    let candidate_block = {
        let valid = ValidBlock::new_dummy_and_modify_header(&leader_private, |header| {
            header.set_height(nonzero!(2_u64));
            header.set_prev_block_hash(Some(prev_hash));
            header.creation_time_ms = 1;
            header.merkle_root = None;
        });
        with_current_state_confidential_features(
            SignedBlock::from(valid),
            &state,
            &[(0, &leader_private)],
        )
    };

    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));
    {
        let mut state_block = state.block(candidate_block.header());
        let validate_result = ValidBlock::validate(
            candidate_block.clone(),
            &topology,
            &state.chain_id.clone(),
            &ALICE_ID,
            &time_source,
            &mut state_block,
        )
        .unpack(|_| {});
        let err = match validate_result {
            Ok(_) => panic!("empty block should be rejected"),
            Err(err) => err,
        };
        assert!(matches!(err.1.as_ref(), BlockValidationError::EmptyBlock));
    }

    {
        let mut state_block = state.block(candidate_block.header());
        let events = std::cell::RefCell::new(Vec::new());
        let validate_result = ValidBlock::validate_with_events(
            candidate_block.clone(),
            &topology,
            &state.chain_id.clone(),
            &ALICE_ID,
            &time_source,
            &mut state_block,
            |event| {
                events.borrow_mut().push(event);
            },
        )
        .unpack(|_| {});
        let err = match validate_result {
            Ok(_) => panic!("empty block should be rejected"),
            Err(err) => err,
        };
        assert!(matches!(err.1.as_ref(), BlockValidationError::EmptyBlock));
        assert!(events.borrow().iter().any(|event| {
            matches!(
                event,
                PipelineEventBox::Block(block_event)
                    if matches!(block_event.status, BlockStatus::Rejected(Reason::EmptyBlock))
            )
        }));
    }

    let mut v2_voting_block: Option<super::super::VotingBlock> = None;
    let parent_time = state
        .view()
        .latest_block()
        .expect("heartbeat fixture parent")
        .header()
        .creation_time();
    let v2_cadence = candidate_block
        .header()
        .creation_time()
        .saturating_sub(parent_time);
    let v2_result = ValidBlock::validate_sumeragi_v2_candidate_keep_voting_block(
        candidate_block.clone(),
        &topology,
        &state.chain_id.clone(),
        &ALICE_ID,
        &time_source,
        v2_cadence,
        SumeragiV2ValidationContext::for_body_without_context_bound_attachments(&candidate_block),
        &state,
        &mut v2_voting_block,
    )
    .unpack(|_| {});
    let (heartbeat, staged_state) =
        v2_result.expect("Sumeragi v2 must accept a valid empty heartbeat block");
    assert!(heartbeat.as_ref().is_empty());
    drop(staged_state);

    let mut voting_block: Option<super::super::VotingBlock> = None;
    let result = ValidBlock::validate_keep_voting_block(
        candidate_block,
        &topology,
        &state.chain_id.clone(),
        &ALICE_ID,
        &time_source,
        &state,
        &mut voting_block,
        false,
    )
    .unpack(|_| {});

    let err = match result {
        Ok(_) => panic!("empty block should be rejected"),
        Err(err) => err,
    };
    assert!(matches!(err.1.as_ref(), BlockValidationError::EmptyBlock));
}

#[test]
fn v2_validation_is_wall_clock_independent_and_uses_height_context_for_reconfiguration() {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = State::new(World::new(), Arc::clone(&kura), query);
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let (leader_public, leader_private) = leader.into_parts();
    let topology = Topology::new(vec![PeerId::new(leader_public)]);

    let first = commit_block_at_height(&state, &kura, &topology, &leader_private, 1, None, 1);
    let second =
        commit_block_at_height(&state, &kura, &topology, &leader_private, 2, Some(first), 2);
    let candidate = with_current_state_confidential_features(
        SignedBlock::from(ValidBlock::new_dummy_and_modify_header(
            &leader_private,
            |header| {
                header.set_height(nonzero!(3_u64));
                header.set_prev_block_hash(Some(second));
                header.creation_time_ms = 1_000_000;
                header.merkle_root = None;
                header.set_prev_roster_evidence_hash(None);
            },
        )),
        &state,
        &[(0, &leader_private)],
    );
    assert!(candidate.previous_roster_evidence().is_none());
    let (_clock, local_time) = TimeSource::new_mock(Duration::ZERO);

    let mut legacy_voting_block = None;
    let legacy = ValidBlock::validate_keep_voting_block(
        candidate.clone(),
        &topology,
        &state.chain_id.clone(),
        &ALICE_ID,
        &local_time,
        &state,
        &mut legacy_voting_block,
        false,
    )
    .unpack(|_| {});
    assert!(matches!(
        legacy,
        Err(error) if matches!(*error.1, BlockValidationError::BlockInTheFuture)
    ));

    let mut v2_voting_block = None;
    let v2 = ValidBlock::validate_sumeragi_v2_candidate_keep_voting_block(
        candidate.clone(),
        &topology,
        &state.chain_id.clone(),
        &ALICE_ID,
        &local_time,
        Duration::from_millis(999_998),
        SumeragiV2ValidationContext::for_body_without_context_bound_attachments(&candidate),
        &state,
        &mut v2_voting_block,
    )
    .unpack(|_| {});
    let (valid, staged) = v2.expect(
                "v2 validation must depend on parent time/context, not a validator's wall clock or legacy roster sidecar",
            );
    assert!(valid.as_ref().is_empty());
    drop(staged);

    let noncanonical = with_current_state_confidential_features(
        SignedBlock::from(ValidBlock::new_dummy_and_modify_header(
            &leader_private,
            |header| {
                header.set_height(nonzero!(3_u64));
                header.set_prev_block_hash(Some(second));
                header.creation_time_ms = 1_000_001;
                header.merkle_root = None;
                header.set_prev_roster_evidence_hash(None);
            },
        )),
        &state,
        &[(0, &leader_private)],
    );
    let mut noncanonical_voting_block = None;
    let rejected = ValidBlock::validate_sumeragi_v2_candidate_keep_voting_block(
        noncanonical.clone(),
        &topology,
        &state.chain_id.clone(),
        &ALICE_ID,
        &local_time,
        Duration::from_millis(999_998),
        SumeragiV2ValidationContext::for_body_without_context_bound_attachments(&noncanonical),
        &state,
        &mut noncanonical_voting_block,
    )
    .unpack(|_| {});
    assert!(matches!(
        rejected,
        Err(error)
            if matches!(
                *error.1,
                BlockValidationError::NonCanonicalV2BlockTime {
                    expected_ms: 1_000_000,
                    actual_ms: 1_000_001,
                }
            )
    ));
}

#[test]
fn v2_snapshot_parent_enforces_authenticated_hash_height_and_logical_time() {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = State::new(World::new(), Arc::clone(&kura), query);
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let peer = PeerId::new(leader.public_key().clone());
    let topology = Topology::new(vec![peer.clone()]);
    let first = commit_block_at_height(&state, &kura, &topology, leader.private_key(), 1, None, 1);
    let second = commit_block_at_height(
        &state,
        &kura,
        &topology,
        leader.private_key(),
        2,
        Some(first),
        2,
    );
    kura.force_hash_only_block_for_testing(nonzero!(2_usize))
        .expect("remove audited parent body");
    assert!(state.view().latest_block().is_none());

    let anchor = consensus_v2::SnapshotBootstrapAnchor {
        snapshot_height: 2,
        snapshot_block_hash: second,
        snapshot_block_creation_time_ms: 2,
        snapshot_state_hash: crate::snapshot::canonical_state_snapshot_hash(&state),
    };
    let roster = vec![consensus_v2::ValidatorPower {
        validator: peer,
        power: 1,
    }];
    let context = consensus_v2::HeightContext {
        chain_id: state.chain_id_ref().clone(),
        protocol_version: consensus_v2::PROTOCOL_VERSION,
        height: 3,
        epoch: 0,
        epoch_end_height: u64::MAX,
        next_epoch_snapshot: None,
        mode: consensus_v2::ConsensusMode::Permissioned,
        parent_commit_qc: None,
        snapshot_bootstrap: Some(anchor),
        quorum: consensus_v2::DualQuorum::from_roster(&roster).expect("fixture quorum"),
        roster,
        nexus_amx_context_hash: Hash::new(b"snapshot validation Nexus/AMX"),
        execution_policy_hash: Hash::new(b"test execution policy"),
        da_layout: consensus_v2::DataAvailabilityLayout {
            encoding: consensus_v2::PayloadEncoding::Plain,
            chunk_size_bytes: 1024,
            data_shards: 0,
            parity_shards: 0,
            max_payload_size_bytes: 4096,
            max_chunk_count: 4,
        },
        leader_seed: [0x51; 32],
    };
    context.validate().expect("valid snapshot context");
    let candidate_at = |creation_time_ms| {
        SignedBlock::from(ValidBlock::new_dummy_and_modify_header(
            leader.private_key(),
            |header| {
                header.set_height(nonzero!(3_u64));
                header.set_prev_block_hash(Some(second));
                header.creation_time_ms = creation_time_ms;
                header.merkle_root = None;
                header.set_prev_roster_evidence_hash(None);
            },
        ))
    };
    let validate = |candidate: SignedBlock, context: &consensus_v2::HeightContext| {
        let mut voting_block = None;
        ValidBlock::validate_sumeragi_v2_candidate_keep_voting_block(
            candidate,
            &topology,
            &state.chain_id.clone(),
            &ALICE_ID,
            &TimeSource::new_system(),
            Duration::from_millis(10),
            SumeragiV2ValidationContext::from_height_context(context),
            &state,
            &mut voting_block,
        )
        .unpack(|_| {})
    };

    let (valid, staged) =
        validate(candidate_at(12), &context).expect("exact anchor time plus cadence is accepted");
    assert!(valid.as_ref().is_empty());
    drop(staged);
    assert!(matches!(
        validate(candidate_at(13), &context),
        Err(error)
            if matches!(
                *error.1,
                BlockValidationError::NonCanonicalV2BlockTime {
                    expected_ms: 12,
                    actual_ms: 13,
                }
            )
    ));
    let mut wrong_hash_context = context;
    wrong_hash_context
        .snapshot_bootstrap
        .as_mut()
        .expect("fixture anchor")
        .snapshot_block_hash = HashOf::from_untyped_unchecked(Hash::new(b"wrong snapshot parent"));
    assert!(matches!(
        validate(candidate_at(12), &wrong_hash_context),
        Err(error)
            if matches!(
                *error.1,
                BlockValidationError::SnapshotBootstrapParentInvalid(_)
            )
    ));
}

#[test]
fn da_only_block_is_not_rejected_as_empty() {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let topology = Topology::new(vec![PeerId::new(leader.public_key().clone())]);

    let mut world = World::new();
    insert_consensus_key(
        &mut world,
        "validator",
        &leader,
        0,
        None,
        ConsensusKeyStatus::Active,
    );
    let state = State::new_for_testing(world, Arc::clone(&kura), query);

    let _prev_hash =
        commit_block_at_height(&state, &kura, &topology, leader.private_key(), 1, None, 0);

    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));
    let record = test_da_commitment_record(LaneId::new(0), 1, 1, [0xAA, 0xBB, 0xCC, 0xEE, 0x11]);
    let bundle = DaCommitmentBundle::new(vec![record]);
    let builder = BlockBuilder::new_with_time_source(Vec::new(), time_source.clone())
        .chain(0, state.view().latest_block().as_deref())
        .with_da_commitments(Some(bundle));
    let new_block = with_current_state_da_sidecars(builder, &state)
        .sign(leader.private_key())
        .unpack(|_| {});
    let signed_block: SignedBlock = new_block.into();

    let (_validation_handle, validation_time_source) =
        TimeSource::new_mock(signed_block.header().creation_time());

    {
        let mut state_block = state.block(signed_block.header());
        ValidBlock::validate(
            signed_block.clone(),
            &topology,
            &state.chain_id.clone(),
            &ALICE_ID,
            &validation_time_source,
            &mut state_block,
        )
        .unpack(|_| {})
        .expect("DA-only block should be accepted");
    }

    {
        let mut state_block = state.block(signed_block.header());
        let events = std::cell::RefCell::new(Vec::new());
        ValidBlock::validate_with_events(
            signed_block.clone(),
            &topology,
            &state.chain_id.clone(),
            &ALICE_ID,
            &validation_time_source,
            &mut state_block,
            |event| {
                events.borrow_mut().push(event);
            },
        )
        .unpack(|_| {})
        .expect("DA-only block should be accepted");
        assert!(events.borrow().is_empty(), "no rejection events expected");
    }

    {
        let mut voting_block: Option<super::super::VotingBlock> = None;
        ValidBlock::validate_keep_voting_block(
            signed_block.clone(),
            &topology,
            &state.chain_id.clone(),
            &ALICE_ID,
            &validation_time_source,
            &state,
            &mut voting_block,
            false,
        )
        .unpack(|_| {})
        .expect("DA-only block should be accepted");
    }

    let mut voting_block: Option<super::super::VotingBlock> = None;
    let mut events = Vec::new();
    ValidBlock::validate_keep_voting_block_with_events(
        signed_block,
        &topology,
        &state.chain_id.clone(),
        &ALICE_ID,
        &validation_time_source,
        &state,
        &mut voting_block,
        false,
        |event| events.push(event),
    )
    .unpack(|_| {})
    .expect("DA-only block should be accepted");
    assert!(events.is_empty(), "no rejection events expected");
}

#[test]
fn rejection_only_block_is_not_treated_as_empty() {
    let (state, topology, leader_private, prev_committed) = committed_blank_state_fixture();

    // Build a transaction that will be rejected (authority account is absent).
    let (authority, signer) = gen_account_in("wonderland");
    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(10));
    let tx = timed_log_transaction_builder(&state.chain_id, authority, &time_source, "reject-only")
        .sign(signer.private_key());
    let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(tx));

    // Assemble and validate a block that contains the rejected transaction.
    let builder = BlockBuilder::new_with_time_source(vec![accepted], time_source.clone());
    let builder = builder.chain(0, Some(prev_committed.as_ref()));
    let new_block = with_current_state_da_sidecars(builder, &state)
        .sign(&leader_private)
        .unpack(|_| {});
    let signed_block: SignedBlock = SignedBlock::from(new_block);
    let mut voting_block: Option<super::super::VotingBlock> = None;

    let result = ValidBlock::validate_keep_voting_block(
        signed_block,
        &topology,
        &state.chain_id.clone(),
        &ALICE_ID,
        &time_source,
        &state,
        &mut voting_block,
        false,
    )
    .unpack(|_| {});

    let (valid_block, state_block) =
        result.expect("rejection-only block should not be treated as empty");
    assert_eq!(valid_block.as_ref().external_transactions().count(), 1);
    assert!(valid_block.as_ref().error(0).is_some());
    assert_eq!(valid_block.as_ref().committed_fragment_count(), Some(1));
    assert_eq!(
        state_block.committed_fragment_count(),
        1,
        "accepted blocks still commit the deterministic pipeline-event fragment"
    );
}

#[test]
fn validate_keep_voting_block_checks_committed_fragment_count_compatibility() {
    for declared_count in [99, 0] {
        let (state, topology, leader_private, prev_committed) = committed_blank_state_fixture();
        let (authority, signer) = gen_account_in("wonderland");
        let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(10));
        let label = if declared_count == 0 {
            "legacy-zero-fragment-count"
        } else {
            "forged-fragment-count"
        };
        let transaction =
            timed_log_transaction_builder(&state.chain_id, authority, &time_source, label)
                .sign(signer.private_key());
        let entry_hash = transaction.hash_as_entrypoint();
        let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(transaction));
        let builder = BlockBuilder::new_with_time_source(vec![accepted], time_source.clone())
            .chain(0, Some(prev_committed.as_ref()));
        let mut signed_block: SignedBlock = with_current_state_da_sidecars(builder, &state)
            .sign(&leader_private)
            .unpack(|_| {})
            .into();
        signed_block
            .set_transaction_results_with_transcripts(
                Vec::new(),
                &[entry_hash],
                vec![dm_transaction::signed::TransactionResultInner::Ok(
                    iroha_data_model::trigger::DataTriggerSequence::default(),
                )],
                BTreeMap::new(),
                Vec::new(),
                AxtPolicySnapshot::default(),
            )
            .expect("fixture result roots match external entrypoint");
        signed_block.set_committed_fragment_count(declared_count);

        let mut voting_block: Option<super::super::VotingBlock> = None;
        let result = ValidBlock::validate_keep_voting_block(
            signed_block,
            &topology,
            &state.chain_id,
            &ALICE_ID,
            &time_source,
            &state,
            &mut voting_block,
            false,
        )
        .unpack(|_| {});
        if declared_count == 0 {
            let (valid_block, state_block) =
                result.expect("legacy zero fragment counts should be normalized");
            assert_eq!(valid_block.as_ref().committed_fragment_count(), Some(1));
            assert_eq!(
                state_block.committed_fragment_count(),
                1,
                "accepted blocks must expose the locally executed fragment count"
            );
        } else {
            let Err((_, error)) = result else {
                panic!("forged committed fragment counts must be rejected");
            };
            assert!(matches!(
                error.as_ref(),
                BlockValidationError::CommittedFragmentCountMismatch {
                    expected: 1,
                    actual: 99,
                }
            ));
        }
    }
}

#[test]
fn validate_keep_voting_block_uses_block_time_for_ttl_checks() {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = State::new(World::new(), Arc::clone(&kura), query);

    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let (leader_public, leader_private) = leader.into_parts();
    let topology = Topology::new(vec![PeerId::new(leader_public.clone())]);

    // Seed the chain with a committed block so height and timestamps are set.
    let _ = commit_block_at_height(&state, &kura, &topology, &leader_private, 1, None, 0);

    // Build a transaction that is valid at block time but would be expired against wall-clock now.
    let (_tx_handle, tx_time_source) = TimeSource::new_mock(Duration::from_millis(0));
    let (authority, signer) = gen_account_in("ttl-synced-block");
    let mut builder = TransactionBuilder::new_with_time_source(
        state.chain_id.clone(),
        authority,
        &tx_time_source,
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_ttl(Duration::from_millis(100));
    let tx = builder
        .with_instructions([Log::new(Level::INFO, "ttl-valid-at-block-time".to_owned())])
        .sign(signer.private_key());
    let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(tx));

    let (_block_handle, block_time_source) = TimeSource::new_mock(Duration::from_millis(50));
    let builder = BlockBuilder::new_with_time_source(vec![accepted], block_time_source.clone());
    let builder = builder.chain(0, state.view().latest_block().as_deref());
    let new_block = with_current_state_da_sidecars(builder, &state)
        .sign(&leader_private)
        .unpack(|_| {});
    let signed_block: SignedBlock = SignedBlock::from(new_block);

    // Validate using a clock far in the future; TTL should be evaluated at block time.
    let (_handle, validation_time_source) = TimeSource::new_mock(Duration::from_secs(10));
    let mut voting_block: Option<super::super::VotingBlock> = None;
    let result = ValidBlock::validate_keep_voting_block(
        signed_block,
        &topology,
        &state.chain_id.clone(),
        &ALICE_ID,
        &validation_time_source,
        &state,
        &mut voting_block,
        false,
    )
    .unpack(|_| {});

    assert!(
        result.is_ok(),
        "block validation should use block timestamp for TTL checks"
    );
}

#[test]
fn validate_keep_voting_paths_populate_stateless_cache() {
    for with_events in [false, true] {
        let (state, topology, leader_private) = stateless_cache_state_fixture();
        let (_tx_handle, _block_handle, block_time_source, tx_hash, signed_block) =
            cacheable_signed_block(&state, &leader_private);
        let mut voting_block: Option<super::super::VotingBlock> = None;

        if with_events {
            let mut events = Vec::new();
            let mut timings = ValidationTimings::new();
            let result = ValidBlock::validate_keep_voting_block_with_events_and_timing(
                signed_block,
                &topology,
                &state.chain_id,
                &ALICE_ID,
                &block_time_source,
                &state,
                &mut voting_block,
                false,
                &mut timings,
                |event| events.push(event),
            )
            .unpack(|_| {});
            assert!(
                result.is_ok(),
                "validation with events should succeed and warm stateless cache"
            );
            assert!(events.is_empty(), "no rejection events expected");
            assert!(
                timings.total_ms >= timings.stateless_ms,
                "total validation timing should cover stateless timing"
            );
        } else {
            let result = ValidBlock::validate_keep_voting_block(
                signed_block,
                &topology,
                &state.chain_id,
                &ALICE_ID,
                &block_time_source,
                &state,
                &mut voting_block,
                false,
            )
            .unpack(|_| {});
            assert!(
                result.is_ok(),
                "validation should succeed and warm stateless cache"
            );
        }

        let cache = state.stateless_validation_cache().lock();
        assert!(
            cache.contains_key(&tx_hash),
            "successful static validation must populate stateless cache",
        );
    }
}

#[test]
fn block_validation_rejects_invalid_signature_despite_warmed_stateless_cache() {
    let (state, topology, leader_private) = stateless_cache_state_fixture();

    let (_tx_handle, tx_time_source) = TimeSource::new_mock(Duration::from_millis(0));
    let (authority, signer) = gen_account_in("cache-signature-test");
    let (other_authority, _) = gen_account_in("cache-signature-test");
    let valid_tx =
        timed_log_transaction_builder(&state.chain_id, authority, &tx_time_source, "cacheable")
            .sign(signer.private_key());

    let valid_accepted = AcceptedTransaction::new_unchecked(Cow::Owned(valid_tx.clone()));
    let (_valid_block_handle, valid_block_time_source) =
        TimeSource::new_mock(Duration::from_millis(10));
    let valid_builder =
        BlockBuilder::new_with_time_source(vec![valid_accepted], valid_block_time_source)
            .chain(0, state.view().latest_block().as_deref());
    let valid_block = with_current_state_da_sidecars(valid_builder, &state)
        .sign(&leader_private)
        .unpack(|_| {});
    let valid_signed_block: SignedBlock = valid_block.into();

    let mut voting_block: Option<super::super::VotingBlock> = None;
    ValidBlock::validate_keep_voting_block(
        valid_signed_block,
        &topology,
        &state.chain_id.clone(),
        &ALICE_ID,
        &TimeSource::new_system(),
        &state,
        &mut voting_block,
        false,
    )
    .unpack(|_| {})
    .expect("valid block should warm stateless cache");

    let invalid_tx = valid_tx.with_authority(other_authority);
    let invalid_hash = invalid_tx.hash();
    let invalid_accepted = AcceptedTransaction::new_unchecked(Cow::Owned(invalid_tx));
    let (_invalid_block_handle, invalid_block_time_source) =
        TimeSource::new_mock(Duration::from_millis(20));
    let invalid_builder =
        BlockBuilder::new_with_time_source(vec![invalid_accepted], invalid_block_time_source)
            .chain(0, state.view().latest_block().as_deref());
    let invalid_block = with_current_state_da_sidecars(invalid_builder, &state)
        .sign(&leader_private)
        .unpack(|_| {});
    let invalid_signed_block: SignedBlock = invalid_block.into();

    {
        let mut cache = state.stateless_validation_cache().lock();
        cache.insert_ok(invalid_hash.clone(), None, 0);
        assert!(
            cache.contains_key(&invalid_hash),
            "test setup should present the invalid transaction as cache-warmed",
        );
    }

    let mut v2_voting_block: Option<super::super::VotingBlock> = None;
    let parent_time = state
        .view()
        .latest_block()
        .expect("signature fixture parent")
        .header()
        .creation_time();
    let v2_cadence = invalid_signed_block
        .header()
        .creation_time()
        .saturating_sub(parent_time);
    let v2_result = ValidBlock::validate_sumeragi_v2_candidate_keep_voting_block(
        invalid_signed_block.clone(),
        &topology,
        &state.chain_id.clone(),
        &ALICE_ID,
        &TimeSource::new_system(),
        v2_cadence,
        SumeragiV2ValidationContext::for_body_without_context_bound_attachments(
            &invalid_signed_block,
        ),
        &state,
        &mut v2_voting_block,
    )
    .unpack(|_| {});
    let Err(v2_error) = v2_result else {
        panic!("v2 candidate validation must still reject invalid transaction signatures");
    };
    assert!(matches!(
        *v2_error.1,
        BlockValidationError::TransactionAccept(AcceptTransactionFail::SignatureVerification(_))
    ));

    let mut voting_block: Option<super::super::VotingBlock> = None;
    let result = ValidBlock::validate_keep_voting_block(
        invalid_signed_block,
        &topology,
        &state.chain_id.clone(),
        &ALICE_ID,
        &TimeSource::new_system(),
        &state,
        &mut voting_block,
        false,
    )
    .unpack(|_| {});
    let Err(err) = result else {
        panic!("invalid transaction signature must reject the block");
    };

    assert!(matches!(
        *err.1,
        BlockValidationError::TransactionAccept(AcceptTransactionFail::SignatureVerification(_))
    ));
}

#[test]
fn transaction_signature_validation_has_no_bypass_terms() {
    let needles = [
        ["signature", "_", "override"].concat(),
        ["signature", "_", "overrides"].concat(),
        ["skip", "_tx", "_signature", "_validation"].concat(),
        ["trust", "_replay", "_tx", "_signatures"].concat(),
        ["cached", "_stateless", "_ok"].concat(),
    ];
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut pending = vec![src.clone()];
    let mut hits = Vec::new();

    while let Some(path) = pending.pop() {
        let metadata = std::fs::metadata(&path).expect("source path metadata");
        if metadata.is_dir() {
            for entry in std::fs::read_dir(&path).expect("source directory readable") {
                pending.push(entry.expect("source directory entry").path());
            }
            continue;
        }
        if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
            continue;
        }

        let source = std::fs::read_to_string(&path).expect("Rust source readable");
        for needle in &needles {
            if source.contains(needle) {
                let relative = path.strip_prefix(&src).unwrap_or(&path);
                hits.push(format!("{} contains {needle}", relative.display()));
            }
        }
    }

    assert!(
        hits.is_empty(),
        "forbidden source terms:\n{}",
        hits.join("\n")
    );
}
