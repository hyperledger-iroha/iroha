#[test]
fn block_validation_reprepares_stale_contract_state_read_modify_write() {
    let chain_id = ChainId::from("durable-state-read-validation");
    let (alice, alice_keypair) = gen_account_in("wonderland");
    let (bob, bob_keypair) = gen_account_in("wonderland");
    let mut world = governance_contract_world(&[alice.clone(), bob.clone()]);

    let source = r#"
seiyaku DynamicAccessCounter {
  state StateMap<int, int> Counters;

  fn bump_hidden(int key, int delta) {
let current = Counters.get(key).unwrap_or(0);
Counters[key] = current + delta;
  }

  kotoage fn bump_direct(int key, int delta) authorize("CanEnactGovernance") {
let current = Counters.get(key).unwrap_or(0);
Counters[key] = current + delta;
  }

  kotoage fn bump_via_helper(int key, int delta) authorize("CanEnactGovernance") {
bump_hidden(key: key, delta: delta);
  }
}
"#;
    let (contract_interface, code_hash, contract_address) =
        install_test_contract(&mut world, source, &alice, &alice_keypair);

    let mut state = state_with_parallel_test_defaults(world, &chain_id);
    enable_parallel_contract_pipeline(&mut state, 2);

    let make_call = |authority: AccountId, keypair: &KeyPair, entrypoint: &str, delta: i64| {
        signed_test_contract_call(
            &chain_id,
            &contract_interface,
            &contract_address,
            code_hash,
            authority,
            keypair,
            entrypoint,
            Json::new(norito::json!({
                "key": "7",
                "delta": (delta.to_string()),
            })),
            None,
        )
    };
    let direct = make_call(alice.clone(), &alice_keypair, "bump_direct", 3);
    let helper = make_call(bob, &bob_keypair, "bump_via_helper", 5);
    let (state_block, valid) =
        validate_unchecked_transactions(&state, alice_keypair.private_key(), vec![direct, helper]);
    let results = valid
        .as_ref()
        .entrypoint_results()
        .map(|(_, _, result)| result.0.clone())
        .collect::<Vec<_>>();
    assert!(
        results.iter().all(Result::is_ok),
        "both co-batched contract calls must succeed: {results:?}"
    );

    let scoped_path = contract_state_map_path(&contract_address, "Counters", 7);
    let stored = state_block
        .world
        .smart_contract_state
        .get(&scoped_path)
        .expect("counter state must be persisted");
    let counter = decode_stored_state_int(stored);
    assert_eq!(
        counter, 8,
        "the second overlay must be recomputed from the first call's committed value"
    );
}

#[test]
fn block_validation_serializes_a_dynamic_target_that_changes_during_reprepare() {
    let chain_id = ChainId::from("dynamic-target-live-reprepare");
    let (alice, alice_keypair) = gen_account_in("wonderland");
    let (bob, bob_keypair) = gen_account_in("wonderland");
    let (charlie, charlie_keypair) = gen_account_in("wonderland");
    let (dave, dave_keypair) = gen_account_in("wonderland");
    let mut world =
        governance_contract_world(&[alice.clone(), bob.clone(), charlie.clone(), dave.clone()]);

    let source = r#"
seiyaku DynamicTarget {
  error enum DynamicTargetError {
SelectorClosed = 1,
  }

  state StateMap<int, int> Selector;
  state StateMap<int, int> Counters;

  kotoage fn choose(int key) authorize("CanEnactGovernance") {
Selector[0] = key;
  }

  kotoage fn set_selected(int value) authorize("CanEnactGovernance") {
let key = Selector.get(0).unwrap_or(1);
Counters[key] = value;
  }

  kotoage fn set_direct(int key, int value) authorize("CanEnactGovernance") {
Counters[key] = value;
  }

  kotoage fn guarded_set(int value) authorize("CanEnactGovernance") {
require(Selector.get(0).unwrap_or(0) == 2, DynamicTargetError::SelectorClosed);
Counters[3] = value;
  }
}
"#;
    let (contract_interface, code_hash, contract_address) =
        install_test_contract(&mut world, source, &alice, &alice_keypair);

    let mut state = state_with_parallel_test_defaults(world, &chain_id);
    enable_parallel_contract_pipeline(&mut state, 4);

    let make_call = |authority: AccountId,
                     keypair: &KeyPair,
                     entrypoint: &str,
                     payload: Json,
                     fixture_nonce: u64| {
        let mut metadata = Metadata::default();
        metadata.insert(
            "dynamic_target_fixture_nonce"
                .parse()
                .expect("fixture nonce name"),
            Json::new(fixture_nonce),
        );
        signed_test_contract_call(
            &chain_id,
            &contract_interface,
            &contract_address,
            code_hash,
            authority,
            keypair,
            entrypoint,
            payload,
            Some(metadata),
        )
    };
    let choose = (0_u64..)
        .find_map(|nonce| {
            let tx = make_call(
                alice.clone(),
                &alice_keypair,
                "choose",
                Json::new(norito::json!({ "key": "2" })),
                nonce,
            );
            (tx.hash_as_entrypoint().as_ref()[0] < 0x10).then_some(tx)
        })
        .expect("find selector update in the first canonical hash band");
    let selected = (0_u64..)
        .find_map(|nonce| {
            let tx = make_call(
                bob.clone(),
                &bob_keypair,
                "set_selected",
                Json::new(norito::json!({ "value": "5" })),
                nonce,
            );
            (0x40..0x50)
                .contains(&tx.hash_as_entrypoint().as_ref()[0])
                .then_some(tx)
        })
        .expect("find selected write in the second canonical hash band");
    let direct = (0_u64..)
        .find_map(|nonce| {
            let tx = make_call(
                charlie.clone(),
                &charlie_keypair,
                "set_direct",
                Json::new(norito::json!({ "key": "2", "value": "7" })),
                nonce,
            );
            (0x80..0x90)
                .contains(&tx.hash_as_entrypoint().as_ref()[0])
                .then_some(tx)
        })
        .expect("find direct write in the third canonical hash band");
    let guarded = (0_u64..)
        .find_map(|nonce| {
            let tx = make_call(
                dave.clone(),
                &dave_keypair,
                "guarded_set",
                Json::new(norito::json!({ "value": "11" })),
                nonce,
            );
            (tx.hash_as_entrypoint().as_ref()[0] >= 0xF0).then_some(tx)
        })
        .expect("find guarded write in the final canonical hash band");
    let (state_block, valid) = validate_unchecked_transactions(
        &state,
        alice_keypair.private_key(),
        vec![choose, selected, direct, guarded],
    );
    let results = valid
        .as_ref()
        .entrypoint_results()
        .map(|(_, _, result)| result.0.clone())
        .collect::<Vec<_>>();
    assert!(
        results.iter().all(Result::is_ok),
        "all dynamic-target calls must succeed: {results:?}"
    );

    let scoped_path = contract_state_map_path(&contract_address, "Counters", 2);
    let stored = state_block
        .world
        .smart_contract_state
        .get(&scoped_path)
        .expect("selected counter must be persisted");
    let counter = decode_stored_state_int(stored);
    assert_eq!(
        counter, 7,
        "a key selected during live re-execution must retain source-order conflict semantics"
    );

    let guarded_path = contract_state_map_path(&contract_address, "Counters", 3);
    let guarded_stored = state_block
        .world
        .smart_contract_state
        .get(&guarded_path)
        .expect("an initially failing VM overlay must be retried against live state");
    let guarded_value = decode_stored_state_int(guarded_stored);
    assert_eq!(guarded_value, 11);
}

#[test]
fn block_validation_non_external_entrypoint_uses_sequential_fallback() {
    let chain_id = ChainId::from("non-external-sequential-fallback");
    let (authority, keypair) = gen_account_in("wonderland");
    let state = state_with_transaction_policy(&chain_id, &authority, false, false);
    let metadata_key = Name::from_str("sequential_fallback_marker").expect("metadata key");
    let (commitment_entrypoint, _reveal_entrypoint) =
        sealed_set_key_entrypoints(&chain_id, &authority, &keypair, 2, 4, metadata_key);
    let commitment_entrypoint_hash = commitment_entrypoint.hash();
    let accepted = AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(commitment_entrypoint));
    let block = BlockBuilder::new(vec![accepted])
        .chain(0, state.view().latest_block().as_deref())
        .sign(keypair.private_key())
        .unpack(|_| {});
    let mut state_block = state.block(block.header());

    let valid_block = block
        .validate_and_record_transactions(&mut state_block)
        .unpack(|_| {});
    let results: Vec<_> = valid_block.as_ref().entrypoint_results().collect();

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].1.hash(), commitment_entrypoint_hash);
    assert!(
        results[0].2.0.is_ok(),
        "non-external entrypoint fallback must preserve execution: {:?}",
        results[0].2
    );
}

#[test]
fn block_validation_sequential_entrypoints_execute_pipeline_triggers() {
    let _guard = sumeragi_status::nexus_fee_test_lock()
        .lock()
        .expect("nexus status test lock");
    sumeragi_status::set_lane_settlement_commitments(Vec::new());
    sumeragi_status::set_lane_relay_envelopes(Vec::new());

    let chain_id = ChainId::from("sequential-pipeline-triggers");
    let (authority, keypair) = gen_account_in("wonderland");
    let domain_id = DomainId::try_new("wonderland", "universal").expect("valid domain");
    let domain = Domain::new(domain_id.clone()).build(&authority);
    let account = Account::new(authority.clone()).build(&authority);
    let mut world = World::with([domain], [account], []);
    let block_key = Name::from_str("sequential_block_pipeline_trigger").expect("metadata key");
    let tx_key = Name::from_str("sequential_tx_pipeline_trigger").expect("metadata key");
    let external_signed = TransactionBuilder::new(
        chain_id.clone(),
        authority.clone(),
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "external".to_owned())])
    .sign(keypair.private_key());
    let external_hash = external_signed.hash();
    add_pipeline_metadata_trigger(
        &mut world,
        &authority,
        "sequential_block_approved",
        block_key.clone(),
        PipelineEventFilterBox::from(BlockEventFilter::new().for_status(BlockStatus::Approved)),
    );
    add_pipeline_metadata_trigger(
        &mut world,
        &authority,
        "sequential_external_approved",
        tx_key.clone(),
        PipelineEventFilterBox::from(
            TransactionEventFilter::new()
                .for_hash(external_hash)
                .for_status(TransactionStatus::Approved),
        ),
    );
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new_with_chain(world, kura, query_handle, chain_id.clone());
    install_test_lane_manifests(&state);
    let metadata_key = Name::from_str("sequential_commitment_marker").expect("metadata key");
    let (commitment_entrypoint, _reveal_entrypoint) =
        sealed_set_key_entrypoints(&chain_id, &authority, &keypair, 2, 4, metadata_key);
    let commitment_entrypoint_hash = commitment_entrypoint.hash();
    let external_entrypoint_hash = external_signed.hash_as_entrypoint();

    let lane_incarnation = Hash::new(b"sequential-settlement-lane-incarnation");
    let validator_set = vec![PeerId::new(keypair.public_key().clone())];
    let mut ownership = dm_consensus::SumeragiLanePayloadOwnership {
        proposal_height: 1,
        proposal_view: 0,
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        lane_incarnation,
        lane_block_height: 1,
        lane_block_view: 0,
        subject_hash: Hash::new(b"sequential settlement subject placeholder"),
        qc_mode_tag: LaneRelayEnvelope::lane_qc_mode_tag_for(
            LaneId::SINGLE,
            DataSpaceId::UNIVERSAL,
            chain_id.as_str(),
        ),
        accepted_candidate_indices: vec![0, 1],
        accepted_transaction_hashes: vec![
            Hash::from(external_entrypoint_hash),
            Hash::from(commitment_entrypoint_hash),
        ],
        previous_lane_block_height: 0,
        previous_lane_block_descriptor_hash: None,
        lane_block_descriptor_hash: Some(Hash::new(
            b"sequential settlement descriptor placeholder",
        )),
        lane_block_descriptor_validator_set: validator_set,
        lane_block_descriptor_validator_count: 1,
        lane_block_descriptor_min_quorum: 1,
        payload_ownership_hash: Hash::new(b"sequential settlement ownership placeholder"),
        rbc_instance_hash: Hash::new(b"sequential settlement rbc placeholder"),
    };
    let replay_hashes = ownership
        .compute_replay_hashes()
        .expect("sequential settlement ownership replay hashes");
    ownership.subject_hash = replay_hashes.subject_hash;
    ownership.payload_ownership_hash = replay_hashes.payload_ownership_hash;
    ownership.rbc_instance_hash = replay_hashes.rbc_instance_hash;
    ownership.lane_block_descriptor_hash = Some(replay_hashes.lane_block_descriptor_hash);
    let execution_context = BlockExecutionContextBundle::new(vec![
        ExternalExecutionContext::new(
            external_entrypoint_hash,
            LaneId::SINGLE,
            DataSpaceId::UNIVERSAL,
        ),
        ExternalExecutionContext::new(
            commitment_entrypoint_hash,
            LaneId::SINGLE,
            DataSpaceId::UNIVERSAL,
        ),
    ])
    .with_lane_payload_ownerships(vec![ownership]);

    let accepted_external = AcceptedTransaction::new_unchecked(Cow::Owned(external_signed));
    let accepted_commitment =
        AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(commitment_entrypoint));
    let block = BlockBuilder::new(vec![accepted_external, accepted_commitment])
        .chain(0, state.view().latest_block().as_deref())
        .with_execution_context(Some(execution_context))
        .sign(keypair.private_key())
        .unpack(|_| {});
    let mut state_block = state.block(block.header());
    let mut source_id = [0; Hash::LENGTH];
    source_id.copy_from_slice(external_hash.as_ref());
    state_block.record_settlement_receipt(
        external_hash,
        test_settlement::PendingSettlement {
            source_id,
            asset_definition_id: AssetDefinitionId::new(
                domain_id,
                "settlement".parse().expect("asset name"),
            ),
            local_amount: test_settlement::quantity_from_micro_units(11),
            xor_due: test_settlement::quantity_from_micro_units(7),
            xor_after_haircut: test_settlement::quantity_from_micro_units(6),
            xor_variance: test_settlement::quantity_from_micro_units(1),
            timestamp_ms: 1,
            liquidity_profile: settlement_router::LiquidityProfile::Tier1,
            volatility_bucket: test_settlement::VolatilityBucket::Stable,
            twap_local_per_xor: Numeric::one(),
            epsilon_bps: 25,
            twap_window_seconds: 60,
            oracle_timestamp_ms: 1,
        },
    );

    let valid_block = block
        .validate_and_record_transactions(&mut state_block)
        .unpack(|_| {});
    assert!(
        valid_block
            .as_ref()
            .entrypoint_results()
            .all(|(_, _, result)| result.0.is_ok()),
        "mixed sequential block should validate successfully"
    );
    let (block_value, tx_value) = state_block
        .world
        .map_account(&authority, |account| {
            (
                account.value().metadata().get(&block_key).cloned(),
                account.value().metadata().get(&tx_key).cloned(),
            )
        })
        .expect("authority account exists");
    assert_eq!(block_value, Some(Json::new("ok")));
    assert_eq!(tx_value, Some(Json::new("ok")));

    let snapshot = sumeragi_status::snapshot();
    assert_eq!(snapshot.lane_settlement_commitments.len(), 1);
    let settlement = &snapshot.lane_settlement_commitments[0];
    assert_eq!(settlement.lane_id, LaneId::SINGLE);
    assert_eq!(settlement.dataspace_id, DataSpaceId::UNIVERSAL);
    assert_eq!(settlement.lane_incarnation, lane_incarnation);
    assert_eq!(settlement.block_height, 1);
    assert_eq!(settlement.tx_count, 1);
    assert_eq!(settlement.receipts.len(), 1);
    assert_eq!(settlement.receipts[0].source_id, source_id);

    sumeragi_status::set_lane_settlement_commitments(Vec::new());
    sumeragi_status::set_lane_relay_envelopes(Vec::new());
}

#[test]
fn block_validation_sealed_only_entrypoint_executes_only_block_pipeline_trigger() {
    let chain_id = ChainId::from("sealed-only-pipeline-triggers");
    let (authority, keypair) = gen_account_in("wonderland");
    let domain_id = DomainId::try_new("wonderland", "universal").expect("valid domain");
    let domain = Domain::new(domain_id).build(&authority);
    let account = Account::new(authority.clone()).build(&authority);
    let mut world = World::with([domain], [account], []);
    let [block_key, wrong_block_height_key, tx_key, any_tx_key] = [
        "sealed_only_block_pipeline_trigger",
        "sealed_only_wrong_height_block_pipeline_trigger",
        "sealed_only_tx_pipeline_trigger",
        "sealed_only_any_tx_pipeline_trigger",
    ]
    .map(|key| Name::from_str(key).expect("metadata key"));
    let dummy_signed = TransactionBuilder::new(
        chain_id.clone(),
        authority.clone(),
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "dummy".to_owned())])
    .sign(keypair.private_key());
    let trigger_cases = [
        (
            "sealed_only_block_approved",
            block_key.clone(),
            PipelineEventFilterBox::from(BlockEventFilter::new().for_status(BlockStatus::Approved)),
        ),
        (
            "sealed_only_wrong_height_block_approved",
            wrong_block_height_key.clone(),
            PipelineEventFilterBox::from(
                BlockEventFilter::new()
                    .for_height(nonzero!(9999_u64))
                    .for_status(BlockStatus::Approved),
            ),
        ),
        (
            "sealed_only_dummy_tx_approved",
            tx_key.clone(),
            PipelineEventFilterBox::from(
                TransactionEventFilter::new()
                    .for_hash(dummy_signed.hash())
                    .for_status(TransactionStatus::Approved),
            ),
        ),
        (
            "sealed_only_any_tx_approved",
            any_tx_key.clone(),
            PipelineEventFilterBox::from(
                TransactionEventFilter::new().for_status(TransactionStatus::Approved),
            ),
        ),
    ];
    for (trigger_id, key, filter) in trigger_cases {
        add_pipeline_metadata_trigger(&mut world, &authority, trigger_id, key, filter);
    }
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new_with_chain(world, kura, query_handle, chain_id.clone());
    install_test_lane_manifests(&state);
    let metadata_key = Name::from_str("sealed_only_commitment_marker").expect("metadata key");
    let (commitment_entrypoint, _reveal_entrypoint) =
        sealed_set_key_entrypoints(&chain_id, &authority, &keypair, 2, 4, metadata_key);
    let accepted_commitment =
        AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(commitment_entrypoint));
    let block = BlockBuilder::new(vec![accepted_commitment])
        .chain(0, state.view().latest_block().as_deref())
        .sign(keypair.private_key())
        .unpack(|_| {});
    assert_ne!(block.header().height(), nonzero!(9999_u64));
    let mut state_block = state.block(block.header());

    let valid_block = block
        .validate_and_record_transactions(&mut state_block)
        .unpack(|_| {});
    assert!(
        valid_block
            .as_ref()
            .entrypoint_results()
            .all(|(_, _, result)| result.0.is_ok()),
        "sealed-only block should validate successfully"
    );
    let [
        block_value,
        wrong_block_height_value,
        tx_value,
        any_tx_value,
    ] = state_block
        .world
        .map_account(&authority, |account| {
            [&block_key, &wrong_block_height_key, &tx_key, &any_tx_key]
                .map(|key| account.value().metadata().get(key).cloned())
        })
        .expect("authority account exists");
    assert_eq!(block_value, Some(Json::new("ok")));
    assert_eq!(
        wrong_block_height_value, None,
        "approved block trigger must not match a different block height"
    );
    assert_eq!(
        tx_value, None,
        "sealed-only entrypoints must not synthesize transaction pipeline events for arbitrary hashes"
    );
    assert_eq!(
        any_tx_value, None,
        "sealed-only entrypoints must not synthesize broad transaction pipeline events"
    );
}

#[test]
fn block_validation_sequential_entrypoints_execute_rejected_transaction_pipeline_trigger() {
    let chain_id = ChainId::from("sequential-rejected-pipeline-trigger");
    let (authority, keypair) = gen_account_in("wonderland");
    let domain_id = DomainId::try_new("wonderland", "universal").expect("valid domain");
    let domain = Domain::new(domain_id.clone()).build(&authority);
    let account = Account::new(authority.clone()).build(&authority);
    let mut world = World::with([domain], [account], []);
    let [
        block_key,
        wrong_block_status_key,
        rejected_key,
        approved_key,
        wrong_rejected_key,
        wrong_hash_key,
        wrong_height_key,
        wrong_lane_key,
        wrong_dataspace_key,
    ] = [
        "sequential_rejected_block_pipeline_trigger",
        "sequential_wrong_committed_block_pipeline_trigger",
        "sequential_rejected_tx_pipeline_trigger",
        "sequential_wrong_approved_tx_pipeline_trigger",
        "sequential_wrong_rejected_tx_pipeline_trigger",
        "sequential_wrong_hash_rejected_tx_pipeline_trigger",
        "sequential_wrong_height_rejected_tx_pipeline_trigger",
        "sequential_wrong_lane_rejected_tx_pipeline_trigger",
        "sequential_wrong_dataspace_rejected_tx_pipeline_trigger",
    ]
    .map(|key| Name::from_str(key).expect("metadata key"));
    let external_signed = TransactionBuilder::new(
        chain_id.clone(),
        authority.clone(),
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Unregister::domain(
        DomainId::try_new("missing-domain", "universal").expect("valid domain id"),
    )])
    .sign(keypair.private_key());
    let external_hash = external_signed.hash();
    let wrong_hash: HashOf<SignedTransaction> =
        HashOf::from_untyped_unchecked(Hash::prehashed([0xE7; Hash::LENGTH]));
    let rejection = {
        let probe_domain = Domain::new(domain_id.clone()).build(&authority);
        let probe_account = Account::new(authority.clone()).build(&authority);
        let probe_state = State::new_with_chain(
            World::with([probe_domain], [probe_account], []),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            chain_id.clone(),
        );
        install_test_lane_manifests(&probe_state);
        let probe_block = BlockBuilder::new(vec![AcceptedTransaction::new_unchecked(Cow::Owned(
            external_signed.clone(),
        ))])
        .chain(0, probe_state.view().latest_block().as_deref())
        .sign(keypair.private_key())
        .unpack(|_| {});
        let mut probe_state_block = probe_state.block(probe_block.header());
        let valid_probe = probe_block
            .validate_and_record_transactions(&mut probe_state_block)
            .unpack(|_| {});
        valid_probe
            .as_ref()
            .entrypoint_results()
            .next()
            .expect("probe result")
            .2
            .0
            .as_ref()
            .expect_err("probe transaction must reject")
            .clone()
    };
    let trigger_cases = [
        (
            "sequential_rejected_block_approved",
            block_key.clone(),
            PipelineEventFilterBox::from(BlockEventFilter::new().for_status(BlockStatus::Approved)),
        ),
        (
            "sequential_rejected_block_wrong_committed",
            wrong_block_status_key.clone(),
            PipelineEventFilterBox::from(
                BlockEventFilter::new().for_status(BlockStatus::Committed),
            ),
        ),
        (
            "sequential_external_rejected",
            rejected_key.clone(),
            PipelineEventFilterBox::from(
                TransactionEventFilter::new()
                    .for_hash(external_hash)
                    .for_status(TransactionStatus::Rejected(Box::new(rejection.clone()))),
            ),
        ),
        (
            "sequential_external_wrong_approved",
            approved_key.clone(),
            PipelineEventFilterBox::from(
                TransactionEventFilter::new()
                    .for_hash(external_hash)
                    .for_status(TransactionStatus::Approved),
            ),
        ),
        (
            "sequential_external_wrong_rejected",
            wrong_rejected_key.clone(),
            PipelineEventFilterBox::from(
                TransactionEventFilter::new()
                    .for_hash(external_hash)
                    .for_status(TransactionStatus::Rejected(Box::new(
                        TransactionRejectionReason::Validation(ValidationFail::TooComplex),
                    ))),
            ),
        ),
        (
            "sequential_external_wrong_hash_rejected",
            wrong_hash_key.clone(),
            PipelineEventFilterBox::from(
                TransactionEventFilter::new()
                    .for_hash(wrong_hash)
                    .for_status(TransactionStatus::Rejected(Box::new(rejection.clone()))),
            ),
        ),
        (
            "sequential_external_wrong_height_rejected",
            wrong_height_key.clone(),
            PipelineEventFilterBox::from(
                TransactionEventFilter::new()
                    .for_hash(external_hash)
                    .for_block_height(Some(nonzero!(9999_u64)))
                    .for_status(TransactionStatus::Rejected(Box::new(rejection.clone()))),
            ),
        ),
        (
            "sequential_external_wrong_lane_rejected",
            wrong_lane_key.clone(),
            PipelineEventFilterBox::from(
                TransactionEventFilter::new()
                    .for_hash(external_hash)
                    .for_lane_id(LaneId::new(7))
                    .for_status(TransactionStatus::Rejected(Box::new(rejection.clone()))),
            ),
        ),
        (
            "sequential_external_wrong_dataspace_rejected",
            wrong_dataspace_key.clone(),
            PipelineEventFilterBox::from(
                TransactionEventFilter::new()
                    .for_hash(external_hash)
                    .for_dataspace_id(DataSpaceId::new(7))
                    .for_status(TransactionStatus::Rejected(Box::new(rejection.clone()))),
            ),
        ),
    ];
    for (trigger_id, key, filter) in trigger_cases {
        add_pipeline_metadata_trigger(&mut world, &authority, trigger_id, key, filter);
    }
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new_with_chain(world, kura, query_handle, chain_id.clone());
    install_test_lane_manifests(&state);
    let metadata_key =
        Name::from_str("sequential_rejected_commitment_marker").expect("metadata key");
    let (commitment_entrypoint, _reveal_entrypoint) =
        sealed_set_key_entrypoints(&chain_id, &authority, &keypair, 2, 4, metadata_key);
    let accepted_external = AcceptedTransaction::new_unchecked(Cow::Owned(external_signed));
    let accepted_commitment =
        AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(commitment_entrypoint));
    let block = BlockBuilder::new(vec![accepted_external, accepted_commitment])
        .chain(0, state.view().latest_block().as_deref())
        .sign(keypair.private_key())
        .unpack(|_| {});
    assert_ne!(block.header().height(), nonzero!(9999_u64));
    let mut state_block = state.block(block.header());

    let valid_block = block
        .validate_and_record_transactions(&mut state_block)
        .unpack(|_| {});
    let results: Vec<_> = valid_block.as_ref().entrypoint_results().collect();
    assert!(
        results.iter().any(|(_, _, result)| result.0.is_err()),
        "mixed sequential block should record the failing external transaction"
    );
    let [
        block_value,
        wrong_block_status_value,
        rejected_value,
        approved_value,
        wrong_rejected_value,
        wrong_hash_value,
        wrong_height_value,
        wrong_lane_value,
        wrong_dataspace_value,
    ] = state_block
        .world
        .map_account(&authority, |account| {
            [
                &block_key,
                &wrong_block_status_key,
                &rejected_key,
                &approved_key,
                &wrong_rejected_key,
                &wrong_hash_key,
                &wrong_height_key,
                &wrong_lane_key,
                &wrong_dataspace_key,
            ]
            .map(|key| account.value().metadata().get(key).cloned())
        })
        .expect("authority account exists");
    assert_eq!(block_value, Some(Json::new("ok")));
    assert_eq!(
        wrong_block_status_value, None,
        "approved sequential block must not match a committed block filter"
    );
    assert_eq!(rejected_value, Some(Json::new("ok")));
    assert_eq!(
        approved_value, None,
        "rejected transaction must not match approved transaction filters"
    );
    assert_eq!(
        wrong_rejected_value, None,
        "rejected transaction must not match a different rejection reason"
    );
    assert_eq!(
        wrong_hash_value, None,
        "rejected transaction must not match a different hash"
    );
    assert_eq!(
        wrong_height_value, None,
        "rejected transaction must not match a different block height"
    );
    assert_eq!(
        wrong_lane_value, None,
        "rejected transaction must not match a different lane"
    );
    assert_eq!(
        wrong_dataspace_value, None,
        "rejected transaction must not match a different dataspace"
    );
}

#[test]
fn block_pipeline_executes_sealed_reveal_and_records_entrypoint_hash() {
    let chain_id = ChainId::from("sealed-block-pipeline");
    let (authority, keypair) = gen_account_in("wonderland");
    let state = state_with_transaction_policy(&chain_id, &authority, false, false);
    let metadata_key = Name::from_str("sealed_reveal_executed").expect("metadata key");
    let (commitment_entrypoint, reveal_entrypoint) =
        sealed_set_key_entrypoints(&chain_id, &authority, &keypair, 2, 4, metadata_key.clone());
    let commitment_entrypoint_hash = commitment_entrypoint.hash();
    let reveal_entrypoint_hash = reveal_entrypoint.hash();

    let accepted_commitment =
        AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(commitment_entrypoint));
    let (_commit_clock, commit_time_source) = TimeSource::new_mock(Duration::from_millis(1));
    let commitment_block =
        BlockBuilder::new_with_time_source(vec![accepted_commitment], commit_time_source)
            .chain(0, state.view().latest_block().as_deref())
            .sign(keypair.private_key())
            .unpack(|_| {});
    let mut commitment_state_block = state.block(commitment_block.header);
    let initial_smart_contract_state_len = commitment_state_block.world.smart_contract_state.len();
    let valid_commitment_block = commitment_block
        .validate_and_record_transactions(&mut commitment_state_block)
        .unpack(|_| {});

    let commitment_result = valid_commitment_block
        .as_ref()
        .entrypoint_results()
        .next()
        .expect("commitment result");
    assert_eq!(commitment_result.1.hash(), commitment_entrypoint_hash);
    assert!(
        commitment_result.2.0.is_ok(),
        "sealed commitment must execute successfully: {:?}",
        commitment_result.2
    );
    assert_eq!(
        commitment_state_block.world.smart_contract_state.len(),
        initial_smart_contract_state_len + 1,
        "commitment block should leave one pending sealed commitment"
    );
    commitment_state_block.commit().expect("commitment commit");
    let commitment_signed_block: SignedBlock = valid_commitment_block.into();

    let accepted_reveal =
        AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(reveal_entrypoint));
    let (_reveal_clock, reveal_time_source) = TimeSource::new_mock(Duration::from_millis(2));
    let reveal_block =
        BlockBuilder::new_with_time_source(vec![accepted_reveal], reveal_time_source)
            .chain(0, Some(&commitment_signed_block))
            .sign(keypair.private_key())
            .unpack(|_| {});
    let mut reveal_state_block = state.block(reveal_block.header);
    let valid_reveal_block = reveal_block
        .validate_and_record_transactions(&mut reveal_state_block)
        .unpack(|_| {});

    let reveal_result = valid_reveal_block
        .as_ref()
        .entrypoint_results()
        .next()
        .expect("reveal result");
    assert_eq!(reveal_result.1.hash(), reveal_entrypoint_hash);
    assert!(
        reveal_result.2.0.is_ok(),
        "sealed reveal must execute the inner transaction: {:?}",
        reveal_result.2
    );
    assert_eq!(
        reveal_state_block.world.smart_contract_state.len(),
        initial_smart_contract_state_len,
        "successful reveal should consume the pending commitment"
    );
    let metadata_value = reveal_state_block
        .world
        .map_account(&authority, |account| {
            account.value().metadata().get(&metadata_key).cloned()
        })
        .expect("authority account exists");
    assert_eq!(metadata_value, Some(Json::new("revealed")));
}

#[test]
fn prune_expired_sealed_commitments_removes_pending_state_after_deadline() {
    let chain_id = ChainId::from("sealed-prune-pipeline");
    let (authority, keypair) = gen_account_in("wonderland");
    let state = state_with_transaction_policy(&chain_id, &authority, false, false);
    let metadata_key = Name::from_str("sealed_prune_marker").expect("metadata key");
    let (commitment_entrypoint, _reveal_entrypoint) =
        sealed_set_key_entrypoints(&chain_id, &authority, &keypair, 2, 2, metadata_key);

    let accepted_commitment =
        AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(commitment_entrypoint));
    let (_commit_clock, commit_time_source) = TimeSource::new_mock(Duration::from_millis(1));
    let commitment_block =
        BlockBuilder::new_with_time_source(vec![accepted_commitment], commit_time_source)
            .chain(0, state.view().latest_block().as_deref())
            .sign(keypair.private_key())
            .unpack(|_| {});
    let mut commitment_state_block = state.block(commitment_block.header);
    let initial_smart_contract_state_len = commitment_state_block.world.smart_contract_state.len();
    let valid_commitment_block = commitment_block
        .validate_and_record_transactions(&mut commitment_state_block)
        .unpack(|_| {});
    assert!(
        valid_commitment_block
            .as_ref()
            .entrypoint_results()
            .all(|(_, _, result)| result.0.is_ok()),
        "commitment block should not reject the sealed commitment"
    );
    assert_eq!(
        commitment_state_block.world.smart_contract_state.len(),
        initial_smart_contract_state_len + 1
    );
    commitment_state_block.commit().expect("commitment commit");

    let prune_header = BlockHeader::new(nonzero!(3_u64), None, None, None, 3, 0);
    let mut prune_state_block = state.block(prune_header);
    assert_eq!(
        prune_state_block.world.smart_contract_state.len(),
        initial_smart_contract_state_len + 1,
        "pending commitment should still be visible before pruning"
    );

    let pruned = crate::tx::prune_expired_sealed_commitments(&mut prune_state_block);

    assert_eq!(pruned, 1);
    assert_eq!(
        prune_state_block.world.smart_contract_state.len(),
        initial_smart_contract_state_len,
        "expired sealed commitment should be removed after its deadline"
    );
}

#[test]
fn block_pipeline_rejects_expired_height_ttl() {
    let chain_id = ChainId::from("block-height-ttl-check");
    let (authority, keypair) = gen_account_in("wonderland");
    let state = state_with_transaction_policy(&chain_id, &authority, true, false);
    let mut metadata = Metadata::default();
    metadata.insert(
        Name::from_str("expires_at_height").expect("metadata key"),
        Json::from(2_u64),
    );

    let error =
        policy_rejection_message(&state, &chain_id, &authority, &keypair, metadata, "expired");
    assert!(error.contains("expired"), "unexpected rejection: {error}");
}

#[test]
fn block_pipeline_rejects_non_increasing_tx_sequence() {
    let chain_id = ChainId::from("block-sequence-check");
    let (authority, keypair) = gen_account_in("wonderland");
    let state = state_with_transaction_policy(&chain_id, &authority, false, true);
    {
        let mut world = state.world.block();
        world.tx_sequences.insert(authority.clone(), 5);
        world.commit();
    }
    let mut metadata = Metadata::default();
    metadata.insert(
        Name::from_str("tx_sequence").expect("metadata key"),
        Json::from(5_u64),
    );

    let error = policy_rejection_message(
        &state, &chain_id, &authority, &keypair, metadata, "sequence",
    );
    assert!(error.contains("sequence"), "unexpected rejection: {error}");
}

#[tokio::test]
async fn should_reject_due_to_repetition() {
    let chain_id = ChainId::from("00000000-0000-0000-0000-000000000000");

    // Predefined world state
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("Valid");
    let account = Account::new(alice_id.clone()).build(&alice_id);
    let domain = Domain::new(domain_id).build(&alice_id);
    let world = World::with([domain], [account], []);
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new(world, kura, query_handle);
    install_test_lane_manifests(&state);
    // Creating an instruction
    let asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").expect("domain id"),
        "xor".parse().expect("asset name"),
    );
    // Make two distinct signed transactions that attempt the same state
    // transition. Exact duplicate signed hashes are rejected by the block
    // execution-context boundary before instruction evaluation.
    let make_transaction = |creation_time_ms| {
        let mut builder = TransactionBuilder::new(
            chain_id.clone(),
            alice_id.clone(),
            dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
        );
        builder.set_creation_time(Duration::from_millis(creation_time_ms));
        builder
            .with_instructions([Register::asset_definition(
                AssetDefinition::numeric(asset_definition_id.clone()).with_name("xor".to_owned()),
            )])
            .sign(alice_keypair.private_key())
    };
    let first_tx = make_transaction(0);
    let second_tx = make_transaction(1);
    let first_tx = accept_test_transaction_with_message(&state, &chain_id, first_tx, "Valid");
    let second_tx = accept_test_transaction_with_message(&state, &chain_id, second_tx, "Valid");

    // Creating a block of two semantically repetitive transactions and validating it
    let (state_block, valid_block) = validate_accepted_transactions(
        &state,
        alice_keypair.private_key(),
        vec![first_tx, second_tx],
    );
    state_block.commit().unwrap();

    // The 1st transaction should be confirmed and the 2nd rejected
    assert_eq!(valid_block.as_ref().errors().next().unwrap().0, 1);
}

#[tokio::test]
async fn tx_order_same_in_validation_and_revalidation() {
    let chain_id = ChainId::from("00000000-0000-0000-0000-000000000000");

    // Predefined world state
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("Valid");
    let account = Account::new(alice_id.clone()).build(&alice_id);
    let domain = Domain::new(domain_id).build(&alice_id);
    let domain_a_id = DomainId::try_new("domain-a", "universal").unwrap();
    let domain_b_id = DomainId::try_new("domain-b", "universal").unwrap();
    let mut world = World::with([domain], [account], []);
    seed_domain_name_lease(&mut world, &alice_id, &domain_a_id);
    seed_domain_name_lease(&mut world, &alice_id, &domain_b_id);
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new(world, kura, query_handle);
    install_test_lane_manifests(&state);
    // Two independent register instructions (no ordering dependencies)
    let domain_a = Register::domain(Domain::new(domain_a_id));
    let domain_b = Register::domain(Domain::new(domain_b_id));

    let tx = TransactionBuilder::new(
        chain_id.clone(),
        alice_id.clone(),
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions::<InstructionBox>([domain_a.into()])
    .sign(alice_keypair.private_key());
    let tx = accept_test_transaction_with_message(&state, &chain_id, tx, "Valid");

    let fail_domain_id = DomainId::try_new("missing-domain", "universal").expect("valid id");
    let fail_instruction = Unregister::domain(fail_domain_id);
    let succeed_instruction = domain_b;

    let tx0 = TransactionBuilder::new(
        chain_id.clone(),
        alice_id.clone(),
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions::<InstructionBox>([fail_instruction.into()])
    .sign(alice_keypair.private_key());
    let tx0 = accept_test_transaction_with_message(&state, &chain_id, tx0, "Valid");

    let tx2 = TransactionBuilder::new(
        chain_id.clone(),
        alice_id,
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions::<InstructionBox>([succeed_instruction.into()])
    .sign(alice_keypair.private_key());
    let tx2 = accept_test_transaction_with_message(&state, &chain_id, tx2, "Valid");

    let fail_hash = tx0.as_ref().hash_as_entrypoint();
    let register_hash = tx.as_ref().hash_as_entrypoint();
    let succeed_hash = tx2.as_ref().hash_as_entrypoint();

    // Creating a block of two identical transactions and validating it
    let (state_block, valid_block) =
        validate_accepted_transactions(&state, alice_keypair.private_key(), vec![tx0, tx, tx2]);
    state_block.commit().unwrap();

    // The 1st transaction should fail and 2nd succeed
    let block_ref = valid_block.as_ref();
    let outcomes: Vec<_> = block_ref
        .entrypoint_hashes()
        .zip(block_ref.results())
        .collect();

    let lookup = |hash: &_, label: &str| {
        outcomes
            .iter()
            .find(|(entry_hash, _)| entry_hash == hash)
            .unwrap_or_else(|| panic!("missing result for {label}"))
            .1
            .as_ref()
    };

    let fail_result = lookup(&fail_hash, "fail tx");
    assert!(fail_result.is_err(), "fail tx must be rejected");
    let register_result = lookup(&register_hash, "register tx");
    assert!(
        register_result.is_ok(),
        "register tx must succeed, got {register_result:?}"
    );
    let succeed_result = lookup(&succeed_hash, "succeed tx");
    assert!(
        succeed_result.is_ok(),
        "succeed tx must succeed, got {succeed_result:?}"
    );
}

#[tokio::test]
async fn failed_transactions_revert() {
    let chain_id = ChainId::from("00000000-0000-0000-0000-000000000000");

    // Predefined world state
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("Valid");
    let account = Account::new(alice_id.clone()).build(&alice_id);
    let domain = Domain::new(domain_id).build(&alice_id);
    let created_domain_id = DomainId::try_new("domain", "universal").expect("Valid");
    let mut world = World::with([domain], [account], []);
    seed_domain_name_lease(&mut world, &alice_id, &created_domain_id);
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new(world, kura, query_handle);
    install_test_lane_manifests(&state);
    let create_domain = Register::domain(Domain::new(created_domain_id));
    let asset_definition_id = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("domain", "universal").unwrap(),
        "coin".parse().unwrap(),
    );
    let create_asset = Register::asset_definition(
        AssetDefinition::numeric(asset_definition_id).with_name("coin".to_owned()),
    );
    let fail_isi = Unregister::domain(DomainId::try_new("dummy", "universal").unwrap());
    let tx_fail = TransactionBuilder::new(
        chain_id.clone(),
        alice_id.clone(),
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions::<InstructionBox>([create_domain.clone().into(), fail_isi.into()])
    .sign(alice_keypair.private_key());
    let tx_fail = accept_test_transaction_with_message(&state, &chain_id, tx_fail, "Valid");
    let tx_accept = TransactionBuilder::new(
        chain_id.clone(),
        alice_id,
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions::<InstructionBox>([create_domain.into(), create_asset.into()])
    .sign(alice_keypair.private_key());
    let tx_accept = accept_test_transaction_with_message(&state, &chain_id, tx_accept, "Valid");

    let fail_hash = tx_fail.as_ref().hash_as_entrypoint();
    let accept_hash = tx_accept.as_ref().hash_as_entrypoint();

    // Creating a block of where first transaction must fail and second one fully executed
    let (state_block, valid_block) = validate_accepted_transactions(
        &state,
        alice_keypair.private_key(),
        vec![tx_fail, tx_accept],
    );
    state_block.commit().unwrap();

    let block_ref = valid_block.as_ref();
    let outcomes: Vec<_> = block_ref
        .entrypoint_hashes()
        .zip(block_ref.results())
        .collect();

    let lookup = |target: &_, msg: &str| {
        outcomes
            .iter()
            .find(|(hash, _)| hash == target)
            .unwrap_or_else(|| panic!("missing result for {msg}"))
            .1
            .as_ref()
    };

    let fail_result = lookup(&fail_hash, "fail tx");
    assert!(fail_result.is_err(), "Failing tx must be rejected");
    let accept_result = lookup(&accept_hash, "accept tx");
    assert!(
        accept_result.is_ok(),
        "Second tx must succeed, got {accept_result:?}"
    );
}

#[test]
fn rejected_live_batch_business_execution_still_charges_nexus_fee() {
    let _guard = nexus_fee_test_guard(false);

    let chain_id = ChainId::from("rejected-live-batch-fee-test");
    let fixture = nexus_fee_fixture(&chain_id, true);
    let latest_signed = latest_signed_test_block();

    let created_domain_id = DomainId::try_new("fee-created", "universal").unwrap();
    let create_domain = Register::domain(Domain::new(created_domain_id.clone()));
    let fail_instruction =
        Unregister::domain(DomainId::try_new("missing-domain", "universal").unwrap());
    let fee_payment = nexus_fee_payment(&fixture.definition);
    let mut builder = TransactionBuilder::new(chain_id.clone(), fixture.payer.clone(), fee_payment);
    builder.set_creation_time(Duration::from_millis(0));
    let tx = builder
        .with_executable(Executable::Batch(
            vec![
                ExecutableBatchItem::Instruction(create_domain.into()),
                ExecutableBatchItem::Instruction(fail_instruction.into()),
            ]
            .into(),
        ))
        .sign(fixture.payer_keypair.private_key());
    let (state_block, valid_block) = fixture.validate_transaction(&chain_id, &latest_signed, tx);

    assert_eq!(
        valid_block.as_ref().errors().next().map(|(idx, _)| idx),
        Some(0)
    );
    let first_error = valid_block
        .as_ref()
        .errors()
        .next()
        .map(|(_, err)| format!("{err:?}"));
    let (payer_balance, sink_balance) = fixture.balances(&state_block);

    assert_eq!(
        payer_balance, "9",
        "rejected mixed batch must still pay its Nexus fee; tx error: {first_error:?}"
    );
    assert_eq!(sink_balance, "0");
    assert!(
        state_block.world.domain(&created_domain_id).is_err(),
        "failed transaction state changes must still be rolled back"
    );
}

#[test]
fn rejected_contract_only_batch_vm_error_still_charges_nexus_fee() {
    let _guard = nexus_fee_test_guard(false);

    let chain_id = ChainId::from("rejected-contract-batch-fee-test");
    let (payer_id, payer_keypair) = gen_account_in("wonderland");
    let (sink_id, _sink_keypair) = gen_account_in("wonderland");
    let domain_id = DomainId::try_new("wonderland", "universal").expect("domain id");
    let domain = Domain::new(domain_id.clone()).build(&payer_id);
    let payer = Account::new(payer_id.clone()).build(&payer_id);
    let sink = Account::new(sink_id.clone()).build(&sink_id);
    let asset_definition_id = AssetDefinitionId::new(domain_id, "xor".parse().expect("asset name"));
    let asset_definition = AssetDefinition::numeric(asset_definition_id.clone())
        .with_name("xor".to_owned())
        .build(&payer_id);
    let payer_asset = Asset::new(
        AssetId::of(asset_definition_id.clone(), payer_id.clone()),
        Quantity::from(10_u32),
    );
    let sink_asset = Asset::new(
        AssetId::of(asset_definition_id.clone(), sink_id.clone()),
        Quantity::zero(),
    );
    let (program, manifest) = ivm::KotodamaCompiler::new()
        .compile_source_with_manifest(
            r#"
seiyaku MeteredFailure {
  kotoage fn run() authorize("CanInvokeContractEntrypoint") {
ledger::account::set_detail(
  account: context::authority(),
  key: Name::parse("must_not_be_written"),
  value: Json::parse("true")
);
  }
}
"#,
        )
        .expect("compile metered failure contract");
    let code_hash = ivm::contract_code_hash(&program);
    let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &payer_id,
        95,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive contract address");
    let contract_subject = Account::new(contract_address.subject_id()).build(&payer_id);
    let mut world = test_world_with_assets(
        vec![domain],
        vec![payer, sink, contract_subject],
        vec![asset_definition],
        vec![payer_asset, sink_asset],
        Vec::new(),
    );
    world.contract_code.insert(code_hash, program);
    world
        .contract_manifests
        .insert(code_hash, manifest.signed(&payer_keypair));
    world
        .contract_instances
        .insert(contract_address.clone(), code_hash);
    let entrypoint_permission: Permission =
        iroha_executor_data_model::permission::smart_contract::CanInvokeContractEntrypoint {
            contract: contract_address.clone(),
            entrypoint: "run".to_owned(),
        }
        .into();
    let mut permissions = iroha_data_model::permission::Permissions::new();
    assert!(permissions.insert(entrypoint_permission));
    world
        .account_permissions_mut_for_testing()
        .insert(payer_id.clone(), permissions);

    let mut state = state_with_test_lane_manifests(world, &chain_id);
    configure_test_nexus_fees(&mut state, true, asset_definition_id.to_string(), &sink_id);
    let latest_signed = latest_signed_test_block();
    let invocation = dm_transaction::executable::ContractInvocation {
        contract_address,
        expected_code_hash: code_hash,
        entrypoint: "run".to_owned(),
        arguments: None,
    };
    let fee_payment = dm_transaction::FeePaymentIntent::authority(
        vec![dm_transaction::FeeChargeLimit::new(
            dm_transaction::FeeChargeKind::Nexus,
            asset_definition_id.clone(),
            Quantity::from(1_u32),
        )],
        core::num::NonZeroU64::new(10),
    );
    let mut builder = TransactionBuilder::new(chain_id.clone(), payer_id.clone(), fee_payment);
    builder.set_creation_time(Duration::from_millis(0));
    let tx = builder
        .with_executable(Executable::Batch(
            vec![ExecutableBatchItem::ContractCall(invocation)].into(),
        ))
        .sign(payer_keypair.private_key());
    let (state_block, valid_block) = validate_signed_test_transaction(
        &state,
        &chain_id,
        &latest_signed,
        payer_keypair.private_key(),
        tx,
    );
    let error = valid_block
        .as_ref()
        .errors()
        .next()
        .map(|(_, error)| error)
        .expect("the gas-capped contract call must fail");
    assert!(
        matches!(
            error,
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(message))
                if message.contains("gas")
        ),
        "unexpected VM rejection: {error:?}"
    );

    let assets = state_block.world.assets();
    let payer_balance = assets
        .get(&AssetId::of(asset_definition_id, payer_id.clone()))
        .expect("payer balance exists")
        .0
        .to_string();
    assert_eq!(
        payer_balance, "9",
        "failed contract VM work must remain chargeable"
    );
    assert!(
        (1..=10).contains(&state_block.gas_used_in_block),
        "failed contract VM work must retain its deterministic metered consumption, observed {}",
        state_block.gas_used_in_block
    );
    let marker: Name = "must_not_be_written".parse().expect("marker name");
    assert!(
        state_block
            .world
            .account(&payer_id)
            .expect("payer account")
            .metadata()
            .get(&marker)
            .is_none(),
        "contract business effects must roll back on VM failure"
    );
}

#[test]
fn successful_live_batches_accumulate_parent_block_gas() {
    for parallel_apply in [false, true] {
        let chain_id = ChainId::try_from(format!("live-batch-parent-gas-{parallel_apply}"))
            .expect("canonical live-batch test chain id");
        let (authority, keypair) = gen_account_in("wonderland");
        let domain_id = DomainId::try_new("wonderland", "universal").expect("domain id");
        let world = World::with(
            [Domain::new(domain_id).build(&authority)],
            [Account::new(authority.clone()).build(&authority)],
            [],
        );
        let mut state = State::new_with_chain_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            chain_id.clone(),
        );
        install_test_lane_manifests(&state);
        let mut pipeline = state.pipeline.clone();
        pipeline.parallel_apply = parallel_apply;
        pipeline.parallel_overlay = true;
        pipeline.workers = 2;
        state.set_pipeline(pipeline);

        let log_instruction =
            InstructionBox::from(Log::new(Level::INFO, "meter one live batch".to_owned()));
        let expected_gas = crate::gas::meter_instructions(core::slice::from_ref(&log_instruction));
        assert!(expected_gas > 0, "the fixture must consume gas");

        let (max_clock_drift, tx_limits) = {
            let state_view = state.world.view();
            let params = state_view.parameters();
            (params.sumeragi().max_clock_drift(), params.transaction())
        };
        let transactions = [0_u64, 1_u64]
            .into_iter()
            .map(|creation_time_ms| {
                let mut builder = TransactionBuilder::new(
                    chain_id.clone(),
                    authority.clone(),
                    dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
                );
                builder.set_creation_time(Duration::from_millis(creation_time_ms));
                let transaction = builder
                    .with_executable(Executable::Batch(
                        vec![ExecutableBatchItem::Instruction(log_instruction.clone())].into(),
                    ))
                    .sign(keypair.private_key());
                AcceptedTransaction::accept(
                    transaction,
                    &chain_id,
                    max_clock_drift,
                    tx_limits,
                    state.crypto().as_ref(),
                )
                .expect("batch must pass stateless admission")
            })
            .collect::<Vec<_>>();

        let block = BlockBuilder::new(transactions)
            .chain(0, None)
            .sign(keypair.private_key())
            .unpack(|_| {});
        let mut state_block = state.block(block.header());
        state_block.gas_limit_per_block = expected_gas;
        let valid = block
            .validate_and_record_transactions(&mut state_block)
            .unpack(|_| {});
        let results = valid
            .as_ref()
            .results()
            .map(|result| result.0.clone())
            .collect::<Vec<_>>();
        let successes = results.iter().filter(|result| result.is_ok()).count();
        let gas_limit_rejections = results
            .iter()
            .filter(|result| {
                matches!(
                    result,
                    Err(TransactionRejectionReason::Validation(
                        ValidationFail::NotPermitted(message)
                    )) if message.contains("block gas limit exceeded")
                )
            })
            .count();

        assert_eq!(
            successes, 1,
            "only one live batch may fit with parallel_apply={parallel_apply}: {results:?}"
        );
        assert_eq!(
            gas_limit_rejections, 1,
            "the second live batch must observe parent gas with parallel_apply={parallel_apply}: {results:?}"
        );
        assert_eq!(
            state_block.gas_used_in_block, expected_gas,
            "successful live-batch gas must be retained by the parent block"
        );
    }
}

#[test]
fn fee_enabled_single_transfer_uses_detached_merge_without_fee_fallback() {
    let _guard = nexus_fee_test_guard(true);

    let chain_id = ChainId::from("fee-detached-single-transfer-test");
    let fixture = transfer_fee_fixture(
        &chain_id,
        TransferFeeMode::Balance(Some(Quantity::from(10_u32))),
    );
    let latest_signed = latest_signed_test_block();
    let transaction = TransactionBuilder::new(
        chain_id.clone(),
        fixture.payer.clone(),
        nexus_fee_payment(&fixture.fee_definition),
    )
    .with_instructions([Transfer::asset_quantity(
        fixture.payer_transfer.clone(),
        1_u32,
        fixture.recipient.clone(),
    )])
    .sign(fixture.payer_keypair.private_key());
    let (state_block, valid_block) = validate_signed_test_transaction(
        &fixture.state,
        &chain_id,
        &latest_signed,
        fixture.payer_keypair.private_key(),
        transaction,
    );

    let errors = valid_block
        .as_ref()
        .errors()
        .map(|(idx, error)| (idx, format!("{error:?}")))
        .collect::<Vec<_>>();
    assert!(
        errors.is_empty(),
        "fee-enabled transfer should be accepted: {errors:?}"
    );
    let snapshot = sumeragi_status::snapshot();
    assert_eq!(snapshot.pipeline_execution.detached_merged_total, 1);
    assert_eq!(snapshot.pipeline_execution.detached_fallback_total, 0);
    assert_eq!(
        snapshot
            .pipeline_execution
            .detached_fallback_fee_postprocessing_total,
        0
    );

    fixture.assert_balances(&state_block, 4, 1, 9);
}

#[test]
fn fee_enabled_supported_non_transfer_uses_fee_postprocessing_fallback() {
    let _guard = nexus_fee_test_guard(true);

    let chain_id = ChainId::from("fee-detached-non-transfer-fallback-test");
    let fixture = nexus_fee_fixture(&chain_id, false);
    let latest_signed = latest_signed_test_block();

    let marker_key: Name = "fee_fallback_marker".parse().expect("metadata key");
    let fee_payment = nexus_fee_payment(&fixture.definition);
    let mut builder = TransactionBuilder::new(chain_id.clone(), fixture.payer.clone(), fee_payment);
    builder.set_creation_time(Duration::from_millis(0));
    let tx = builder
        .with_instructions([SetKeyValue::account(
            fixture.payer.clone(),
            marker_key.clone(),
            Json::from(true),
        )])
        .sign(fixture.payer_keypair.private_key());
    let (state_block, valid_block) = fixture.validate_transaction(&chain_id, &latest_signed, tx);

    assert!(
        valid_block.as_ref().errors().next().is_none(),
        "supported non-transfer fee transaction should be accepted through sequential fallback"
    );
    let snapshot = sumeragi_status::snapshot();
    assert_eq!(snapshot.pipeline_execution.detached_merged_total, 0);
    assert_eq!(
        snapshot.pipeline_execution.detached_fallback_total, 1,
        "account metadata requires the live sequential authorization path"
    );
    assert_eq!(
        snapshot
            .pipeline_execution
            .detached_fallback_fee_postprocessing_total,
        0,
        "live authorization takes precedence over fee postprocessing as the fallback reason"
    );
    assert_eq!(
        snapshot
            .pipeline_execution
            .detached_fallback_unsupported_instruction_total,
        1,
        "metadata writes are deliberately unsupported by detached execution"
    );

    let assets = state_block.world.assets();
    assert_eq!(
        assets.get(&fixture.payer_asset).expect("payer xor").0,
        Quantity::from(9_u32)
    );
    let marker_value = state_block
        .world
        .map_account(&fixture.payer, |account| {
            account.value().metadata().get(&marker_key).cloned()
        })
        .expect("payer account exists");
    assert_eq!(marker_value, Some(Json::from(true)));
}

#[test]
fn fee_enabled_single_transfer_rejects_without_partial_state_when_fee_missing() {
    let _guard = nexus_fee_test_guard(true);

    let chain_id = ChainId::from("fee-detached-insufficient-fee-test");
    let fixture = transfer_fee_fixture(&chain_id, TransferFeeMode::Balance(Some(Quantity::zero())));
    let latest_signed = latest_signed_test_block();
    let (state_block, valid_block) = fixture.validate_transfer(
        &chain_id,
        &latest_signed,
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    );

    assert_eq!(
        valid_block.as_ref().errors().next().map(|(idx, _)| idx),
        Some(0),
        "insufficient fee must reject the transaction"
    );

    let assets = state_block.world.assets();
    assert_eq!(
        assets.get(&fixture.payer_transfer).expect("payer rose").0,
        Quantity::from(5_u32),
        "business transfer must not leak when fee charging fails"
    );
    assert_eq!(
        assets
            .get(&fixture.recipient_transfer)
            .expect("recipient rose")
            .0,
        Quantity::zero(),
        "recipient balance must remain unchanged when fee charging fails"
    );
    assert_eq!(
        assets.get(&fixture.payer_fee).expect("payer xor").0,
        Quantity::zero(),
        "failed fee debit must not create a negative or partial fee state"
    );
}

#[test]
fn fee_enabled_single_transfer_with_active_data_trigger_uses_fee_fallback() {
    let _guard = nexus_fee_test_guard(true);

    let chain_id = ChainId::from("fee-detached-data-trigger-fallback-test");
    let fixture = transfer_fee_fixture(
        &chain_id,
        TransferFeeMode::Balance(Some(Quantity::from(10_u32))),
    );

    let trigger_marker_key: Name = "fee_trigger_marker".parse().expect("metadata key");
    let trigger_id: TriggerId = "fee_transfer_trigger_guard".parse().unwrap();
    let trigger = Trigger::new(
        trigger_id,
        Action::new(
            vec![InstructionBox::from(SetKeyValue::account(
                fixture.payer.clone(),
                trigger_marker_key.clone(),
                Json::from("triggered"),
            ))],
            Repeats::Exactly(1),
            fixture.payer.clone(),
            DataEventFilter::Asset(
                AssetEventFilter::new().for_asset(fixture.payer_transfer.clone()),
            ),
        ),
    );
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let (_leader_public, leader_private) = leader.into_parts();
    let setup_block = ValidBlock::new_dummy_and_modify_header(&leader_private, |header| {
        header.set_height(nonzero!(1_u64));
    });
    let setup_signed: SignedBlock = setup_block.clone().into();
    {
        let mut setup_state_block = fixture.state.block(setup_block.as_ref().header());
        let mut setup_tx = setup_state_block.transaction();
        Register::trigger(trigger)
            .execute(&fixture.payer, &mut setup_tx)
            .expect("register data trigger");
        setup_tx.apply();
        setup_state_block.commit().expect("commit trigger setup");
    }

    let (state_block, valid_block) = fixture.validate_transfer(
        &chain_id,
        &setup_signed,
        nexus_fee_payment(&fixture.fee_definition),
    );

    assert!(
        valid_block.as_ref().errors().next().is_none(),
        "fee-enabled transfer with an active data trigger should be accepted through fallback"
    );
    let snapshot = sumeragi_status::snapshot();
    assert_eq!(snapshot.pipeline_execution.detached_merged_total, 0);
    assert_eq!(snapshot.pipeline_execution.detached_fallback_total, 1);
    assert_eq!(
        snapshot
            .pipeline_execution
            .detached_fallback_fee_postprocessing_total,
        1
    );

    fixture.assert_balances(&state_block, 4, 1, 9);
    let marker_value = state_block
        .world
        .map_account(&fixture.payer, |account| {
            account.value().metadata().get(&trigger_marker_key).cloned()
        })
        .expect("payer account exists");
    assert_eq!(marker_value, Some(Json::from("triggered")));
}

#[test]
fn fee_enabled_single_transfer_rejects_without_partial_state_when_fee_asset_missing() {
    let _guard = nexus_fee_test_guard(true);

    let chain_id = ChainId::from("fee-detached-missing-fee-asset-test");
    let fixture = transfer_fee_fixture(&chain_id, TransferFeeMode::Balance(None));
    let latest_signed = latest_signed_test_block();
    let (state_block, valid_block) = fixture.validate_transfer(
        &chain_id,
        &latest_signed,
        nexus_fee_payment(&fixture.fee_definition),
    );

    assert_eq!(
        valid_block.as_ref().errors().next().map(|(idx, _)| idx),
        Some(0),
        "missing payer fee asset must reject the transaction"
    );

    let assets = state_block.world.assets();
    assert_eq!(
        assets.get(&fixture.payer_transfer).expect("payer rose").0,
        Quantity::from(5_u32),
        "business transfer must not leak when fee asset lookup fails"
    );
    assert_eq!(
        assets
            .get(&fixture.recipient_transfer)
            .expect("recipient rose")
            .0,
        Quantity::zero(),
        "recipient balance must remain unchanged when fee asset lookup fails"
    );
    assert!(
        assets.get(&fixture.payer_fee).is_none(),
        "fee charging must not create the missing payer fee asset"
    );
}

#[test]
fn fee_enabled_transfer_fee_same_asset_rejects_without_partial_state() {
    let _guard = nexus_fee_test_guard(true);

    let chain_id = ChainId::from("fee-detached-same-asset-fee-test");
    let fixture = transfer_fee_fixture(&chain_id, TransferFeeMode::SameAsset);
    let latest_signed = latest_signed_test_block();
    let (state_block, valid_block) = fixture.validate_transfer(
        &chain_id,
        &latest_signed,
        nexus_fee_payment(&fixture.fee_definition),
    );

    assert_eq!(
        valid_block.as_ref().errors().next().map(|(idx, _)| idx),
        Some(0),
        "fee debit must reject when the payer only has enough balance for the transfer itself"
    );
    let snapshot = sumeragi_status::snapshot();
    assert_eq!(snapshot.pipeline_execution.detached_merged_total, 0);
    assert_eq!(snapshot.pipeline_execution.detached_fallback_total, 1);

    let assets = state_block.world.assets();
    assert_eq!(
        assets.get(&fixture.payer_transfer).expect("payer rose").0,
        Quantity::from(1_u32),
        "transfer must not leak when post-transfer fee debit fails"
    );
    assert_eq!(
        assets
            .get(&fixture.recipient_transfer)
            .expect("recipient rose")
            .0,
        Quantity::zero(),
        "recipient must not receive funds from a transaction rejected during fee charging"
    );
}

#[test]
fn fee_enabled_shared_fee_balance_rejects_later_transfer_without_rolling_back_prior_success() {
    let _guard = nexus_fee_test_guard(true);

    let chain_id = ChainId::from("fee-detached-shared-fee-balance-test");
    let fixture = transfer_fee_fixture(
        &chain_id,
        TransferFeeMode::Balance(Some(Quantity::from(1_u32))),
    );

    let (max_clock_drift, tx_limits) = {
        let state_view = fixture.state.world.view();
        let params = state_view.parameters();
        (params.sumeragi().max_clock_drift(), params.transaction())
    };
    let latest_signed = latest_signed_test_block();

    let fee_payment = nexus_fee_payment(&fixture.fee_definition);
    let first_tx = fixture.accepted_transfer(
        &chain_id,
        fee_payment.clone(),
        "first transaction should pass stateless admission",
    );

    let mut second_builder =
        TransactionBuilder::new(chain_id.clone(), fixture.payer.clone(), fee_payment);
    second_builder.set_creation_time(Duration::from_millis(1));
    let second_tx = second_builder
        .with_instructions([Transfer::asset_quantity(
            fixture.payer_transfer.clone(),
            1_u32,
            fixture.recipient.clone(),
        )])
        .sign(fixture.payer_keypair.private_key());
    let second_tx = AcceptedTransaction::accept(
        second_tx,
        &chain_id,
        max_clock_drift,
        tx_limits,
        fixture.state.crypto().as_ref(),
    )
    .expect("second transaction should pass stateless admission");

    let (_block_handle, block_time_source) = TimeSource::new_mock(Duration::from_millis(10));
    let unverified_block =
        BlockBuilder::new_with_time_source(vec![first_tx, second_tx], block_time_source)
            .chain(1, Some(&latest_signed))
            .sign(fixture.payer_keypair.private_key())
            .unpack(|_| {});
    let mut state_block = fixture.state.block(unverified_block.header);
    let valid_block = unverified_block
        .validate_and_record_transactions(&mut state_block)
        .unpack(|_| {});

    assert_eq!(
        valid_block.as_ref().errors().count(),
        1,
        "only one of the two transfers can pay the configured base fee"
    );
    let snapshot = sumeragi_status::snapshot();
    assert_eq!(
        snapshot.pipeline_execution.detached_merged_total, 1,
        "one transfer should stay on the detached merge path"
    );
    assert_eq!(
        snapshot.pipeline_execution.detached_fallback_total, 0,
        "signed fee admission must reject after the first debit drains the balance, before detached execution"
    );

    let assets = state_block.world.assets();
    assert_eq!(
        assets
            .get(&fixture.payer_transfer)
            .expect("payer rose after block")
            .0,
        Quantity::from(4_u32),
        "the accepted transfer must remain committed"
    );
    assert_eq!(
        assets
            .get(&fixture.recipient_transfer)
            .expect("recipient rose after block")
            .0,
        Quantity::from(1_u32),
        "the rejected transfer must not leak after the first fee drains the payer"
    );
    assert_eq!(
        assets
            .get(&fixture.payer_fee)
            .map(|asset| asset.0.clone())
            .unwrap_or_else(Quantity::zero),
        Quantity::zero(),
        "only the accepted transaction may consume the available fee balance"
    );
}

#[test]
fn fee_enabled_transfer_then_failing_instruction_falls_back_without_leaking_transfer() {
    let _guard = nexus_fee_test_guard(true);

    let chain_id = ChainId::from("fee-detached-transfer-then-fail-test");
    let fixture = transfer_fee_fixture(
        &chain_id,
        TransferFeeMode::Balance(Some(Quantity::from(10_u32))),
    );

    let latest_signed = latest_signed_test_block();

    let fee_payment = nexus_fee_payment(&fixture.fee_definition);
    let mut builder = TransactionBuilder::new(chain_id.clone(), fixture.payer.clone(), fee_payment);
    builder.set_creation_time(Duration::from_millis(0));
    let missing_domain_id = DomainId::try_new("missing-domain", "universal").unwrap();
    let tx = builder
        .with_instructions::<InstructionBox>([
            Transfer::asset_quantity(
                fixture.payer_transfer.clone(),
                1_u32,
                fixture.recipient.clone(),
            )
            .into(),
            Unregister::domain(missing_domain_id).into(),
        ])
        .sign(fixture.payer_keypair.private_key());
    let (state_block, valid_block) = validate_signed_test_transaction(
        &fixture.state,
        &chain_id,
        &latest_signed,
        fixture.payer_keypair.private_key(),
        tx,
    );

    assert_eq!(
        valid_block.as_ref().errors().next().map(|(idx, _)| idx),
        Some(0),
        "the failing instruction after the transfer must reject the whole transaction"
    );
    let snapshot = sumeragi_status::snapshot();
    assert_eq!(snapshot.pipeline_execution.detached_merged_total, 0);
    assert_eq!(snapshot.pipeline_execution.detached_fallback_total, 1);
    assert_eq!(
        snapshot
            .pipeline_execution
            .detached_fallback_unsupported_instruction_total,
        1,
        "multi-instruction transfer transactions must not use detached transfer merge"
    );

    let assets = state_block.world.assets();
    assert_eq!(
        assets
            .get(&fixture.payer_transfer)
            .expect("payer rose after rejected transfer")
            .0,
        Quantity::from(5_u32),
        "payer balance must remain unchanged after rejected transfer"
    );
    assert_eq!(
        assets
            .get(&fixture.recipient_transfer)
            .expect("recipient rose after rejected transfer")
            .0,
        Quantity::zero(),
        "recipient must not receive assets from a transaction rejected after the transfer"
    );
    assert_eq!(
        assets
            .get(&fixture.payer_fee)
            .expect("payer xor after rejected transfer")
            .0,
        Quantity::from(9_u32),
        "rejected business execution must still charge the configured Nexus fee"
    );
}

#[test]
fn fee_enabled_non_increasing_sequence_rejects_before_transfer_or_fee() {
    let _guard = nexus_fee_test_guard(true);

    let chain_id = ChainId::from("fee-detached-sequence-admission-test");
    let fixture = transfer_fee_fixture(&chain_id, TransferFeeMode::Sequence);
    let latest_signed = latest_signed_test_block();

    let mut metadata = Metadata::default();
    metadata.insert(
        Name::from_str("tx_sequence").expect("metadata key"),
        Json::from(5_u64),
    );
    let mut builder = TransactionBuilder::new(
        chain_id.clone(),
        fixture.payer.clone(),
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(0));
    let tx = builder
        .with_metadata(metadata)
        .with_instructions([Transfer::asset_quantity(
            fixture.payer_transfer.clone(),
            1_u32,
            fixture.recipient.clone(),
        )])
        .sign(fixture.payer_keypair.private_key());
    let (state_block, valid_block) = validate_signed_test_transaction(
        &fixture.state,
        &chain_id,
        &latest_signed,
        fixture.payer_keypair.private_key(),
        tx,
    );

    assert_eq!(
        valid_block.as_ref().errors().next().map(|(idx, _)| idx),
        Some(0),
        "non-increasing tx_sequence must reject before transfer or fee application"
    );
    let snapshot = sumeragi_status::snapshot();
    assert_eq!(snapshot.pipeline_execution.detached_merged_total, 0);
    assert_eq!(snapshot.pipeline_execution.detached_fallback_total, 0);

    let assets = state_block.world.assets();
    assert_eq!(
        assets
            .get(&fixture.payer_transfer)
            .expect("payer rose after sequence rejection")
            .0,
        Quantity::from(5_u32)
    );
    assert_eq!(
        assets
            .get(&fixture.recipient_transfer)
            .expect("recipient rose after sequence rejection")
            .0,
        Quantity::zero()
    );
    assert_eq!(
        assets
            .get(&fixture.payer_fee)
            .expect("payer xor after sequence rejection")
            .0,
        Quantity::from(10_u32),
        "stateful admission failures must not charge Nexus fees"
    );
    assert_eq!(
        state_block.world.tx_sequences.get(&fixture.payer),
        Some(&5),
        "rejected sequence must not advance stored per-authority state"
    );
}

#[test]
fn legacy_fee_sponsor_metadata_is_rejected_with_or_without_nexus_fees() {
    let _guard = nexus_fee_test_guard(true);

    for fees_enabled in [false, true] {
        sumeragi_status::reset_nexus_economics_for_tests();
        sumeragi_status::reset_rbc_backlog_stats_for_tests();
        let (state, payer, recipient, sponsor, error) = legacy_fee_sponsor_fixture(fees_enabled);
        assert_legacy_fee_sponsor_rejection(&state, &payer, &recipient, &sponsor, &error);
    }
}

#[test]
fn fee_enabled_invalid_fee_asset_rejects_without_partial_transfer_or_fee() {
    let _guard = nexus_fee_test_guard(true);

    let chain_id = ChainId::from("fee-detached-invalid-fee-asset-test");
    let fixture = transfer_fee_fixture(&chain_id, TransferFeeMode::InvalidFeeAsset);
    let latest_signed = latest_signed_test_block();
    let (state_block, valid_block) = fixture.validate_transfer(
        &chain_id,
        &latest_signed,
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    );

    assert_eq!(
        valid_block.as_ref().errors().next().map(|(idx, _)| idx),
        Some(0),
        "invalid configured fee asset must reject the transaction"
    );
    let snapshot = sumeragi_status::snapshot();
    assert_eq!(snapshot.pipeline_execution.detached_merged_total, 0);
    assert_eq!(
        snapshot.pipeline_execution.detached_fallback_total, 0,
        "invalid governed fee configuration must fail signed admission before execution"
    );

    let assets = state_block.world.assets();
    assert_eq!(
        assets
            .get(&fixture.payer_transfer)
            .expect("payer rose after invalid fee asset rejection")
            .0,
        Quantity::from(5_u32)
    );
    assert_eq!(
        assets
            .get(&fixture.recipient_transfer)
            .expect("recipient rose after invalid fee asset rejection")
            .0,
        Quantity::zero()
    );
}
