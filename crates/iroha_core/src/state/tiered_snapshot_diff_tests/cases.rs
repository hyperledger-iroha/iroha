use super::*;

#[test]
fn contract_upload_json_keys_are_stable_text_and_reject_trailing_components() {
    use mv::json::JsonKeyCodec;

    let authority = AccountId::new(checked_keypair().public_key().clone());
    let code_hash = iroha_crypto::Hash::new(b"stable contract upload json key");
    let upload_key = SmartContractCodeUploadKey::new(authority.clone(), code_hash);
    let expected_upload = format!("{}|{}", authority, hex::encode(code_hash.as_ref()));
    let mut encoded_upload = String::new();
    upload_key.encode_json_key(&mut encoded_upload);
    let mut parser = norito::json::Parser::new(&encoded_upload);
    let raw_upload = parser.parse_string().expect("parse upload JSON key");
    assert_eq!(raw_upload, expected_upload);
    assert_eq!(
        SmartContractCodeUploadKey::decode_json_key(&raw_upload)
            .expect("decode stable upload JSON key"),
        upload_key
    );
    assert!(
        SmartContractCodeUploadKey::decode_json_key(&format!("{raw_upload}|trailing")).is_err()
    );

    let chunk_key = SmartContractCodeUploadChunkKey::new(upload_key, 7);
    let expected_chunk = format!("{expected_upload}|7");
    let mut encoded_chunk = String::new();
    chunk_key.encode_json_key(&mut encoded_chunk);
    let mut parser = norito::json::Parser::new(&encoded_chunk);
    let raw_chunk = parser.parse_string().expect("parse upload chunk JSON key");
    assert_eq!(raw_chunk, expected_chunk);
    assert_eq!(
        SmartContractCodeUploadChunkKey::decode_json_key(&raw_chunk)
            .expect("decode stable upload chunk JSON key"),
        chunk_key
    );
    assert!(
        SmartContractCodeUploadChunkKey::decode_json_key(&format!("{raw_chunk}|trailing")).is_err()
    );
}

#[test]
fn contract_upload_ranges_isolate_authorities_and_uploads() {
    let first_authority = AccountId::new(checked_keypair().public_key().clone());
    let second_authority = AccountId::new(checked_keypair().public_key().clone());
    assert_ne!(first_authority, second_authority);

    let first_upload = SmartContractCodeUploadKey::new(
        first_authority.clone(),
        Hash::prehashed([0; Hash::LENGTH]),
    );
    let last_upload = SmartContractCodeUploadKey::new(
        first_authority.clone(),
        Hash::prehashed([u8::MAX; Hash::LENGTH]),
    );
    let other_upload = SmartContractCodeUploadKey::new(
        second_authority.clone(),
        Hash::new(b"other authority upload"),
    );
    let descriptor = SmartContractCodeUploadDescriptor {
        total_size: 2,
        chunk_count: 2,
    };
    let mut world = World::default();
    for upload in [&first_upload, &last_upload, &other_upload] {
        world
            .contract_code_uploads
            .insert(upload.clone(), descriptor);
    }
    for (upload, marker) in [(&first_upload, 1_u8), (&other_upload, 2_u8)] {
        for chunk_index in 0..2 {
            world.contract_code_upload_chunks.insert(
                SmartContractCodeUploadChunkKey::new(upload.clone(), chunk_index),
                vec![marker],
            );
        }
    }

    let view = world.view();
    assert_eq!(
        view.contract_code_uploads
            .range(SmartContractCodeUploadKey::authority_range(
                &first_authority,
            ))
            .count(),
        2
    );
    assert_eq!(
        view.contract_code_uploads
            .range(SmartContractCodeUploadKey::authority_range(
                &second_authority,
            ))
            .count(),
        1
    );
    assert_eq!(
        view.contract_code_upload_chunks
            .range(SmartContractCodeUploadChunkKey::upload_range(&first_upload,))
            .count(),
        2
    );
    assert_eq!(
        view.contract_code_upload_progress(&first_authority, &first_upload.code_hash),
        Some(SmartContractCodeUploadProgress {
            descriptor,
            received_chunks: 2,
        })
    );
}

#[test]
fn world_block_tiered_snapshot_diff_collects_changed_keys() {
    let world = World::default();
    let mut block = world.block();
    let (definition_id, asset_binding, contract_address, contract_binding) =
        sample_alias_bindings();
    block
        .asset_definition_alias_bindings
        .insert(definition_id.clone(), asset_binding);
    block
        .contract_alias_bindings
        .insert(contract_address.clone(), contract_binding);
    let hash = iroha_crypto::Hash::new([7_u8; 32]);
    block.contract_code.insert(hash, vec![1, 2, 3]);
    let upload_key = SmartContractCodeUploadKey::new(
        AccountId::new(checked_keypair().public_key().clone()),
        iroha_crypto::Hash::new(b"tiered upload diff"),
    );
    let upload_chunk_key = SmartContractCodeUploadChunkKey::new(upload_key.clone(), 0);
    block.contract_code_uploads.insert(
        upload_key.clone(),
        SmartContractCodeUploadDescriptor {
            total_size: 3,
            chunk_count: 1,
        },
    );
    block
        .contract_code_upload_chunks
        .insert(upload_chunk_key.clone(), vec![1, 2, 3]);
    let (marker_key, marker) = sample_direct_lane_marker();
    block
        .direct_lane_block_application_markers
        .insert(marker_key, marker);
    let (inbound_key, inbound_record) = sample_sccp_inbound();
    block
        .sccp_inbound_messages
        .insert(inbound_key, inbound_record);
    let high_water_key = SccpInboundAnchorHighWaterKeyV1::new(
        inbound_key.lane,
        inbound_record.trust_anchor.anchor_hash,
    )
    .expect("valid inbound high-water key");
    block
        .sccp_inbound_anchor_high_water
        .insert(high_water_key, inbound_record.anchor_interval_height);
    let (proof_key, _, _, proof_record) = sample_sccp_outbound_proof();
    block.sccp_outbound_proofs.insert(proof_key, proof_record);

    let diff = block.tiered_snapshot_diff();
    assert!(
        diff.entries()
            .iter()
            .any(|entry| { matches!(entry, TieredKeyHandle::ContractCode(key) if *key == hash) })
    );
    assert!(diff.entries().iter().any(|entry| {
        matches!(entry, TieredKeyHandle::ContractCodeUpload(key) if *key == upload_key)
    }));
    assert!(diff.entries().iter().any(|entry| {
        matches!(entry, TieredKeyHandle::ContractCodeUploadChunk(key) if *key == upload_chunk_key)
    }));
    assert!(diff.entries().iter().any(|entry| {
            matches!(entry, TieredKeyHandle::DirectLaneBlockApplicationMarker(key) if *key == marker_key)
        }));
    assert!(diff.entries().iter().any(|entry| {
        matches!(entry, TieredKeyHandle::SccpInboundMessage(key) if *key == inbound_key)
    }));
    assert!(diff.entries().iter().any(|entry| {
        matches!(entry, TieredKeyHandle::SccpInboundAnchorHighWater(key) if *key == high_water_key)
    }));
    assert!(diff.entries().iter().any(|entry| {
        matches!(entry, TieredKeyHandle::SccpOutboundProof(key) if *key == proof_key)
    }));
    assert!(diff.entries().iter().any(|entry| {
        matches!(entry, TieredKeyHandle::AssetDefinitionAliasBinding(key) if *key == definition_id)
    }));
    assert!(diff.entries().iter().any(|entry| {
        matches!(entry, TieredKeyHandle::ContractAliasBinding(key) if *key == contract_address)
    }));
}

#[test]
fn world_block_tiered_snapshot_payload_collects_changed_keys() {
    let world = World::default();
    let mut block = world.block();
    let (definition_id, asset_binding, contract_address, contract_binding) =
        sample_alias_bindings();
    block
        .asset_definition_alias_bindings
        .insert(definition_id.clone(), asset_binding);
    block
        .contract_alias_bindings
        .insert(contract_address.clone(), contract_binding);
    let hash = iroha_crypto::Hash::new([9_u8; 32]);
    block.contract_code.insert(hash, vec![4, 5, 6]);
    let upload_key = SmartContractCodeUploadKey::new(
        AccountId::new(checked_keypair().public_key().clone()),
        iroha_crypto::Hash::new(b"tiered upload payload"),
    );
    let upload_chunk_key = SmartContractCodeUploadChunkKey::new(upload_key.clone(), 0);
    block.contract_code_uploads.insert(
        upload_key.clone(),
        SmartContractCodeUploadDescriptor {
            total_size: 3,
            chunk_count: 1,
        },
    );
    block
        .contract_code_upload_chunks
        .insert(upload_chunk_key.clone(), vec![4, 5, 6]);
    let (marker_key, marker) = sample_direct_lane_marker();
    block
        .direct_lane_block_application_markers
        .insert(marker_key, marker);
    let (inbound_key, inbound_record) = sample_sccp_inbound();
    block
        .sccp_inbound_messages
        .insert(inbound_key, inbound_record);
    let high_water_key = SccpInboundAnchorHighWaterKeyV1::new(
        inbound_key.lane,
        inbound_record.trust_anchor.anchor_hash,
    )
    .expect("valid inbound high-water key");
    block
        .sccp_inbound_anchor_high_water
        .insert(high_water_key, inbound_record.anchor_interval_height);
    let (proof_key, _, _, proof_record) = sample_sccp_outbound_proof();
    block.sccp_outbound_proofs.insert(proof_key, proof_record);

    let payload = block.tiered_snapshot_payload();
    let diff = TieredSnapshotDiff::from(&payload);
    assert!(
        diff.entries()
            .iter()
            .any(|entry| { matches!(entry, TieredKeyHandle::ContractCode(key) if *key == hash) })
    );
    assert!(diff.entries().iter().any(|entry| {
        matches!(entry, TieredKeyHandle::ContractCodeUpload(key) if *key == upload_key)
    }));
    assert!(diff.entries().iter().any(|entry| {
        matches!(entry, TieredKeyHandle::ContractCodeUploadChunk(key) if *key == upload_chunk_key)
    }));
    assert!(diff.entries().iter().any(|entry| {
            matches!(entry, TieredKeyHandle::DirectLaneBlockApplicationMarker(key) if *key == marker_key)
        }));
    assert!(diff.entries().iter().any(|entry| {
        matches!(entry, TieredKeyHandle::SccpInboundMessage(key) if *key == inbound_key)
    }));
    assert!(diff.entries().iter().any(|entry| {
        matches!(entry, TieredKeyHandle::SccpInboundAnchorHighWater(key) if *key == high_water_key)
    }));
    assert!(diff.entries().iter().any(|entry| {
        matches!(entry, TieredKeyHandle::SccpOutboundProof(key) if *key == proof_key)
    }));
    assert!(diff.entries().iter().any(|entry| {
        matches!(entry, TieredKeyHandle::AssetDefinitionAliasBinding(key) if *key == definition_id)
    }));
    assert!(diff.entries().iter().any(|entry| {
        matches!(entry, TieredKeyHandle::ContractAliasBinding(key) if *key == contract_address)
    }));
}

#[test]
fn pending_contract_upload_roundtrips_in_state_snapshot_without_legacy_defaults() {
    let authority = AccountId::new(checked_keypair().public_key().clone());
    let code_hash = iroha_crypto::Hash::new(b"partial contract upload snapshot");
    let upload_key = SmartContractCodeUploadKey::new(authority, code_hash);
    let chunk_key = SmartContractCodeUploadChunkKey::new(upload_key.clone(), 1);
    let descriptor = SmartContractCodeUploadDescriptor {
        total_size: 65_539,
        chunk_count: 2,
    };
    let mut world = World::default();
    world
        .contract_code_uploads
        .insert(upload_key.clone(), descriptor);
    world
        .contract_code_upload_chunks
        .insert(chunk_key.clone(), vec![7, 8, 9]);

    let decoded = decode_sccp_world_snapshot(world).expect("decode pending upload snapshot");
    let view = decoded.view();
    assert_eq!(
        view.world.contract_code_uploads.get(&upload_key),
        Some(&descriptor)
    );
    assert_eq!(
        view.world.contract_code_upload_chunks.get(&chunk_key),
        Some(&vec![7, 8, 9])
    );

    for field in ["contract_code_uploads", "contract_code_upload_chunks"] {
        let mut snapshot = sccp_state_snapshot_value(World::default(), SCCP_SNAPSHOT_CHAIN_ID);
        state_snapshot_world_mut(&mut snapshot).remove(field);
        let error = decode_state_snapshot_value(snapshot)
            .err()
            .unwrap_or_else(|| panic!("snapshot missing {field} must fail"));
        assert!(
            error.to_string().contains(field),
            "missing required {field} produced unexpected error: {error}"
        );
    }
}

#[test]
fn provider_ingest_completion_authority_snapshot_is_required_and_owner_bound() {
    let owner = AccountId::new(checked_keypair().public_key().clone());
    let provider_id = ProviderId::new([0xA1; 32]);
    let authority = ProviderIngestCompletionAuthorityV1::new(
        owner.clone(),
        iroha_data_model::sorafs::pin_registry::ProviderIngestCompletionSignerPolicyV1 {
            policy_id: [0xA2; 32],
            revision: 1,
            predecessor_digest: None,
            policy_digest: [0xA3; 32],
        },
    );
    let mut world = World::default();
    let (owner_id, owner_value) = iroha_data_model::account::Account::new(owner.clone())
        .build(&owner)
        .into_key_value();
    world.accounts.insert(owner_id, owner_value);
    world.provider_owners.insert(provider_id, owner);
    world
        .provider_ingest_completion_authorities
        .insert(provider_id, authority.clone());

    let decoded = decode_sccp_world_snapshot(world).expect("decode completion-authority snapshot");
    assert_eq!(
        decoded
            .view()
            .world
            .provider_ingest_completion_authorities
            .get(&provider_id),
        Some(&authority)
    );

    for field in ["provider_owners", "provider_ingest_completion_authorities"] {
        let mut snapshot = sccp_state_snapshot_value(World::default(), SCCP_SNAPSHOT_CHAIN_ID);
        state_snapshot_world_mut(&mut snapshot).remove(field);
        let error = decode_state_snapshot_value(snapshot)
            .err()
            .unwrap_or_else(|| panic!("snapshot missing {field} must fail"));
        assert!(
            error.to_string().contains(field),
            "missing required {field} produced unexpected error: {error}"
        );
    }

    let mut mismatched = World::default();
    mismatched
        .provider_ingest_completion_authorities
        .insert(provider_id, authority);
    let error = match decode_sccp_world_snapshot(mismatched) {
        Ok(_) => panic!("completion authority without its registered owner must fail"),
        Err(error) => error,
    };
    assert!(
        error
            .to_string()
            .contains("provider_ingest_completion_authorities"),
        "owner mismatch produced unexpected error: {error}"
    );
}

#[test]
fn sccp_inbound_replay_entries_apply_commit_and_survive_world_views() {
    let (key, record) = sample_sccp_inbound();
    let high_water_key =
        SccpInboundAnchorHighWaterKeyV1::new(key.lane, record.trust_anchor.anchor_hash)
            .expect("valid inbound high-water key");
    let world = World::default();
    {
        let mut block = world.block();
        {
            let mut transaction = block.transaction_without_telemetry(
                iroha_config::parameters::actual::LaneConfig::default(),
                0,
            );
            transaction.sccp_inbound_messages.insert(key, record);
            transaction
                .sccp_inbound_anchor_high_water
                .insert(high_water_key, record.anchor_interval_height);
            transaction.apply();
        }
        assert_eq!(block.sccp_inbound_messages.get(&key), Some(&record));
        assert_eq!(
            block.sccp_inbound_anchor_high_water.get(&high_water_key),
            Some(&record.anchor_interval_height)
        );
        block.commit();
    }

    let view = world.view();
    assert_eq!(view.sccp_inbound_messages.get(&key), Some(&record));
    assert_eq!(
        view.sccp_inbound_anchor_high_water.get(&high_water_key),
        Some(&record.anchor_interval_height)
    );
}

#[test]
fn sccp_outbound_pending_to_terminal_transition_applies_and_commits_atomically() {
    let (key, record, index, proof_record) = sample_sccp_outbound_proof();
    let mut world = World::default();
    insert_complete_sccp_outbound_record(&mut world, key, record.clone());
    let pending_usage = SccpOutboundPendingUsageV1::default()
        .checked_add_payload(record.payload_bytes.len())
        .expect("one pending payload has bounded usage");
    {
        let mut block = world.block();
        {
            let mut transaction = block.transaction_without_telemetry(
                iroha_config::parameters::actual::LaneConfig::default(),
                0,
            );
            assert_eq!(
                *transaction.sccp_outbound_pending_usage.get(),
                pending_usage
            );
            transition_sccp_outbound_record_in_transaction(
                &mut transaction,
                key,
                &record,
                proof_record,
            );
            transaction.apply();
        }
        assert!(block.sccp_outbound_pending_messages.get(&key).is_none());
        assert_eq!(
            *block.sccp_outbound_pending_usage.get(),
            SccpOutboundPendingUsageV1::default()
        );
        assert_eq!(
            block.sccp_outbound_message_locator.get(&key.message_id),
            Some(&key)
        );
        assert_eq!(block.sccp_outbound_message_index.get(&index), Some(&()));
        assert_eq!(block.sccp_outbound_proofs.get(&key), Some(&proof_record));
        block.commit();
    }

    let view = world.view();
    assert!(view.sccp_outbound_pending_messages.get(&key).is_none());
    assert_eq!(
        *view.sccp_outbound_pending_usage.get(),
        SccpOutboundPendingUsageV1::default()
    );
    assert_eq!(
        view.sccp_outbound_message_locator.get(&key.message_id),
        Some(&key)
    );
    assert_eq!(view.sccp_outbound_message_index.get(&index), Some(&()));
    assert_eq!(view.sccp_outbound_proofs.get(&key), Some(&proof_record));
    assert_eq!(
        view.sccp_outbound_proof_by_id(&key.message_id),
        Some((&key, &proof_record))
    );
}

#[test]
fn sccp_outbound_proof_and_artifact_rollback_across_transaction_and_fork_retry() {
    let (key, message, _, outbound_proof) = sample_sccp_outbound_proof();
    let proof = iroha_data_model::bridge::BridgeProof {
        range: iroha_data_model::bridge::BridgeProofRange {
            start_height: outbound_proof.finality_height,
            end_height: outbound_proof.finality_height,
        },
        payload: iroha_data_model::bridge::BridgeProofPayload::SccpDestination(
            iroha_data_model::bridge::BridgeSccpDestinationProofV1 {
                backend:
                    iroha_data_model::bridge::BridgeSccpDestinationProofBackendV1::EvmGroth16Bn254,
                route_configuration_hash: outbound_proof.route_configuration_hash,
                encoded_artifact: vec![0xA1, 0xA2],
            },
        ),
    };
    let proof_id = iroha_data_model::proof::ProofId {
        backend: proof.backend_label(),
        proof_hash: outbound_proof.destination_proof_commitment,
    };
    let proof_record = iroha_data_model::proof::ProofRecord {
        id: proof_id.clone(),
        vk_ref: None,
        vk_commitment: None,
        status: iroha_data_model::proof::ProofStatus::Verified,
        verified_at_height: Some(outbound_proof.accepted_at_height),
        bridge: Some(iroha_data_model::bridge::BridgeProofRecord {
            proof,
            commitment: proof_id.proof_hash,
            size_bytes: 2,
        }),
    };

    let mut world = World::default();
    insert_complete_sccp_outbound_record(&mut world, key, message.clone());
    let pending_usage = *world.sccp_outbound_pending_usage.view().get();
    {
        let mut fork = world.block();
        {
            let mut abandoned = fork.transaction_without_telemetry(
                iroha_config::parameters::actual::LaneConfig::default(),
                0,
            );
            abandoned.insert_proof_record(proof_record.clone());
            transition_sccp_outbound_record_in_transaction(
                &mut abandoned,
                key,
                &message,
                outbound_proof,
            );
            assert!(abandoned.proofs.get(&proof_id).is_some());
            assert!(abandoned.sccp_outbound_proofs.get(&key).is_some());
            assert!(abandoned.sccp_outbound_pending_messages.get(&key).is_none());
            assert_eq!(
                *abandoned.sccp_outbound_pending_usage.get(),
                SccpOutboundPendingUsageV1::default()
            );
        }

        let mut retry = fork.transaction_without_telemetry(
            iroha_config::parameters::actual::LaneConfig::default(),
            0,
        );
        assert!(retry.proofs.get(&proof_id).is_none());
        assert!(retry.sccp_outbound_proofs.get(&key).is_none());
        assert_eq!(
            retry.sccp_outbound_pending_messages.get(&key),
            Some(&message)
        );
        assert_eq!(*retry.sccp_outbound_pending_usage.get(), pending_usage);
        retry.insert_proof_record(proof_record.clone());
        transition_sccp_outbound_record_in_transaction(&mut retry, key, &message, outbound_proof);
        retry.apply();
        assert!(fork.proofs.get(&proof_id).is_some());
        assert!(fork.sccp_outbound_proofs.get(&key).is_some());
        assert!(fork.sccp_outbound_pending_messages.get(&key).is_none());
        assert_eq!(
            *fork.sccp_outbound_pending_usage.get(),
            SccpOutboundPendingUsageV1::default()
        );
    }

    assert!(world.proofs.view().get(&proof_id).is_none());
    assert!(world.sccp_outbound_proofs.view().get(&key).is_none());
    assert_eq!(
        world.sccp_outbound_pending_messages.view().get(&key),
        Some(&message)
    );
    assert_eq!(
        *world.sccp_outbound_pending_usage.view().get(),
        pending_usage
    );
    {
        let mut retry_fork = world.block();
        let mut retry = retry_fork.transaction_without_telemetry(
            iroha_config::parameters::actual::LaneConfig::default(),
            0,
        );
        retry.insert_proof_record(proof_record.clone());
        transition_sccp_outbound_record_in_transaction(&mut retry, key, &message, outbound_proof);
        retry.apply();
        retry_fork.commit();
    }
    assert_eq!(world.proofs.view().get(&proof_id), Some(&proof_record));
    assert_eq!(
        world.sccp_outbound_proofs.view().get(&key),
        Some(&outbound_proof)
    );
    assert!(
        world
            .sccp_outbound_pending_messages
            .view()
            .get(&key)
            .is_none()
    );
    assert_eq!(
        *world.sccp_outbound_pending_usage.view().get(),
        SccpOutboundPendingUsageV1::default()
    );
    assert_eq!(
        world
            .sccp_outbound_message_locator
            .view()
            .get(&key.message_id),
        Some(&key)
    );
    assert!(
        world
            .sccp_outbound_message_index
            .view()
            .iter()
            .any(|(index, ())| index.message_key() == key && index.commitment_index == 0)
    );
}

#[test]
fn sccp_outbound_api_fixture_insert_is_atomic_and_globally_unique() {
    use iroha_data_model::bridge::sccp::{SccpLaneIdV1, SccpNetworkV1};

    let (key, record, index) = sample_sccp_outbound();
    let state = State::new_with_chain(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        ChainId::from(iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1),
    );
    state
        .insert_sccp_outbound_message_for_testing(key, record.clone())
        .expect("first exact fixture insert succeeds");

    let view = state.view();
    assert_eq!(
        view.world.sccp_outbound_pending_messages.get(&key),
        Some(&record)
    );
    assert_eq!(
        view.world
            .sccp_outbound_message_locator
            .get(&key.message_id),
        Some(&key)
    );
    assert_eq!(
        view.world.sccp_outbound_message_index.get(&index),
        Some(&())
    );
    drop(view);

    let duplicate = state
        .insert_sccp_outbound_message_for_testing(key, record.clone())
        .expect_err("duplicate composite key must fail");
    assert!(duplicate.contains("already exists"), "{duplicate}");

    let alias_key = SccpOutboundMessageKeyV1::new(
        SccpLaneIdV1 {
            source: SccpNetworkV1::SoraTaira,
            target: SccpNetworkV1::BscMainnet,
        },
        key.message_id,
    )
    .expect("alternate exact lane is structurally valid");
    let alias_record = SccpOutboundPendingMessageRecordV1 {
        destination_binding_hash: record.destination_binding_hash,
        route_configuration_hash: record.route_configuration_hash,
        payload_hash: record.payload_hash,
        payload_bytes: record.payload_bytes.clone(),
        recorded_at_height: 20,
        commitment_index: 0,
    };
    let alias_error = state
        .insert_sccp_outbound_message_for_testing(alias_key, alias_record)
        .expect_err("one message id must not alias another exact lane");
    assert!(
        alias_error.contains("failed canonical validation"),
        "{alias_error}"
    );
    let view = state.view();
    assert_eq!(view.world.sccp_outbound_pending_messages.len(), 1);
    assert_eq!(view.world.sccp_outbound_message_locator.len(), 1);
    assert_eq!(view.world.sccp_outbound_message_index.len(), 1);
    assert_eq!(view.world.sccp_outbound_proofs.len(), 0);
    assert_eq!(
        *view.world.sccp_outbound_pending_usage.get(),
        SccpOutboundPendingUsageV1::default()
            .checked_add_payload(record.payload_bytes.len())
            .expect("one bounded fixture payload")
    );
}

#[test]
fn sccp_outbound_api_terminal_transition_is_exact_and_atomic() {
    let (key, pending, index, terminal) = sample_sccp_outbound_proof();
    let state = State::new_with_chain(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        ChainId::from(iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1),
    );
    state
        .insert_sccp_outbound_message_for_testing(key, pending.clone())
        .expect("insert exact pending fixture");
    let pending_usage = SccpOutboundPendingUsageV1::default()
        .checked_add_payload(pending.payload_bytes.len())
        .expect("one bounded fixture payload");

    let mut mismatched = terminal;
    mismatched.payload_hash = [0xC4; 32];
    assert!(mismatched.is_well_formed_for_key(&key));
    assert_ne!(mismatched.descriptor(), pending.descriptor());
    let error = state
        .transition_sccp_outbound_message_to_terminal_for_testing(key, mismatched)
        .expect_err("descriptor substitution must fail before mutation");
    assert!(error.contains("descriptors differ"), "{error}");
    {
        let view = state.view();
        assert_eq!(
            view.world.sccp_outbound_pending_messages.get(&key),
            Some(&pending)
        );
        assert_eq!(*view.world.sccp_outbound_pending_usage.get(), pending_usage);
        assert!(view.world.sccp_outbound_proofs.get(&key).is_none());
        assert_eq!(
            view.world
                .sccp_outbound_message_locator
                .get(&key.message_id),
            Some(&key)
        );
        assert_eq!(
            view.world.sccp_outbound_message_index.get(&index),
            Some(&())
        );
    }

    state
        .transition_sccp_outbound_message_to_terminal_for_testing(key, terminal)
        .expect("exact pending descriptor transitions to terminal state");
    {
        let view = state.view();
        assert!(
            view.world
                .sccp_outbound_pending_messages
                .get(&key)
                .is_none()
        );
        assert_eq!(
            *view.world.sccp_outbound_pending_usage.get(),
            SccpOutboundPendingUsageV1::default()
        );
        assert_eq!(view.world.sccp_outbound_proofs.get(&key), Some(&terminal));
        assert_eq!(
            view.world
                .sccp_outbound_message_locator
                .get(&key.message_id),
            Some(&key)
        );
        assert_eq!(
            view.world.sccp_outbound_message_index.get(&index),
            Some(&())
        );
    }

    let replay = state
        .transition_sccp_outbound_message_to_terminal_for_testing(key, terminal)
        .expect_err("terminal transition replay must fail closed");
    assert!(replay.contains("already exists"), "{replay}");
}

#[test]
fn sccp_outbound_api_terminal_transition_rejects_corrupt_usage_atomically() {
    let (key, pending, _, terminal) = sample_sccp_outbound_proof();
    let mut world = World::default();
    insert_complete_sccp_outbound_record(&mut world, key, pending.clone());
    let corrupt_usage = SccpOutboundPendingUsageV1 {
        message_count: 2,
        payload_bytes: 1,
    };
    assert!(!corrupt_usage.is_structurally_valid());
    world.sccp_outbound_pending_usage = Cell::new(corrupt_usage);
    let state = State::new_with_chain(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        ChainId::from(iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1),
    );

    let error = state
        .transition_sccp_outbound_message_to_terminal_for_testing(key, terminal)
        .expect_err("corrupt usage must fail before terminal mutation");
    assert!(error.contains("structurally corrupt"), "{error}");
    let view = state.view();
    assert_eq!(
        view.world.sccp_outbound_pending_messages.get(&key),
        Some(&pending)
    );
    assert_eq!(*view.world.sccp_outbound_pending_usage.get(), corrupt_usage);
    assert!(view.world.sccp_outbound_proofs.get(&key).is_none());
}

#[test]
fn sccp_outbound_api_fixture_insert_rejects_untrusted_payload_evidence_atomically() {
    let (key, record, _) = sample_sccp_outbound();
    let state = State::new_with_chain(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        ChainId::from(iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1),
    );

    let mut malformed = record.clone();
    malformed.payload_bytes[0] ^= 0x7f;
    let mut noncanonical = record.clone();
    noncanonical.payload_bytes.push(0);
    let mut oversized = record.clone();
    oversized.payload_bytes =
        vec![0xA5; iroha_data_model::bridge::SCCP_OUTBOUND_MESSAGE_MAX_PAYLOAD_BYTES_V1 + 1];
    let mut wrong_hash = record.clone();
    wrong_hash.payload_hash = [0xA6; 32];
    let wrong_key = SccpOutboundMessageKeyV1 {
        message_id: [0xA7; 32],
        ..key
    };
    let mut aliased_asset_payload =
        iroha_sccp::decode_canonical_sccp_payload_bytes(&record.payload_bytes)
            .expect("exact fixture payload decodes");
    let iroha_sccp::SccpPayloadV1::Transfer(transfer) = &mut aliased_asset_payload;
    transfer.asset_id = b"xor#scope".to_vec();
    let aliased_asset_bytes = iroha_sccp::canonical_sccp_payload_bytes(&aliased_asset_payload)
        .expect("scoped-asset payload remains canonically encodable");
    let aliased_asset_key = SccpOutboundMessageKeyV1::new(
        key.lane,
        iroha_sccp::sccp_message_id(key.lane, &aliased_asset_payload)
            .expect("scoped-asset payload remains structurally lane-bound"),
    )
    .expect("scoped-asset payload forms a structurally valid key");
    let aliased_asset_record = SccpOutboundPendingMessageRecordV1 {
        payload_hash: iroha_sccp::payload_hash(&aliased_asset_bytes),
        payload_bytes: aliased_asset_bytes,
        ..record.clone()
    };
    assert!(aliased_asset_record.is_well_formed_for_key(&aliased_asset_key));

    for (hostile_key, hostile_record) in [
        (key, malformed),
        (key, noncanonical),
        (key, oversized),
        (key, wrong_hash),
        (wrong_key, record.clone()),
        (aliased_asset_key, aliased_asset_record),
    ] {
        let error = state
            .insert_sccp_outbound_message_for_testing(hostile_key, hostile_record)
            .expect_err("untrusted durable payload evidence must fail before mutation");
        assert!(error.contains("canonical validation"), "{error}");
        let view = state.view();
        assert!(view.world.sccp_outbound_pending_messages.is_empty());
        assert!(view.world.sccp_outbound_message_locator.is_empty());
        assert!(view.world.sccp_outbound_message_index.is_empty());
        assert!(view.world.sccp_outbound_proofs.is_empty());
        assert_eq!(
            *view.world.sccp_outbound_pending_usage.get(),
            SccpOutboundPendingUsageV1::default()
        );
    }
}

#[test]
fn sccp_replay_snapshot_roundtrips_and_requires_each_replay_index() {
    let (inbound_world, key, record, _, _) = world_with_valid_sccp_inbound_history();
    let decoded = decode_sccp_world_snapshot(inbound_world)
        .expect("deserialize authoritative inbound state snapshot");
    let decoded_world = decoded.world_view();
    assert_eq!(
        decoded_world.sccp_inbound_messages().get(&key),
        Some(&record)
    );
    assert_eq!(
        decoded_world
            .sccp_inbound_messages()
            .get(&key)
            .expect("roundtripped inbound record")
            .anchor_interval_height,
        record.anchor_interval_height
    );
    let high_water_key =
        SccpInboundAnchorHighWaterKeyV1::new(key.lane, record.trust_anchor.anchor_hash)
            .expect("valid roundtrip high-water key");
    assert_eq!(
        decoded_world
            .sccp_inbound_anchor_high_water()
            .get(&high_water_key),
        Some(&record.anchor_interval_height)
    );
    let (outbound_world, outbound_key, _, proof_record, _, _) =
        world_with_valid_sccp_outbound_history();
    let decoded = decode_terminal_sccp_world_snapshot(outbound_world)
        .expect("deserialize authoritative outbound state snapshot");
    assert_eq!(
        decoded
            .world_view()
            .sccp_outbound_proofs()
            .get(&outbound_key),
        Some(&proof_record)
    );

    let encoded = sccp_state_snapshot_value(World::default(), SCCP_SNAPSHOT_CHAIN_ID);

    for field in [
        "sccp_outbound_pending_usage",
        "sccp_outbound_pending_messages",
        "sccp_outbound_message_locator",
        "sccp_outbound_message_index",
        "sccp_outbound_proofs",
        "sccp_inbound_messages",
        "sccp_inbound_anchor_high_water",
    ] {
        let mut missing = encoded.clone();
        assert!(
            state_snapshot_world_mut(&mut missing)
                .remove(field)
                .is_some()
        );
        let error = match decode_state_snapshot_value(missing) {
            Ok(_) => panic!("snapshot missing {field} must fail closed"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains(field),
            "unexpected missing-field error for {field}: {error}"
        );
    }
}

#[test]
fn sccp_snapshot_deserialization_rejects_inbound_high_water_drift() {
    let assert_rejected = |world: World, label: &str, expected: &str| {
        let error = decode_sccp_world_snapshot(world)
            .err()
            .unwrap_or_else(|| panic!("{label}: hostile high-water snapshot must fail"));
        assert!(
            error.to_string().contains(expected),
            "{label}: unexpected snapshot error: {error}"
        );
    };

    let (mut missing, _, _, _, _) = world_with_valid_sccp_inbound_history();
    missing.sccp_inbound_anchor_high_water = Storage::default();
    assert_rejected(missing, "missing entry", "missing an admitted anchor entry");

    let (mut stale, key, record, _, _) = world_with_valid_sccp_inbound_history();
    let high_water_key =
        SccpInboundAnchorHighWaterKeyV1::new(key.lane, record.trust_anchor.anchor_hash)
            .expect("valid high-water key");
    stale
        .sccp_inbound_anchor_high_water
        .insert(high_water_key, record.anchor_interval_height + 1);
    assert_rejected(
        stale,
        "stale maximum",
        "does not equal recomputed admitted maximum",
    );

    let (mut extra, key, _, _, _) = world_with_valid_sccp_inbound_history();
    let extra_key = SccpInboundAnchorHighWaterKeyV1::new(key.lane, [0xA7; 32])
        .expect("well-formed forged high-water key");
    extra.sccp_inbound_anchor_high_water.insert(extra_key, 1);
    assert_rejected(extra, "unbacked entry", "extra unbacked entry");
}

#[test]
fn sccp_replay_snapshot_rejects_stripping_both_replay_indexes() {
    let mut encoded = sccp_state_snapshot_value(World::default(), SCCP_SNAPSHOT_CHAIN_ID);
    let world = state_snapshot_world_mut(&mut encoded);
    for field in [
        "sccp_outbound_pending_usage",
        "sccp_outbound_pending_messages",
        "sccp_outbound_message_locator",
        "sccp_outbound_message_index",
        "sccp_outbound_proofs",
        "sccp_inbound_messages",
        "sccp_inbound_anchor_high_water",
    ] {
        assert!(world.remove(field).is_some());
    }
    let error = match decode_state_snapshot_value(encoded) {
        Ok(_) => panic!("snapshot stripped of both SCCP replay indexes must fail closed"),
        Err(error) => error,
    };
    assert!(
        error.to_string().contains("sccp_outbound_pending_usage")
            || error.to_string().contains("sccp_outbound_pending_messages")
            || error.to_string().contains("sccp_outbound_message_locator")
            || error.to_string().contains("sccp_outbound_message_index")
            || error.to_string().contains("sccp_outbound_proofs")
            || error.to_string().contains("sccp_inbound_messages"),
        "unexpected stripped-snapshot error: {error}"
    );
}

#[test]
fn sccp_outbound_proof_snapshot_rejects_missing_or_drifted_authority() {
    fn world_with_outbound_proof() -> (
        World,
        SccpOutboundMessageKeyV1,
        SccpOutboundMessageIndexKeyV1,
        SccpOutboundProofRecordV1,
    ) {
        let (key, _, _, proof_record) = sample_sccp_outbound_proof();
        let index = SccpOutboundMessageIndexKeyV1::from_terminal(key, &proof_record)
            .expect("terminal record forms its exact index");
        let mut world = World::default();
        world
            .sccp_outbound_message_locator
            .insert(key.message_id, key);
        world.sccp_outbound_message_index.insert(index, ());
        world.sccp_outbound_proofs.insert(key, proof_record);
        (world, key, index, proof_record)
    }

    fn assert_outbound_proof_snapshot_rejected(world: World, label: &str) {
        let error = match decode_terminal_sccp_world_snapshot(world) {
            Ok(_) => panic!("{label} outbound proof replay snapshot must fail closed"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("sccp_outbound_proofs")
                || error.to_string().contains("sccp_outbound_message"),
            "unexpected {label} snapshot error: {error}"
        );
    }

    let (missing_terminal, key, _, _) = world_with_outbound_proof();
    {
        let mut terminal = missing_terminal.sccp_outbound_proofs.block();
        terminal.remove(key);
        terminal.commit();
    }
    assert_outbound_proof_snapshot_rejected(missing_terminal, "missing terminal record");

    let (missing_locator, key, _, _) = world_with_outbound_proof();
    {
        let mut locator = missing_locator.sccp_outbound_message_locator.block();
        locator.remove(key.message_id);
        locator.commit();
    }
    assert_outbound_proof_snapshot_rejected(missing_locator, "missing global locator");

    let (missing_index, _, index, _) = world_with_outbound_proof();
    {
        let mut index_storage = missing_index.sccp_outbound_message_index.block();
        index_storage.remove(index);
        index_storage.commit();
    }
    assert_outbound_proof_snapshot_rejected(missing_index, "missing ordered index");

    let (mut overlap, key, _, proof_record) = world_with_outbound_proof();
    let (_, pending, _) = sample_sccp_outbound();
    assert_eq!(pending.descriptor(), proof_record.descriptor());
    let usage = SccpOutboundPendingUsageV1::default()
        .checked_add_payload(pending.payload_bytes.len())
        .expect("one pending fixture payload");
    overlap.sccp_outbound_pending_messages.insert(key, pending);
    overlap.sccp_outbound_pending_usage = Cell::new(usage);
    assert_outbound_proof_snapshot_rejected(overlap, "pending/terminal overlap");

    let mutations: [(&str, fn(&mut SccpOutboundProofRecordV1)); 5] = [
        ("zero finality block", |record| {
            record.finality_block_hash = [0; 32];
        }),
        ("zero proof commitment", |record| {
            record.destination_proof_commitment = [0; 32];
        }),
        ("acceptance before finality", |record| {
            record.accepted_at_height = record.finality_height - 1;
        }),
        ("out-of-range commitment index", |record| {
            record.commitment_index =
                iroha_data_model::bridge::SCCP_OUTBOUND_MESSAGES_MAX_PER_BLOCK_V1;
        }),
        ("aliased payload and route hashes", |record| {
            record.payload_hash = record.route_configuration_hash;
        }),
    ];
    for (label, mutate) in mutations {
        let (mut world, key, _, mut proof_record) = world_with_outbound_proof();
        mutate(&mut proof_record);
        world.sccp_outbound_proofs.insert(key, proof_record);
        assert_outbound_proof_snapshot_rejected(world, label);
    }
}

pub(super) fn world_with_valid_pending_sccp_outbound() -> (
    World,
    SccpOutboundMessageKeyV1,
    SccpOutboundPendingMessageRecordV1,
) {
    let (mut world, key, message, _, _, _) = world_with_valid_sccp_outbound_history();
    world.sccp_outbound_pending_usage = Cell::default();
    world.sccp_outbound_pending_messages = Storage::default();
    world.sccp_outbound_message_locator = Storage::default();
    world.sccp_outbound_message_index = Storage::default();
    world.sccp_outbound_proofs = Storage::default();
    insert_complete_sccp_outbound_record(&mut world, key, message.clone());
    (world, key, message)
}

#[test]
fn sccp_pending_usage_snapshot_is_exact_and_actual_config_is_fail_closed() {
    let (world, _, message) = world_with_valid_pending_sccp_outbound();
    decode_state_snapshot_value_with_kura(
        sccp_state_snapshot_value(world, SCCP_SNAPSHOT_CHAIN_ID),
        exact_sccp_finality_kura(),
    )
    .expect("exact pending usage and immutable archive descriptor hydrate");

    let payload_bytes = u64::try_from(message.payload_bytes.len()).expect("small payload");
    for hostile in [
        SccpOutboundPendingUsageV1 {
            message_count: 0,
            payload_bytes,
        },
        SccpOutboundPendingUsageV1 {
            message_count: 2,
            payload_bytes,
        },
        SccpOutboundPendingUsageV1 {
            message_count: 1,
            payload_bytes: payload_bytes + 1,
        },
        SccpOutboundPendingUsageV1 {
            message_count: u64::MAX,
            payload_bytes: u64::MAX,
        },
    ] {
        let (mut world, _, _) = world_with_valid_pending_sccp_outbound();
        world.sccp_outbound_pending_usage = Cell::new(hostile);
        let error = match decode_sccp_world_snapshot(world) {
            Ok(_) => panic!("tampered pending usage must fail snapshot hydration"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("sccp_outbound_pending_usage"),
            "unexpected pending-usage error: {error}"
        );
    }

    let (world, _, _) = world_with_valid_pending_sccp_outbound();
    let mut state = decode_state_snapshot_value_with_kura(
        sccp_state_snapshot_value(world, SCCP_SNAPSHOT_CHAIN_ID),
        exact_sccp_finality_kura(),
    )
    .expect("configuration-independent SCCP snapshot hydration succeeds");

    // Snapshot hydration must not consult the placeholder/default runtime
    // configuration: the actual node configuration is installed only after
    // decoding. A raised actual cap must therefore be able to accept state
    // that would exceed a placeholder cap.
    state.zk.sccp.max_pending_outbound_messages = NonZeroU64::new(1).expect("one is nonzero");
    state.zk.sccp.max_pending_outbound_payload_bytes =
        NonZeroU64::new(payload_bytes - 1).expect("fixture payload exceeds one byte");
    validate_sccp_state_local_profile(&state)
        .expect("hydration validation is independent of runtime SCCP caps");

    let mut raised = state.zk_snapshot();
    raised.sccp.max_pending_outbound_messages = NonZeroU64::new(2).expect("two is nonzero");
    raised.sccp.max_pending_outbound_payload_bytes =
        NonZeroU64::new(payload_bytes + 1).expect("raised fixture cap is nonzero");
    state
        .set_zk(raised.clone())
        .expect("actual raised pending caps accept hydrated state");
    assert_eq!(state.zk_snapshot().sccp, raised.sccp);

    let mut lowered = raised.clone();
    lowered.sccp.max_pending_outbound_payload_bytes =
        NonZeroU64::new(payload_bytes - 1).expect("fixture payload exceeds one byte");
    let error = state
        .set_zk(lowered)
        .expect_err("actual cap below hydrated usage must fail closed");
    assert_eq!(
        error,
        ZkConfigInstallError::SccpPendingUsageLimitExceeded {
            usage: SccpOutboundPendingUsageV1 {
                message_count: 1,
                payload_bytes,
            },
            max_messages: NonZeroU64::new(2).expect("two is nonzero"),
            max_payload_bytes: NonZeroU64::new(payload_bytes - 1)
                .expect("fixture payload exceeds one byte"),
        }
    );
    assert_eq!(
        state.zk_snapshot().sccp,
        raised.sccp,
        "rejected config must not partially mutate state"
    );
}

#[test]
fn set_zk_rejects_structurally_corrupt_pending_usage_without_mutation() {
    let corrupt_usage = SccpOutboundPendingUsageV1 {
        message_count: 0,
        payload_bytes: 1,
    };
    let mut world = World::default();
    world.sccp_outbound_pending_usage = Cell::new(corrupt_usage);
    let mut state = State::new_with_chain(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        ChainId::from(SCCP_SNAPSHOT_CHAIN_ID),
    );
    let installed = state.zk_snapshot();
    let mut candidate = installed.clone();
    candidate.sccp.max_pending_outbound_messages = NonZeroU64::new(1).expect("one is nonzero");

    assert_eq!(
        state
            .set_zk(candidate)
            .expect_err("structurally corrupt pending usage must fail closed"),
        ZkConfigInstallError::InvalidSccpPendingUsage {
            usage: corrupt_usage,
        }
    );
    assert_eq!(state.zk_snapshot().sccp, installed.sccp);
}

#[test]
fn set_zk_rejects_structurally_valid_usage_drift_without_global_or_state_mutation() {
    let _gas_guard = crate::gas::lock_confidential_gas_for_tests();
    let (_, _, message) = world_with_valid_pending_sccp_outbound();
    let expected = SccpOutboundPendingUsageV1::default()
        .checked_add_payload(message.payload_bytes.len())
        .expect("fixture pending usage is representable");
    let hostile = [
        (
            "undercount",
            SccpOutboundPendingUsageV1 {
                message_count: expected.message_count,
                payload_bytes: expected.payload_bytes - 1,
            },
        ),
        (
            "overcount",
            SccpOutboundPendingUsageV1 {
                message_count: expected.message_count + 1,
                payload_bytes: expected.payload_bytes + 1,
            },
        ),
    ];

    for (label, usage) in hostile {
        assert!(
            usage.is_structurally_valid(),
            "{label} fixture is structural"
        );
        let (mut world, _, _) = world_with_valid_pending_sccp_outbound();
        world.sccp_outbound_pending_usage = Cell::new(usage);
        let mut state = State::new_with_chain(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            ChainId::from(SCCP_SNAPSHOT_CHAIN_ID),
        );
        let installed = state.zk_snapshot();
        let gas_before = crate::gas::confidential_gas_schedule_for_tests();
        let mut candidate = installed.clone();
        candidate.gas.proof_base = gas_before.base_verify ^ 1;

        assert_eq!(
            state
                .set_zk(candidate)
                .expect_err("usage drift must fail before any configuration mutation"),
            ZkConfigInstallError::SccpPendingUsageMismatch { usage, expected },
            "unexpected {label} error"
        );
        let after = state.zk_snapshot();
        assert_eq!(after.sccp, installed.sccp, "{label} changed SCCP config");
        assert_eq!(
            after.gas.proof_base, installed.gas.proof_base,
            "{label} changed state gas config"
        );
        assert_eq!(
            crate::gas::confidential_gas_schedule_for_tests(),
            gas_before,
            "{label} changed the process-wide gas schedule"
        );
    }
}

#[test]
fn isolated_zk_prevalidation_install_preserves_process_gas_schedule() {
    let _gas_guard = crate::gas::lock_confidential_gas_for_tests();
    let mut state = State::new_with_chain(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        ChainId::from(SCCP_SNAPSHOT_CHAIN_ID),
    );
    let gas_before = crate::gas::confidential_gas_schedule_for_tests();
    let mut candidate = state.zk_snapshot();
    candidate.gas.proof_base = gas_before.base_verify ^ 1;

    state
        .install_zk_for_isolated_prevalidation(candidate.clone())
        .expect("isolated ZK install accepts valid empty SCCP state");

    assert_eq!(
        state.zk_snapshot().gas.proof_base,
        candidate.gas.proof_base,
        "isolated State must carry the candidate configuration for canonical replay"
    );
    assert_eq!(
        crate::gas::confidential_gas_schedule_for_tests(),
        gas_before,
        "snapshot prevalidation must not mutate the running process gas schedule"
    );
}

#[test]
fn pending_usage_accumulator_rejects_zero_length_and_counter_overflow() {
    assert_eq!(
        checked_accumulate_sccp_pending_usage(SccpOutboundPendingUsageV1::default(), 0),
        Err(ZkConfigInstallError::InvalidSccpPendingPayloadLength)
    );
    assert_eq!(
        checked_accumulate_sccp_pending_usage(
            SccpOutboundPendingUsageV1 {
                message_count: u64::MAX,
                payload_bytes: u64::MAX,
            },
            1,
        ),
        Err(ZkConfigInstallError::SccpPendingUsageOverflow)
    );
}

#[test]
fn sccp_snapshot_rejects_first_middle_and_last_whole_archive_height_omission() {
    for removed_position in 0..3 {
        let (snapshot, kura, removed_height) =
            snapshot_with_whole_sccp_height_removed(removed_position);
        let error = match decode_state_snapshot_value_with_kura(snapshot, kura) {
            Ok(_) => panic!("whole retained SCCP archive height omission must fail closed"),
            Err(error) => error,
        };
        let message = error.to_string();
        assert!(
            message.contains(&format!("height {removed_height}"))
                && message.contains("committed WSV retains 0"),
            "unexpected whole-height omission error at position {removed_position}: {message}"
        );
    }
}

#[test]
fn sccp_snapshot_allows_rootless_committed_height_and_nonempty_kura_suffix() {
    let kura = authenticated_sccp_archive_kura();
    let rootless = rootless_retained_block(None);
    kura.persist_block_with_retained_archive_for_tests(&rootless)
        .expect("persist rootless committed block");
    let (suffix, _, _) = retained_sccp_archive_block(Some(rootless.as_ref()), 404);
    kura.persist_block_with_retained_archive_for_tests(&suffix)
        .expect("persist nonempty retained Kura suffix");

    let state = State::new_with_chain(
        World::default(),
        Arc::clone(&kura),
        LiveQueryStore::start_test(),
        ChainId::from("rootless-with-kura-suffix"),
    );
    seed_sccp_snapshot_height_one(&state, rootless.hash());
    let snapshot = norito::json::to_value(&state).expect("serialize rootless/suffix SCCP snapshot");

    let restored = decode_state_snapshot_value_with_kura(snapshot, kura)
        .expect("rootless committed height and Kura-ahead suffix are both admissible");
    assert_eq!(restored.committed_height(), 1);
}

#[test]
fn sccp_snapshot_rejects_fabricated_wsv_message_at_rootless_height() {
    let kura = Kura::blank_kura_for_testing();
    let rootless = rootless_retained_block(None);
    kura.persist_block_with_retained_archive_for_tests(&rootless)
        .expect("persist rootless committed block");
    let (world, _, _) = world_with_valid_pending_sccp_outbound();
    let state = State::new_with_chain(
        world,
        Arc::clone(&kura),
        LiveQueryStore::start_test(),
        ChainId::from(SCCP_SNAPSHOT_CHAIN_ID),
    );
    seed_sccp_snapshot_height_one(&state, rootless.hash());
    let snapshot =
        norito::json::to_value(&state).expect("serialize fabricated rootless-height SCCP snapshot");

    let error = match decode_state_snapshot_value_with_kura(snapshot, kura) {
        Ok(_) => panic!("rootless Kura height cannot back a fabricated WSV message"),
        Err(error) => error,
    };
    let message = error.to_string();
    assert!(
        message.contains("committed WSV retains 1 SCCP messages at height 1")
            && message.contains("Kura has no nonempty immutable archive"),
        "unexpected rootless-height fabrication error: {message}"
    );
}

#[test]
fn sccp_pending_snapshot_rejects_coordinated_record_and_index_substitution() {
    let (mut world, original_key, original_record) = world_with_valid_pending_sccp_outbound();
    let alternate = iroha_sccp::sccp_exact_outbound_test_fixture_for_nonce_v1(8);
    let alternate_key = SccpOutboundMessageKeyV1::new(
        alternate.bundle.commitment.context.lane,
        alternate.bundle.commitment.message_id,
    )
    .expect("alternate fixture forms an exact outbound key");
    let alternate_record = SccpOutboundPendingMessageRecordV1 {
        destination_binding_hash: alternate.bundle.commitment.context.destination_binding_hash,
        route_configuration_hash: alternate.bundle.commitment.context.route_configuration_hash,
        payload_hash: alternate.bundle.commitment.payload_hash,
        payload_bytes: iroha_sccp::canonical_sccp_payload_bytes(&alternate.bundle.payload)
            .expect("alternate payload encodes canonically"),
        recorded_at_height: original_record.recorded_at_height,
        commitment_index: original_record.commitment_index,
    };
    assert_ne!(alternate_key, original_key);
    assert_ne!(alternate_record.payload_hash, original_record.payload_hash);
    assert_eq!(alternate_key.lane, original_key.lane);
    assert_eq!(
        alternate_record.destination_binding_hash,
        original_record.destination_binding_hash
    );
    assert_eq!(
        alternate_record.route_configuration_hash,
        original_record.route_configuration_hash
    );
    crate::bridge::validate_sccp_outbound_message_record_v1(&alternate_key, &alternate_record)
        .expect("coordinated alternate record remains structurally canonical");

    world.sccp_outbound_pending_usage = Cell::default();
    world.sccp_outbound_pending_messages = Storage::default();
    world.sccp_outbound_message_locator = Storage::default();
    world.sccp_outbound_message_index = Storage::default();
    world.sccp_outbound_proofs = Storage::default();
    insert_complete_sccp_outbound_record(&mut world, alternate_key, alternate_record.clone());
    let alternate_index = SccpOutboundMessageIndexKeyV1::new(alternate_key, &alternate_record)
        .expect("coordinated alternate index remains dense and self-consistent");
    assert_eq!(alternate_index.commitment_index, 0);
    assert_eq!(world.sccp_outbound_message_index.view().len(), 1);

    let error = match decode_state_snapshot_value_with_kura(
        sccp_state_snapshot_value(world, SCCP_SNAPSHOT_CHAIN_ID),
        exact_sccp_finality_kura(),
    ) {
        Ok(_) => panic!(
            "a structurally dense coordinated pending/index substitution must fail Kura binding"
        ),
        Err(error) => error,
    };
    assert!(
        error
            .to_string()
            .contains("differs from its immutable Kura archive entry"),
        "unexpected coordinated pending/index substitution error: {error}"
    );
}

#[test]
fn sccp_local_profile_rejects_standalone_pending_usage_without_payload_state() {
    let mut world = World::default();
    world.sccp_outbound_pending_usage = Cell::new(SccpOutboundPendingUsageV1 {
        message_count: 1,
        payload_bytes: 1,
    });
    let state = State::new_with_chain(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        ChainId::from(SCCP_SNAPSHOT_CHAIN_ID),
    );

    let error = validate_sccp_state_local_profile(&state)
        .expect_err("standalone usage counters must not bypass profile validation");
    assert!(
        error.contains("differs from payload-bearing state"),
        "unexpected standalone usage error: {error}"
    );
}

#[test]
fn sccp_local_profile_rejects_orphan_outbound_locator_without_records() {
    let (key, _, _) = sample_sccp_outbound();
    let mut world = World::default();
    world
        .sccp_outbound_message_locator
        .insert(key.message_id, key);
    let state = State::new_with_chain(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        ChainId::from(SCCP_SNAPSHOT_CHAIN_ID),
    );

    let error = validate_sccp_state_local_profile(&state)
        .expect_err("orphan SCCP locator must not bypass the empty-state fast path");
    assert!(
        error.contains("global locator cardinality 1")
            && error.contains("pending/terminal union cardinality 0"),
        "unexpected orphan-locator error: {error}"
    );
}

#[test]
fn sccp_local_profile_rejects_orphan_outbound_index_without_records() {
    let (_, _, index) = sample_sccp_outbound();
    let mut world = World::default();
    world.sccp_outbound_message_index.insert(index, ());
    let state = State::new_with_chain(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        ChainId::from(SCCP_SNAPSHOT_CHAIN_ID),
    );

    let error = validate_sccp_state_local_profile(&state)
        .expect_err("orphan SCCP ordered index must not bypass the empty-state fast path");
    assert!(
        error.contains("ordered index cardinality 1")
            && error.contains("pending/terminal union cardinality 0"),
        "unexpected orphan-index error: {error}"
    );
}

#[test]
fn sccp_local_profile_rejects_malformed_direct_terminal_record() {
    let (mut world, key, _message, mut proof, _, _) = world_with_valid_sccp_outbound_history();
    proof.accepted_at_height = 0;
    world.sccp_outbound_proofs.insert(key, proof);
    let state = direct_sccp_state_at_height_one(world, exact_sccp_finality_kura());

    let error = validate_sccp_state_local_profile(&state)
        .expect_err("direct State construction must not bypass terminal validation");
    assert!(
        error.contains("terminal SCCP replay record") && error.contains("malformed"),
        "unexpected malformed-terminal error: {error}"
    );
}

#[test]
fn sccp_local_profile_rejects_future_terminal_acceptance_height() {
    let (mut world, key, message, mut proof, _, _) = world_with_valid_sccp_outbound_history();
    proof.accepted_at_height = 2;
    assert!(proof.is_well_formed_for_key(&key));
    replace_complete_sccp_outbound_history(&mut world, key, message, proof);
    let state = direct_sccp_state_at_height_one(world, exact_sccp_finality_kura());

    let error = validate_sccp_state_local_profile(&state)
        .expect_err("future terminal acceptance height must fail closed");
    assert!(
        error.contains("accepted at future local height 2")
            && error.contains("committed WSV height 1"),
        "unexpected future-terminal error: {error}"
    );
}

#[test]
fn sccp_local_profile_rejects_malformed_direct_inbound_record() {
    let (mut world, key, mut record, _, _) = world_with_valid_sccp_inbound_history();
    record.admitted_at_height = 0;
    world.sccp_inbound_messages.insert(key, record);
    rebuild_sccp_inbound_anchor_high_water(&mut world);
    let state = direct_sccp_state_at_height_one(world, Kura::blank_kura_for_testing());

    let error = validate_sccp_state_local_profile(&state)
        .expect_err("direct State construction must not bypass inbound validation");
    assert!(
        error.contains("inbound SCCP replay record") && error.contains("malformed"),
        "unexpected malformed-inbound error: {error}"
    );
}

#[test]
fn sccp_local_profile_rejects_future_inbound_admission_height() {
    let (mut world, key, mut record, _, _) = world_with_valid_sccp_inbound_history();
    record.admitted_at_height = 2;
    assert!(record.is_well_formed_for_lane(key.lane));
    world.sccp_inbound_messages.insert(key, record);
    rebuild_sccp_inbound_anchor_high_water(&mut world);
    let state = direct_sccp_state_at_height_one(world, Kura::blank_kura_for_testing());

    let error = validate_sccp_state_local_profile(&state)
        .expect_err("future inbound admission height must fail closed");
    assert!(
        error.contains("admitted at future local height 2")
            && error.contains("committed WSV height 1"),
        "unexpected future-inbound error: {error}"
    );
}

#[test]
fn sccp_outbound_proof_snapshot_rejects_duplicate_map_field() {
    let (world, _, _, _, _, _) = world_with_valid_sccp_outbound_history();
    let state = State::new_with_chain(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        ChainId::from(SCCP_SNAPSHOT_CHAIN_ID),
    );
    let canonical = norito::json::to_string(&state).expect("serialize canonical state");
    let duplicate_value = norito::json::to_string(&state.world.sccp_outbound_proofs)
        .expect("serialize duplicate outbound proof map");
    let world_prefix = "\"world\":{";
    let insertion = canonical
        .find(world_prefix)
        .map(|offset| offset + world_prefix.len())
        .expect("canonical state contains a world object");
    let duplicated = format!(
        "{}\"sccp_outbound_proofs\":{duplicate_value},{}",
        &canonical[..insertion],
        &canonical[insertion..]
    );
    let error = match norito::json::from_str::<norito::json::Value>(&duplicated) {
        Ok(_) => panic!("duplicate outbound proof snapshot field must fail closed"),
        Err(error) => error,
    };
    assert!(
        error.to_string().contains("duplicate")
            && error.to_string().contains("sccp_outbound_proofs"),
        "unexpected duplicate-field error: {error}"
    );
}

#[test]
fn sccp_inbound_replay_snapshot_rejects_invalid_evidence_and_backend_family() {
    let (key, record) = sample_sccp_inbound();
    for invalid in [
        SccpInboundMessageRecordV1 {
            payload_hash: [0; 32],
            ..record
        },
        SccpInboundMessageRecordV1 {
            route_configuration_hash: [0; 32],
            ..record
        },
        SccpInboundMessageRecordV1 {
            source_identity_hash: [0; 32],
            ..record
        },
        SccpInboundMessageRecordV1 {
            trust_anchor: SccpNativeTrustAnchorV1 {
                anchor_hash: [0; 32],
                ..record.trust_anchor
            },
            ..record
        },
        SccpInboundMessageRecordV1 {
            trust_anchor: SccpNativeTrustAnchorV1 {
                checkpoint_height: 0,
                ..record.trust_anchor
            },
            ..record
        },
        SccpInboundMessageRecordV1 {
            route_configuration_hash: record.payload_hash,
            ..record
        },
        SccpInboundMessageRecordV1 {
            route_configuration_hash: record.source_identity_hash,
            ..record
        },
        SccpInboundMessageRecordV1 {
            anchor_interval_height: 0,
            ..record
        },
        SccpInboundMessageRecordV1 {
            anchor_interval_height: record.trust_anchor.checkpoint_height - 1,
            ..record
        },
        SccpInboundMessageRecordV1 {
            source_finality_height: 0,
            ..record
        },
        SccpInboundMessageRecordV1 {
            source_finality_hash: [0; 32],
            ..record
        },
        SccpInboundMessageRecordV1 {
            source_proof_commitment: [0; 32],
            ..record
        },
        SccpInboundMessageRecordV1 {
            admitted_at_height: 0,
            ..record
        },
        SccpInboundMessageRecordV1 {
            trust_anchor: SccpNativeTrustAnchorV1 {
                backend: BridgeNativeProofBackendV1::EthereumBeacon,
                ..record.trust_anchor
            },
            ..record
        },
    ] {
        let mut world = World::default();
        world.sccp_inbound_messages.insert(key, invalid);
        let error = match decode_sccp_world_snapshot(world) {
            Ok(_) => panic!("invalid SCCP inbound evidence must not hydrate"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("sccp_inbound_messages"),
            "unexpected snapshot error: {error}"
        );
    }
}

#[test]
fn sccp_replay_snapshot_rejects_forged_outbound_entries() {
    use iroha_data_model::bridge::{SccpLaneIdV1, SccpNetworkV1};

    let (valid_key, valid_record, _) = sample_sccp_outbound();
    let mut malformed_payload = valid_record.clone();
    malformed_payload.payload_bytes[0] ^= 0x7f;
    let mut noncanonical_payload = valid_record.clone();
    noncanonical_payload.payload_bytes.push(0);
    let mut oversized_payload = valid_record.clone();
    oversized_payload.payload_bytes =
        vec![0xA5; iroha_data_model::bridge::SCCP_OUTBOUND_MESSAGE_MAX_PAYLOAD_BYTES_V1 + 1];
    for (key, record) in [
        (
            SccpOutboundMessageKeyV1 {
                lane: SccpLaneIdV1 {
                    source: SccpNetworkV1::EthereumSepolia,
                    target: SccpNetworkV1::SoraTaira,
                },
                ..valid_key
            },
            valid_record.clone(),
        ),
        (
            SccpOutboundMessageKeyV1 {
                lane: SccpLaneIdV1 {
                    source: SccpNetworkV1::SoraTaira,
                    target: SccpNetworkV1::SoraTaira,
                },
                ..valid_key
            },
            valid_record.clone(),
        ),
        (
            SccpOutboundMessageKeyV1 {
                lane: SccpLaneIdV1 {
                    source: SccpNetworkV1::EthereumSepolia,
                    target: SccpNetworkV1::BscTestnet,
                },
                ..valid_key
            },
            valid_record.clone(),
        ),
        (
            SccpOutboundMessageKeyV1 {
                message_id: [0; 32],
                ..valid_key
            },
            valid_record.clone(),
        ),
        (
            valid_key,
            SccpOutboundPendingMessageRecordV1 {
                destination_binding_hash: [0; 32],
                ..valid_record.clone()
            },
        ),
        (
            valid_key,
            SccpOutboundPendingMessageRecordV1 {
                route_configuration_hash: [0; 32],
                ..valid_record.clone()
            },
        ),
        (
            valid_key,
            SccpOutboundPendingMessageRecordV1 {
                payload_hash: [0; 32],
                ..valid_record.clone()
            },
        ),
        (
            valid_key,
            SccpOutboundPendingMessageRecordV1 {
                recorded_at_height: 0,
                ..valid_record.clone()
            },
        ),
        (
            valid_key,
            SccpOutboundPendingMessageRecordV1 {
                payload_hash: valid_record.destination_binding_hash,
                ..valid_record.clone()
            },
        ),
        (
            valid_key,
            SccpOutboundPendingMessageRecordV1 {
                route_configuration_hash: valid_record.destination_binding_hash,
                ..valid_record.clone()
            },
        ),
        (
            valid_key,
            SccpOutboundPendingMessageRecordV1 {
                route_configuration_hash: valid_record.payload_hash,
                ..valid_record.clone()
            },
        ),
        (
            SccpOutboundMessageKeyV1 {
                message_id: valid_record.destination_binding_hash,
                ..valid_key
            },
            valid_record.clone(),
        ),
        (
            SccpOutboundMessageKeyV1 {
                message_id: valid_record.route_configuration_hash,
                ..valid_key
            },
            valid_record.clone(),
        ),
        (
            SccpOutboundMessageKeyV1 {
                message_id: valid_record.payload_hash,
                ..valid_key
            },
            valid_record.clone(),
        ),
        (valid_key, malformed_payload),
        (valid_key, noncanonical_payload),
        (valid_key, oversized_payload),
        (
            valid_key,
            SccpOutboundPendingMessageRecordV1 {
                payload_bytes: Vec::new(),
                ..valid_record.clone()
            },
        ),
        (
            valid_key,
            SccpOutboundPendingMessageRecordV1 {
                payload_hash: [0xA3; 32],
                ..valid_record.clone()
            },
        ),
        (
            SccpOutboundMessageKeyV1 {
                message_id: [0xA1; 32],
                ..valid_key
            },
            valid_record.clone(),
        ),
    ] {
        let mut world = World::default();
        world.sccp_outbound_pending_messages.insert(key, record);
        let error = match decode_sccp_world_snapshot(world) {
            Ok(_) => panic!("forged outbound replay entry must not hydrate"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("sccp_outbound_pending_messages"),
            "unexpected forged-outbound error: {error}"
        );
    }
}

#[test]
fn sccp_replay_snapshot_rejects_malformed_inbound_keys() {
    use iroha_data_model::bridge::sccp::{SccpLaneIdV1, SccpNetworkV1};

    let (valid_key, record) = sample_sccp_inbound();
    for key in [
        SccpInboundMessageKeyV1 {
            lane: SccpLaneIdV1 {
                source: SccpNetworkV1::SoraTaira,
                target: SccpNetworkV1::BscMainnet,
            },
            ..valid_key
        },
        SccpInboundMessageKeyV1 {
            lane: SccpLaneIdV1 {
                source: SccpNetworkV1::BscTestnet,
                target: SccpNetworkV1::BscMainnet,
            },
            ..valid_key
        },
        SccpInboundMessageKeyV1 {
            message_id: [0; 32],
            ..valid_key
        },
    ] {
        let mut world = World::default();
        world.sccp_inbound_messages.insert(key, record);
        let error = match decode_sccp_world_snapshot(world) {
            Ok(_) => panic!("malformed inbound replay key must not hydrate"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("sccp_inbound_messages")
                || error.to_string().contains("SCCP inbound"),
            "unexpected malformed-inbound error: {error}"
        );
    }
}

#[test]
fn sccp_inbound_replay_index_separates_exact_lanes() {
    use iroha_data_model::bridge::sccp::{SccpLaneIdV1, SccpNetworkV1};

    let (first, record) = sample_sccp_inbound();
    let second = SccpInboundMessageKeyV1::new(
        SccpLaneIdV1 {
            source: SccpNetworkV1::BscMainnet,
            target: SccpNetworkV1::SoraTaira,
        },
        first.message_id,
    )
    .expect("second exact lane is valid");
    let mut world = World::default();
    world.sccp_inbound_messages.insert(first, record);
    world.sccp_inbound_messages.insert(
        second,
        SccpInboundMessageRecordV1 {
            source_finality_height: record.source_finality_height + 1,
            ..record
        },
    );

    let messages = world.sccp_inbound_messages.view();
    assert_eq!(messages.len(), 2);
    assert_ne!(
        messages
            .get(&first)
            .expect("first lane record")
            .source_finality_height,
        messages
            .get(&second)
            .expect("second lane record")
            .source_finality_height
    );
}

fn hydrate_sccp_profile_test_state(
    world: World,
    chain_id: &str,
) -> Result<State, norito::json::Error> {
    let has_outbound = world
        .sccp_outbound_pending_messages
        .view()
        .iter()
        .next()
        .is_some()
        || world.sccp_outbound_proofs.view().iter().next().is_some();
    let encoded = sccp_state_snapshot_value(world, chain_id);
    let kura = if has_outbound {
        exact_sccp_finality_kura()
    } else {
        Kura::blank_kura_for_testing()
    };
    decode_state_snapshot_value_with_kura(encoded, kura)
}

#[test]
fn hydrated_sccp_inbound_history_is_bound_to_retained_governance() {
    let chain_id = iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1;
    let (valid_world, _, valid_record, _, _) = world_with_valid_sccp_inbound_history();
    hydrate_sccp_profile_test_state(valid_world, chain_id)
        .expect("exact retained inbound governance must hydrate");

    let assert_rejected = |world: World, label: &str, expected: &str| {
        let error = match hydrate_sccp_profile_test_state(world, chain_id) {
            Ok(_) => panic!("{label}: hostile governed inbound history must fail hydration"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains(expected),
            "{label}: unexpected hydration error: {error}"
        );
    };

    let (mut world, key, mut record, _, _) = world_with_valid_sccp_inbound_history();
    record.trust_anchor.checkpoint_height += 1;
    record.anchor_interval_height = record.trust_anchor.checkpoint_height;
    assert!(record.is_well_formed_for_lane(key.lane));
    world.sccp_inbound_messages.insert(key, record);
    rebuild_sccp_inbound_anchor_high_water(&mut world);
    assert_rejected(
        world,
        "forged anchor material",
        "forges retained trust-anchor",
    );

    let (mut world, key, mut record, _, successor) = world_with_valid_sccp_inbound_history();
    record.anchor_interval_height = successor.checkpoint_height + 1;
    assert!(record.is_well_formed_for_lane(key.lane));
    world.sccp_inbound_messages.insert(key, record);
    rebuild_sccp_inbound_anchor_high_water(&mut world);
    assert_rejected(
        world,
        "coordinate above successor",
        "outside its retained trust-anchor interval",
    );

    let (mut world, key, mut record, _, _) = world_with_valid_sccp_inbound_history();
    record.trust_anchor.anchor_hash = [0x99; 32];
    assert!(record.is_well_formed_for_lane(key.lane));
    world.sccp_inbound_messages.insert(key, record);
    rebuild_sccp_inbound_anchor_high_water(&mut world);
    assert_rejected(world, "unknown anchor", "unknown retained trust anchor");

    let (mut world, key, mut record, _, _) = world_with_valid_sccp_inbound_history();
    let other_route = iroha_sccp::sccp_exact_evm_governed_route_test_fixture_v1(
        iroha_data_model::bridge::SccpNetworkV1::EthereumSepolia,
        SccpRouteActivationV1::Staged,
    );
    record.route_configuration_hash = other_route
        .route_configuration_hash()
        .expect("other-lane route configuration");
    record.source_identity_hash =
        iroha_data_model::bridge::sccp_source_identity_hash_v1(&other_route.source_identity)
            .expect("other-lane source identity");
    assert!(record.is_well_formed_for_lane(key.lane));
    let mut registry = world.sccp_registry.view().get().clone();
    registry.lanes.push(SccpGovernedLaneV1 {
        lane_id: other_route.lane_id,
        native_trust_anchors: Vec::new(),
        current_native_trust_anchor_hash: None,
        routes: vec![other_route],
    });
    registry.lanes.sort_by_key(|lane| lane.lane_id);
    registry
        .validate()
        .expect("cross-lane configuration fixture registry");
    world.sccp_registry = Cell::new(registry);
    world.sccp_inbound_messages.insert(key, record);
    rebuild_sccp_inbound_anchor_high_water(&mut world);
    assert_rejected(
        world,
        "configuration on another lane",
        "belongs to another exact lane",
    );

    let (mut world, key, mut record, _, _) = world_with_valid_sccp_inbound_history();
    record.source_identity_hash = [0xA9; 32];
    assert!(record.is_well_formed_for_lane(key.lane));
    world.sccp_inbound_messages.insert(key, record);
    rebuild_sccp_inbound_anchor_high_water(&mut world);
    assert_rejected(world, "wrong source identity", "source identity differs");

    assert_ne!(
        valid_record.anchor_interval_height, valid_record.source_finality_height,
        "snapshot fixture must exercise distinct consensus-progress and event-height roles"
    );
}

#[test]
fn hydrated_sccp_inbound_anchor_high_water_must_equal_recomputed_maxima() {
    let chain_id = iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1;
    let assert_rejected = |world: World, label: &str, expected: &str| {
        let error = match hydrate_sccp_profile_test_state(world, chain_id) {
            Ok(_) => panic!("{label}: hostile inbound high-water index must fail hydration"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains(expected),
            "{label}: unexpected hydration error: {error}"
        );
    };

    let (mut missing, _, _, _, _) = world_with_valid_sccp_inbound_history();
    missing.sccp_inbound_anchor_high_water = Storage::default();
    assert_rejected(missing, "missing entry", "missing an admitted anchor entry");

    let (mut stale, key, record, _, _) = world_with_valid_sccp_inbound_history();
    let high_water_key =
        SccpInboundAnchorHighWaterKeyV1::new(key.lane, record.trust_anchor.anchor_hash)
            .expect("valid high-water key");
    stale
        .sccp_inbound_anchor_high_water
        .insert(high_water_key, record.anchor_interval_height + 1);
    assert_rejected(
        stale,
        "stale maximum",
        "does not equal recomputed admitted maximum",
    );

    let (mut extra, key, _, _, _) = world_with_valid_sccp_inbound_history();
    let extra_key = SccpInboundAnchorHighWaterKeyV1::new(key.lane, [0xA7; 32])
        .expect("well-formed forged high-water key");
    extra.sccp_inbound_anchor_high_water.insert(extra_key, 1);
    assert_rejected(extra, "unbacked entry", "extra unbacked entry");

    let (mut malformed, key, _, _, _) = world_with_valid_sccp_inbound_history();
    malformed.sccp_inbound_anchor_high_water.insert(
        SccpInboundAnchorHighWaterKeyV1 {
            lane: key.lane,
            anchor_hash: [0; 32],
        },
        1,
    );
    assert_rejected(malformed, "forged malformed key", "nonzero anchor hash");
}

#[test]
fn hydrated_sccp_outbound_history_is_bound_to_one_retained_route_and_lane() {
    let chain_id = iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1;
    let (valid, _, _, _, _, _) = world_with_valid_sccp_outbound_history();
    hydrate_sccp_profile_test_state(valid, chain_id)
        .expect("exact retained outbound governance must hydrate");

    let assert_rejected = |world: World, label: &str, expected: &str| {
        let error = match hydrate_sccp_profile_test_state(world, chain_id) {
            Ok(_) => panic!("{label}: hostile governed outbound history must fail hydration"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains(expected),
            "{label}: unexpected hydration error: {error}"
        );
    };

    let (mut world, key, mut message, mut proof, _, _) = world_with_valid_sccp_outbound_history();
    let mut payload = iroha_sccp::decode_canonical_sccp_payload_bytes(&message.payload_bytes)
        .expect("exact outbound snapshot payload decodes");
    let iroha_sccp::SccpPayloadV1::Transfer(transfer) = &mut payload;
    transfer.route_id[0] ^= 0x20;
    message.payload_bytes = iroha_sccp::canonical_sccp_payload_bytes(&payload)
        .expect("wrong-route snapshot payload remains canonically encodable");
    message.payload_hash = iroha_sccp::payload_hash(&message.payload_bytes);
    let wrong_route_key = SccpOutboundMessageKeyV1::new(
        key.lane,
        iroha_sccp::sccp_message_id(key.lane, &payload)
            .expect("wrong-route snapshot payload remains structurally lane-bound"),
    )
    .expect("wrong-route snapshot payload forms a structural replay key");
    proof.payload_hash = message.payload_hash;
    assert!(message.is_well_formed_for_key(&wrong_route_key));
    assert!(proof.is_well_formed_for_key(&wrong_route_key));
    assert!(
        crate::bridge::validate_sccp_outbound_message_record_v1(&wrong_route_key, &message,)
            .is_some(),
        "generic canonical projection must leave governed route matching to state hydration"
    );
    replace_complete_sccp_outbound_history(&mut world, wrong_route_key, message, proof);
    assert_rejected(
        world,
        "payload route drift",
        "differs from its immutable Kura archive entry",
    );

    let (mut world, key, mut message, mut proof, _, _) = world_with_valid_sccp_outbound_history();
    let mut payload = iroha_sccp::decode_canonical_sccp_payload_bytes(&message.payload_bytes)
        .expect("exact outbound snapshot payload decodes");
    let iroha_sccp::SccpPayloadV1::Transfer(transfer) = &mut payload;
    transfer.sender = b"alice".to_vec();
    message.payload_bytes = iroha_sccp::canonical_sccp_payload_bytes(&payload)
        .expect("non-address sender remains canonically encodable");
    message.payload_hash = iroha_sccp::payload_hash(&message.payload_bytes);
    let wrong_sender_key = SccpOutboundMessageKeyV1::new(
        key.lane,
        iroha_sccp::sccp_message_id(key.lane, &payload)
            .expect("non-address sender remains structurally lane-bound"),
    )
    .expect("non-address sender forms a structural replay key");
    proof.payload_hash = message.payload_hash;
    assert!(message.is_well_formed_for_key(&wrong_sender_key));
    assert!(proof.is_well_formed_for_key(&wrong_sender_key));
    replace_complete_sccp_outbound_history(&mut world, wrong_sender_key, message, proof);
    assert_rejected(
        world,
        "non-address sender",
        "differs from its immutable Kura archive entry",
    );

    let (mut world, key, mut message, mut proof, _, _) = world_with_valid_sccp_outbound_history();
    message.destination_binding_hash = [0xA1; 32];
    proof.destination_binding_hash = message.destination_binding_hash;
    assert!(message.is_well_formed_for_key(&key));
    assert!(proof.is_well_formed_for_key(&key));
    replace_complete_sccp_outbound_history(&mut world, key, message, proof);
    assert_rejected(
        world,
        "unknown binding",
        "unknown retained destination binding",
    );

    let (mut world, key, mut message, mut proof, _, _) = world_with_valid_sccp_outbound_history();
    message.route_configuration_hash = [0xA2; 32];
    proof.route_configuration_hash = message.route_configuration_hash;
    assert!(message.is_well_formed_for_key(&key));
    assert!(proof.is_well_formed_for_key(&key));
    replace_complete_sccp_outbound_history(&mut world, key, message, proof);
    assert_rejected(
        world,
        "unknown configuration",
        "unknown retained route configuration",
    );

    let (mut world, key, mut message, mut proof, _, other_route) =
        world_with_valid_sccp_outbound_history();
    message.route_configuration_hash = other_route
        .route_configuration_hash()
        .expect("other retained route configuration");
    proof.route_configuration_hash = message.route_configuration_hash;
    assert!(message.is_well_formed_for_key(&key));
    assert!(proof.is_well_formed_for_key(&key));
    replace_complete_sccp_outbound_history(&mut world, key, message, proof);
    assert_rejected(
        world,
        "cross-route binding/configuration",
        "resolve to different retained routes",
    );

    let (mut world, key, message, proof, _, other_route) = world_with_valid_sccp_outbound_history();
    let other_lane_key = SccpOutboundMessageKeyV1::new(
        iroha_data_model::bridge::SccpLaneIdV1 {
            source: other_route.lane_id.target,
            target: other_route.lane_id.source,
        },
        key.message_id,
    )
    .expect("alternate exact outbound lane key");
    assert!(message.is_well_formed_for_key(&other_lane_key));
    assert!(proof.is_well_formed_for_key(&other_lane_key));
    replace_complete_sccp_outbound_history(&mut world, other_lane_key, message, proof);
    assert_rejected(world, "cross-lane route", "belongs to another exact lane");
}

#[test]
fn in_memory_sccp_outbound_proof_index_fails_closed_on_route_forgery() {
    let assert_rejected = |mut world: World,
                           key: SccpOutboundMessageKeyV1,
                           proof: SccpOutboundProofRecordV1,
                           label: &str,
                           expected: &str| {
        world.sccp_outbound_pending_messages = Storage::default();
        world.sccp_outbound_message_locator = Storage::default();
        world.sccp_outbound_message_index = Storage::default();
        world.sccp_outbound_proofs = Storage::default();
        world.sccp_outbound_proofs.insert(key, proof);
        let state = direct_sccp_state_at_height_one(world, Kura::blank_kura_for_testing());
        let error = validate_sccp_state_local_profile(&state)
            .expect_err("forged in-memory outbound proof index must fail closed");
        assert!(
            error.contains(expected),
            "{label}: unexpected error: {error}"
        );
    };

    let (world, key, _, mut proof, _, _) = world_with_valid_sccp_outbound_history();
    proof.destination_binding_hash = [0xB7; 32];
    assert!(proof.is_well_formed_for_key(&key));
    assert_rejected(
        world,
        key,
        proof,
        "unknown binding",
        "unknown retained destination binding",
    );

    let (world, key, _, mut proof, _, _) = world_with_valid_sccp_outbound_history();
    proof.route_configuration_hash = [0xB8; 32];
    assert!(proof.is_well_formed_for_key(&key));
    assert_rejected(
        world,
        key,
        proof,
        "unknown configuration",
        "unknown retained route configuration",
    );

    let (world, key, _, mut proof, _, other_route) = world_with_valid_sccp_outbound_history();
    proof.route_configuration_hash = other_route
        .route_configuration_hash()
        .expect("other retained route configuration");
    assert!(proof.is_well_formed_for_key(&key));
    assert_rejected(
        world,
        key,
        proof,
        "cross-route binding/configuration",
        "resolve to different retained routes",
    );

    let (world, key, _, proof, _, other_route) = world_with_valid_sccp_outbound_history();
    let other_lane_key = SccpOutboundMessageKeyV1::new(
        iroha_data_model::bridge::SccpLaneIdV1 {
            source: other_route.lane_id.target,
            target: other_route.lane_id.source,
        },
        key.message_id,
    )
    .expect("alternate exact outbound lane key");
    assert!(proof.is_well_formed_for_key(&other_lane_key));
    assert_rejected(
        world,
        other_lane_key,
        proof,
        "cross-lane route",
        "belongs to another exact lane",
    );
}

pub(super) fn insert_complete_sccp_outbound_record(
    world: &mut World,
    key: SccpOutboundMessageKeyV1,
    record: SccpOutboundPendingMessageRecordV1,
) {
    let index = SccpOutboundMessageIndexKeyV1::new(key, &record)
        .expect("valid outbound record must form an ordered index key");
    let usage = world
        .sccp_outbound_pending_usage
        .view()
        .get()
        .checked_add_payload(record.payload_bytes.len())
        .expect("test pending usage remains bounded");
    world.sccp_outbound_pending_messages.insert(key, record);
    world
        .sccp_outbound_message_locator
        .insert(key.message_id, key);
    world.sccp_outbound_message_index.insert(index, ());
    world.sccp_outbound_pending_usage = Cell::new(usage);
}

fn transition_sccp_outbound_record_in_transaction(
    transaction: &mut WorldTransaction<'_, '_>,
    key: SccpOutboundMessageKeyV1,
    pending: &SccpOutboundPendingMessageRecordV1,
    terminal: SccpOutboundProofRecordV1,
) {
    assert_eq!(pending.descriptor(), terminal.descriptor());
    let current_usage = *transaction.sccp_outbound_pending_usage.get();
    let next_usage = current_usage
        .checked_remove_payload(pending.payload_bytes.len())
        .expect("pending transition usage cannot underflow");
    assert_eq!(
        transaction.sccp_outbound_pending_messages.remove(key),
        Some(pending.clone())
    );
    *transaction.sccp_outbound_pending_usage.get_mut() = next_usage;
    transaction.sccp_outbound_proofs.insert(key, terminal);
}

#[test]
fn sccp_local_profile_accepts_only_the_exact_taira_chain_id() {
    use iroha_data_model::bridge::SccpNetworkV1;

    let taira = iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1
        .parse()
        .expect("canonical Taira chain id");
    assert_eq!(
        sccp_local_sora_network_for_chain_id(&taira),
        Some(SccpNetworkV1::SoraTaira)
    );

    for removed_or_alias in [
        "00000000-0000-0000-0000-000000000753",
        "sora-taira",
        "sora_nexus",
        "sora:nexus:global",
    ] {
        let chain_id = removed_or_alias.parse().expect("nonempty chain id");
        assert_eq!(
            sccp_local_sora_network_for_chain_id(&chain_id),
            None,
            "accepted retired or alias chain id {removed_or_alias:?}"
        );
    }
}
