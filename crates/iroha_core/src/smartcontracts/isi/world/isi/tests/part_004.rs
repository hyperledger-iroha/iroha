#[test]
fn native_proof_rejects_unknown_and_forged_historical_anchor_without_side_effects() {
    default_runtime_transaction!(state, block, state_block, stx);
    stx.zk.sccp.max_proofs_per_transaction = NonZeroU32::new(2).unwrap();
    let (proof, native, registry) = native_ethereum_bridge_proof_for_test();
    let previous = native.trust_anchor;
    let next = SccpNativeTrustAnchorV1 {
        anchor_hash: [0xD8; 32],
        checkpoint_height: native.anchor_interval_height + 1,
        ..previous
    };
    stx.sccp_registry = rotate_native_registry_for_test(registry.as_ref(), next);
    stx.chain_id = iroha_data_model::ChainId::from(iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1);
    stx.zk.max_proof_size_bytes = 32 * 1024 * 1024;
    seed_sccp_test_tx_call_hash(&mut stx, 0x90);

    let unknown = replace_native_proof_trust_anchor_for_test(
        proof.clone(),
        SccpNativeTrustAnchorV1 {
            anchor_hash: [0xE1; 32],
            ..previous
        },
    );
    let error = SubmitBridgeProof::new(unknown)
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert!(format!("{error:?}").contains("unknown historical"));

    let forged = replace_native_proof_trust_anchor_for_test(
        proof,
        SccpNativeTrustAnchorV1 {
            checkpoint_height: previous.checkpoint_height + 1,
            ..previous
        },
    );
    let error = SubmitBridgeProof::new(forged)
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert!(format!("{error:?}").contains("forges governed"));
    assert!(stx.world.sccp_inbound_messages.is_empty());
    assert!(stx.world.proofs.is_empty());
    assert!(stx.bridge_receipt_proofs_available_in_tx.is_empty());
}

#[test]
fn submit_native_bridge_proof_records_durable_exact_lane_replay_evidence() {
    default_runtime_transaction!(state, block, state_block, stx);
    let (proof, native, _, _) = native_transfer_settlement_fixture(
        &mut stx,
        194,
        NumericSpec::default(),
        Quantity::from(100_u64),
    );
    let proof_commitment = bridge_proof_hash_for_test(&proof);
    seed_sccp_test_tx_call_hash(&mut stx, 0x94);

    SubmitBridgeProof::new(proof)
        .execute(&ALICE_ID, &mut stx)
        .unwrap();

    let key = SccpInboundMessageKeyV1::new(native.message_key.lane, native.message_key.message_id)
        .unwrap();
    let record = stx.world.sccp_inbound_messages.get(&key).unwrap();
    assert_eq!(record.payload_hash, native.payload_hash);
    assert_eq!(record.source_identity_hash, native.source_identity_hash);
    assert_eq!(record.trust_anchor, native.trust_anchor);
    assert_eq!(record.anchor_interval_height, native.anchor_interval_height);
    assert_ne!(
        record.anchor_interval_height, record.source_finality_height,
        "Ethereum beacon-slot admission must remain distinct from the execution-block proof range"
    );
    assert_eq!(record.source_finality_height, native.source_finality.height);
    assert_eq!(
        record.source_finality_hash,
        native.source_finality.block_hash
    );
    assert_eq!(record.source_proof_commitment, proof_commitment);
    assert_eq!(record.admitted_at_height, stx._curr_block.height.get());
    assert!(record.is_well_formed_for_lane(key.lane));
    let high_water_key =
        SccpInboundAnchorHighWaterKeyV1::new(key.lane, native.trust_anchor.anchor_hash).unwrap();
    assert_eq!(
        stx.world
            .sccp_inbound_anchor_high_water
            .get(&high_water_key),
        Some(&native.anchor_interval_height)
    );
}

#[test]
fn submit_native_bridge_proof_rejects_replay_after_retention_prunes_artifact() {
    default_runtime_transaction!(state, block, state_block, stx);
    let (proof, native, _, _) = native_transfer_settlement_fixture(
        &mut stx,
        195,
        NumericSpec::default(),
        Quantity::from(100_u64),
    );
    // Leave enough cheap proof-count/byte capacity for the adversarial replay so the
    // assertion below specifically proves that the durable lane/message index rejects
    // before verifier-work reservation, not merely that a generic quota rejects first.
    stx.zk.sccp.max_proofs_per_transaction = NonZeroU32::new(2).unwrap();
    stx.zk.sccp.max_proof_bytes_per_transaction = stx.zk.sccp.max_proof_bytes_per_block;
    let proof_commitment = bridge_proof_hash_for_test(&proof);
    seed_sccp_test_tx_call_hash(&mut stx, 0x95);

    SubmitBridgeProof::new(proof.clone())
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    let proof_id = ProofId {
        backend: proof.backend_label(),
        proof_hash: proof_commitment,
    };
    let mut newer_proof = proof.clone();
    newer_proof.range.start_height = newer_proof.range.start_height.saturating_add(1);
    newer_proof.range.end_height = newer_proof.range.end_height.saturating_add(1);
    let newer_commitment = bridge_proof_hash_for_test(&newer_proof);
    let newer_id = ProofId {
        backend: newer_proof.backend_label(),
        proof_hash: newer_commitment,
    };
    let newer_size = norito::to_bytes(&newer_proof).unwrap().len();
    let verified_at_height = stx._curr_block.height.get().saturating_add(1);
    stx.world.insert_proof_record(verified_bridge_proof_record(
        newer_id,
        newer_proof,
        newer_commitment,
        u32::try_from(newer_size).unwrap(),
        verified_at_height,
    ));
    let retention_height = stx._curr_block.height.get().saturating_add(1);
    let outcome =
        enforce_bridge_history_cap(&mut stx, &proof.backend_label(), 1, 0, 10, retention_height)
            .unwrap();
    assert!(outcome.removed.contains(&proof_id));
    assert!(stx.world.proofs.get(&proof_id).is_none());
    stx.bridge_receipt_proofs_available_in_tx.clear();
    stx.world.internal_event_buf.clear();
    let proof_count_before = stx.world.proofs.iter().count();
    let verifier_work_before = stx.sccp_verifier_work_for_testing();

    let error = SubmitBridgeProof::new(proof)
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert!(format!("{error:?}").contains("already been admitted on this exact lane"));
    assert_eq!(stx.world.proofs.iter().count(), proof_count_before);
    assert_eq!(stx.sccp_verifier_work_for_testing(), verifier_work_before);
    assert!(stx.bridge_receipt_proofs_available_in_tx.is_empty());
    assert!(stx.world.internal_event_buf.is_empty());
    let key = SccpInboundMessageKeyV1::new(native.message_key.lane, native.message_key.message_id)
        .unwrap();
    assert!(stx.world.sccp_inbound_messages.get(&key).is_some());
}

#[test]
fn submit_native_bridge_proof_does_not_alias_same_message_id_on_another_exact_lane() {
    default_runtime_transaction!(state, block, state_block, stx);
    let (proof, native, _, _) = native_transfer_settlement_fixture(
        &mut stx,
        196,
        NumericSpec::default(),
        Quantity::from(100_u64),
    );
    seed_sccp_test_tx_call_hash(&mut stx, 0x96);

    let other_key = SccpInboundMessageKeyV1::new(
        dm_bridge::SccpLaneIdV1 {
            source: dm_bridge::SccpNetworkV1::BscMainnet,
            target: native.message_key.lane.target,
        },
        native.message_key.message_id,
    )
    .unwrap();
    let other_record = SccpInboundMessageRecordV1 {
        payload_hash: [0xB1; 32],
        route_configuration_hash: [0xB5; 32],
        source_identity_hash: [0xB0; 32],
        trust_anchor: SccpNativeTrustAnchorV1 {
            backend: dm_bridge::BridgeNativeProofBackendV1::BscParlia,
            anchor_hash: [0xB4; 32],
            checkpoint_height: 18,
        },
        anchor_interval_height: 18,
        source_finality_height: 19,
        source_finality_hash: [0xB2; 32],
        source_proof_commitment: [0xB3; 32],
        admitted_at_height: 1,
    };
    stx.world
        .sccp_inbound_messages
        .insert(other_key, other_record);

    SubmitBridgeProof::new(proof)
        .execute(&ALICE_ID, &mut stx)
        .unwrap();

    let native_key =
        SccpInboundMessageKeyV1::new(native.message_key.lane, native.message_key.message_id)
            .unwrap();
    assert_ne!(native_key, other_key);
    assert_eq!(stx.world.sccp_inbound_messages.len(), 2);
    assert_eq!(
        stx.world.sccp_inbound_messages.get(&other_key),
        Some(&other_record)
    );
    assert!(stx.world.sccp_inbound_messages.get(&native_key).is_some());
}

#[test]
fn dropped_native_bridge_transaction_rolls_back_proof_and_replay_record_atomically() {
    let state = state_with_default_runtime(World::default());
    let block = new_dummy_block();
    let mut state_block = state.block(block.as_ref().header());
    let (proof, native, registry) = native_ethereum_bridge_proof_for_payload_for_test(
        sccp_native_inbound_transfer_payload_for_test(197, 7),
    );
    let key = SccpInboundMessageKeyV1::new(native.message_key.lane, native.message_key.message_id)
        .unwrap();

    {
        let mut abandoned = state_block.transaction();
        let _ = configure_native_sccp_settlement_for_test(
            &mut abandoned,
            Arc::clone(&registry),
            NumericSpec::default(),
            Quantity::from(100_u64),
        );
        seed_sccp_test_tx_call_hash(&mut abandoned, 0x97);
        SubmitBridgeProof::new(proof.clone())
            .execute(&ALICE_ID, &mut abandoned)
            .unwrap();
        assert!(abandoned.world.sccp_inbound_messages.get(&key).is_some());
    }

    let mut retry = state_block.transaction();
    let _ = configure_native_sccp_settlement_for_test(
        &mut retry,
        registry,
        NumericSpec::default(),
        Quantity::from(100_u64),
    );
    seed_sccp_test_tx_call_hash(&mut retry, 0x97);
    assert!(retry.world.sccp_inbound_messages.get(&key).is_none());
    assert!(retry.world.proofs.iter().all(|(_, record)| {
        record
            .bridge
            .as_ref()
            .is_none_or(|bridge| bridge.commitment != bridge_proof_hash_for_test(&proof))
    }));
    SubmitBridgeProof::new(proof)
        .execute(&ALICE_ID, &mut retry)
        .unwrap();
    assert!(retry.world.sccp_inbound_messages.get(&key).is_some());
}

#[test]
fn record_bridge_receipt_requires_same_transaction_proof() {
    let state = state_with_default_runtime(World::default());

    let block = new_dummy_block();
    let mut state_block = state.block(block.as_ref().header());
    let artifact = sccp_receipt_artifact(sccp_receipt_transfer(49), 3);
    let proof = sccp_receipt_proof(&artifact);
    let proof_hash;
    {
        let mut seed_stx = state_block.transaction();
        proof_hash = insert_receipt_proof(&mut seed_stx, proof.clone());
        seed_stx.apply();
    }

    let mut replay_stx = state_block.transaction();
    set_current_lane_for_test(&mut replay_stx, LaneId::SINGLE);

    let receipt = sccp_bridge_receipt_for_proof_test(proof_hash, &proof);
    let receipt_err = RecordBridgeReceipt::new(receipt)
        .execute(&ALICE_ID, &mut replay_stx)
        .unwrap_err();
    assert!(format!("{receipt_err:?}").contains("same transaction"));
    assert!(
        replay_stx
            .world
            .internal_event_buf
            .iter()
            .all(|event| { !matches!(event.as_ref(), DataEvent::Bridge(BridgeEvent::Emitted(_))) })
    );
}

#[test]
fn record_bridge_receipt_rejects_unknown_proof_hash() {
    default_runtime_transaction!(state, block, state_block, stx);
    set_current_lane_for_test(&mut stx, LaneId::SINGLE);

    let receipt = bridge_receipt_for_test([0x44; 32]);
    let err = RecordBridgeReceipt::new(receipt)
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert!(format!("{err:?}").contains("does not reference a verified bridge proof"));
    assert!(stx.world.internal_event_buf.is_empty());
}

#[test]
fn record_bridge_receipt_consumes_proof_hash_once() {
    default_runtime_transaction!(state, block, state_block, stx);

    let artifact = sccp_receipt_artifact(sccp_receipt_transfer(48), 4);
    let proof = sccp_receipt_proof(&artifact);
    let proof_hash = insert_receipt_proof(&mut stx, proof.clone());
    set_current_lane_for_test(&mut stx, LaneId::SINGLE);
    stx.world.internal_event_buf.clear();
    let receipt = sccp_bridge_receipt_for_proof_test(proof_hash, &proof);
    RecordBridgeReceipt::new(receipt.clone())
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    let err = RecordBridgeReceipt::new(receipt)
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert!(format!("{err:?}").contains("same transaction"));
    let emitted = stx
        .world
        .internal_event_buf
        .iter()
        .filter(|event| matches!(event.as_ref(), DataEvent::Bridge(BridgeEvent::Emitted(_))))
        .count();
    assert_eq!(emitted, 1);
}

#[derive(Clone, Copy)]
enum BridgeReceiptContextRejection {
    MissingLane,
    NexusDisabled,
    MismatchedLane,
    StaleGeometry,
}

fn assert_bridge_receipt_context_rejected(case: BridgeReceiptContextRejection) {
    default_runtime_transaction!(state, block, state_block, stx);
    let seed = match case {
        BridgeReceiptContextRejection::MissingLane => 5,
        BridgeReceiptContextRejection::NexusDisabled => 12,
        BridgeReceiptContextRejection::MismatchedLane => 6,
        BridgeReceiptContextRejection::StaleGeometry => 7,
    };
    let (_, proof_hash) = seed_generic_receipt_proof(&mut stx, seed);
    let (expectation, expected_message, receipt_lane) = match case {
        BridgeReceiptContextRejection::MissingLane => (
            "bridge receipt without transaction lane must reject",
            "active transaction lane",
            None,
        ),
        BridgeReceiptContextRejection::NexusDisabled => {
            set_current_lane_for_test(&mut stx, LaneId::SINGLE);
            stx.nexus.enabled = false;
            (
                "bridge receipt must reject when Nexus is disabled",
                "requires nexus.enabled=true",
                None,
            )
        }
        BridgeReceiptContextRejection::MismatchedLane => {
            configure_active_test_lanes(&mut stx, &[LaneId::SINGLE, LaneId::new(7)]);
            set_current_lane_for_test(&mut stx, LaneId::new(7));
            (
                "receipt lane must match transaction lane",
                "does not match transaction lane 7",
                None,
            )
        }
        BridgeReceiptContextRejection::StaleGeometry => {
            let stale_lane = LaneId::new(1);
            let catalog = LaneCatalog::new(
                NonZeroU32::new(2).unwrap(),
                vec![
                    LaneConfig::default(),
                    LaneConfig {
                        id: stale_lane,
                        alias: "stale-receipt".to_owned(),
                        ..LaneConfig::default()
                    },
                ],
            )
            .unwrap();
            stx.nexus.lane_config = RuntimeLaneConfig::from_catalog(&catalog);
            set_current_lane_for_test(&mut stx, stale_lane);
            (
                "stale lane geometry must not authorize bridge receipt emission",
                "active Nexus lane 1",
                Some(stale_lane),
            )
        }
    };

    stx.world.internal_event_buf.clear();
    let mut receipt = bridge_receipt_for_test(proof_hash);
    if let Some(lane) = receipt_lane {
        receipt.lane = lane;
    }
    let error = RecordBridgeReceipt::new(receipt)
        .execute(&ALICE_ID, &mut stx)
        .expect_err(expectation);
    assert!(format!("{error:?}").contains(expected_message));
    assert_receipt_proof_available(&stx, proof_hash, true);
    assert_no_bridge_receipt_event(&stx);
}

#[test]
fn record_bridge_receipt_rejects_invalid_transaction_contexts() {
    for case in [
        BridgeReceiptContextRejection::MissingLane,
        BridgeReceiptContextRejection::NexusDisabled,
        BridgeReceiptContextRejection::MismatchedLane,
        BridgeReceiptContextRejection::StaleGeometry,
    ] {
        assert_bridge_receipt_context_rejected(case);
    }
}

#[test]
fn record_bridge_receipt_accepts_sccp_transfer_receipt_matching_proof() {
    assert_record_bridge_receipt_emits_event(51, 5, false);
}

#[derive(Clone, Copy)]
enum BridgeReceiptMismatch {
    Direction,
    SourceTx,
    DestTx,
    Amount,
    AssetId,
    Recipient,
}

const BRIDGE_RECEIPT_MISMATCHES: [BridgeReceiptMismatch; 6] = [
    BridgeReceiptMismatch::Direction,
    BridgeReceiptMismatch::SourceTx,
    BridgeReceiptMismatch::DestTx,
    BridgeReceiptMismatch::Amount,
    BridgeReceiptMismatch::AssetId,
    BridgeReceiptMismatch::Recipient,
];

fn forge_bridge_receipt(
    mut receipt: BridgeReceipt,
    mismatch: BridgeReceiptMismatch,
) -> BridgeReceipt {
    match mismatch {
        BridgeReceiptMismatch::Direction => receipt.direction.push(b'!'),
        BridgeReceiptMismatch::SourceTx => receipt.source_tx[0] ^= 0xFF,
        BridgeReceiptMismatch::DestTx => receipt.dest_tx = Some([0xD5; 32]),
        BridgeReceiptMismatch::Amount => {
            receipt.amount = receipt.amount.checked_add(&Quantity::from(1_u64)).unwrap();
        }
        BridgeReceiptMismatch::AssetId => receipt.asset_id.push(b'!'),
        BridgeReceiptMismatch::Recipient => receipt.recipient.push(b'!'),
    }
    receipt
}

fn assert_receipt_rejected_then_corrected(
    stx: &mut StateTransaction<'_, '_>,
    proof_hash: [u8; 32],
    receipt: BridgeReceipt,
    mismatch: BridgeReceiptMismatch,
) {
    let forged = forge_bridge_receipt(receipt.clone(), mismatch);
    assert_ne!(
        forged, receipt,
        "mismatch must alter the receipt projection"
    );
    let error = RecordBridgeReceipt::new(forged)
        .execute(&ALICE_ID, stx)
        .unwrap_err();
    assert!(format!("{error:?}").contains("complete proof-derived projection"));
    assert_receipt_proof_available(stx, proof_hash, true);
    assert_no_bridge_receipt_event(stx);

    RecordBridgeReceipt::new(receipt.clone())
        .execute(&ALICE_ID, stx)
        .unwrap();
    assert_receipt_proof_available(stx, proof_hash, false);
    let emitted: Vec<_> = stx
        .world
        .internal_event_buf
        .iter()
        .filter_map(|event| match event.as_ref() {
            DataEvent::Bridge(BridgeEvent::Emitted(emitted)) => Some(emitted),
            _ => None,
        })
        .collect();
    assert_eq!(emitted, vec![&receipt]);
}

#[test]
fn record_bridge_receipt_rejects_sccp_transfer_receipt_payload_mismatches() {
    for (index, mismatch) in BRIDGE_RECEIPT_MISMATCHES.into_iter().enumerate() {
        default_runtime_transaction!(state, block, state_block, stx);

        let (proof_hash, receipt) =
            seed_sccp_bridge_receipt(&mut stx, 60 + index as u64, 10 + index as u8, false);
        assert_receipt_rejected_then_corrected(&mut stx, proof_hash, receipt, mismatch);
    }
}

#[test]
fn record_bridge_receipt_allows_corrected_sccp_receipt_after_failed_validation() {
    default_runtime_transaction!(state, block, state_block, stx);

    let (proof_hash, receipt) = seed_sccp_bridge_receipt(&mut stx, 68, 18, false);
    assert_receipt_rejected_then_corrected(
        &mut stx,
        proof_hash,
        receipt,
        BridgeReceiptMismatch::Amount,
    );
}

#[test]
fn native_bridge_receipt_binds_every_field_and_allows_exact_correction() {
    let (proof, _, _) = native_ethereum_bridge_proof_for_payload_for_test(
        sccp_native_inbound_transfer_payload_for_test(160, 20),
    );
    for mismatch in BRIDGE_RECEIPT_MISMATCHES {
        default_runtime_transaction!(state, block, state_block, stx);
        let proof_hash = insert_receipt_proof(&mut stx, proof.clone());
        set_current_lane_for_test(&mut stx, LaneId::SINGLE);
        stx.world.internal_event_buf.clear();
        let receipt = sccp_bridge_receipt_for_proof_test(proof_hash, &proof);
        assert!(receipt.dest_tx.is_none());
        assert_receipt_rejected_then_corrected(&mut stx, proof_hash, receipt, mismatch);
    }
}

#[test]
fn sccp_outbound_proof_replay_index_detects_distinct_artifact_same_message() {
    default_runtime_transaction!(state, block, state_block, stx);

    let original_artifact = sccp_receipt_artifact(sccp_receipt_transfer(91), 41);
    let original_key = sccp_outbound_proof_key_for_test(&original_artifact);
    let original_hash = [0xD1; 32];
    let original_record = sccp_outbound_proof_record_for_test(&original_artifact, original_hash);
    stx.world
        .sccp_outbound_proofs
        .insert(original_key, original_record);

    // A malformed historical proof payload must be irrelevant to the
    // fixed replay lookup. This record would be undecodable as a
    // destination artifact if the removed historical scan touched it.
    let poisoned_proof = BridgeProof {
        range: BridgeProofRange {
            start_height: 1,
            end_height: 1,
        },
        payload: BridgeProofPayload::SccpDestination(dm_bridge::BridgeSccpDestinationProofV1 {
            backend: dm_bridge::BridgeSccpDestinationProofBackendV1::EvmGroth16Bn254,
            route_configuration_hash: [0xE1; 32],
            encoded_artifact: vec![0xFF; 257],
        }),
    };
    insert_receipt_proof(&mut stx, poisoned_proof);

    let replay_artifact = sccp_receipt_artifact(sccp_receipt_transfer(91), 42);
    let replay_key = sccp_outbound_proof_key_for_test(&replay_artifact);
    assert_eq!(original_key, replay_key);
    assert_eq!(
        stx.world.sccp_outbound_proofs.get(&replay_key),
        Some(&original_record)
    );

    let distinct_artifact = sccp_receipt_artifact(sccp_receipt_transfer(92), 43);
    assert!(
        stx.world
            .sccp_outbound_proofs
            .get(&sccp_outbound_proof_key_for_test(&distinct_artifact))
            .is_none()
    );
}

#[test]
fn sccp_outbound_proof_record_binds_payload_destination_and_route() {
    let artifact = sccp_receipt_artifact(sccp_receipt_transfer(95), 45);
    let record = sccp_outbound_proof_record_for_test(&artifact, [0xD2; 32]);
    assert_eq!(record.payload_hash, artifact.bundle.commitment.payload_hash);
    assert_eq!(
        record.destination_binding_hash,
        artifact.destination_binding_hash
    );
    assert_eq!(
        record.route_configuration_hash,
        artifact.route_configuration_hash
    );
    for drifted in [
        dm_bridge::SccpOutboundProofRecordV1 {
            payload_hash: [0xA1; 32],
            ..record
        },
        dm_bridge::SccpOutboundProofRecordV1 {
            destination_binding_hash: [0xA2; 32],
            ..record
        },
        dm_bridge::SccpOutboundProofRecordV1 {
            route_configuration_hash: [0xA3; 32],
            ..record
        },
    ] {
        assert_ne!(drifted, record);
    }
}

#[test]
fn sccp_outbound_proof_index_allows_distinct_messages_at_same_finality_height() {
    default_runtime_transaction!(state, block, state_block, stx);

    let first_artifact = sccp_receipt_artifact(sccp_receipt_transfer(101), 50);
    let first_proof = sccp_receipt_proof(&first_artifact);
    insert_receipt_proof(&mut stx, first_proof);
    let first_key = sccp_outbound_proof_key_for_test(&first_artifact);
    let first_record = sccp_outbound_proof_record_for_test(&first_artifact, [0xD3; 32]);
    stx.world
        .sccp_outbound_proofs
        .insert(first_key, first_record);

    let second_artifact = sccp_receipt_artifact(sccp_receipt_transfer(102), 50);
    let second_proof = sccp_receipt_proof(&second_artifact);
    let second_key = sccp_outbound_proof_key_for_test(&second_artifact);
    let second_record = sccp_outbound_proof_record_for_test(&second_artifact, [0xD4; 32]);
    assert_ne!(first_key, second_key);
    assert_eq!(first_record.finality_height, second_record.finality_height);
    stx.world
        .sccp_outbound_proofs
        .insert(second_key, second_record);
    assert_eq!(stx.world.sccp_outbound_proofs.len(), 2);
    assert!(
        find_overlapping_bridge_range(&stx, &second_proof.backend_label(), &second_proof.range,)
            .is_some()
    );
    assert!(
        find_bridge_range_overlap_conflict(
            &stx,
            &second_proof.backend_label(),
            &second_proof.range,
            true,
        )
        .is_none()
    );
    assert!(
        find_bridge_range_overlap_conflict(
            &stx,
            &second_proof.backend_label(),
            &second_proof.range,
            false,
        )
        .is_some()
    );
}

#[derive(Clone, Copy)]
enum EmergencyRelayRejection {
    Permission,
    NexusDisabled,
    FeatureDisabled,
    SingleSignature,
    UnknownLane,
    StaleGeometry,
    FutureAutoscale,
    UnregisteredPeer,
    MissingLiveKey,
    OutsideTopology,
    MissingExpiry,
    ExcessiveTtl,
}

fn assert_emergency_relay_rejected(case: EmergencyRelayRejection) {
    let state = state_with_default_runtime(World::default());
    let block = if matches!(case, EmergencyRelayRejection::FutureAutoscale) {
        new_dummy_block_at_height(NonZeroU64::new(2).unwrap())
    } else {
        new_dummy_block()
    };
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    bootstrap_alice_account(&mut stx);
    stx.nexus.enabled = true;
    stx.nexus.lane_relay_emergency.enabled = true;
    configure_universal_dataspace(&mut stx);
    let multisig = register_multisig_authority(&mut stx, 3, 5);
    grant_manage_lane_relay_emergency_permission(&mut stx, &multisig);
    let live_peer = seed_live_peer(
        &mut stx,
        &checked_keypair_with_algorithm(Algorithm::BlsNormal),
    );
    let mut authority = multisig.clone();
    let mut lane = LaneId::SINGLE;
    let mut peers = vec![live_peer];
    let mut expiry = Some(12);
    let expected = match case {
        EmergencyRelayRejection::Permission => {
            stx.world.account_permissions.remove(multisig);
            "not permitted: CanManageLaneRelayEmergency"
        }
        EmergencyRelayRejection::NexusDisabled => {
            stx.nexus.enabled = false;
            "lane relay emergency override requires nexus.enabled=true"
        }
        EmergencyRelayRejection::FeatureDisabled => {
            stx.nexus.lane_relay_emergency.enabled = false;
            "lane relay emergency override requires nexus.lane_relay_emergency.enabled=true"
        }
        EmergencyRelayRejection::SingleSignature => {
            authority = ALICE_ID.clone();
            grant_manage_lane_relay_emergency_permission(&mut stx, &authority);
            "lane relay emergency override requires multisig authority"
        }
        EmergencyRelayRejection::UnknownLane => {
            lane = LaneId::new(42);
            "unknown lane id"
        }
        EmergencyRelayRejection::StaleGeometry => {
            lane = LaneId::new(1);
            let catalog = LaneCatalog::new(
                NonZeroU32::new(2).unwrap(),
                vec![
                    LaneConfig::default(),
                    LaneConfig {
                        id: lane,
                        alias: "stale-emergency".to_owned(),
                        ..LaneConfig::default()
                    },
                ],
            )
            .unwrap();
            stx.nexus.lane_config = RuntimeLaneConfig::from_catalog(&catalog);
            assert!(stx.nexus.lane_config.entry(lane).is_some());
            assert!(
                stx.nexus
                    .lane_catalog
                    .lanes()
                    .iter()
                    .all(|row| row.id != lane)
            );
            "unknown lane id 1"
        }
        EmergencyRelayRejection::FutureAutoscale => {
            lane = LaneId::new(1);
            stx.nexus.autoscale.enabled = true;
            stx.nexus.autoscale.min_lanes = NonZeroU32::new(1).unwrap();
            stx.nexus.autoscale.max_lanes = NonZeroU32::new(3).unwrap();
            let catalog = future_autoscale_lane_catalog(lane);
            stx.nexus.lane_config = RuntimeLaneConfig::from_catalog(&catalog);
            stx.nexus.lane_catalog = catalog;
            "unknown lane id 1"
        }
        EmergencyRelayRejection::UnregisteredPeer => {
            peers = vec![PeerId::new(
                checked_keypair_with_algorithm(Algorithm::BlsNormal)
                    .public_key()
                    .clone(),
            )];
            "is not registered"
        }
        EmergencyRelayRejection::MissingLiveKey => {
            let peer = PeerId::new(
                checked_keypair_with_algorithm(Algorithm::BlsNormal)
                    .public_key()
                    .clone(),
            );
            let _ = stx.world.peers.push(peer.clone());
            peers = vec![peer];
            "does not have a live consensus key"
        }
        EmergencyRelayRejection::OutsideTopology => {
            let topology_peer = seed_live_peer(
                &mut stx,
                &checked_keypair_with_algorithm(Algorithm::BlsNormal),
            );
            peers = vec![seed_live_peer(
                &mut stx,
                &checked_keypair_with_algorithm(Algorithm::BlsNormal),
            )];
            *stx.commit_topology.get_mut() = vec![topology_peer];
            "is not in the current commit topology"
        }
        EmergencyRelayRejection::MissingExpiry => {
            expiry = None;
            "requires expires_at_height"
        }
        EmergencyRelayRejection::ExcessiveTtl => {
            expiry = Some(40);
            "exceeds max_ttl_blocks"
        }
    };
    let error = emergency_validators_instruction(lane, peers, expiry)
        .execute(&authority, &mut stx)
        .unwrap_err();
    assert_isi_error_contains(error, expected);
    assert!(
        stx.world
            .lane_relay_emergency_validators
            .get(&lane)
            .is_none()
    );
}

#[test]
fn set_lane_relay_emergency_validators_rejection_matrix() {
    for case in [
        EmergencyRelayRejection::Permission,
        EmergencyRelayRejection::NexusDisabled,
        EmergencyRelayRejection::FeatureDisabled,
        EmergencyRelayRejection::SingleSignature,
        EmergencyRelayRejection::UnknownLane,
        EmergencyRelayRejection::StaleGeometry,
        EmergencyRelayRejection::FutureAutoscale,
        EmergencyRelayRejection::UnregisteredPeer,
        EmergencyRelayRejection::MissingLiveKey,
        EmergencyRelayRejection::OutsideTopology,
        EmergencyRelayRejection::MissingExpiry,
        EmergencyRelayRejection::ExcessiveTtl,
    ] {
        assert_emergency_relay_rejected(case);
    }
}

#[test]
fn set_lane_relay_emergency_validators_inserts_and_deduplicates() {
    emergency_relay_transaction!(state, block, state_block, stx, authority);

    let validator_a = seed_live_peer(
        &mut stx,
        &checked_keypair_with_algorithm(Algorithm::BlsNormal),
    );
    let validator_b = seed_live_peer(
        &mut stx,
        &checked_keypair_with_algorithm(Algorithm::BlsNormal),
    );

    emergency_validators_instruction(
        LaneId::new(0),
        vec![
            validator_b.clone(),
            validator_a.clone(),
            validator_b.clone(),
        ],
        Some(12),
    )
    .execute(&authority, &mut stx)
    .unwrap();

    let record = stx
        .world
        .lane_relay_emergency_validators
        .get(&LaneId::new(0))
        .unwrap();
    let mut expected = vec![validator_a, validator_b];
    expected.sort();
    expected.dedup();
    assert_eq!(record.peers, expected);
    assert_eq!(record.expires_at_height, 12);
    assert!(record.metadata.is_empty());
}

#[test]
fn set_lane_relay_emergency_validators_clears_on_empty_list() {
    emergency_relay_transaction!(state, block, state_block, stx, authority);
    let validator = seed_live_peer(
        &mut stx,
        &checked_keypair_with_algorithm(Algorithm::BlsNormal),
    );

    emergency_validators_instruction(LaneId::new(0), vec![validator.clone()], Some(12))
        .execute(&authority, &mut stx)
        .unwrap();
    assert!(
        stx.world
            .lane_relay_emergency_validators
            .get(&LaneId::new(0))
            .is_some()
    );

    emergency_validators_instruction(LaneId::new(0), Vec::new(), None)
        .execute(&authority, &mut stx)
        .unwrap();
    assert!(
        stx.world
            .lane_relay_emergency_validators
            .get(&LaneId::new(0))
            .is_none()
    );
}

fn smart_contract_instruction_error_message(err: InstructionExecutionError) -> String {
    match err {
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(msg)) => {
            msg
        }
        InstructionExecutionError::InvariantViolation(msg) => msg.to_string(),
        other => panic!("unexpected error: {other:?}"),
    }
}

fn smart_contract_error_message(err: ValidationFail) -> String {
    match err {
        ValidationFail::InstructionFailed(inner) => smart_contract_instruction_error_message(inner),
        other => panic!("unexpected error: {other:?}"),
    }
}

fn assert_isi_error_contains(error: InstructionExecutionError, expected: &str) {
    let message = smart_contract_instruction_error_message(error);
    assert!(message.contains(expected));
}

fn assert_isi_error_with_context(error: InstructionExecutionError, expected: &str, context: &str) {
    let message = smart_contract_instruction_error_message(error);
    assert!(message.contains(expected), "{context}: {message}");
}

fn assert_validation_contains(error: ValidationFail, expected: &str) {
    let message = smart_contract_error_message(error);
    assert!(message.contains(expected));
}

fn execute_verify_proof_for_test(
    stx: &mut StateTransaction<'_, '_>,
    attachment: ProofAttachment,
) -> Result<(), ValidationFail> {
    dm_isi::zk::VerifyProof::new(attachment)
        .execute(&ALICE_ID, stx)
        .map_err(ValidationFail::InstructionFailed)
}

fn grant_manage_verifying_keys(stx: &mut StateTransaction<'_, '_>) {
    let perm: Permission = CanManageVerifyingKeys.into();
    Grant::account_permission(perm, ALICE_ID.clone())
        .execute(&ALICE_ID, stx)
        .unwrap();
}

fn grant_manage_consensus_keys(stx: &mut StateTransaction<'_, '_>) {
    let permission = Permission::new(
        "CanManageConsensusKeys".parse().unwrap(),
        iroha_primitives::json::Json::new(()),
    );
    Grant::account_permission(permission, ALICE_ID.clone())
        .execute(&ALICE_ID, stx)
        .unwrap();
}

fn test_hsm_binding(provider: &str, key_label: &str, slot: Option<u16>) -> HsmBinding {
    HsmBinding {
        provider: provider.into(),
        key_label: key_label.into(),
        slot,
    }
}

fn pending_validator_key_record(
    name: &str,
    keypair: &KeyPair,
    activation_height: u64,
    hsm: Option<HsmBinding>,
    replaces: Option<ConsensusKeyId>,
) -> (ConsensusKeyId, ConsensusKeyRecord) {
    let id = ConsensusKeyId::new(ConsensusKeyRole::Validator, name);
    let pop = (keypair.algorithm() == Algorithm::BlsNormal)
        .then(|| iroha_crypto::bls_normal_pop_prove(keypair.private_key()).unwrap());
    let record = ConsensusKeyRecord {
        id: id.clone(),
        public_key: keypair.public_key().clone(),
        pop,
        activation_height,
        expiry_height: None,
        hsm,
        replaces,
        status: ConsensusKeyStatus::Pending,
    };
    (id, record)
}

fn execute_register_consensus_key(
    stx: &mut StateTransaction<'_, '_>,
    id: ConsensusKeyId,
    record: ConsensusKeyRecord,
) -> Result<(), ValidationFail> {
    Executor::default().execute_instruction(
        stx,
        &ALICE_ID.clone(),
        consensus_keys::RegisterConsensusKey { id, record }.into(),
    )
}

fn execute_rotate_consensus_key(
    stx: &mut StateTransaction<'_, '_>,
    id: ConsensusKeyId,
    record: ConsensusKeyRecord,
) -> Result<(), ValidationFail> {
    Executor::default().execute_instruction(
        stx,
        &ALICE_ID.clone(),
        consensus_keys::RotateConsensusKey { id, record }.into(),
    )
}

fn register_pending_validator_key_for_test(
    name: &str,
    activation_height: u64,
    hsm: Option<HsmBinding>,
    stx: &mut StateTransaction<'_, '_>,
) -> ConsensusKeyId {
    let keypair = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let (id, record) = pending_validator_key_record(name, &keypair, activation_height, hsm, None);
    execute_register_consensus_key(stx, id.clone(), record).unwrap();
    id
}

fn execute_register_vk(
    stx: &mut StateTransaction<'_, '_>,
    id: VerifyingKeyId,
    record: VerifyingKeyRecord,
) -> Result<(), ValidationFail> {
    Executor::default().execute_instruction(
        stx,
        &ALICE_ID.clone(),
        verifying_keys::RegisterVerifyingKey { id, record }.into(),
    )
}

fn execute_update_vk(
    stx: &mut StateTransaction<'_, '_>,
    id: VerifyingKeyId,
    record: VerifyingKeyRecord,
) -> Result<(), ValidationFail> {
    Executor::default().execute_instruction(
        stx,
        &ALICE_ID.clone(),
        verifying_keys::UpdateVerifyingKey { id, record }.into(),
    )
}

fn configure_single_endorsement_committee(stx: &mut StateTransaction<'_, '_>) -> KeyPair {
    stx.nexus.enabled = true;
    let keypair = checked_keypair();
    stx.nexus.endorsement.quorum = 1;
    stx.nexus
        .endorsement
        .committee_keys
        .push(keypair.public_key().to_string());
    let id = ConsensusKeyId::new(ConsensusKeyRole::Endorsement, "committee-key");
    let record = ConsensusKeyRecord {
        id: id.clone(),
        public_key: keypair.public_key().clone(),
        pop: None,
        activation_height: stx.block_height(),
        expiry_height: None,
        hsm: None,
        replaces: None,
        status: ConsensusKeyStatus::Active,
    };
    stx.world.consensus_keys.insert(id.clone(), record);
    stx.world
        .consensus_keys_by_pk
        .insert(keypair.public_key().to_string(), vec![id]);
    keypair
}

#[derive(Clone, Copy)]
enum ActiveVkProfile {
    Halo2,
    Stark(&'static str),
}

fn active_vk_record(
    version: u32,
    circuit_id: &str,
    public_inputs_schema_hash: [u8; 32],
    key: VerifyingKeyBox,
    profile: ActiveVkProfile,
) -> VerifyingKeyRecord {
    let (backend, curve, gas_schedule) = match profile {
        ActiveVkProfile::Halo2 => (BackendTag::Halo2IpaPasta, "pallas", "halo2_default"),
        ActiveVkProfile::Stark(curve) => (BackendTag::Stark, curve, "stark_default"),
    };
    let mut record = VerifyingKeyRecord::new_with_owner(
        version,
        circuit_id,
        None,
        "test",
        backend,
        curve,
        public_inputs_schema_hash,
        hash_vk(&key),
    );
    record.vk_len = u32::try_from(key.bytes.len()).unwrap();
    record.status = ConfidentialStatus::Active;
    record.key = Some(key);
    record.gas_schedule_id = Some(gas_schedule.into());
    record
}

fn active_halo2_vk_record(
    version: u32,
    circuit_id: &str,
    public_inputs_schema_hash: [u8; 32],
    key: VerifyingKeyBox,
) -> VerifyingKeyRecord {
    active_vk_record(
        version,
        circuit_id,
        public_inputs_schema_hash,
        key,
        ActiveVkProfile::Halo2,
    )
}

fn active_stark_vk_record(
    version: u32,
    circuit_id: &str,
    curve: &'static str,
    public_inputs_schema_hash: [u8; 32],
    key: VerifyingKeyBox,
) -> VerifyingKeyRecord {
    active_vk_record(
        version,
        circuit_id,
        public_inputs_schema_hash,
        key,
        ActiveVkProfile::Stark(curve),
    )
}

fn open_verify_attachment(
    vk_id: VerifyingKeyId,
    backend: BackendTag,
    circuit_id: &str,
    vk_hash: [u8; 32],
    public_inputs: Vec<u8>,
    proof_bytes: Vec<u8>,
    aux: Vec<u8>,
) -> ProofAttachment {
    let envelope = OpenVerifyEnvelope {
        backend,
        circuit_id: circuit_id.to_owned(),
        vk_hash,
        public_inputs,
        proof_bytes,
        aux,
    };
    ProofAttachment::new_ref(
        "halo2/ipa".into(),
        ProofBox::new("halo2/ipa".into(), norito::to_bytes(&envelope).unwrap()),
        vk_id,
    )
}

fn register_verifying_key_for_test(
    mut stx: StateTransaction<'_, '_>,
    id: VerifyingKeyId,
    record: VerifyingKeyRecord,
) {
    execute_register_vk(&mut stx, id, record).unwrap();
    stx.apply();
}

#[derive(Clone, Copy)]
struct SoracloudFheVkTestProfile {
    label: &'static str,
    circuit_id: &'static str,
    version: u16,
    gas_schedule_id: &'static str,
    public_inputs_schema_hash: fn() -> [u8; 32],
    commitment_fill: u8,
}

fn soracloud_fhe_stark_vk_test_profiles() -> [SoracloudFheVkTestProfile; 4] {
    [
        SoracloudFheVkTestProfile {
            label: "input_admission",
            circuit_id: SORACLOUD_FHE_INPUT_ADMISSION_CIRCUIT_ID_V1,
            version: SORACLOUD_FHE_INPUT_ADMISSION_PROOF_VERSION_V1,
            gas_schedule_id: SORACLOUD_FHE_INPUT_ADMISSION_GAS_SCHEDULE_ID_V1,
            public_inputs_schema_hash: soracloud_fhe_input_admission_public_inputs_schema_hash_v1,
            commitment_fill: 0x90,
        },
        SoracloudFheVkTestProfile {
            label: "bootstrap_key",
            circuit_id: SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1,
            version: SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_VERSION_V1,
            gas_schedule_id: SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_GAS_SCHEDULE_ID_V1,
            public_inputs_schema_hash:
                soracloud_fhe_bootstrap_key_proof_public_inputs_schema_hash_v1,
            commitment_fill: 0x91,
        },
        SoracloudFheVkTestProfile {
            label: "full_bootstrap_material",
            circuit_id: SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1,
            version: SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_VERSION_V1,
            gas_schedule_id: SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_GAS_SCHEDULE_ID_V1,
            public_inputs_schema_hash:
                soracloud_fhe_full_bootstrap_material_proof_public_inputs_schema_hash_v1,
            commitment_fill: 0x94,
        },
        SoracloudFheVkTestProfile {
            label: "full_bootstrap_execution",
            circuit_id: SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
            version: SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_VERSION_V1,
            gas_schedule_id: SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_GAS_SCHEDULE_ID_V1,
            public_inputs_schema_hash:
                soracloud_fhe_full_bootstrap_execution_proof_public_inputs_schema_hash_v1,
            commitment_fill: 0x97,
        },
    ]
}

fn soracloud_fhe_stark_vk_id(profile: SoracloudFheVkTestProfile) -> VerifyingKeyId {
    VerifyingKeyId::new("stark/fri/sha256-goldilocks", profile.circuit_id)
}

fn soracloud_fhe_stark_vk_record(
    profile: SoracloudFheVkTestProfile,
    version: u32,
) -> VerifyingKeyRecord {
    debug_assert!(
        version <= u32::from(profile.version),
        "test {} verifier-key version {version} exceeds canonical version {}",
        profile.label,
        profile.version
    );
    let mut record = VerifyingKeyRecord::new_with_owner(
        version,
        profile.circuit_id,
        None,
        "soracloud",
        BackendTag::Stark,
        "goldilocks",
        (profile.public_inputs_schema_hash)(),
        [profile.commitment_fill; 32],
    );
    record.gas_schedule_id = Some(profile.gas_schedule_id.into());
    record
}

#[cfg(feature = "zk-stark")]
fn soracloud_fhe_stark_vk_box_for_test(
    profile: SoracloudFheVkTestProfile,
    n_log2: u8,
    blowup_log2: u8,
    queries: u16,
) -> VerifyingKeyBox {
    let payload = crate::zk_stark::StarkFriVerifyingKeyV1 {
        version: 1,
        circuit_id: profile.circuit_id.to_owned(),
        n_log2,
        blowup_log2,
        fold_arity: 2,
        queries,
        merkle_arity: 2,
        hash_fn: crate::zk_stark::STARK_HASH_SHA256_V1,
    };
    VerifyingKeyBox::new(
        "stark/fri/sha256-goldilocks".into(),
        norito::encode_canonical(&payload).unwrap(),
    )
}

#[cfg(feature = "zk-stark")]
fn attach_soracloud_fhe_stark_vk_box(record: &mut VerifyingKeyRecord, vk_box: VerifyingKeyBox) {
    record.commitment = hash_vk(&vk_box);
    record.vk_len = u32::try_from(vk_box.bytes.len()).unwrap();
    record.status = ConfidentialStatus::Active;
    record.key = Some(vk_box);
}

#[cfg(feature = "zk-stark")]
fn soracloud_fhe_stark_vk_with_n_log2(
    profile: SoracloudFheVkTestProfile,
    n_log2: u8,
) -> (VerifyingKeyId, VerifyingKeyRecord) {
    let id = soracloud_fhe_stark_vk_id(profile);
    let mut record = soracloud_fhe_stark_vk_record(profile, u32::from(profile.version));
    let vk_box = soracloud_fhe_stark_vk_box_for_test(
        profile,
        n_log2,
        crate::zk_stark::STARK_FRI_CONSENSUS_MIN_BLOWUP_LOG2,
        crate::zk_stark::STARK_FRI_CONSENSUS_MIN_QUERIES,
    );
    attach_soracloud_fhe_stark_vk_box(&mut record, vk_box);
    (id, record)
}

fn seed_soracloud_fhe_stark_vk(
    stx: &mut StateTransaction<'_, '_>,
    id: VerifyingKeyId,
    record: VerifyingKeyRecord,
) {
    let index = (record.circuit_id.clone(), record.version);
    stx.world.verifying_keys.insert(id.clone(), record);
    stx.world.verifying_keys_by_circuit.insert(index, id);
}

fn assert_soracloud_vk_registers(profile: SoracloudFheVkTestProfile) {
    default_runtime_transaction!(state, block, state_block, stx; bootstrap_and_grant_vk);

    let mut stx = state_block.transaction();
    let id = soracloud_fhe_stark_vk_id(profile);
    let record = soracloud_fhe_stark_vk_record(profile, u32::from(profile.version));
    execute_register_vk(&mut stx, id.clone(), record).unwrap_or_else(|err| {
        panic!(
            "canonical Soracloud {} verifier record: {err:?}",
            profile.label
        )
    });
    assert_eq!(
        stx.world.verifying_keys.get(&id).unwrap().circuit_id,
        profile.circuit_id
    );
}

fn assert_soracloud_vk_metadata_drift_rejected(profile: SoracloudFheVkTestProfile) {
    #[derive(Clone, Copy)]
    enum Tamper {
        IdName,
        Namespace,
        Schema,
        Version,
        GasSchedule,
    }

    use Tamper as T;
    const BAD_ID: &str = "id name must use the canonical v1 circuit";
    const BAD_NAMESPACE: &str = "must be in the soracloud namespace";
    for (suffix, tamper, expected_msg) in [
        ("id_name", T::IdName, BAD_ID),
        ("namespace", T::Namespace, BAD_NAMESPACE),
        ("schema", T::Schema, "public-input schema mismatch"),
        ("version", T::Version, "canonical v1 circuit version"),
        ("gas", T::GasSchedule, "canonical gas_schedule_id"),
    ] {
        default_runtime_transaction!(state, block, state_block, stx; bootstrap_and_grant_vk);

        let mut id = soracloud_fhe_stark_vk_id(profile);
        let mut record = soracloud_fhe_stark_vk_record(profile, u32::from(profile.version));
        match tamper {
            Tamper::IdName => id.name = format!("{}_drift", id.name),
            Tamper::Namespace => record.namespace = "test".to_owned(),
            Tamper::Schema => {
                record.public_inputs_schema_hash = [profile.commitment_fill.wrapping_add(1); 32]
            }
            Tamper::Version => record.version += 1,
            Tamper::GasSchedule => record.gas_schedule_id = Some("stark_default".into()),
        }

        let mut stx = state_block.transaction();
        let err = execute_register_vk(&mut stx, id, record).unwrap_err();
        let msg = smart_contract_error_message(err);
        assert!(
            msg.contains(expected_msg),
            "unexpected {} msg for {suffix}: {msg}",
            profile.label
        );
    }
}

fn assert_active_soracloud_vk_requires_inline_key(profile: SoracloudFheVkTestProfile) {
    default_runtime_transaction!(state, block, state_block, stx; bootstrap_and_grant_vk);

    let mut stx = state_block.transaction();
    let id = soracloud_fhe_stark_vk_id(profile);
    let mut record = soracloud_fhe_stark_vk_record(profile, u32::from(profile.version));
    record.status = ConfidentialStatus::Active;
    let err = execute_register_vk(&mut stx, id, record).unwrap_err();
    assert!(smart_contract_error_message(err).contains("active verifying key bytes missing"));
}

fn assert_soracloud_vk_update_drift_rejected(profile: SoracloudFheVkTestProfile) {
    default_runtime_transaction!(state, block, state_block, stx; bootstrap_and_grant_vk);

    let id = soracloud_fhe_stark_vk_id(profile);
    let old_record = soracloud_fhe_stark_vk_record(profile, 0);
    let mut seed_stx = state_block.transaction();
    seed_soracloud_fhe_stark_vk(&mut seed_stx, id.clone(), old_record);
    seed_stx.apply();

    let mut new_record = soracloud_fhe_stark_vk_record(profile, u32::from(profile.version));
    new_record.public_inputs_schema_hash = [profile.commitment_fill.wrapping_add(2); 32];
    let mut stx = state_block.transaction();
    let err = execute_update_vk(&mut stx, id, new_record).unwrap_err();
    assert!(smart_contract_error_message(err).contains("public-input schema mismatch"));
}

const UNSUPPORTED_PROTOCOL_BACKEND_LABELS: &[&str] = &[
    "halo2/ipa/orchard",
    "halo2/ipa:zcash-orchard",
    "groth16/bls12-377",
    "penumbra-masp",
    "fcmp-plus-plus-curve-tree",
    "lattice-pcs-sis",
    "jindo",
    "miden-stark",
    "stark/fri/miden",
    "aztec-plonkish-private-kernel",
    "pq-masp-stark-fri",
    "stark/fri/pq-masp-stark-fri",
    "anonymous-pgc",
    "verange",
    "zkat",
    "zk-ams",
    "vega-existing-credential-zk",
    "silent-threshold-anoncred",
    "zk-x509",
    "sis-hints-anoncred-pq-v0",
    "sis-with-hints",
];

const PRODUCTION_CLAIM_VERIFIER_LABELS: &[&str] = &[
    "halo2/ipa:production-ready",
    "halo2/ipa:claimed-production",
    "halo2/ipa:mainnet-ready",
    "halo2/ipa:production-certified",
    "halo2/ipa:release-ready",
    "halo2/ipa:certified-mainnet",
    "halo2/ipa:third-party-audited",
    "stark/fri/audit-signoff",
    "stark/fri/externally-audited",
    "stark/fri/boi-audited",
    "stark/fri/external-security-review",
    "stark/fri/security-review-passed",
    "stark/fri/S.e.c.u.r.i.t.yReviewPassed",
    "stark/fri/s-e-c-u-r-i-t-y-a-u-d-i-t-e-d",
    "stark/fri/a-u-d-i-t-c-l-a-i-m",
];

fn unsupported_label_generic_record_profile(
    backend: &str,
) -> (BackendTag, &'static str, &'static str) {
    if backend.trim_start().starts_with("stark/") || backend.starts_with("../stark/") {
        (BackendTag::Stark, "goldilocks", "stark_default")
    } else {
        (BackendTag::Halo2IpaPasta, "pallas", "halo2_default")
    }
}

fn active_generic_vk_record(
    backend: &str,
    circuit_id: &str,
    schema_fill: u8,
) -> VerifyingKeyRecord {
    let key = VerifyingKeyBox::new(backend.into(), vec![1, 2, 3]);
    let (tag, curve, schedule) = unsupported_label_generic_record_profile(backend);
    let mut record = VerifyingKeyRecord::new_with_owner(
        1,
        circuit_id,
        None,
        "test",
        tag,
        curve,
        [schema_fill; 32],
        hash_vk(&key),
    );
    record.vk_len = 3;
    record.status = ConfidentialStatus::Active;
    record.key = Some(key);
    record.gas_schedule_id = Some(schedule.into());
    record
}

fn generic_vk_record_without_key(
    backend: &str,
    circuit_id: &str,
    version: u32,
    schema_fill: u8,
    commitment_fill: u8,
) -> VerifyingKeyRecord {
    let (tag, curve, schedule) = unsupported_label_generic_record_profile(backend);
    let mut record = VerifyingKeyRecord::new_with_owner(
        version,
        circuit_id,
        None,
        "test",
        tag,
        curve,
        [schema_fill; 32],
        [commitment_fill; 32],
    );
    record.status = ConfidentialStatus::Active;
    record.gas_schedule_id = Some(schedule.into());
    record
}

fn assert_vk_registration_rejected(
    stx: &mut StateTransaction<'_, '_>,
    id: VerifyingKeyId,
    record: VerifyingKeyRecord,
    expectation: &str,
    expected_message: &str,
) {
    let error = execute_register_vk(stx, id.clone(), record).expect_err(expectation);
    assert_validation_contains(error, expected_message);
    assert!(
        stx.world.verifying_keys.get(&id).is_none(),
        "rejected verifying key must not enter WSV"
    );
}

fn assert_proof_backend_labels_rejected(
    labels: &[&str],
    id_prefix: &str,
    expectation: &str,
    expected_message: &str,
) {
    for (index, backend) in labels.iter().copied().enumerate() {
        let state = state_with_default_runtime(World::default());
        let mut block = state.block(test_block_header(1));
        let mut setup = block.transaction();
        bootstrap_alice_account(&mut setup);
        setup.apply();
        let attachment = ProofAttachment::new_ref(
            backend.into(),
            ProofBox::new(backend.into(), vec![u8::try_from(index).unwrap()]),
            VerifyingKeyId::new(backend, format!("{id_prefix}_{index}")),
        );
        let error = execute_verify_proof_for_test(&mut block.transaction(), attachment)
            .expect_err(expectation);
        let message = smart_contract_error_message(error);
        let expected_message = if expected_message == "unsupported proof backends"
            && crate::zk::is_trusted_setup_backend_label(backend)
        {
            "trusted-setup proof backends"
        } else {
            expected_message
        };
        assert!(
            message.contains(expected_message),
            "unexpected message for {backend}: {message}"
        );
    }
}

fn fail_closed_confidential_fixture(domain_name: &str) -> (State, AssetDefinitionId) {
    let domain_id = DomainId::try_new(domain_name, "universal").unwrap();
    let domain = Domain::new(domain_id.clone()).build(&ALICE_ID);
    let account = new_account_in_domain(&ALICE_ID).build(&ALICE_ID);
    let asset_definition_id = AssetDefinitionId::new(domain_id, "token".parse().unwrap());
    let asset_definition = AssetDefinition::numeric(asset_definition_id.clone())
        .with_name(asset_definition_id.name().to_string())
        .confidential_policy(AssetConfidentialPolicy::convertible())
        .build(&ALICE_ID);
    let mut world = World::with_assets([domain], [account], [asset_definition], [], []);
    world.zk_assets.insert(asset_definition_id.clone(), {
        let mut state = crate::state::ZkAssetState::default();
        state.mode = dm_isi::zk::ZkAssetMode::Hybrid;
        state.allow_shield = true;
        state.allow_unshield = true;
        state.root_history.push([0u8; 32]);
        state
    });
    (
        State::new(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        ),
        asset_definition_id,
    )
}

fn fail_closed_proof_attachment(vk_id: VerifyingKeyId) -> ProofAttachment {
    ProofAttachment::new_ref(
        crate::zk::ZK_BACKEND_HALO2_IPA.into(),
        ProofBox::new(crate::zk::ZK_BACKEND_HALO2_IPA.into(), vec![0xCA, 0xFE]),
        vk_id,
    )
}

fn confidential_state_snapshot(
    state_transaction: &StateTransaction<'_, '_>,
    asset_definition_id: &AssetDefinitionId,
) -> (Vec<[u8; 32]>, BTreeSet<[u8; 32]>, Vec<[u8; 32]>) {
    let state = state_transaction
        .world
        .zk_assets
        .get(asset_definition_id)
        .unwrap();
    (
        state.commitments.clone(),
        state.nullifiers.clone(),
        state.root_history.clone(),
    )
}

#[derive(Clone, Copy)]
enum ConfidentialVerifierSlot {
    Transfer,
    Unshield,
}

fn seed_fail_closed_confidential_verifier(
    stx: &mut StateTransaction<'_, '_>,
    asset_definition_id: &AssetDefinitionId,
    name: &str,
    key_bytes: [u8; 4],
    public_inputs_schema_hash: [u8; 32],
    slot: ConfidentialVerifierSlot,
) -> VerifyingKeyId {
    let id = VerifyingKeyId::new(crate::zk::ZK_BACKEND_HALO2_IPA, name);
    let key = VerifyingKeyBox::new(crate::zk::ZK_BACKEND_HALO2_IPA.into(), key_bytes.to_vec());
    let commitment = hash_vk(&key);
    let mut record = VerifyingKeyRecord::new_with_owner(
        1,
        confidential_v2::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID.to_owned(),
        None,
        "test",
        BackendTag::Halo2IpaPasta,
        "pallas",
        public_inputs_schema_hash,
        commitment,
    );
    record.status = ConfidentialStatus::Active;
    record.vk_len = 4;
    record.key = Some(key);
    stx.world.verifying_keys.insert(id.clone(), record);

    let mut confidential_state = stx
        .world
        .zk_assets
        .get(asset_definition_id)
        .cloned()
        .unwrap();
    let binding = crate::state::ZkAssetVerifierBinding {
        id: id.clone(),
        commitment,
    };
    match slot {
        ConfidentialVerifierSlot::Transfer => confidential_state.vk_transfer = Some(binding),
        ConfidentialVerifierSlot::Unshield => confidential_state.vk_unshield = Some(binding),
    }
    stx.world.zk_assets.remove(asset_definition_id.clone());
    stx.world
        .zk_assets
        .insert(asset_definition_id.clone(), confidential_state);
    id
}

#[test]
fn confidential_transfer_missing_bound_verifier_cannot_mutate_state() {
    let (state, asset_definition_id) = fail_closed_confidential_fixture("cfmissingvk");
    let block = new_dummy_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    let before = confidential_state_snapshot(&stx, &asset_definition_id);
    let transfer = dm_isi::zk::ZkTransfer::new(
        asset_definition_id.clone(),
        vec![[0x11; 32]],
        vec![[0x22; 32]],
        fail_closed_proof_attachment(VerifyingKeyId::new(
            crate::zk::ZK_BACKEND_HALO2_IPA,
            "unbound-transfer",
        )),
        Some([0u8; 32]),
    );

    let error = transfer.execute(&ALICE_ID, &mut stx).unwrap_err();
    assert_isi_error_contains(
        error,
        "confidential transfer verifying key is not configured",
    );
    assert_eq!(
        confidential_state_snapshot(&stx, &asset_definition_id),
        before
    );
}

#[cfg(feature = "zk-halo2-ipa")]
#[test]
fn confidential_transfer_arbitrary_key_claiming_v2_cannot_mutate_state() {
    let (state, asset_definition_id) = fail_closed_confidential_fixture("cfarbitraryvk");
    let block = new_dummy_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    let vk_id = seed_fail_closed_confidential_verifier(
        &mut stx,
        &asset_definition_id,
        "arbitrary-transfer-v2",
        [1, 2, 3, 4],
        CryptoHash::new(confidential_v2::CONFIDENTIAL_TRANSFER_V2_PUBLIC_INPUTS_SCHEMA_V1).into(),
        ConfidentialVerifierSlot::Transfer,
    );
    let before = confidential_state_snapshot(&stx, &asset_definition_id);
    let transfer = dm_isi::zk::ZkTransfer::new(
        asset_definition_id.clone(),
        vec![[0x31; 32]],
        vec![[0x32; 32]],
        fail_closed_proof_attachment(vk_id),
        Some([0u8; 32]),
    );

    let error = transfer.execute(&ALICE_ID, &mut stx).unwrap_err();
    assert_isi_error_contains(error, "invalid confidential-transfer-v2 verifying key");
    assert_eq!(
        confidential_state_snapshot(&stx, &asset_definition_id),
        before
    );
}

#[test]
fn confidential_unshield_wrong_circuit_cannot_mutate_state_or_mint() {
    let (state, asset_definition_id) = fail_closed_confidential_fixture("cfwrongcircuit");
    let block = new_dummy_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    let vk_id = seed_fail_closed_confidential_verifier(
        &mut stx,
        &asset_definition_id,
        "wrong-unshield-circuit",
        [4, 3, 2, 1],
        [0; 32],
        ConfidentialVerifierSlot::Unshield,
    );
    let before = confidential_state_snapshot(&stx, &asset_definition_id);
    let public_asset_id = AssetId::of(asset_definition_id.clone(), ALICE_ID.clone());
    assert!(stx.world.assets.get(&public_asset_id).is_none());
    let unshield = dm_isi::zk::Unshield::new(
        asset_definition_id.clone(),
        ALICE_ID.clone(),
        5u128,
        vec![[0x41; 32]],
        fail_closed_proof_attachment(vk_id),
        Some([0u8; 32]),
    );

    let error = unshield.execute(&ALICE_ID, &mut stx).unwrap_err();
    assert_isi_error_contains(
        error,
        "confidential unshield requires a confidential-unshield-v2 or confidential-unshield-v3 circuit",
    );
    assert_eq!(
        confidential_state_snapshot(&stx, &asset_definition_id),
        before
    );
    assert!(stx.world.assets.get(&public_asset_id).is_none());
}

#[derive(Clone, Copy)]
enum ConfidentialEnvelopeTamper {
    BackendTag,
    CircuitId,
    PublicInputsSchema,
    EmptyCircuitId,
    EmptyPublicInputs,
    OversizedPublicInputs,
    EmptyProofBytes,
    AuxiliaryBytes,
    ZeroVerifyingKeyHash,
    VerifyingKeyHash,
    MissingCircuitIndex,
}

const BAD_BACKEND: &str = "unexpected OpenVerifyEnvelope backend tag";
const BAD_CIRCUIT: &str = "verifying key circuit mismatch";
const BAD_SCHEMA: &str = "public inputs schema mismatch";
const BAD_ENVELOPE: &str = "invalid OpenVerifyEnvelope";
const BAD_AUX: &str = "envelope auxiliary bytes must be empty";
const BAD_ZERO_HASH: &str = "verifier-key hash must be non-zero";
const BAD_HASH: &str = "verifying key commitment mismatch";
const MISSING_CIRCUIT: &str = "verifying key circuit/version not active";
const BAD_SCHEMA_HASH: &str = "public inputs schema hash mismatch";
const INACTIVE_KEY: &str = "verifying key is not active";

fn confidential_envelope_tamper_cases()
-> [(&'static str, ConfidentialEnvelopeTamper, &'static str); 11] {
    use ConfidentialEnvelopeTamper as T;
    [
        ("backend", T::BackendTag, BAD_BACKEND),
        ("circuit", T::CircuitId, BAD_CIRCUIT),
        ("schema", T::PublicInputsSchema, BAD_SCHEMA),
        ("empty_circuit", T::EmptyCircuitId, BAD_ENVELOPE),
        ("empty_public_inputs", T::EmptyPublicInputs, BAD_ENVELOPE),
        (
            "oversized_public_inputs",
            T::OversizedPublicInputs,
            BAD_ENVELOPE,
        ),
        ("empty_proof_bytes", T::EmptyProofBytes, BAD_ENVELOPE),
        ("aux", T::AuxiliaryBytes, BAD_AUX),
        ("zero_vk_hash", T::ZeroVerifyingKeyHash, BAD_ZERO_HASH),
        ("wrong_vk_hash", T::VerifyingKeyHash, BAD_HASH),
        (
            "missing_circuit_index",
            T::MissingCircuitIndex,
            MISSING_CIRCUIT,
        ),
    ]
}

#[allow(clippy::too_many_arguments)]
fn assert_confidential_envelope_tampers_rejected(
    id_prefix: &str,
    label: &str,
    circuit_id: &str,
    expected_schema: &[u8],
    key_bytes: &[u8],
    proof_bytes: &[u8],
    invalid_schema: &[u8],
    auxiliary_bytes: &[u8],
) {
    use ConfidentialEnvelopeTamper as Tamper;
    for (suffix, tamper, expected_message) in confidential_envelope_tamper_cases() {
        let state = state_with_default_runtime(World::default());
        let mut block = state.block(test_block_header(1));
        let mut stx = block.transaction();
        let vk_id = VerifyingKeyId::new("halo2/ipa", format!("{id_prefix}_{suffix}"));
        let vk_box = VerifyingKeyBox::new("halo2/ipa".into(), key_bytes.to_vec());
        let vk_commitment = hash_vk(&vk_box);
        let public_inputs_schema_hash = if matches!(tamper, Tamper::PublicInputsSchema) {
            [0u8; 32]
        } else {
            CryptoHash::new(expected_schema).into()
        };
        let record = active_halo2_vk_record(1, circuit_id, public_inputs_schema_hash, vk_box);
        stx.world
            .verifying_keys
            .insert(vk_id.clone(), record.clone());
        if !matches!(tamper, Tamper::MissingCircuitIndex) {
            stx.world
                .verifying_keys_by_circuit
                .insert((record.circuit_id.clone(), record.version), vk_id.clone());
        }

        let mut envelope = OpenVerifyEnvelope {
            backend: BackendTag::Halo2IpaPasta,
            circuit_id: record.circuit_id.clone(),
            vk_hash: vk_commitment,
            public_inputs: expected_schema.to_vec(),
            proof_bytes: proof_bytes.to_vec(),
            aux: Vec::new(),
        };
        match tamper {
            Tamper::BackendTag => envelope.backend = BackendTag::Stark,
            Tamper::CircuitId => envelope.circuit_id = "halo2/pasta/ipa/vote-ballot".into(),
            Tamper::PublicInputsSchema => envelope.public_inputs = invalid_schema.to_vec(),
            Tamper::EmptyCircuitId => envelope.circuit_id.clear(),
            Tamper::EmptyPublicInputs => envelope.public_inputs.clear(),
            Tamper::OversizedPublicInputs => {
                envelope.public_inputs =
                    vec![0xA5; dm_zk::OPEN_VERIFY_DEFAULT_MAX_PUBLIC_INPUT_BYTES + 1];
            }
            Tamper::EmptyProofBytes => envelope.proof_bytes.clear(),
            Tamper::AuxiliaryBytes => envelope.aux = auxiliary_bytes.to_vec(),
            Tamper::ZeroVerifyingKeyHash => envelope.vk_hash = [0u8; 32],
            Tamper::VerifyingKeyHash => envelope.vk_hash[0] ^= 0x80,
            Tamper::MissingCircuitIndex => {}
        }
        let proof_box = ProofBox::new("halo2/ipa".into(), norito::to_bytes(&envelope).unwrap());
        let attachment = ProofAttachment::new_ref("halo2/ipa".into(), proof_box, vk_id);

        let err = super::validate_confidential_v2_open_verify_envelope_metadata(
            label,
            &attachment,
            &stx,
            &record,
            expected_schema,
        )
        .unwrap_err();
        assert_isi_error_contains(err, expected_message);
    }
}

#[test]
fn confidential_transfer_v2_rejects_noncanonical_envelope_metadata_before_proof_decode() {
    assert_confidential_envelope_tampers_rejected(
        "vk_conf_v2",
        "confidential transfer v2",
        confidential_v2::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
        confidential_v2::CONFIDENTIAL_TRANSFER_V2_PUBLIC_INPUTS_SCHEMA_V1,
        &[1, 3, 3, 7],
        &[0xAA, 0xBB, 0xCC],
        b"not the confidential transfer schema",
        b"fee-binding",
    );
}

#[test]
fn confidential_transfer_v2_accepts_canonical_envelope_metadata_before_proof_decode() {
    let state = state_with_default_runtime(World::default());
    let header = test_block_header(1);
    let mut block = state.block(header);
    let mut stx = block.transaction();

    let vk_id = VerifyingKeyId::new("halo2/ipa", "vk_conf_v2_canonical");
    let vk_box = VerifyingKeyBox::new("halo2/ipa".into(), vec![2, 4, 6, 8]);
    let vk_commitment = hash_vk(&vk_box);
    let expected_schema = confidential_v2::CONFIDENTIAL_TRANSFER_V2_PUBLIC_INPUTS_SCHEMA_V1;
    let record = active_halo2_vk_record(
        1,
        confidential_v2::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
        CryptoHash::new(expected_schema).into(),
        vk_box,
    );
    stx.world
        .verifying_keys
        .insert(vk_id.clone(), record.clone());
    stx.world
        .verifying_keys_by_circuit
        .insert((record.circuit_id.clone(), record.version), vk_id.clone());

    let envelope = OpenVerifyEnvelope {
        backend: BackendTag::Halo2IpaPasta,
        circuit_id: record.circuit_id.clone(),
        vk_hash: vk_commitment,
        public_inputs: expected_schema.to_vec(),
        proof_bytes: vec![0xAA, 0xBB, 0xCC],
        aux: Vec::new(),
    };
    let proof_box = ProofBox::new("halo2/ipa".into(), norito::to_bytes(&envelope).unwrap());
    let attachment = ProofAttachment::new_ref("halo2/ipa".into(), proof_box, vk_id);

    super::validate_confidential_v2_open_verify_envelope_metadata(
        "confidential transfer v2",
        &attachment,
        &stx,
        &record,
        expected_schema,
    )
    .unwrap();
}

#[test]
fn confidential_unshield_v2_v3_reject_noncanonical_envelope_metadata_before_proof_decode() {
    for (role_suffix, label, circuit_id, expected_schema) in [
        (
            "unshield_v2",
            "confidential unshield v2",
            confidential_v2::CONFIDENTIAL_UNSHIELD_V2_CIRCUIT_ID,
            confidential_v2::CONFIDENTIAL_UNSHIELD_V2_PUBLIC_INPUTS_SCHEMA_V1,
        ),
        (
            "unshield_v3",
            "confidential unshield v3",
            confidential_v2::CONFIDENTIAL_UNSHIELD_V3_CIRCUIT_ID,
            confidential_v2::CONFIDENTIAL_UNSHIELD_V3_PUBLIC_INPUTS_SCHEMA_V1,
        ),
    ] {
        assert_confidential_envelope_tampers_rejected(
            &format!("vk_conf_{role_suffix}"),
            label,
            circuit_id,
            expected_schema,
            &[5, 8, 13, 21],
            &[0xDD, 0xEE, 0xFF],
            b"not the confidential unshield schema",
            b"side-channel",
        );
    }
}

#[test]
fn register_domain_rejects_labels_failing_norm_current() {
    let err = DomainId::try_new("wÍḷd-card", "universal").unwrap_err();
    let msg = err.reason();
    assert!(
        msg.contains("normalization"),
        "unexpected error message: {msg}"
    );
}

#[test]
fn register_domain_accepts_idn_labels() {
    default_runtime_transaction!(state, block, state_block, stx);

    let domain_id: DomainId = DomainId::try_new("例え", "テスト").unwrap();
    Register::domain(Domain::new(domain_id.clone()))
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    let canonical_label = name::canonicalize_domain_label("例え.テスト").unwrap();
    let canonical_id: DomainId = DomainId::parse_fully_qualified(&canonical_label).unwrap();
    assert!(stx.world.domain(&canonical_id).is_ok());
}

#[test]
fn register_domain_requires_endorsement_when_configured() {
    default_runtime_transaction!(state, block, state_block, stx);

    let kp = configure_single_endorsement_committee(&mut stx);

    let domain_id: DomainId = DomainId::try_new("endorsed", "universal").unwrap();
    let (canonical_id, new_domain, msg_hash) = endorsed_domain(
        domain_id,
        stx.block_height(),
        stx.block_height() + 10,
        std::slice::from_ref(&kp),
    );

    Register::domain(new_domain)
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    assert!(stx.world.domain(&canonical_id).is_ok());
    let record = stx.world.domain_endorsements.get(&msg_hash).unwrap();
    assert_eq!(record.accepted_at_height, stx.block_height());
}

#[test]
fn register_domain_rejects_missing_endorsement_when_quorum_set() {
    default_runtime_transaction!(state, block, state_block, stx);
    let _ = configure_single_endorsement_committee(&mut stx);

    let domain_id: DomainId = DomainId::try_new("endorse-missing", "universal").unwrap();
    let res = Register::domain(Domain::new(domain_id)).execute(&ALICE_ID, &mut stx);
    assert!(res.is_err(), "missing endorsement must be rejected");
}

#[test]
fn register_domain_duplicate_does_not_persist_endorsement() {
    default_runtime_transaction!(state, block, state_block, stx);
    let kp = configure_single_endorsement_committee(&mut stx);

    let domain_id: DomainId = DomainId::try_new("endorsed", "universal").unwrap();
    let (canonical_id, domain, msg_hash) = endorsed_domain(
        domain_id.clone(),
        stx.block_height(),
        stx.block_height() + 10,
        std::slice::from_ref(&kp),
    );

    Register::domain(domain)
        .execute(&ALICE_ID, &mut stx)
        .unwrap();

    let (_, dup_domain, msg_hash_dupe) = endorsed_domain(
        domain_id,
        stx.block_height(),
        stx.block_height() + 20,
        std::slice::from_ref(&kp),
    );

    let err = Register::domain(dup_domain)
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert!(matches!(err, InstructionExecutionError::Repetition(_)));

    assert!(
        stx.world.domain_endorsements.get(&msg_hash).is_some(),
        "initial endorsement should remain recorded"
    );
    assert!(
        stx.world.domain_endorsements.get(&msg_hash_dupe).is_none(),
        "duplicate attempt must not persist endorsement"
    );
    let hashes = stx
        .world
        .domain_endorsements_by_domain
        .get(&canonical_id)
        .cloned()
        .unwrap_or_default();
    assert!(
        !hashes.contains(&msg_hash_dupe),
        "duplicate endorsement hash must not be indexed"
    );
}

#[test]
fn register_domain_rejects_expired_endorsement() {
    default_runtime_transaction!(state, block, state_block, stx);

    let kp = configure_single_endorsement_committee(&mut stx);

    let domain_id: DomainId = DomainId::try_new("endorse-expired", "universal").unwrap();
    let (_, new_domain, _) = endorsed_domain(
        domain_id,
        stx.block_height().saturating_sub(5),
        stx.block_height().saturating_sub(1),
        &[kp],
    );

    let res = Register::domain(new_domain).execute(&ALICE_ID, &mut stx);
    assert!(res.is_err(), "expired endorsement must be rejected");
}

#[derive(Clone, Copy, Debug)]
enum PeerRegistrationCase {
    ValidProofOfPossession,
    DefaultPolicy,
    DerivedIdCollision,
    BlsSmall,
    BlsSmallWithBatching,
    BatchingDisabled,
    HsmRequired,
    ActivationLeadTime,
    PublicKeyCollision,
}

fn assert_peer_registration_case(case: PeerRegistrationCase) {
    let guarded = matches!(
        case,
        PeerRegistrationCase::HsmRequired
            | PeerRegistrationCase::ActivationLeadTime
            | PeerRegistrationCase::PublicKeyCollision
    );
    let _guard = guarded.then(sumeragi_status::peer_key_policy_test_guard);
    let mut state = state_with_default_runtime(World::default());
    let mut pipeline = state.view().pipeline().clone();
    pipeline.signature_batch_max_bls = match case {
        PeerRegistrationCase::BlsSmallWithBatching => 16,
        PeerRegistrationCase::BatchingDisabled => 0,
        _ => 4,
    };
    state.set_pipeline(pipeline);
    let block = if matches!(
        case,
        PeerRegistrationCase::DefaultPolicy | PeerRegistrationCase::ActivationLeadTime
    ) {
        new_dummy_block_non_genesis()
    } else {
        new_dummy_block()
    };
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    match case {
        PeerRegistrationCase::ValidProofOfPossession => {
            let (_, peer, instruction) = peer_registration_fixture(Algorithm::BlsNormal);
            instruction.execute(&ALICE_ID, &mut stx).unwrap();
            assert!(stx.world.peers().iter().any(|candidate| candidate == &peer));
            let other = checked_keypair_with_algorithm(Algorithm::BlsNormal);
            let bad_pop = iroha_crypto::bls_normal_pop_prove(other.private_key()).unwrap();
            let invalid = dm_isi::register::RegisterPeerWithPop::new(peer, bad_pop);
            assert!(invalid.execute(&ALICE_ID, &mut stx).is_err());
        }
        PeerRegistrationCase::DefaultPolicy => {
            let params = stx.world.parameters.get().sumeragi.clone();
            let (_, peer, mut instruction) = peer_registration_fixture(Algorithm::BlsNormal);
            if params.key_require_hsm {
                instruction = instruction.with_hsm(HsmBinding {
                    provider: params
                        .key_allowed_hsm_providers
                        .first()
                        .cloned()
                        .unwrap_or_else(|| "softkey".to_owned()),
                    key_label: peer.public_key().to_string(),
                    slot: Some(1),
                });
            }
            instruction.execute(&ALICE_ID, &mut stx).unwrap();
            let ids = stx
                .world
                .consensus_keys_by_pk
                .get(&peer.public_key().to_string())
                .unwrap();
            assert_eq!(ids.len(), 1);
            let record = stx.world.consensus_keys.get(&ids[0]).unwrap();
            assert_eq!(
                record.activation_height,
                stx.block_height()
                    .saturating_add(params.key_activation_lead_blocks)
            );
            assert_eq!(record.status, ConsensusKeyStatus::Pending);
            assert_eq!(record.hsm.is_some(), params.key_require_hsm);
        }
        PeerRegistrationCase::DerivedIdCollision => {
            let (_, peer, instruction) = peer_registration_fixture(Algorithm::BlsNormal);
            let id = crate::state::derive_validator_key_id(peer.public_key());
            let other = checked_keypair_with_algorithm(Algorithm::BlsNormal);
            let bogus = ConsensusKeyRecord {
                id: id.clone(),
                public_key: other.public_key().clone(),
                pop: Some(iroha_crypto::bls_normal_pop_prove(other.private_key()).unwrap()),
                activation_height: stx.block_height(),
                expiry_height: None,
                hsm: None,
                replaces: None,
                status: ConsensusKeyStatus::Active,
            };
            stx.world.consensus_keys.insert(id.clone(), bogus.clone());
            stx.world
                .consensus_keys_by_pk
                .insert(other.public_key().to_string(), vec![id.clone()]);
            assert_isi_error_contains(
                instruction.execute(&ALICE_ID, &mut stx).unwrap_err(),
                "collision",
            );
            assert!(stx.world.peers().iter().all(|candidate| candidate != &peer));
            assert_eq!(
                stx.world.consensus_keys.get(&id).unwrap().public_key,
                bogus.public_key
            );
        }
        PeerRegistrationCase::BlsSmall | PeerRegistrationCase::BlsSmallWithBatching => {
            let (_, peer, instruction) = peer_registration_fixture(Algorithm::BlsSmall);
            assert!(
                instruction.execute(&ALICE_ID, &mut stx).is_err(),
                "{case:?}"
            );
            assert!(stx.world.peers().iter().all(|candidate| candidate != &peer));
        }
        PeerRegistrationCase::BatchingDisabled => {
            let (_, _, instruction) = peer_registration_fixture(Algorithm::BlsNormal);
            assert_isi_error_contains(
                instruction.execute(&ALICE_ID, &mut stx).unwrap_err(),
                "signature_batch_max_bls",
            );
        }
        PeerRegistrationCase::HsmRequired => {
            let params = stx.world.parameters.get_mut();
            params.sumeragi.key_require_hsm = true;
            params.sumeragi.key_allowed_hsm_providers = vec!["softkey".into()];
            stx.apply();
            sumeragi_status::reset_peer_key_policy_counters_for_tests();
            let (_, missing_peer, missing) = peer_registration_fixture(Algorithm::BlsNormal);
            {
                let mut stx = state_block.transaction();
                assert_isi_error_contains(
                    missing.execute(&ALICE_ID, &mut stx).unwrap_err(),
                    "HSM binding required",
                );
                assert!(stx.world.peers().iter().all(|peer| peer != &missing_peer));
                assert_eq!(
                    sumeragi_status::peer_key_policy_reject_snapshot_for_tests(),
                    (1, Some("missing_hsm"))
                );
            }
            let (_, peer, instruction) = peer_registration_fixture(Algorithm::BlsNormal);
            let binding = HsmBinding {
                provider: "softkey".into(),
                key_label: peer.public_key().to_string(),
                slot: Some(1),
            };
            let mut stx = state_block.transaction();
            instruction
                .with_hsm(binding)
                .execute(&ALICE_ID, &mut stx)
                .unwrap();
            assert!(stx.world.peers().iter().any(|candidate| candidate == &peer));
        }
        PeerRegistrationCase::ActivationLeadTime => {
            stx.world
                .parameters
                .get_mut()
                .sumeragi
                .key_activation_lead_blocks = 2;
            stx.apply();
            sumeragi_status::reset_peer_key_policy_counters_for_tests();
            let mut stx = state_block.transaction();
            let (_, peer, instruction) = peer_registration_fixture(Algorithm::BlsNormal);
            let error = instruction
                .with_activation_at(stx.block_height())
                .execute(&ALICE_ID, &mut stx)
                .unwrap_err();
            assert_isi_error_contains(error, "lead-time policy");
            assert!(stx.world.peers().iter().all(|candidate| candidate != &peer));
            assert_eq!(
                sumeragi_status::peer_key_policy_reject_snapshot_for_tests(),
                (1, Some("lead_time_violation"))
            );
        }
        PeerRegistrationCase::PublicKeyCollision => {
            let (keypair, peer, instruction) = peer_registration_fixture(Algorithm::BlsNormal);
            let id = ConsensusKeyId::new(ConsensusKeyRole::Validator, "validator-existing");
            stx.world.consensus_keys.insert(
                id.clone(),
                ConsensusKeyRecord {
                    id: id.clone(),
                    public_key: peer.public_key().clone(),
                    pop: Some(iroha_crypto::bls_normal_pop_prove(keypair.private_key()).unwrap()),
                    activation_height: stx.block_height(),
                    expiry_height: None,
                    hsm: None,
                    replaces: None,
                    status: ConsensusKeyStatus::Active,
                },
            );
            stx.world
                .consensus_keys_by_pk
                .insert(peer.public_key().to_string(), vec![id]);
            stx.apply();
            sumeragi_status::reset_peer_key_policy_counters_for_tests();
            let mut stx = state_block.transaction();
            assert_isi_error_contains(
                instruction.execute(&ALICE_ID, &mut stx).unwrap_err(),
                "collision",
            );
            assert_eq!(
                sumeragi_status::peer_key_policy_reject_snapshot_for_tests(),
                (1, Some("identifier_collision"))
            );
        }
    }
}

#[test]
fn register_peer_policy_matrix() {
    for case in [
        PeerRegistrationCase::ValidProofOfPossession,
        PeerRegistrationCase::DefaultPolicy,
        PeerRegistrationCase::DerivedIdCollision,
        PeerRegistrationCase::BlsSmall,
        PeerRegistrationCase::BlsSmallWithBatching,
        PeerRegistrationCase::BatchingDisabled,
        PeerRegistrationCase::HsmRequired,
        PeerRegistrationCase::ActivationLeadTime,
        PeerRegistrationCase::PublicKeyCollision,
    ] {
        assert_peer_registration_case(case);
    }
}

#[test]
fn soracloud_bootstrap_verifying_key_record_matrix() {
    type Check = fn(SoracloudFheVkTestProfile);
    let profiles = soracloud_fhe_stark_vk_test_profiles();
    let checks: [Check; 4] = [
        assert_soracloud_vk_registers,
        assert_soracloud_vk_metadata_drift_rejected,
        assert_active_soracloud_vk_requires_inline_key,
        assert_soracloud_vk_update_drift_rejected,
    ];
    for profile in [profiles[1], profiles[2]] {
        for check in checks {
            check(profile);
        }
    }
}
