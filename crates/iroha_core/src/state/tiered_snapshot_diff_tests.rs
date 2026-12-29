use super::*;
use iroha_data_model::bridge::{
    BridgeNativeProofBackendV1, SccpGovernedLaneV1, SccpGovernedRouteV1, SccpNativeTrustAnchorV1,
    SccpRegistryV1, SccpRouteActivationV1,
};

use crate::query::store::LiveQueryStore;

const SCCP_SNAPSHOT_CHAIN_ID: &str = iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1;

fn authenticated_sccp_archive_kura() -> Arc<Kura> {
    let catalog = LaneCatalog::default();
    let lane_config = iroha_config::parameters::actual::LaneConfig::from_catalog(&catalog);
    let config = iroha_config::parameters::actual::Kura {
        init_mode: iroha_config::kura::InitMode::Strict,
        // The temporary authenticated constructor replaces this path before opening Kura.
        store_dir: iroha_config::base::WithOrigin::inline(std::path::PathBuf::new()),
        max_disk_usage_bytes: iroha_config::parameters::defaults::kura::MAX_DISK_USAGE_BYTES,
        blocks_in_memory: iroha_config::parameters::defaults::kura::BLOCKS_IN_MEMORY,
        debug_output_new_blocks: false,
        merge_ledger_cache_capacity:
            iroha_config::parameters::defaults::kura::MERGE_LEDGER_CACHE_CAPACITY,
        fsync_mode: iroha_config::kura::FsyncMode::Batched,
        fsync_interval: iroha_config::parameters::defaults::kura::FSYNC_INTERVAL,
        block_sync_roster_retention:
            iroha_config::parameters::defaults::kura::BLOCK_SYNC_ROSTER_RETENTION,
        roster_sidecar_retention:
            iroha_config::parameters::defaults::kura::ROSTER_SIDECAR_RETENTION,
        replica_advert: iroha_config::parameters::defaults::kura::REPLICA_ADVERT_POLICY,
    };
    let kura = Kura::new_temporary_with_configured_lane_catalog(&config, &lane_config, &catalog)
        .expect("initialize authenticated SCCP archive Kura");
    let baseline = LaneLifecycleParameterV1::catalog_hash(&catalog);
    let incarnations =
        derive_static_lane_incarnations(&ChainId::from(SCCP_SNAPSHOT_CHAIN_ID), &catalog);
    let activation_heights = BTreeMap::from([(LaneId::SINGLE, 0)]);
    kura.establish_or_verify_configured_primary_geometry_anchor(
        lane_config.primary(),
        incarnations[&LaneId::SINGLE],
        baseline,
    )
    .expect("anchor authenticated SCCP primary geometry");
    kura.mark_lane_geometry_catalog_published(
        &lane_config,
        &incarnations,
        &activation_heights,
        Some(baseline),
    )
    .expect("publish authenticated SCCP lane geometry");
    kura
}

fn seed_sccp_snapshot_block_hashes(
    state: &State,
    hashes: impl IntoIterator<Item = HashOf<BlockHeader>>,
) {
    let mut committed_hashes = state.block_hashes.block();
    for block_hash in hashes {
        committed_hashes.push_for_tests(block_hash);
    }
    committed_hashes.commit_for_tests();
    let history = state
        .block_hashes
        .view()
        .iter()
        .copied()
        .enumerate()
        .map(|(index, block_hash)| {
            let block_height = u64::try_from(index)
                .expect("SCCP snapshot fixture height fits u64")
                .saturating_add(1);
            AutoscaleSampleRecord {
                block_height,
                block_hash,
                creation_time_ms: block_height,
                work_count: 0,
            }
        })
        .collect();
    *state.autoscale_sample_history.write() = history;
}

fn seed_sccp_snapshot_height_one(state: &State, block_hash: HashOf<BlockHeader>) {
    seed_sccp_snapshot_block_hashes(state, [block_hash]);
}

fn sccp_state_snapshot_value(world: World, chain_id: &str) -> norito::json::Value {
    let state = State::new_with_chain(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        chain_id.parse().expect("canonical SCCP snapshot chain id"),
    );
    let (fixture, _) = exact_sccp_finalized_block_fixture();
    let finality = iroha_sccp::decode_taira_bridge_finality_proof(&fixture.bundle.finality_proof)
        .expect("exact SCCP finality fixture decodes");
    seed_sccp_snapshot_height_one(&state, finality.finality_artifact.block_hash);
    norito::json::to_value(&state).expect("serialize authoritative state snapshot")
}

fn decode_state_snapshot_value(value: norito::json::Value) -> Result<State, norito::json::Error> {
    decode_state_snapshot_value_with_kura(value, Kura::blank_kura_for_testing())
}

fn decode_state_snapshot_value_with_kura(
    value: norito::json::Value,
    kura: Arc<Kura>,
) -> Result<State, norito::json::Error> {
    deserialize::KuraSeed {
        kura,
        query_handle: LiveQueryStore::start_test(),
        #[cfg(feature = "telemetry")]
        telemetry: crate::telemetry::StateTelemetry::default(),
    }
    .into_state_from_json(value)
}

fn direct_sccp_state_at_height_one(world: World, kura: Arc<Kura>) -> State {
    let state = State::new_with_chain(
        world,
        kura,
        LiveQueryStore::start_test(),
        ChainId::from(SCCP_SNAPSHOT_CHAIN_ID),
    );
    let (fixture, _) = exact_sccp_finalized_block_fixture();
    let finality = iroha_sccp::decode_taira_bridge_finality_proof(&fixture.bundle.finality_proof)
        .expect("exact SCCP finality fixture decodes");
    seed_sccp_snapshot_height_one(&state, finality.finality_artifact.block_hash);
    state
}

fn exact_sccp_finalized_block_fixture()
-> (iroha_sccp::SccpExactOutboundTestFixtureV1, Arc<SignedBlock>) {
    static EXACT: std::sync::LazyLock<(iroha_sccp::SccpExactOutboundTestFixtureV1, SignedBlock)> =
        std::sync::LazyLock::new(build_exact_sccp_finalized_block_fixture);
    let (fixture, block) = &*EXACT;
    (fixture.clone(), Arc::new(block.clone()))
}

fn build_exact_sccp_finalized_block_fixture()
-> (iroha_sccp::SccpExactOutboundTestFixtureV1, SignedBlock) {
    let fixture = iroha_sccp::sccp_exact_outbound_test_fixture_v1();
    let provisional_finality =
        iroha_sccp::decode_taira_bridge_finality_proof(&fixture.bundle.finality_proof)
            .expect("exact provisional SCCP finality fixture decodes");
    let payload = iroha_sccp::canonical_sccp_payload_bytes(&fixture.bundle.payload)
        .expect("exact SCCP payload encodes");
    let instruction = crate::bridge::test_record_sccp_message(payload);
    assert_eq!(
        instruction.context, fixture.bundle.commitment.context,
        "exact retained block instruction must preserve the bundle context"
    );
    let key_pair = KeyPair::try_from_seed(vec![0x71; 32], Algorithm::Ed25519)
        .expect("derive exact SCCP transaction fixture key");
    let authority = AccountId::new(key_pair.public_key().clone());
    let mut transaction = TransactionBuilder::new(
        ChainId::from(iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1),
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    transaction.set_creation_time(core::time::Duration::from_millis(1));
    let transaction = transaction
        .with_executable(iroha_data_model::transaction::Executable::IvmProved(
            iroha_data_model::transaction::IvmProved {
                bytecode: iroha_data_model::transaction::IvmBytecode::from_compiled(vec![
                    0x01, 0x02, 0x03,
                ]),
                overlay: vec![InstructionBox::from(instruction)].into(),
                events_commitment: Hash::new(b"events"),
                gas_policy_commitment: Hash::new(b"gas"),
            },
        ))
        .sign(key_pair.private_key());
    let entry_hash = transaction.hash_as_entrypoint();
    let block_signer = KeyPair::try_from_seed(vec![0x72; 32], Algorithm::Ed25519)
        .expect("derive exact SCCP block fixture key");
    let template_header = provisional_finality.block_header;
    let mut provisional_header = iroha_data_model::block::BlockHeader::new(
        template_header.height(),
        template_header.prev_block_hash(),
        None,
        None,
        u64::try_from(template_header.creation_time().as_millis())
            .expect("fixture creation time fits u64"),
        template_header.view_change_index(),
    );
    provisional_header.set_sccp_commitment_root(template_header.sccp_commitment_root());
    let signature = iroha_data_model::block::BlockSignature::new(
        0,
        iroha_crypto::SignatureOf::try_from_hash(
            block_signer.private_key(),
            provisional_header.hash(),
        )
        .expect("sign provisional retained SCCP header"),
    );
    let mut block = SignedBlock::presigned(signature, provisional_header, vec![transaction]);
    block
        .set_transaction_results(
            Vec::new(),
            &[entry_hash],
            vec![iroha_data_model::transaction::TransactionResultInner::Ok(
                iroha_data_model::transaction::DataTriggerSequence::default(),
            )],
        )
        .expect("exact retained SCCP block results");
    assert!(
        provisional_finality
            .finality_artifact
            .validate_for_header(&block.header())
            .is_err(),
        "pre-finalization SCCP artifact must reject the completed retained block"
    );
    let signature = iroha_data_model::block::BlockSignature::new(
        0,
        iroha_crypto::SignatureOf::try_from_hash(block_signer.private_key(), block.hash())
            .expect("sign completed retained SCCP header"),
    );
    block
        .replace_signatures([signature].into_iter().collect())
        .expect("replace provisional retained SCCP signature");
    block
        .signatures()
        .next()
        .expect("completed retained SCCP signature")
        .signature()
        .verify_hash(block_signer.public_key(), block.hash())
        .expect("completed retained SCCP signature verifies");
    crate::bridge::validate_sccp_commitment_root_for_signed_block(&block)
        .expect("completed retained block authenticates its exact SCCP message");

    let fixture = fixture.with_finalized_block(&block, None);
    let finality = iroha_sccp::decode_taira_bridge_finality_proof(&fixture.bundle.finality_proof)
        .expect("exact completed SCCP finality fixture decodes");
    assert_eq!(block.header(), finality.block_header);
    assert_eq!(block.hash(), finality.finality_artifact.block_hash);
    assert_eq!(
        fixture.request.public_inputs.finality_block_hash,
        <[u8; 32]>::from(Hash::from(block.hash()))
    );
    finality
        .finality_artifact
        .validate_for_header(&block.header())
        .expect("completed retained SCCP artifact binds the exact block header");
    finality
        .finality_artifact
        .verify()
        .expect("completed retained SCCP artifact is cryptographically valid");

    (fixture, block)
}

fn exact_sccp_finality_kura() -> Arc<Kura> {
    let (fixture, block) = exact_sccp_finalized_block_fixture();
    let finality = iroha_sccp::decode_taira_bridge_finality_proof(&fixture.bundle.finality_proof)
        .expect("exact completed SCCP finality fixture decodes");
    let kura = authenticated_sccp_archive_kura();
    kura.persist_block_with_retained_archive_for_tests(&block)
        .expect("persist exact SCCP block and archive");
    let _receipt = kura
        .store_v2_finality_artifact(&finality.finality_artifact)
        .expect("persist exact SCCP finality artifact");
    kura
}

fn retained_sccp_archive_block(
    previous: Option<&SignedBlock>,
    nonce: u64,
) -> (
    Arc<SignedBlock>,
    SccpOutboundMessageKeyV1,
    SccpOutboundPendingMessageRecordV1,
) {
    let key_pair = checked_keypair();
    let authority = AccountId::new(key_pair.public_key().clone());
    let sender = authority
        .to_i105_for_discriminant(iroha_sccp::SCCP_TAIRA_I105_DISCRIMINANT_V1)
        .expect("retained SCCP inventory sender has one canonical Taira I105 rendering");
    let payload = iroha_sccp::SccpPayloadV1::Transfer(iroha_sccp::TransferPayloadV1 {
        version: 1,
        source_domain: iroha_sccp::SCCP_DOMAIN_SORA,
        dest_domain: iroha_sccp::SCCP_DOMAIN_ETH,
        nonce,
        route_revision: 1,
        asset_home_domain: iroha_sccp::SCCP_DOMAIN_SORA,
        asset_id_codec: iroha_sccp::SCCP_CODEC_CANONICAL_TEXT,
        asset_id: b"xor".to_vec(),
        amount: 77,
        sender_codec: iroha_sccp::SCCP_CODEC_CANONICAL_TEXT,
        sender: sender.into_bytes(),
        recipient_codec: iroha_sccp::SCCP_CODEC_EVM_ADDRESS20,
        recipient: [0x22; 20].to_vec(),
        route_id_codec: iroha_sccp::SCCP_CODEC_CANONICAL_TEXT,
        route_id: iroha_sccp::SCCP_TAIRA_ETH_XOR_ROUTE_ID_V1
            .as_bytes()
            .to_vec(),
    });
    let payload_bytes = iroha_sccp::canonical_sccp_payload_bytes(&payload)
        .expect("retained SCCP inventory payload encodes canonically");
    let isi = crate::bridge::test_record_sccp_message(payload_bytes.clone());
    let projection = crate::bridge::validate_recorded_sccp_message_payload_bytes(
        isi.context,
        &isi.payload_bytes,
    )
    .expect("retained SCCP inventory payload validates");

    let transaction = TransactionBuilder::new(
        ChainId::from(iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1),
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([isi])
    .sign(key_pair.private_key());
    let entry_hash = transaction.hash_as_entrypoint();
    let accepted =
        crate::tx::AcceptedTransaction::new_unchecked(std::borrow::Cow::Owned(transaction));
    // This fixture exercises the retained SCCP archive, not lane-consensus
    // artifact replay. Supply the exact external routing context so the
    // generic block-builder test helper does not fabricate lane-block
    // height one for every member of this multi-height chain.
    let execution_context = iroha_data_model::block::BlockExecutionContextBundle::new(vec![
        iroha_data_model::block::ExternalExecutionContext::new(
            entry_hash,
            LaneId::SINGLE,
            DataSpaceId::UNIVERSAL,
        ),
    ]);
    let root = iroha_sccp::commitment_merkle_root(&[projection.commitment]);
    let signer = checked_keypair();
    let mut block: SignedBlock = crate::block::BlockBuilder::new(vec![accepted])
        .chain(0, previous)
        .with_sccp_commitment_root(root)
        .with_execution_context(Some(execution_context))
        .sign(signer.private_key())
        .unpack(|_| {})
        .into();
    block
        .set_transaction_results(
            Vec::new(),
            &[entry_hash],
            vec![iroha_data_model::transaction::TransactionResultInner::Ok(
                iroha_data_model::transaction::DataTriggerSequence::default(),
            )],
        )
        .expect("retained SCCP inventory block results match its entrypoint");
    crate::bridge::validate_sccp_commitment_root_for_signed_block(&block)
        .expect("retained SCCP inventory block authenticates its message");

    let key =
        SccpOutboundMessageKeyV1::new(projection.context.lane, projection.commitment.message_id)
            .expect("retained SCCP inventory key is canonical");
    let record = SccpOutboundPendingMessageRecordV1 {
        destination_binding_hash: projection.context.destination_binding_hash,
        route_configuration_hash: projection.context.route_configuration_hash,
        payload_hash: projection.commitment.payload_hash,
        payload_bytes,
        recorded_at_height: block.header().height().get(),
        commitment_index: 0,
    };
    crate::bridge::validate_sccp_outbound_message_record_v1(&key, &record)
        .expect("retained SCCP inventory WSV record is canonical");
    (Arc::new(block), key, record)
}

fn rootless_retained_block(previous: Option<&SignedBlock>) -> Arc<SignedBlock> {
    Arc::new(
        crate::block::BlockBuilder::new(Vec::<crate::tx::AcceptedTransaction<'static>>::new())
            .chain(0, previous)
            .sign(checked_keypair().private_key())
            .unpack(|_| {})
            .into(),
    )
}

fn snapshot_with_whole_sccp_height_removed(
    removed_position: usize,
) -> (norito::json::Value, Arc<Kura>, u64) {
    let kura = authenticated_sccp_archive_kura();
    let mut previous = None;
    let mut blocks = Vec::new();
    let mut records = Vec::new();
    for nonce in [101_u64, 202, 303] {
        let (block, key, record) = retained_sccp_archive_block(previous.as_deref(), nonce);
        kura.persist_block_with_retained_archive_for_tests(&block)
            .expect("persist retained SCCP inventory block");
        previous = Some(Arc::clone(&block));
        blocks.push(block);
        records.push((key, record));
    }

    let (mut world, _, _) = cases::world_with_valid_pending_sccp_outbound();
    world.sccp_outbound_pending_usage = Cell::default();
    world.sccp_outbound_pending_messages = Storage::default();
    world.sccp_outbound_message_locator = Storage::default();
    world.sccp_outbound_message_index = Storage::default();
    world.sccp_outbound_proofs = Storage::default();
    let removed_height = records[removed_position].1.recorded_at_height;
    for (position, (key, record)) in records.into_iter().enumerate() {
        if position != removed_position {
            cases::insert_complete_sccp_outbound_record(&mut world, key, record);
        }
    }

    let state = State::new_with_chain(
        world,
        Arc::clone(&kura),
        LiveQueryStore::start_test(),
        ChainId::from(SCCP_SNAPSHOT_CHAIN_ID),
    );
    seed_sccp_snapshot_block_hashes(&state, blocks.iter().map(|block| block.hash()));
    (
        norito::json::to_value(&state).expect("serialize whole-height deletion snapshot"),
        kura,
        removed_height,
    )
}

fn decode_terminal_sccp_world_snapshot(world: World) -> Result<State, norito::json::Error> {
    decode_state_snapshot_value_with_kura(
        sccp_state_snapshot_value(world, SCCP_SNAPSHOT_CHAIN_ID),
        exact_sccp_finality_kura(),
    )
}

fn state_snapshot_world_mut(snapshot: &mut norito::json::Value) -> &mut norito::json::Map {
    let norito::json::Value::Object(state) = snapshot else {
        panic!("state snapshot must be an object");
    };
    let norito::json::Value::Object(world) = state
        .get_mut("world")
        .expect("state snapshot must contain world")
    else {
        panic!("state snapshot world must be an object");
    };
    world
}

fn decode_sccp_world_snapshot(world: World) -> Result<State, norito::json::Error> {
    decode_state_snapshot_value(sccp_state_snapshot_value(world, SCCP_SNAPSHOT_CHAIN_ID))
}

fn sample_sccp_inbound() -> (SccpInboundMessageKeyV1, SccpInboundMessageRecordV1) {
    use iroha_data_model::bridge::sccp::{SccpLaneIdV1, SccpNetworkV1};

    let key = SccpInboundMessageKeyV1::new(
        SccpLaneIdV1 {
            source: SccpNetworkV1::BscTestnet,
            target: SccpNetworkV1::SoraTaira,
        },
        [0x91; 32],
    )
    .expect("valid native inbound replay key");
    let record = SccpInboundMessageRecordV1 {
        payload_hash: [0x92; 32],
        route_configuration_hash: [0x97; 32],
        source_identity_hash: [0x95; 32],
        trust_anchor: SccpNativeTrustAnchorV1 {
            backend: BridgeNativeProofBackendV1::BscParlia,
            anchor_hash: [0x96; 32],
            checkpoint_height: 300_000_000,
        },
        anchor_interval_height: 300_000_000,
        source_finality_height: 300_000_001,
        source_finality_hash: [0x93; 32],
        source_proof_commitment: [0x94; 32],
        admitted_at_height: 1,
    };
    (key, record)
}

fn rebuild_sccp_inbound_anchor_high_water(world: &mut World) {
    let maxima = world
        .sccp_inbound_messages
        .view()
        .iter()
        .map(|(key, record)| {
            (
                SccpInboundAnchorHighWaterKeyV1::new(key.lane, record.trust_anchor.anchor_hash)
                    .expect("well-formed inbound record forms a high-water key"),
                record.anchor_interval_height,
            )
        })
        .fold(BTreeMap::new(), |mut maxima, (key, height)| {
            maxima
                .entry(key)
                .and_modify(|current: &mut u64| *current = (*current).max(height))
                .or_insert(height);
            maxima
        });
    world.sccp_inbound_anchor_high_water = Storage::default();
    for (key, height) in maxima {
        world.sccp_inbound_anchor_high_water.insert(key, height);
    }
}

fn world_with_valid_sccp_inbound_history() -> (
    World,
    SccpInboundMessageKeyV1,
    SccpInboundMessageRecordV1,
    SccpGovernedRouteV1,
    SccpNativeTrustAnchorV1,
) {
    let (key, mut record) = sample_sccp_inbound();
    let route = iroha_sccp::sccp_exact_evm_governed_route_test_fixture_v1(
        iroha_data_model::bridge::SccpNetworkV1::BscTestnet,
        SccpRouteActivationV1::Staged,
    );
    assert_eq!(key.lane, route.lane_id);
    record.route_configuration_hash = route
        .route_configuration_hash()
        .expect("fixture route configuration");
    record.source_identity_hash =
        iroha_data_model::bridge::sccp_source_identity_hash_v1(&route.source_identity)
            .expect("fixture source identity hash");
    let successor = SccpNativeTrustAnchorV1 {
        anchor_hash: [0x98; 32],
        checkpoint_height: record.trust_anchor.checkpoint_height + 10,
        ..record.trust_anchor
    };
    let registry = SccpRegistryV1 {
        version: 1,
        lanes: vec![SccpGovernedLaneV1 {
            lane_id: key.lane,
            native_trust_anchors: vec![record.trust_anchor, successor],
            current_native_trust_anchor_hash: Some(successor.anchor_hash),
            routes: vec![route.clone()],
        }],
    };
    registry
        .validate()
        .expect("inbound replay registry fixture must be valid");
    assert!(record.is_well_formed_for_lane(key.lane));
    let mut world = World::default();
    world.sccp_registry = Cell::new(registry);
    world.sccp_inbound_messages.insert(key, record);
    rebuild_sccp_inbound_anchor_high_water(&mut world);
    (world, key, record, route, successor)
}

fn sample_sccp_outbound() -> (
    SccpOutboundMessageKeyV1,
    SccpOutboundPendingMessageRecordV1,
    SccpOutboundMessageIndexKeyV1,
) {
    static FIXTURE: std::sync::LazyLock<(
        SccpOutboundMessageKeyV1,
        SccpOutboundPendingMessageRecordV1,
    )> = std::sync::LazyLock::new(|| {
        let exact = iroha_sccp::sccp_exact_outbound_test_fixture_v1();
        let key = SccpOutboundMessageKeyV1::new(
            exact.bundle.commitment.context.lane,
            exact.bundle.commitment.message_id,
        )
        .expect("valid outbound replay key");
        let record = SccpOutboundPendingMessageRecordV1 {
            destination_binding_hash: exact.bundle.commitment.context.destination_binding_hash,
            route_configuration_hash: exact.bundle.commitment.context.route_configuration_hash,
            payload_hash: exact.bundle.commitment.payload_hash,
            payload_bytes: iroha_sccp::canonical_sccp_payload_bytes(&exact.bundle.payload)
                .expect("exact fixture payload encodes canonically"),
            recorded_at_height: 1,
            commitment_index: 0,
        };
        (key, record)
    });
    let (key, record) = &*FIXTURE;
    crate::bridge::validate_sccp_outbound_message_record_v1(key, record)
        .expect("exact fixture forms a canonical durable record");
    let index =
        SccpOutboundMessageIndexKeyV1::new(*key, record).expect("valid outbound record index");
    (*key, record.clone(), index)
}

fn sample_sccp_outbound_proof() -> (
    SccpOutboundMessageKeyV1,
    SccpOutboundPendingMessageRecordV1,
    SccpOutboundMessageIndexKeyV1,
    SccpOutboundProofRecordV1,
) {
    let (key, message, index) = sample_sccp_outbound();
    let (exact, block) = exact_sccp_finalized_block_fixture();
    assert_eq!(exact.bundle.commitment.message_id, key.message_id);
    assert_eq!(
        exact.request.public_inputs.finality_block_hash,
        <[u8; 32]>::from(Hash::from(block.hash()))
    );
    let proof_record = SccpOutboundProofRecordV1 {
        payload_hash: message.payload_hash,
        destination_binding_hash: message.destination_binding_hash,
        route_configuration_hash: message.route_configuration_hash,
        finality_block_hash: exact.request.public_inputs.finality_block_hash,
        destination_proof_commitment: [0x86; 32],
        finality_height: message.recorded_at_height,
        commitment_index: message.commitment_index,
        accepted_at_height: message.recorded_at_height,
    };
    assert!(proof_record.is_well_formed_for_key(&key));
    (key, message, index, proof_record)
}

fn replace_complete_sccp_outbound_history(
    world: &mut World,
    key: SccpOutboundMessageKeyV1,
    message: SccpOutboundPendingMessageRecordV1,
    proof: SccpOutboundProofRecordV1,
) {
    world.sccp_outbound_pending_messages = Storage::default();
    world.sccp_outbound_pending_usage = Cell::default();
    world.sccp_outbound_message_locator = Storage::default();
    world.sccp_outbound_message_index = Storage::default();
    world.sccp_outbound_proofs = Storage::default();
    assert_eq!(message.descriptor(), proof.descriptor());
    let index = SccpOutboundMessageIndexKeyV1::from_terminal(key, &proof)
        .expect("terminal outbound record forms an index");
    world
        .sccp_outbound_message_locator
        .insert(key.message_id, key);
    world.sccp_outbound_message_index.insert(index, ());
    world.sccp_outbound_proofs.insert(key, proof);
}

fn world_with_valid_sccp_outbound_history() -> (
    World,
    SccpOutboundMessageKeyV1,
    SccpOutboundPendingMessageRecordV1,
    SccpOutboundProofRecordV1,
    SccpGovernedRouteV1,
    SccpGovernedRouteV1,
) {
    use iroha_data_model::bridge::SccpNetworkV1;

    let (key, mut message, _, mut proof) = sample_sccp_outbound_proof();
    let route = iroha_sccp::sccp_exact_evm_governed_route_test_fixture_v1(
        SccpNetworkV1::EthereumMainnet,
        SccpRouteActivationV1::Staged,
    );
    let other_route = iroha_sccp::sccp_exact_evm_governed_route_test_fixture_v1(
        SccpNetworkV1::EthereumSepolia,
        SccpRouteActivationV1::Staged,
    );
    assert_eq!(
        key.lane,
        iroha_data_model::bridge::SccpLaneIdV1 {
            source: route.lane_id.target,
            target: route.lane_id.source,
        }
    );
    message.destination_binding_hash = route
        .destination_binding_hash()
        .expect("fixture destination binding");
    message.route_configuration_hash = route
        .route_configuration_hash()
        .expect("fixture route configuration");
    proof.destination_binding_hash = message.destination_binding_hash;
    proof.route_configuration_hash = message.route_configuration_hash;
    assert!(message.is_well_formed_for_key(&key));
    assert!(proof.is_well_formed_for_key(&key));

    let mut registry = SccpRegistryV1 {
        version: 1,
        lanes: vec![
            SccpGovernedLaneV1 {
                lane_id: route.lane_id,
                native_trust_anchors: Vec::new(),
                current_native_trust_anchor_hash: None,
                routes: vec![route.clone()],
            },
            SccpGovernedLaneV1 {
                lane_id: other_route.lane_id,
                native_trust_anchors: Vec::new(),
                current_native_trust_anchor_hash: None,
                routes: vec![other_route.clone()],
            },
        ],
    };
    canonicalize_sccp_registry(&mut registry);
    registry
        .validate()
        .expect("outbound replay registry fixture must be valid");
    let mut world = World::default();
    world.sccp_registry = Cell::new(registry);
    replace_complete_sccp_outbound_history(&mut world, key, message.clone(), proof);
    (world, key, message, proof, route, other_route)
}

fn sample_direct_lane_marker() -> (
    DirectLaneBlockApplicationKey,
    DirectLaneBlockApplicationMarker,
) {
    let key = DirectLaneBlockApplicationKey {
        lane_id: LaneId::new(7),
        lane_incarnation: iroha_crypto::Hash::new(b"direct marker incarnation"),
        lane_block_height: 3,
    };
    let marker = DirectLaneBlockApplicationMarker {
        lane_id: key.lane_id,
        lane_incarnation: key.lane_incarnation,
        proposal_height: 3,
        dataspace_id: DataSpaceId::new(11),
        lane_block_height: key.lane_block_height,
        descriptor_hash: iroha_crypto::Hash::new(b"direct marker descriptor"),
        proposal_hash: iroha_crypto::Hash::new(b"direct marker proposal"),
        preflight_state_height: 2,
        preflight_state_hash: HashOf::<BlockHeader>::from_untyped_unchecked(
            iroha_crypto::Hash::new(b"direct marker preflight state"),
        ),
        result_hashes: vec![iroha_crypto::Hash::new(b"direct marker result")],
    };
    (key, marker)
}

fn sample_alias_bindings() -> (
    AssetDefinitionId,
    AssetDefinitionAliasBindingRecord,
    ContractAddress,
    ContractAliasBindingRecord,
) {
    let definition_id = AssetDefinitionId::from_uuid_bytes_unchecked([
        0x21, 0x43, 0x65, 0x87, 0xa9, 0xcb, 0x4d, 0xef, 0x80, 0x12, 0x23, 0x34, 0x45, 0x56, 0x67,
        0x78,
    ]);
    let asset_binding = AssetDefinitionAliasBindingRecord {
        alias: "tiered_asset#universal".parse().expect("asset alias"),
        lease_expiry_ms: Some(2_000),
        grace_until_ms: Some(2_500),
        bound_at_ms: 1_000,
    };
    let authority = AccountId::new(checked_keypair().public_key().clone());
    let contract_address = ContractAddress::derive(
        iroha_data_model::smart_contract::CHAIN_DISCRIMINANT_MAINNET,
        &authority,
        77,
        DataSpaceId::UNIVERSAL,
    )
    .expect("contract address");
    let contract_binding = ContractAliasBindingRecord {
        alias: "tiered_router::universal".parse().expect("contract alias"),
        lease_expiry_ms: Some(3_000),
        grace_until_ms: Some(3_500),
        bound_at_ms: 1_000,
    };
    (
        definition_id,
        asset_binding,
        contract_address,
        contract_binding,
    )
}

#[path = "tiered_snapshot_diff_tests/cases.rs"]
mod cases;
