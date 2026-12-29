use std::{
    borrow::Cow,
    collections::BTreeSet,
    num::{NonZeroU32, NonZeroUsize},
    sync::Arc,
    time::Duration,
};

use iroha_config::{
    kura::{FsyncMode, InitMode},
    parameters::{
        actual::{
            DataspaceGossipFallback, Kura as KuraConfig, LaneConfig as LaneGeometry, LaneProfile,
            Queue as QueueConfig, RelayMode, RestrictedPublicPayload, SoranetHandshake,
            SoranetPrivacy, SoranetVpn,
        },
        defaults,
    },
};
use iroha_config_base::WithOrigin;
use iroha_crypto::{
    Algorithm, BfvEvaluationKeyBundle, BfvParameters, KeyPair, RamLfeBackend,
    RamLfeVerificationMode, bfv_programmed_policy_commitment_with_program,
    default_bfv_programmed_hidden_program, derive_identifier_key_material_from_seed,
    ram_lfe_bfv_parameters_v1, try_bfv_programmed_public_parameters_with_program,
};
use iroha_data_model::{
    ChainId, DataSpaceId, Level,
    account::{AccountDetails, AccountValue},
    domain::{Domain, DomainId},
    identifier::IdentifierPolicyId,
    isi::{Instruction, InstructionBox, Log, Register, ram_lfe::RegisterRamLfeProgramPolicy},
    nexus::{DataSpaceCatalog, DataSpaceMetadata, LaneCatalog, LaneConfig, LaneId, LaneVisibility},
    ram_lfe::{RamLfeProgramId, RamLfeProgramPolicy},
    transaction::{
        TransactionBuilder,
        signed::{
            SealedTransactionCommitmentPayload, SignedSealedTransactionCommitment,
            TransactionSignature, compute_sealed_transaction_commitment,
        },
    },
};
use iroha_primitives::{addr::socket_addr, numeric::Quantity, time::TimeSource};
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_KEYPAIR, CARPENTER_KEYPAIR, PEER_KEYPAIR};
use norito::{codec::Decode, core as ncore};
use tempfile::{TempDir, tempdir};

use crate::NetworkMessage;

use super::*;
use crate::{
    kura::Kura,
    query::store::LiveQueryStore,
    queue::{LaneRouter, RoutingDecision},
    state::{State, World},
};

fn build_transaction(message: &str) -> (SignedTransaction, AcceptedTransaction<'static>) {
    let chain_id: ChainId = "test-chain".parse().expect("valid chain id");
    let authority = (*ALICE_ID).clone();
    let signed = TransactionBuilder::new(
        chain_id,
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, message.to_string())])
    .sign(ALICE_KEYPAIR.private_key());
    let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(signed.clone()));
    (signed, accepted)
}

fn world_with_alice() -> World {
    let mut world = World::new();
    world.accounts.insert(
        (*ALICE_ID).clone(),
        AccountValue::new(AccountDetails::default()),
    );
    world
}

fn install_active_single_lane_nexus(state: &State) {
    let lane_catalog = LaneCatalog::new(
        NonZeroU32::new(1).expect("non-zero lane count"),
        vec![LaneConfig::default()],
    )
    .expect("authoritative default lane catalog");
    let mut nexus = state.nexus.write();
    nexus.enabled = true;
    nexus.autoscale.enabled = false;
    nexus.lane_catalog = lane_catalog;
    nexus.lane_config = LaneGeometry::from_catalog(&nexus.lane_catalog);
    nexus.dataspace_catalog = DataSpaceCatalog::default();
    nexus.routing_policy = iroha_config::parameters::actual::LaneRoutingPolicy::default();
    nexus.fees.base_fee = Quantity::zero();
    nexus.fees.per_byte_fee = Quantity::zero();
    nexus.fees.per_instruction_fee = Quantity::zero();
    nexus.fees.per_gas_unit_fee = Quantity::zero();
}

fn payload_for(tx: &SignedTransaction) -> Arc<Vec<u8>> {
    Arc::new(encode_transaction_entrypoint(
        &TransactionEntrypoint::External(tx.clone()),
    ))
}

fn lazy_gossip_transaction(tx: &SignedTransaction) -> GossipTransaction {
    GossipTransaction::with_encoded(tx.clone(), payload_for(tx))
}

fn plan_for_route(route: GossipRoute) -> RoutingPlan {
    RoutingPlan::single(RoutingDecision::new(route.lane_id, route.dataspace_id))
}

fn default_route() -> GossipRoute {
    GossipRoute {
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
    }
}

fn default_plan() -> RoutingPlan {
    RoutingPlan::single(RoutingDecision::default())
}

fn test_lane(id: u32, dataspace_id: u64, alias: &str, visibility: LaneVisibility) -> LaneConfig {
    LaneConfig {
        id: LaneId::new(id),
        dataspace_id: DataSpaceId::new(dataspace_id),
        alias: alias.to_string(),
        visibility,
        ..LaneConfig::default()
    }
}

fn decode_gossip_message(message: &TransactionGossip) -> TransactionGossip {
    let encoded = message.encode();
    Decode::decode(&mut encoded.as_slice()).expect("decode transaction gossip")
}

fn handle_shared_gossip(
    gossiper: &TransactionGossiper,
    decoded: TransactionGossip,
) -> Arc<TransactionGossip> {
    let shared = Arc::new(decoded);
    let retained = Arc::clone(&shared);
    gossiper.handle_transaction_gossip(shared);
    retained
}

fn corrupt_signature(tx: &mut SignedTransaction) {
    let mut signature_payload = tx.signature().payload().payload().to_vec();
    let flip_index = signature_payload
        .len()
        .checked_sub(1)
        .expect("transaction signature payload should never be empty");
    signature_payload[flip_index] ^= 0xFF;
    let forged_signature = iroha_crypto::Signature::try_from_bytes(&signature_payload)
        .expect("tampered gossip signature remains structurally admissible");
    tx.set_signature(TransactionSignature(
        iroha_crypto::SignatureOf::from_signature(forged_signature),
    ));
}

#[test]
fn gossip_transaction_hash_from_framed_entrypoint_matches_canonical_hash() {
    let (signed, _accepted) = build_transaction("framed-entrypoint-hash");
    let entrypoint = TransactionEntrypoint::External(signed);
    let payload = Arc::new(encode_transaction_entrypoint(&entrypoint));

    let hash = crate::tx::entrypoint_hash_from_framed_bytes(payload.as_slice())
        .expect("hash framed entrypoint payload");

    assert_eq!(hash, entrypoint.hash());
    let gossip_tx = GossipTransaction::with_encoded(entrypoint, payload);
    assert_eq!(gossip_tx.hash_as_entrypoint(), hash);
}

#[test]
fn gossip_transaction_hash_rejects_zero_filled_logical_frame_tail() {
    let (signed, _accepted) = build_transaction("framed-entrypoint-zero-tail");
    let canonical = encode_transaction_entrypoint(&TransactionEntrypoint::External(signed));
    let view = ncore::from_bytes_view(&canonical).expect("canonical entrypoint frame");
    let flags = view.flags();
    let mut tailed_payload = view.as_bytes().to_vec();
    tailed_payload.push(0);
    let reframed =
        ncore::frame_bare_with_header_flags::<TransactionEntrypoint>(&tailed_payload, flags)
            .expect("reframe checksummed tailed payload");

    assert!(matches!(
        crate::tx::entrypoint_hash_from_framed_bytes(&reframed),
        Err(ncore::Error::LengthMismatch)
    ));
}

#[test]
fn gossip_transaction_rejects_alternate_layout_frame() {
    let (signed, _accepted) = build_transaction("framed-entrypoint-alternate-layout");
    let entrypoint = TransactionEntrypoint::External(signed);
    let canonical = encode_transaction_entrypoint(&entrypoint);
    let alternate_flags = ncore::default_encode_flags() ^ ncore::header_flags::COMPACT_LEN;
    let alternate = {
        let _alternate = ncore::DecodeFlagsGuard::enter(alternate_flags);
        ncore::to_bytes(&entrypoint).expect("encode alternate-layout entrypoint")
    };

    assert_ne!(alternate, canonical);
    norito::decode_from_bytes::<TransactionEntrypoint>(&alternate)
        .expect("ordinary Norito accepts the advertised alternate layout");
    assert!(matches!(
        crate::tx::entrypoint_hash_from_framed_bytes(&alternate),
        Err(ncore::Error::NonCanonicalEncoding)
    ));
    assert!(matches!(
        decode_framed_transaction_entrypoint(&alternate),
        Err(ncore::Error::NonCanonicalEncoding)
    ));
}

fn build_sealed_commitment_entrypoint() -> TransactionEntrypoint {
    let chain_id: ChainId = "test-chain".parse().expect("valid chain id");
    let authority = (*ALICE_ID).clone();
    let inner = TransactionBuilder::new(
        chain_id.clone(),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "sealed-inner".to_string())])
    .sign(ALICE_KEYPAIR.private_key());
    let reveal_deadline_height = 10;
    let commitment = compute_sealed_transaction_commitment(
        &chain_id,
        &inner,
        [0x5A; 32],
        reveal_deadline_height,
    );
    let payload = SealedTransactionCommitmentPayload::new(
        chain_id,
        authority,
        commitment,
        5,
        reveal_deadline_height,
        None,
    );
    TransactionEntrypoint::SealedCommitment(SignedSealedTransactionCommitment::sign(
        payload,
        ALICE_KEYPAIR.private_key(),
    ))
}

fn identifier_bfv_parameters() -> BfvParameters {
    ram_lfe_bfv_parameters_v1()
}

fn checked_ram_lfe_policy_signer() -> KeyPair {
    KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
        .expect("generate checked RAM-LFE policy signer")
}

fn register_ram_lfe_program_policy_tx() -> SignedTransaction {
    let chain_id: ChainId = "test-chain".parse().expect("valid chain id");
    let owner = (*ALICE_ID).clone();
    let signer = checked_ram_lfe_policy_signer();
    let policy_id = "email#retail"
        .parse::<IdentifierPolicyId>()
        .expect("valid policy id");
    let program_id = policy_id
        .to_string()
        .replace('#', "_")
        .parse::<RamLfeProgramId>()
        .expect("valid program id");
    let hidden_program = default_bfv_programmed_hidden_program();
    let (public_parameters, _, relinearization_key) = derive_identifier_key_material_from_seed(
        &identifier_bfv_parameters(),
        63,
        b"email-secret",
        &norito::to_bytes(&program_id).expect("encode program id"),
    )
    .expect("derive key material");
    let evaluation_keys = BfvEvaluationKeyBundle {
        relinearization_key,
        rotation_keys: Vec::new(),
        galois_keys: Vec::new(),
        bootstrap_key: None,
    };
    let programmed_public_parameters = try_bfv_programmed_public_parameters_with_program(
        public_parameters,
        evaluation_keys,
        &hidden_program,
        RamLfeVerificationMode::Signed,
        None,
    )
    .expect("build programmed BFV public parameters");
    let encoded_public_parameters =
        norito::to_bytes(&programmed_public_parameters).expect("encode public parameters");
    let commitment = bfv_programmed_policy_commitment_with_program(
        b"email-secret",
        &encoded_public_parameters,
        &hidden_program,
    )
    .expect("policy commitment");
    let policy = RamLfeProgramPolicy::new(
        program_id,
        owner.clone(),
        RamLfeBackend::BfvProgrammedSha3_256V1,
        RamLfeVerificationMode::Signed,
        commitment,
        signer.public_key().clone(),
    );
    let instructions: [InstructionBox; 1] =
        [Box::new(RegisterRamLfeProgramPolicy { policy }).into_instruction_box()];

    TransactionBuilder::new(
        chain_id,
        owner,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(instructions)
    .sign(ALICE_KEYPAIR.private_key())
}

#[test]
fn gossip_transaction_decode_cache_reuses_arcs() {
    let (signed, _accepted) = build_transaction("gossip-decode-cache-test");
    let payload = payload_for(&signed);
    let bytes = payload.as_ref().as_slice();

    let (first, used1) = <GossipTransaction as ncore::DecodeFromSlice>::decode_from_slice(bytes)
        .expect("decode first gossip transaction");
    let (second, used2) = <GossipTransaction as ncore::DecodeFromSlice>::decode_from_slice(bytes)
        .expect("decode second gossip transaction");

    assert_eq!(used1, bytes.len());
    assert_eq!(used2, bytes.len());
    assert!(
        !first.is_entrypoint_materialized(),
        "decode must defer semantic entrypoint materialization"
    );
    assert!(
        !second.is_entrypoint_materialized(),
        "cached decode must stay lazy"
    );
    assert!(
        Arc::ptr_eq(&first.encoded, &second.encoded),
        "encoded bytes must be reused from cache"
    );
    assert_eq!(first.as_signed().hash(), signed.hash());
    assert!(first.is_entrypoint_materialized());
}

#[test]
fn gossip_transaction_decode_cache_is_byte_bounded() {
    let (signed, _accepted) = build_transaction("gossip-decode-cache-byte-bound");
    let tx_hash = signed.hash();
    let mut cache = GossipTxDecodeCache::with_limits(8, 10);

    let first = Arc::new(vec![1_u8; 6]);
    let first_key = GossipTxDecodeCacheKey::from_bytes(first.as_slice());
    cache.insert(
        first_key,
        GossipTxDecodeCacheEntry {
            encoded: Arc::clone(&first),
            tx_hash,
            consumed: first.len(),
        },
    );
    assert!(cache.get(&first_key).is_some());
    assert_eq!(cache.bytes, first.len());

    let second = Arc::new(vec![2_u8; 6]);
    let second_key = GossipTxDecodeCacheKey::from_bytes(second.as_slice());
    cache.insert(
        second_key,
        GossipTxDecodeCacheEntry {
            encoded: Arc::clone(&second),
            tx_hash,
            consumed: second.len(),
        },
    );
    assert!(
        cache.get(&first_key).is_none(),
        "inserting past the byte cap should clear older cached payloads"
    );
    assert!(cache.get(&second_key).is_some());
    assert_eq!(cache.bytes, second.len());

    let oversized = Arc::new(vec![3_u8; 11]);
    cache.insert(
        second_key,
        GossipTxDecodeCacheEntry {
            encoded: oversized,
            tx_hash,
            consumed: 11,
        },
    );
    assert!(
        cache.get(&second_key).is_none(),
        "oversized payloads should not remain cached"
    );
    assert_eq!(cache.bytes, 0);
}

#[test]
fn gossip_transaction_try_deserialize_uses_decode_cache() {
    let (signed, _accepted) = build_transaction("gossip-try-deserialize-cache-test");
    let payload = payload_for(&signed);
    let gossip_tx = GossipTransaction::with_encoded(
        TransactionEntrypoint::External(signed),
        Arc::clone(&payload),
    );
    let encoded = gossip_tx.encode();

    let first: GossipTransaction =
        Decode::decode(&mut encoded.as_slice()).expect("decode first gossip transaction");
    let second: GossipTransaction =
        Decode::decode(&mut encoded.as_slice()).expect("decode second gossip transaction");

    assert!(
        !first.is_entrypoint_materialized(),
        "try_deserialize must defer semantic entrypoint materialization"
    );
    assert!(
        !second.is_entrypoint_materialized(),
        "cached try_deserialize must stay lazy"
    );
    assert!(
        Arc::ptr_eq(&first.encoded, &second.encoded),
        "try_deserialize must reuse encoded bytes from cache"
    );
}

fn test_network_config(addr: iroha_primitives::addr::SocketAddr) -> NetworkConfig {
    let public_addr = addr.clone();
    NetworkConfig {
        address: WithOrigin::inline(addr),
        public_address: WithOrigin::inline(public_addr),
        relay_mode: RelayMode::Disabled,
        relay_hub_addresses: Vec::new(),
        relay_ttl: defaults::network::RELAY_TTL,
        soranet_handshake: SoranetHandshake::default(),
        soranet_privacy: SoranetPrivacy::default(),
        soranet_vpn: SoranetVpn::default(),
        lane_profile: LaneProfile::Core,
        require_sm_handshake_match: defaults::network::REQUIRE_SM_HANDSHAKE_MATCH,
        require_sm_openssl_preview_match: defaults::network::REQUIRE_SM_OPENSSL_PREVIEW_MATCH,
        idle_timeout: defaults::network::IDLE_TIMEOUT,
        reply_writer_flush_timeout: defaults::network::REPLY_WRITER_FLUSH_TIMEOUT,
        connect_startup_delay: defaults::network::CONNECT_STARTUP_DELAY,
        dial_timeout: defaults::network::DIAL_TIMEOUT,
        peer_gossip_period: defaults::network::PEER_GOSSIP_PERIOD,
        peer_gossip_max_period: defaults::network::PEER_GOSSIP_PERIOD,
        trust_gossip: defaults::network::TRUST_GOSSIP,
        trust_decay_half_life: defaults::network::TRUST_DECAY_HALF_LIFE,
        trust_penalty_bad_gossip: defaults::network::TRUST_PENALTY_BAD_GOSSIP,
        trust_penalty_unknown_peer: defaults::network::TRUST_PENALTY_UNKNOWN_PEER,
        trust_min_score: defaults::network::TRUST_MIN_SCORE,
        debug_packet_loss_inbound_percent: 0,
        debug_packet_loss_outbound_percent: 0,
        deferred_send_ttl: Duration::from_millis(defaults::network::DEFERRED_SEND_TTL_MS),
        deferred_send_max_per_peer: defaults::network::DEFERRED_SEND_MAX_PER_PEER,
        deferred_send_max_bytes_per_peer: defaults::network::DEFERRED_SEND_MAX_BYTES_PER_PEER,
        deferred_send_max_bytes_total:
            iroha_config::parameters::defaults::network::DEFERRED_SEND_MAX_BYTES_TOTAL,
        dns_refresh_interval: None,
        dns_refresh_ttl: None,
        p2p_proxy: None,
        p2p_proxy_required: false,
        p2p_no_proxy: Vec::new(),
        p2p_proxy_tls_verify: true,
        p2p_proxy_tls_pinned_cert_der_base64: None,
        scion: iroha_config::parameters::actual::ScionConfig::default(),
        quic_enabled: false,
        quic_datagrams_enabled: defaults::network::QUIC_DATAGRAMS_ENABLED,
        quic_datagram_max_payload_bytes: defaults::network::QUIC_DATAGRAM_MAX_PAYLOAD_BYTES.get(),
        quic_datagram_receive_buffer_bytes: defaults::network::QUIC_DATAGRAM_RECEIVE_BUFFER_BYTES
            .get(),
        quic_datagram_send_buffer_bytes: defaults::network::QUIC_DATAGRAM_SEND_BUFFER_BYTES.get(),
        tls_enabled: false,
        tls_fallback_to_plain: true,
        tls_listen_address: None,
        tls_inbound_only: false,
        prefer_ws_fallback: false,
        p2p_queue_cap_high: defaults::network::P2P_QUEUE_CAP_HIGH,
        p2p_queue_cap_low: defaults::network::P2P_QUEUE_CAP_LOW,
        p2p_post_queue_cap: defaults::network::P2P_POST_QUEUE_CAP,
        p2p_outbound_frame_queue_max_high_bytes:
            defaults::network::P2P_OUTBOUND_FRAME_QUEUE_MAX_HIGH_BYTES,
        p2p_outbound_frame_queue_max_low_bytes:
            defaults::network::P2P_OUTBOUND_FRAME_QUEUE_MAX_LOW_BYTES,
        p2p_outbound_frame_queue_max_high_frames:
            defaults::network::P2P_OUTBOUND_FRAME_QUEUE_MAX_HIGH_FRAMES,
        p2p_outbound_frame_queue_max_low_frames:
            defaults::network::P2P_OUTBOUND_FRAME_QUEUE_MAX_LOW_FRAMES,
        p2p_subscriber_queue_cap: defaults::network::P2P_SUBSCRIBER_QUEUE_CAP,
        consensus_ingress_rate_per_sec: defaults::network::CONSENSUS_INGRESS_RATE_PER_SEC,
        consensus_ingress_burst: defaults::network::CONSENSUS_INGRESS_BURST,
        consensus_ingress_bytes_per_sec: defaults::network::CONSENSUS_INGRESS_BYTES_PER_SEC,
        consensus_ingress_bytes_burst: defaults::network::CONSENSUS_INGRESS_BYTES_BURST,
        consensus_ingress_critical_rate_per_sec:
            iroha_config::parameters::defaults::network::CONSENSUS_INGRESS_CRITICAL_RATE_PER_SEC,
        consensus_ingress_critical_burst:
            iroha_config::parameters::defaults::network::CONSENSUS_INGRESS_CRITICAL_BURST,
        consensus_ingress_critical_bytes_per_sec:
            iroha_config::parameters::defaults::network::CONSENSUS_INGRESS_CRITICAL_BYTES_PER_SEC,
        consensus_ingress_critical_bytes_burst:
            iroha_config::parameters::defaults::network::CONSENSUS_INGRESS_CRITICAL_BYTES_BURST,
        consensus_ingress_penalty_threshold: defaults::network::CONSENSUS_INGRESS_PENALTY_THRESHOLD,
        consensus_ingress_penalty_window: Duration::from_millis(
            defaults::network::CONSENSUS_INGRESS_PENALTY_WINDOW_MS,
        ),
        consensus_ingress_penalty_cooldown: Duration::from_millis(
            defaults::network::CONSENSUS_INGRESS_PENALTY_COOLDOWN_MS,
        ),
        happy_eyeballs_stagger: defaults::network::HAPPY_EYEBALLS_STAGGER,
        addr_ipv6_first: false,
        max_incoming: None,
        max_total_connections: None,
        accept_rate_per_ip_per_sec: None,
        accept_burst_per_ip: None,
        max_accept_buckets: defaults::network::MAX_ACCEPT_BUCKETS,
        accept_bucket_idle: defaults::network::ACCEPT_BUCKET_IDLE,
        accept_prefix_v4_bits: defaults::network::ACCEPT_PREFIX_V4_BITS,
        accept_prefix_v6_bits: defaults::network::ACCEPT_PREFIX_V6_BITS,
        accept_rate_per_prefix_per_sec: None,
        accept_burst_per_prefix: None,
        low_priority_rate_per_sec: None,
        low_priority_burst: None,
        low_priority_bytes_per_sec: None,
        low_priority_bytes_burst: None,
        allowlist_only: false,
        allow_keys: Vec::new(),
        deny_keys: Vec::new(),
        allow_cidrs: Vec::new(),
        deny_cidrs: Vec::new(),
        disconnect_on_post_overflow: defaults::network::DISCONNECT_ON_POST_OVERFLOW,
        max_frame_bytes: defaults::network::MAX_FRAME_BYTES.get(),
        tcp_nodelay: defaults::network::TCP_NODELAY,
        tcp_keepalive: Some(defaults::network::TCP_KEEPALIVE),
        max_frame_bytes_consensus: defaults::network::MAX_FRAME_BYTES_CONSENSUS.get(),
        max_frame_bytes_control: defaults::network::MAX_FRAME_BYTES_CONTROL.get(),
        max_frame_bytes_block_sync: defaults::network::MAX_FRAME_BYTES_BLOCK_SYNC.get(),
        max_frame_bytes_tx_gossip: defaults::network::MAX_FRAME_BYTES_TX_GOSSIP.get(),
        max_frame_bytes_peer_gossip: defaults::network::MAX_FRAME_BYTES_PEER_GOSSIP.get(),
        max_frame_bytes_health: defaults::network::MAX_FRAME_BYTES_HEALTH.get(),
        max_frame_bytes_other: defaults::network::MAX_FRAME_BYTES_OTHER.get(),
        tls_only_v1_3: true,
        quic_max_idle_timeout: None,
    }
}

fn test_state(world: World) -> (TempDir, Arc<State>) {
    let temp_dir = tempdir().expect("temp dir");
    let kura_cfg = KuraConfig {
        init_mode: InitMode::Strict,
        store_dir: WithOrigin::inline(temp_dir.path().to_path_buf()),
        max_disk_usage_bytes: defaults::kura::MAX_DISK_USAGE_BYTES,
        blocks_in_memory: defaults::kura::BLOCKS_IN_MEMORY,
        block_sync_roster_retention: defaults::kura::BLOCK_SYNC_ROSTER_RETENTION,
        roster_sidecar_retention: defaults::kura::ROSTER_SIDECAR_RETENTION,
        replica_advert: iroha_config::parameters::defaults::kura::REPLICA_ADVERT_POLICY,
        debug_output_new_blocks: false,
        merge_ledger_cache_capacity: defaults::kura::MERGE_LEDGER_CACHE_CAPACITY,
        fsync_mode: FsyncMode::Batched,
        fsync_interval: defaults::kura::FSYNC_INTERVAL,
    };
    let (kura, _) = Kura::new(&kura_cfg, &LaneGeometry::default()).expect("init kura");
    let live_query = LiveQueryStore::start_test();
    (
        temp_dir,
        Arc::new(State::new_for_testing(world, kura, live_query)),
    )
}

fn test_queue() -> Arc<Queue> {
    Arc::new(Queue::test(
        QueueConfig::default(),
        &TimeSource::new_system(),
    ))
}

fn test_gossiper(
    state: Arc<State>,
    queue: Arc<Queue>,
    gossip_size: NonZeroU32,
    resend_ticks: NonZeroU32,
    now: Instant,
) -> TransactionGossiper {
    TransactionGossiper {
        chain_id: "test-chain".parse().expect("chain id"),
        gossip_period: Duration::from_millis(50),
        gossip_size,
        gossip_resend_ticks: resend_ticks,
        gossip_tick: 0,
        gossip_deferred: vec![Vec::new(); resend_ticks.get() as usize],
        peer_recently_sent: BTreeMap::new(),
        peer_recent_ring: vec![Vec::new(); GOSSIP_PEER_RECENT_SUPPRESSION_TTL_TICKS],
        last_drop_count: iroha_p2p::network::subscriber_queue_full_count(),
        last_drop_at: None,
        network: IrohaNetwork::closed_for_tests(),
        queue,
        state,
        tx_frame_cap: 1024,
        dataspace_cfg: DataspaceGossip::default(),
        public_seed: GossipTargetSeed::new(0xBEEF_0001, Duration::from_secs(1), now),
        restricted_seed: GossipTargetSeed::new(0xBEEF_0002, Duration::from_secs(1), now),
    }
}

fn closed_test_gossiper(resend_ticks: NonZeroU32) -> TransactionGossiper {
    let (_temp_dir, state) = test_state(world_with_alice());
    install_active_single_lane_nexus(state.as_ref());
    test_gossiper(
        state,
        test_queue(),
        defaults::network::TRANSACTION_GOSSIP_SIZE,
        resend_ticks,
        Instant::now(),
    )
}

#[test]
fn transaction_gossip_priority_elevates_under_queue_age_pressure() {
    let gossiper = closed_test_gossiper(NonZeroU32::new(2).expect("nonzero resend ticks"));
    let (_signed, accepted) = build_transaction("priority-pressure");

    gossiper
        .queue
        .push(accepted, gossiper.state.view())
        .expect("queue accepts tx");
    gossiper
        .queue
        .set_pressure_age_budget_for_tests(Duration::from_secs(60));
    assert_eq!(gossiper.gossip_priority(), Priority::Low);

    gossiper
        .queue
        .set_pressure_age_budget_for_tests(Duration::from_millis(1));
    std::thread::sleep(Duration::from_millis(2));

    assert_eq!(gossiper.gossip_priority(), Priority::High);
}

#[test]
fn tx_gossip_frame_probe_keypair_uses_checked_ed25519_derivation() {
    let keypair = tx_gossip_frame_probe_keypair();
    assert_eq!(
        keypair
            .public_key()
            .try_algorithm()
            .expect("checked probe public key algorithm"),
        Algorithm::Ed25519
    );
    let chain_id: ChainId = "probe-signing".parse().expect("chain id");
    let authority = iroha_data_model::account::AccountId::new(keypair.public_key().clone());
    let transaction = TransactionBuilder::new(
        chain_id,
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(std::iter::empty::<InstructionBox>())
    .try_sign(keypair.private_key())
    .expect("checked transaction gossip frame probe signing");
    transaction
        .verify_signature()
        .expect("transaction gossip frame probe signature should verify");
}

#[test]
fn ram_lfe_policy_signer_uses_checked_ed25519_generation() {
    let keypair = checked_ram_lfe_policy_signer();
    assert_eq!(
        keypair
            .public_key()
            .try_algorithm()
            .expect("checked RAM-LFE policy signer algorithm"),
        Algorithm::Ed25519
    );
}

#[tokio::test(flavor = "current_thread")]
async fn gossiper_tx_frame_cap_respects_encrypted_frame_limit() {
    let (_temp_dir, state) = test_state(World::new());
    let queue = test_queue();

    let mut network_cfg = test_network_config(socket_addr!(127.0.0.1:0));
    network_cfg.max_frame_bytes = 512;
    network_cfg.max_frame_bytes_tx_gossip = 1024;
    let self_peer_id = PeerId::new(PEER_KEYPAIR.public_key().clone());
    let max_peer_id = self_peer_id.clone();
    let chain_id: ChainId = "test-chain".parse().expect("chain id");
    let expected =
        tx_gossip_frame_payload_cap(&network_cfg, &chain_id, &self_peer_id, &max_peer_id);

    let network = IrohaNetwork::closed_for_tests();

    let gossiper = TransactionGossiper::from_config(
        chain_id,
        Config {
            gossip_period: Duration::from_millis(1000),
            gossip_size: NonZeroU32::new(1).expect("nonzero size"),
            gossip_resend_ticks: defaults::network::TRANSACTION_GOSSIP_RESEND_TICKS,
            dataspace: DataspaceGossip::default(),
        },
        &network_cfg,
        self_peer_id,
        max_peer_id,
        network,
        queue,
        Arc::clone(&state),
    );

    assert_eq!(gossiper.tx_frame_cap, expected);
}

#[test]
fn gossip_defers_requeue_until_resend_tick() {
    let (_temp_dir, state) = test_state(World::new());
    install_active_single_lane_nexus(state.as_ref());
    let queue = test_queue();

    let (_signed, accepted) = build_transaction("defer");
    queue
        .push(accepted, state.view())
        .expect("queue accepts tx");
    let batch = queue.gossip_batch(1, &state.view());
    assert_eq!(batch.len(), 1);
    let hash = batch[0].tx.hash();

    let resend_ticks = NonZeroU32::new(2).expect("nonzero resend ticks");
    let mut gossiper = test_gossiper(
        Arc::clone(&state),
        Arc::clone(&queue),
        NonZeroU32::new(1).expect("nonzero size"),
        resend_ticks,
        Instant::now(),
    );

    gossiper.release_deferred_gossip();
    gossiper.defer_gossip_hashes(vec![hash]);
    gossiper.advance_gossip_tick();
    assert!(queue.gossip_batch(1, &state.view()).is_empty());

    gossiper.release_deferred_gossip();
    gossiper.advance_gossip_tick();
    assert!(queue.gossip_batch(1, &state.view()).is_empty());

    gossiper.release_deferred_gossip();
    let batch = queue.gossip_batch(1, &state.view());
    assert_eq!(batch.len(), 1);
}

#[test]
fn gossip_deferred_slot_deduplicates_repeated_hashes() {
    let resend_ticks = NonZeroU32::new(2).expect("nonzero resend ticks");
    let mut gossiper = closed_test_gossiper(resend_ticks);

    let (_signed, accepted) = build_transaction("deferred-dedup");
    let hash = accepted.hash();
    gossiper
        .queue
        .push(accepted, gossiper.state.view())
        .expect("queue accepts tx");

    gossiper.defer_gossip_hashes([hash, hash]);
    gossiper.defer_gossip_hashes([hash]);

    assert_eq!(
        gossiper.gossip_deferred[gossiper.deferred_index()].len(),
        1,
        "same transaction hash should be retained once per resend slot"
    );
}

#[test]
fn public_broadcast_retry_hashes_return_to_gossip_backlog() {
    let resend_ticks = NonZeroU32::new(2).expect("nonzero resend ticks");
    let mut gossiper = closed_test_gossiper(resend_ticks);

    let (_signed, accepted) = build_transaction("public-broadcast-retry");
    gossiper
        .queue
        .push(accepted, gossiper.state.view())
        .expect("queue accepts tx");
    let first_batch = gossiper.queue.gossip_batch(1, &gossiper.state.view());
    assert_eq!(first_batch.len(), 1);
    let hash = first_batch[0].tx.hash();
    assert!(
        gossiper
            .queue
            .gossip_batch(1, &gossiper.state.view())
            .is_empty()
    );

    gossiper.retry_public_broadcast_hashes(vec![hash]);
    gossiper.advance_gossip_tick();
    gossiper.release_deferred_gossip();
    assert!(
        gossiper
            .queue
            .gossip_batch(1, &gossiper.state.view())
            .is_empty(),
        "retry should wait until the configured resend tick"
    );

    gossiper.advance_gossip_tick();
    gossiper.release_deferred_gossip();
    let retried_batch = gossiper.queue.gossip_batch(1, &gossiper.state.view());
    assert_eq!(retried_batch.len(), 1);
}

#[test]
fn gossip_backpressure_cooldown_respects_last_drop() {
    let (_temp_dir, state) = test_state(World::new());
    let queue = test_queue();
    let resend_ticks = NonZeroU32::new(2).expect("nonzero resend ticks");
    let now = Instant::now();
    let mut gossiper = test_gossiper(
        state,
        queue,
        NonZeroU32::new(1).expect("nonzero size"),
        resend_ticks,
        now,
    );
    gossiper.last_drop_count = u64::MAX;
    gossiper.last_drop_at = Some(now);

    assert!(gossiper.gossip_backpressure_active(now));

    let cooldown = gossiper.backpressure_cooldown();
    let past = now
        .checked_sub(cooldown.saturating_add(Duration::from_millis(1)))
        .unwrap_or(now);
    gossiper.last_drop_at = Some(past);
    assert!(!gossiper.gossip_backpressure_active(now));
}

#[test]
fn peer_recent_suppression_expires_after_ttl_ticks() {
    let resend_ticks = NonZeroU32::new(2).expect("nonzero resend ticks");
    let mut gossiper = closed_test_gossiper(resend_ticks);
    let peer: PeerId = (*PEER_KEYPAIR).public_key().clone().into();
    let (signed, _) = build_transaction("suppression-expiry");
    let tx_hash = signed.hash();

    gossiper
        .remember_peer_recent_sends(std::slice::from_ref(&peer), std::slice::from_ref(&tx_hash));
    let (targets, suppressed) = gossiper.filter_targets_by_peer_recent_suppression(
        vec![peer.clone()],
        std::slice::from_ref(&tx_hash),
    );
    assert!(
        targets.is_empty(),
        "all-suppressed target sets should wait for resend TTL instead of replaying immediately"
    );
    assert_eq!(suppressed, 1);

    for _ in 0..GOSSIP_PEER_RECENT_SUPPRESSION_TTL_TICKS {
        gossiper.expire_peer_recent_suppression();
        gossiper.advance_gossip_tick();
    }
    gossiper.expire_peer_recent_suppression();

    let (targets, suppressed) = gossiper.filter_targets_by_peer_recent_suppression(
        vec![peer.clone()],
        std::slice::from_ref(&tx_hash),
    );
    assert_eq!(targets, vec![peer]);
    assert_eq!(suppressed, 0);
}

#[test]
fn peer_recent_suppression_deduplicates_same_tick_entries() {
    let resend_ticks = NonZeroU32::new(2).expect("nonzero resend ticks");
    let mut gossiper = closed_test_gossiper(resend_ticks);
    let peer: PeerId = (*PEER_KEYPAIR).public_key().clone().into();
    let (signed, _) = build_transaction("suppression-same-tick-dedup");
    let tx_hash = signed.hash();
    let slot = gossiper.peer_recent_slot_for_tick(
        gossiper
            .gossip_tick
            .saturating_add(GOSSIP_PEER_RECENT_SUPPRESSION_TTL_TICKS as u64),
    );

    gossiper
        .remember_peer_recent_sends(std::slice::from_ref(&peer), std::slice::from_ref(&tx_hash));
    gossiper
        .remember_peer_recent_sends(std::slice::from_ref(&peer), std::slice::from_ref(&tx_hash));

    assert_eq!(
        gossiper.peer_recent_ring[slot].len(),
        1,
        "same peer/hash expiry should have one ring entry"
    );
}

#[test]
fn peer_recent_suppression_drops_stale_replaced_ring_entries() {
    let resend_ticks = NonZeroU32::new(2).expect("nonzero resend ticks");
    let mut gossiper = closed_test_gossiper(resend_ticks);
    let peer: PeerId = (*PEER_KEYPAIR).public_key().clone().into();
    let (signed, _) = build_transaction("suppression-stale-ring-entry");
    let tx_hash = signed.hash();
    let ttl = GOSSIP_PEER_RECENT_SUPPRESSION_TTL_TICKS as u64;
    let first_expiry = gossiper.gossip_tick.saturating_add(ttl);
    let first_slot = gossiper.peer_recent_slot_for_tick(first_expiry);

    gossiper
        .remember_peer_recent_sends(std::slice::from_ref(&peer), std::slice::from_ref(&tx_hash));
    gossiper.advance_gossip_tick();
    let second_expiry = gossiper.gossip_tick.saturating_add(ttl);
    let second_slot = gossiper.peer_recent_slot_for_tick(second_expiry);
    gossiper
        .remember_peer_recent_sends(std::slice::from_ref(&peer), std::slice::from_ref(&tx_hash));

    assert_eq!(gossiper.peer_recent_ring[first_slot].len(), 1);
    assert_eq!(gossiper.peer_recent_ring[second_slot].len(), 1);

    gossiper.gossip_tick = first_expiry;
    gossiper.expire_peer_recent_suppression();
    assert!(
        gossiper.peer_recent_ring[first_slot].is_empty(),
        "overwritten expiry entry should be dropped instead of retained forever"
    );
    assert!(
        gossiper
            .peer_recently_sent
            .get(&peer)
            .is_some_and(|seen| seen.get(&tx_hash) == Some(&second_expiry)),
        "newer suppression expiry should remain active"
    );

    gossiper.gossip_tick = second_expiry;
    gossiper.expire_peer_recent_suppression();
    assert!(
        !gossiper.peer_recently_sent.contains_key(&peer),
        "current suppression entry should still expire normally"
    );
}

#[test]
fn peer_recent_suppression_keeps_peers_missing_any_hash() {
    let resend_ticks = NonZeroU32::new(2).expect("nonzero resend ticks");
    let mut gossiper = closed_test_gossiper(resend_ticks);
    let peer_a: PeerId = (*ALICE_KEYPAIR).public_key().clone().into();
    let peer_b: PeerId = (*BOB_KEYPAIR).public_key().clone().into();
    let (signed_a, _) = build_transaction("peer-a");
    let (signed_b, _) = build_transaction("peer-b");
    let tx_hash_a = signed_a.hash();
    let tx_hash_b = signed_b.hash();
    let all_hashes = vec![tx_hash_a.clone(), tx_hash_b.clone()];

    gossiper.remember_peer_recent_sends(std::slice::from_ref(&peer_a), &[tx_hash_a]);
    gossiper.remember_peer_recent_sends(std::slice::from_ref(&peer_b), &all_hashes);

    let (targets, suppressed) = gossiper.filter_targets_by_peer_recent_suppression(
        vec![peer_a.clone(), peer_b.clone()],
        &all_hashes,
    );
    assert_eq!(targets, vec![peer_a]);
    assert_eq!(suppressed, 1);
}

#[test]
fn peer_recent_suppression_defers_when_every_target_was_recently_sent() {
    let resend_ticks = NonZeroU32::new(2).expect("nonzero resend ticks");
    let mut gossiper = closed_test_gossiper(resend_ticks);
    let peer_a: PeerId = (*ALICE_KEYPAIR).public_key().clone().into();
    let peer_b: PeerId = (*BOB_KEYPAIR).public_key().clone().into();
    let (signed, _) = build_transaction("peer-recent-defer");
    let tx_hash = signed.hash();
    let targets = vec![peer_a.clone(), peer_b.clone()];

    gossiper.remember_peer_recent_sends(&targets, std::slice::from_ref(&tx_hash));

    let (targets, suppressed, replayed) = gossiper
        .filter_targets_or_replay_recent_suppressed(targets, std::slice::from_ref(&tx_hash));

    assert!(targets.is_empty());
    assert_eq!(suppressed, 2);
    assert!(!replayed);
}

#[test]
fn partition_respects_frame_cap() {
    let (small_signed, small_accepted) = build_transaction("small");
    let (large_signed, large_accepted) = build_transaction(&"x".repeat(512));

    let small_route = default_route();
    let large_route = GossipRoute {
        lane_id: LaneId::new(2),
        dataspace_id: DataSpaceId::new(7),
    };
    let small_len = norito::codec::Encode::encode(&TransactionGossip {
        txs: vec![small_signed.clone().into()],
        routes: vec![small_route],
        plans: vec![plan_for_route(small_route)],
        plane: GossipPlane::Public,
    })
    .len();
    let both_len = norito::codec::Encode::encode(&TransactionGossip {
        txs: vec![small_signed.clone().into(), large_signed.clone().into()],
        routes: vec![small_route, large_route],
        plans: vec![plan_for_route(small_route), plan_for_route(large_route)],
        plane: GossipPlane::Public,
    })
    .len();
    let frame_cap = small_len + 8;
    assert!(frame_cap < both_len, "cap should exclude both transactions");

    let partitioned = partition_gossip_batch(
        usize::MAX,
        frame_cap,
        GossipPlane::Public,
        vec![
            GossipBatchEntry {
                tx: small_accepted,
                routing: RoutingDecision::default(),
                routing_plan: default_plan(),
                payload: payload_for(&small_signed),
            },
            GossipBatchEntry {
                tx: large_accepted,
                routing: RoutingDecision::default(),
                routing_plan: default_plan(),
                payload: payload_for(&large_signed),
            },
        ],
    );

    let partitioned_hashes: Vec<_> = partitioned
        .message
        .txs
        .iter()
        .map(|tx| tx.as_signed().hash())
        .collect();
    assert_eq!(partitioned_hashes, vec![small_signed.hash()]);
    assert_eq!(
        partitioned.encoded_len,
        norito::codec::Encode::encode(&partitioned.message).len()
    );
    assert_eq!(partitioned.requeue, vec![large_signed.hash()]);
}

#[test]
fn transaction_gossip_decode_accepts_canonical_sequence_limit() {
    let limit = transaction_gossip_sequence_limit();
    let (signed, _accepted) = build_transaction("canonical-gossip-count-boundary");
    let route = default_route();
    let message = TransactionGossip {
        txs: vec![lazy_gossip_transaction(&signed); limit],
        routes: vec![route; limit],
        plans: vec![plan_for_route(route); limit],
        plane: GossipPlane::Public,
    };

    let decoded = decode_gossip_message(&message);

    assert_eq!(decoded.txs.len(), limit);
    assert_eq!(decoded.routes.len(), limit);
    assert_eq!(decoded.plans.len(), limit);
}

#[test]
fn transaction_gossip_serialize_rejects_count_above_canonical_limit() {
    let limit = transaction_gossip_sequence_limit();
    let (signed, _accepted) = build_transaction("oversized-gossip-encode");
    let message = TransactionGossip {
        txs: vec![lazy_gossip_transaction(&signed); limit + 1],
        routes: Vec::new(),
        plans: Vec::new(),
        plane: GossipPlane::Public,
    };

    let mut payload = Vec::new();
    let error = ncore::serialize_to_buffer(&message, &mut payload)
        .expect_err("an oversized transaction sequence must not be serialized");

    assert!(matches!(
        error,
        ncore::Error::SequenceLengthExceeded {
            length,
            limit: encoded_limit,
        } if length == u64::try_from(limit + 1).expect("test length fits u64")
            && encoded_limit == u64::try_from(limit).expect("test limit fits u64")
    ));
}

#[test]
fn transaction_gossip_decode_rejects_oversized_count_before_sequence_planning() {
    let limit = u64::from(TRANSACTION_GOSSIP_MAX_SIZE.get());
    let declared_count = limit + 1;
    let mut payload = Vec::new();
    ncore::write_len_header_to_vec(
        &mut payload,
        u64::try_from(core::mem::size_of::<u64>()).expect("u64 width fits u64"),
    );
    payload.extend_from_slice(&declared_count.to_le_bytes());

    let error = decode_transaction_gossip_payload(&payload)
        .expect_err("an oversized declared count must fail before element planning");

    assert!(matches!(
        error,
        ncore::Error::SequenceLengthExceeded {
            length,
            limit: encoded_limit,
        } if length == declared_count && encoded_limit == limit
    ));
}

#[test]
fn gossip_roundtrip_preserves_cached_payload() {
    let (signed, _accepted) = build_transaction("cached");
    let payload = payload_for(&signed);
    let message = TransactionGossip {
        txs: vec![GossipTransaction::with_encoded(
            signed.clone(),
            Arc::clone(&payload),
        )],
        routes: vec![default_route()],
        plans: vec![default_plan()],
        plane: GossipPlane::Public,
    };

    let encoded = message.encode();
    let decoded: TransactionGossip =
        Decode::decode(&mut encoded.as_slice()).expect("decode gossip");

    assert_eq!(decoded.txs.len(), 1);
    assert_eq!(decoded.routes.len(), 1);
    assert_eq!(decoded.txs[0].as_signed().hash(), signed.hash());
    assert_eq!(decoded.txs[0].encoded.as_slice(), payload.as_slice());
    assert_eq!(decoded.routes[0].lane_id, LaneId::SINGLE);
    assert_eq!(decoded.routes[0].dataspace_id, DataSpaceId::UNIVERSAL);
    assert_eq!(decoded.plane, GossipPlane::Public);
    assert_eq!(decoded.txs[0].encode().as_slice(), payload.as_slice());
}

#[test]
fn gossip_roundtrip_preserves_sealed_commitment_entrypoint() {
    let entrypoint = build_sealed_commitment_entrypoint();
    let payload = Arc::new(encode_transaction_entrypoint(&entrypoint));
    let expected_hash = entrypoint.hash();
    let message = TransactionGossip {
        txs: vec![GossipTransaction::with_encoded(
            entrypoint,
            Arc::clone(&payload),
        )],
        routes: vec![default_route()],
        plans: vec![default_plan()],
        plane: GossipPlane::Public,
    };

    let encoded = message.encode();
    let decoded: TransactionGossip =
        Decode::decode(&mut encoded.as_slice()).expect("decode gossip");

    assert_eq!(decoded.txs.len(), 1);
    assert!(matches!(
        decoded.txs[0].as_entrypoint(),
        TransactionEntrypoint::SealedCommitment(_)
    ));
    assert_eq!(decoded.txs[0].as_entrypoint().hash(), expected_hash);
    assert_eq!(decoded.txs[0].encoded.as_slice(), payload.as_slice());
}

#[test]
fn partition_gossip_batch_keeps_sealed_commitments() {
    let entrypoint = build_sealed_commitment_entrypoint();
    let accepted = AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(entrypoint.clone()));
    let payload = Arc::new(encode_transaction_entrypoint(&entrypoint));

    let partitioned = partition_gossip_batch(
        usize::MAX,
        usize::MAX,
        GossipPlane::Public,
        vec![GossipBatchEntry {
            tx: accepted,
            routing: RoutingDecision::default(),
            routing_plan: default_plan(),
            payload,
        }],
    );

    assert_eq!(partitioned.message.txs.len(), 1);
    assert!(partitioned.requeue.is_empty());
    assert!(matches!(
        partitioned.message.txs[0].as_entrypoint(),
        TransactionEntrypoint::SealedCommitment(_)
    ));
}

#[test]
fn gossip_transaction_len_hints_use_cached_payload() {
    let (signed, _accepted) = build_transaction("hint");
    let payload = payload_for(&signed);
    let tx = GossipTransaction::with_encoded(signed, Arc::clone(&payload));

    assert_eq!(
        ncore::NoritoSerialize::encoded_len_hint(&tx),
        Some(payload.len())
    );
    assert_eq!(
        ncore::NoritoSerialize::encoded_len_exact(&tx),
        Some(payload.len())
    );
}

#[test]
fn gossip_route_encoded_len_matches_wire() {
    let route = GossipRoute {
        lane_id: LaneId::new(3),
        dataspace_id: DataSpaceId::new(7),
    };

    let encoded = route.encode();
    let expected = gossip_route_encoded_len().expect("gossip route len");
    assert_eq!(encoded.len(), expected);

    let decoded: GossipRoute =
        Decode::decode(&mut encoded.as_slice()).expect("decode gossip route");
    assert_eq!(decoded.lane_id, route.lane_id);
    assert_eq!(decoded.dataspace_id, route.dataspace_id);
}

#[test]
fn transaction_gossip_encoded_len_exact_matches_encode() {
    let (signed, _accepted) = build_transaction("len");
    let payload = payload_for(&signed);
    let message = TransactionGossip {
        txs: vec![GossipTransaction::with_encoded(
            signed,
            Arc::clone(&payload),
        )],
        routes: vec![default_route()],
        plans: vec![default_plan()],
        plane: GossipPlane::Public,
    };

    let encoded = message.encode();
    assert_eq!(
        ncore::NoritoSerialize::encoded_len_exact(&message),
        Some(encoded.len())
    );
}

#[test]
fn gossip_transaction_decode_rejects_trailing_bytes() {
    let (signed, _accepted) = build_transaction("trailing");
    let mut encoded = ncore::to_bytes(&TransactionEntrypoint::External(signed))
        .expect("encode transaction entrypoint");
    encoded.extend_from_slice(&[0xAA, 0xBB]);

    let err = ncore::decode_field_canonical::<GossipTransaction>(&encoded).expect_err("bad bytes");
    assert!(matches!(err, ncore::Error::LengthMismatch));
}

#[test]
fn gossip_network_message_roundtrip_cached_payload_is_context_free() {
    let (signed, _accepted) = build_transaction("cached-network-flags");
    let canonical_payload = payload_for(&signed);
    let payload = {
        let _guard = ncore::DecodeFlagsGuard::enter(ncore::header_flags::COMPACT_LEN);
        Arc::new(
            ncore::to_bytes(&TransactionEntrypoint::External(signed.clone()))
                .expect("encode transaction entrypoint"),
        )
    };
    std::thread::spawn(move || {
        let message = TransactionGossip {
            txs: vec![GossipTransaction::with_encoded(
                signed.clone(),
                Arc::clone(&payload),
            )],
            routes: vec![default_route()],
            plans: vec![default_plan()],
            plane: GossipPlane::Public,
        };
        let encoded = NetworkMessage::TransactionGossiper(Arc::new(message)).encode();
        let decoded: NetworkMessage =
            Decode::decode(&mut encoded.as_slice()).expect("decode network message");

        match decoded {
            NetworkMessage::TransactionGossiper(message) => {
                assert_eq!(message.txs.len(), 1);
                assert_eq!(
                    message.txs[0].encoded.as_slice(),
                    canonical_payload.as_slice()
                );
                assert!(message.txs[0].encoded.starts_with(&ncore::MAGIC));
            }
            other => panic!("unexpected network message: {other:?}"),
        }
    })
    .join()
    .expect("context-free network gossip thread");
}

#[test]
fn transaction_gossip_roundtrip_cached_payload_is_context_free() {
    let (signed, _accepted) = build_transaction("cached-txgossip-flags");
    let canonical_payload = payload_for(&signed);
    let payload = {
        let _guard = ncore::DecodeFlagsGuard::enter(ncore::header_flags::COMPACT_LEN);
        Arc::new(
            ncore::to_bytes(&TransactionEntrypoint::External(signed.clone()))
                .expect("encode transaction entrypoint"),
        )
    };
    std::thread::spawn(move || {
        let message = TransactionGossip {
            txs: vec![GossipTransaction::with_encoded(
                signed.clone(),
                Arc::clone(&payload),
            )],
            routes: vec![default_route()],
            plans: vec![default_plan()],
            plane: GossipPlane::Public,
        };
        let encoded = message.encode();
        let decoded: TransactionGossip =
            Decode::decode(&mut encoded.as_slice()).expect("decode transaction gossip");

        assert_eq!(decoded.txs.len(), 1);
        assert_eq!(
            decoded.txs[0].encoded.as_slice(),
            canonical_payload.as_slice()
        );
        assert!(decoded.txs[0].encoded.starts_with(&ncore::MAGIC));
        assert_eq!(decoded.routes.len(), 1);
        assert_eq!(decoded.routes[0].lane_id, LaneId::SINGLE);
        assert_eq!(decoded.routes[0].dataspace_id, DataSpaceId::UNIVERSAL);
        assert_eq!(decoded.plane, GossipPlane::Public);
    })
    .join()
    .expect("context-free transaction gossip thread");
}

#[test]
fn gossip_roundtrip_preserves_large_ram_lfe_policy_transaction() {
    let signed = register_ram_lfe_program_policy_tx();
    let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(signed.clone()));
    let signed_encoded = signed.encode();
    let signed_decoded: SignedTransaction =
        Decode::decode(&mut signed_encoded.as_slice()).expect("decode signed transaction");
    assert_eq!(signed_decoded.hash(), signed.hash());
    let gossip_tx = GossipTransaction::new(accepted.clone());
    let gossip_tx_encoded = gossip_tx.encode();
    let gossip_tx_decoded: GossipTransaction =
        Decode::decode(&mut gossip_tx_encoded.as_slice()).expect("decode gossip transaction");
    assert_eq!(gossip_tx_decoded.as_signed().hash(), signed.hash());
    let message = TransactionGossip {
        txs: vec![gossip_tx],
        routes: vec![default_route()],
        plans: vec![default_plan()],
        plane: GossipPlane::Public,
    };

    let encoded = message.encode();
    let decoded: TransactionGossip =
        Decode::decode(&mut encoded.as_slice()).expect("decode gossip");

    assert_eq!(decoded.txs.len(), 1);
    assert_eq!(decoded.txs[0].as_signed().hash(), signed.hash());
}

#[test]
fn gossip_network_message_roundtrip_preserves_cached_payload() {
    let (signed, _accepted) = build_transaction("cached-network");
    let payload = payload_for(&signed);
    let message = TransactionGossip {
        txs: vec![GossipTransaction::with_encoded(
            signed.clone(),
            Arc::clone(&payload),
        )],
        routes: vec![default_route()],
        plans: vec![default_plan()],
        plane: GossipPlane::Public,
    };

    let network = NetworkMessage::TransactionGossiper(Arc::new(message));
    let encoded = network.encode();
    let decoded: NetworkMessage =
        Decode::decode(&mut encoded.as_slice()).expect("decode network gossip");

    match decoded {
        NetworkMessage::TransactionGossiper(message) => {
            assert_eq!(message.txs.len(), 1);
            assert_eq!(message.routes.len(), 1);
            assert_eq!(message.txs[0].as_signed().hash(), signed.hash());
            assert_eq!(message.txs[0].encoded.as_slice(), payload.as_slice());
            assert_eq!(message.routes[0].lane_id, LaneId::SINGLE);
            assert_eq!(message.routes[0].dataspace_id, DataSpaceId::UNIVERSAL);
            assert_eq!(message.plane, GossipPlane::Public);
        }
        other => panic!("unexpected network message: {other:?}"),
    }
}

#[test]
fn partition_yields_empty_when_cap_too_small() {
    let (signed, accepted) = build_transaction("tiny");
    let cap = 1;
    let partitioned = partition_gossip_batch(
        usize::MAX,
        cap,
        GossipPlane::Public,
        vec![GossipBatchEntry {
            tx: accepted,
            routing: RoutingDecision::default(),
            routing_plan: default_plan(),
            payload: payload_for(&signed),
        }],
    );
    assert!(partitioned.message.txs.is_empty());
    assert!(partitioned.message.routes.is_empty());
    assert_eq!(partitioned.requeue, vec![signed.hash()]);
}

#[test]
fn partition_preserves_native_amx_full_routing_plan() {
    let (signed, accepted) = build_transaction("native-amx-gossip");
    let coordinator = RoutingDecision::new(LaneId::new(2), DataSpaceId::new(7));
    let first_participant = RoutingDecision::new(LaneId::new(2), DataSpaceId::new(7));
    let second_participant = RoutingDecision::new(LaneId::new(3), DataSpaceId::new(8));
    let plan = RoutingPlan::native_amx(
        coordinator,
        vec![
            crate::queue::RouteLeg::new(first_participant, crate::queue::RouteLegRole::Participant),
            crate::queue::RouteLeg::new(
                second_participant,
                crate::queue::RouteLegRole::Participant,
            ),
        ],
    );
    let partitioned = partition_gossip_batch(
        usize::MAX,
        usize::MAX,
        GossipPlane::Public,
        vec![GossipBatchEntry {
            tx: accepted,
            routing: coordinator,
            routing_plan: plan.clone(),
            payload: payload_for(&signed),
        }],
    );

    assert!(partitioned.requeue.is_empty());
    assert_eq!(partitioned.message.plans, vec![plan.clone()]);
    let decoded = decode_gossip_message(&partitioned.message);
    assert_eq!(decoded.plans, vec![plan]);
    let RoutingPlan::NativeAmx(native_plan) = &decoded.plans[0] else {
        panic!("decoded gossip plan should remain native AMX");
    };
    assert_eq!(
        native_plan
            .participants
            .iter()
            .map(|leg| leg.route)
            .collect::<Vec<_>>(),
        vec![first_participant, second_participant]
    );
}

#[test]
fn partition_respects_max_count() {
    let (tx_a_signed, tx_a_accepted) = build_transaction("a");
    let (tx_b_signed, tx_b_accepted) = build_transaction("b");

    let cap = norito::codec::Encode::encode(&TransactionGossip {
        txs: vec![tx_a_signed.clone().into(), tx_b_signed.clone().into()],
        plans: vec![
            default_plan(),
            RoutingPlan::single(RoutingDecision::new(LaneId::new(2), DataSpaceId::new(5))),
        ],
        routes: vec![
            default_route(),
            GossipRoute {
                lane_id: LaneId::new(2),
                dataspace_id: DataSpaceId::new(5),
            },
        ],
        plane: GossipPlane::Public,
    })
    .len()
        + 16;

    let partitioned = partition_gossip_batch(
        1,
        cap,
        GossipPlane::Public,
        vec![
            GossipBatchEntry {
                tx: tx_a_accepted,
                routing: RoutingDecision::default(),
                routing_plan: default_plan(),
                payload: payload_for(&tx_a_signed),
            },
            GossipBatchEntry {
                tx: tx_b_accepted,
                routing: RoutingDecision::default(),
                routing_plan: default_plan(),
                payload: payload_for(&tx_b_signed),
            },
        ],
    );
    let hashes: Vec<_> = partitioned
        .message
        .txs
        .iter()
        .map(|tx| tx.as_signed().hash())
        .collect();
    assert_eq!(hashes, vec![tx_a_signed.hash()]);
    assert_eq!(partitioned.requeue, vec![tx_b_signed.hash()]);
}

#[test]
fn validate_route_rejects_missing_lane() {
    let catalog = LaneCatalog::default();
    let dataspace_catalog = DataSpaceCatalog::default();
    let route = GossipRoute {
        lane_id: LaneId::new(5),
        dataspace_id: DataSpaceId::new(7),
    };
    assert_eq!(
        validate_route(&catalog, &dataspace_catalog, None, route),
        Err("unknown_lane")
    );
}

#[test]
fn validate_route_rejects_dataspace_mismatch() {
    let lane = test_lane(1, 2, "alpha", LaneVisibility::Public);
    let catalog = LaneCatalog::new(
        core::num::NonZeroU32::new(4).expect("nonzero lanes"),
        vec![lane],
    )
    .expect("lane catalog");
    let dataspace_catalog = DataSpaceCatalog::new(vec![
        DataSpaceMetadata {
            id: DataSpaceId::new(2),
            alias: "lane-dataspace".to_string(),
            description: None,
            fault_tolerance: 1,
        },
        DataSpaceMetadata {
            id: DataSpaceId::new(3),
            alias: "route-dataspace".to_string(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .expect("dataspace catalog");
    let route = GossipRoute {
        lane_id: LaneId::new(1),
        dataspace_id: DataSpaceId::new(3),
    };
    assert_eq!(
        validate_route(&catalog, &dataspace_catalog, None, route),
        Err("lane_dataspace_mismatch")
    );
}

#[test]
fn validate_route_rejects_missing_dataspace() {
    let lane = test_lane(1, 9, "dangling", LaneVisibility::Restricted);
    let catalog = LaneCatalog::new(
        core::num::NonZeroU32::new(2).expect("nonzero lanes"),
        vec![lane],
    )
    .expect("lane catalog");
    let dataspace_catalog = DataSpaceCatalog::default();
    let route = GossipRoute {
        lane_id: LaneId::new(1),
        dataspace_id: DataSpaceId::new(9),
    };
    assert_eq!(
        validate_route(&catalog, &dataspace_catalog, None, route),
        Err("unknown_dataspace")
    );
}

#[test]
fn validate_route_accepts_matching_lane() {
    let lane = test_lane(2, 9, "beta", LaneVisibility::Restricted);
    let catalog = LaneCatalog::new(
        core::num::NonZeroU32::new(3).expect("nonzero lanes"),
        vec![lane],
    )
    .expect("lane catalog");
    let dataspace_catalog = DataSpaceCatalog::new(vec![DataSpaceMetadata {
        id: DataSpaceId::new(9),
        alias: "beta-dataspace".to_string(),
        description: None,
        fault_tolerance: 1,
    }])
    .expect("dataspace catalog");
    let route = GossipRoute {
        lane_id: LaneId::new(2),
        dataspace_id: DataSpaceId::new(9),
    };
    assert_eq!(
        validate_route(&catalog, &dataspace_catalog, None, route),
        Ok(())
    );
}

#[test]
fn validate_route_rejects_inactive_lane() {
    let lane = test_lane(2, 9, "inactive", LaneVisibility::Restricted);
    let catalog = LaneCatalog::new(
        core::num::NonZeroU32::new(3).expect("nonzero lanes"),
        vec![lane],
    )
    .expect("lane catalog");
    let dataspace_catalog = DataSpaceCatalog::new(vec![DataSpaceMetadata {
        id: DataSpaceId::new(9),
        alias: "inactive-dataspace".to_string(),
        description: None,
        fault_tolerance: 1,
    }])
    .expect("dataspace catalog");
    let active_lane_ids = BTreeSet::from([LaneId::SINGLE]);
    let route = GossipRoute {
        lane_id: LaneId::new(2),
        dataspace_id: DataSpaceId::new(9),
    };

    assert_eq!(
        validate_route(&catalog, &dataspace_catalog, Some(&active_lane_ids), route),
        Err(DROP_REASON_INACTIVE_LANE)
    );
}

#[test]
fn validate_advertised_routing_plan_rejects_inactive_participant_lane() {
    let coordinator = RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL);
    let participant = RoutingDecision::new(LaneId::new(2), DataSpaceId::new(9));
    let catalog = LaneCatalog::new(
        core::num::NonZeroU32::new(3).expect("nonzero lanes"),
        vec![
            iroha_data_model::nexus::LaneConfig::default(),
            iroha_data_model::nexus::LaneConfig {
                id: participant.lane_id,
                dataspace_id: participant.dataspace_id,
                alias: "inactive-participant".to_string(),
                visibility: LaneVisibility::Restricted,
                ..iroha_data_model::nexus::LaneConfig::default()
            },
        ],
    )
    .expect("lane catalog");
    let dataspace_catalog = DataSpaceCatalog::new(vec![
        DataSpaceMetadata::default(),
        DataSpaceMetadata {
            id: participant.dataspace_id,
            alias: "participant-dataspace".to_string(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .expect("dataspace catalog");
    let plan = RoutingPlan::native_amx(
        coordinator,
        vec![crate::queue::RouteLeg::new(
            participant,
            crate::queue::RouteLegRole::Participant,
        )],
    );
    let active_lane_ids = BTreeSet::from([LaneId::SINGLE]);

    assert_eq!(
        validate_advertised_routing_plan(
            &catalog,
            &dataspace_catalog,
            Some(&active_lane_ids),
            &plan,
        ),
        Err(DROP_REASON_INACTIVE_LANE)
    );
}

#[test]
fn dataspace_plane_favors_restricted_when_mixed() {
    let lanes = vec![
        iroha_data_model::nexus::LaneConfig {
            id: LaneId::new(0),
            dataspace_id: DataSpaceId::new(42),
            alias: "public-lane".to_string(),
            visibility: LaneVisibility::Public,
            ..iroha_data_model::nexus::LaneConfig::default()
        },
        iroha_data_model::nexus::LaneConfig {
            id: LaneId::new(1),
            dataspace_id: DataSpaceId::new(42),
            alias: "restricted-lane".to_string(),
            visibility: LaneVisibility::Restricted,
            ..iroha_data_model::nexus::LaneConfig::default()
        },
    ];
    let catalog = LaneCatalog::new(core::num::NonZeroU32::new(2).expect("nonzero lanes"), lanes)
        .expect("lane catalog");
    let lane_config = LaneGeometry::from_catalog(&catalog);
    assert_eq!(
        dataspace_plane(&lane_config, DataSpaceId::new(42)),
        Some(GossipPlane::Restricted)
    );
}

#[test]
fn dataspace_plane_handles_unknown_dataspace() {
    let catalog = LaneCatalog::default();
    let lane_config = LaneGeometry::from_catalog(&catalog);
    assert_eq!(dataspace_plane(&lane_config, DataSpaceId::new(999)), None);
}

#[test]
fn gossip_plane_labels_are_stable() {
    assert_eq!(gossip_plane_label(GossipPlane::Public), "public");
    assert_eq!(gossip_plane_label(GossipPlane::Restricted), "restricted");
}

#[test]
fn dataspace_label_renders_numeric_id() {
    let dataspace = DataSpaceId::new(42);
    assert_eq!(dataspace_label(dataspace), "42");
}

#[test]
fn restricted_plan_refuses_public_overlay_policy() {
    let peer: PeerId = (*PEER_KEYPAIR).public_key().clone().into();
    let plan = decide_restricted_target_plan(
        vec![peer.clone()],
        DataspaceGossipFallback::UsePublicOverlay,
        RestrictedPublicPayload::Refuse,
        2,
    );
    assert_eq!(
        plan,
        RestrictedTargetPlan::Drop {
            reason: DROP_REASON_PUBLIC_OVERLAY_REFUSED,
            fallback_used: true,
            fallback_surface: Some(SURFACE_PUBLIC_OVERLAY),
            targets: vec![peer.clone()],
        }
    );
}

#[test]
fn restricted_plan_drops_when_fallback_policy_is_drop() {
    let peer: PeerId = (*PEER_KEYPAIR).public_key().clone().into();
    let plan = decide_restricted_target_plan(
        vec![peer.clone()],
        DataspaceGossipFallback::Drop,
        RestrictedPublicPayload::Forward,
        3,
    );
    assert_eq!(
        plan,
        RestrictedTargetPlan::Drop {
            reason: DROP_REASON_NO_RESTRICTED_TARGETS,
            fallback_used: false,
            fallback_surface: None,
            targets: vec![peer],
        }
    );
}

#[test]
fn restricted_plan_drops_when_no_fallback_targets() {
    let plan = decide_restricted_target_plan(
        Vec::new(),
        DataspaceGossipFallback::UsePublicOverlay,
        RestrictedPublicPayload::Forward,
        1,
    );
    assert_eq!(
        plan,
        RestrictedTargetPlan::Drop {
            reason: DROP_REASON_NO_RESTRICTED_TARGETS,
            fallback_used: true,
            fallback_surface: Some(SURFACE_PUBLIC_OVERLAY),
            targets: Vec::new(),
        }
    );
}

#[test]
fn restricted_plan_forwards_public_overlay_when_allowed() {
    let peer: PeerId = (*PEER_KEYPAIR).public_key().clone().into();
    let plan = decide_restricted_target_plan(
        vec![peer.clone()],
        DataspaceGossipFallback::UsePublicOverlay,
        RestrictedPublicPayload::Forward,
        1,
    );
    assert_eq!(
        plan,
        RestrictedTargetPlan::Send {
            targets: vec![peer],
            fallback_used: true,
            reason: Some(OUTCOME_PUBLIC_OVERLAY_FORWARD),
            fallback_surface: Some(SURFACE_PUBLIC_OVERLAY),
        }
    );
}

#[test]
fn select_targets_dedups_and_caps_with_seed() {
    let targets = vec![
        (*ALICE_KEYPAIR).public_key().clone().into(),
        (*BOB_KEYPAIR).public_key().clone().into(),
        (*ALICE_KEYPAIR).public_key().clone().into(),
        (*PEER_KEYPAIR).public_key().clone().into(),
    ];
    let cap = NonZeroUsize::new(2).expect("non-zero cap");
    let seed = 0xA5A5_1234;

    let (selected, total) =
        TransactionGossiper::select_targets_with_seed(targets.clone(), Some(cap), seed);

    let unique: BTreeSet<_> = targets.into_iter().collect();
    assert_eq!(total, unique.len(), "total should count unique targets");
    assert_eq!(selected.len(), cap.get(), "selection should respect cap");
    assert!(
        selected.iter().all(|peer| unique.contains(peer)),
        "selection must be a subset of inputs"
    );
}

#[test]
fn select_targets_is_deterministic_for_seed() {
    let targets = vec![
        (*ALICE_KEYPAIR).public_key().clone().into(),
        (*BOB_KEYPAIR).public_key().clone().into(),
        (*PEER_KEYPAIR).public_key().clone().into(),
        (*CARPENTER_KEYPAIR).public_key().clone().into(),
    ];
    let cap = NonZeroUsize::new(3).expect("non-zero cap");
    let seed = 0xDEAD_BEEF;

    let (first, _) =
        TransactionGossiper::select_targets_with_seed(targets.clone(), Some(cap), seed);
    let (second, _) = TransactionGossiper::select_targets_with_seed(targets, Some(cap), seed);

    assert_eq!(
        first, second,
        "selection should be stable for the same seed"
    );
}

#[test]
fn public_gossip_fanout_keeps_cap_without_backlog() {
    let cap = NonZeroUsize::new(4).expect("non-zero cap");
    let gossip_size = NonZeroU32::new(8).expect("non-zero gossip size");

    let effective =
        TransactionGossiper::effective_public_target_cap(Some(cap), gossip_size, 7, false);

    assert_eq!(effective, Some(cap));
}

#[test]
fn public_gossip_fanout_widens_under_targeted_backlog() {
    let cap = NonZeroUsize::new(4).expect("non-zero cap");
    let gossip_size = NonZeroU32::new(8).expect("non-zero gossip size");

    let effective =
        TransactionGossiper::effective_public_target_cap(Some(cap), gossip_size, 16, false);

    assert_eq!(
        effective, None,
        "backlogged public ingress should feed the whole online validator set"
    );
}

#[test]
fn public_gossip_fanout_widens_when_queue_is_saturated() {
    let cap = NonZeroUsize::new(4).expect("non-zero cap");
    let gossip_size = NonZeroU32::new(8).expect("non-zero gossip size");

    let effective =
        TransactionGossiper::effective_public_target_cap(Some(cap), gossip_size, 1, true);

    assert_eq!(effective, None);
}

#[test]
fn targeted_backlog_keeps_gossip_active_at_threshold() {
    let gossip_size = NonZeroU32::new(8).expect("non-zero gossip size");

    assert!(!TransactionGossiper::targeted_backlog_requires_gossip(
        gossip_size,
        15
    ));
    assert!(TransactionGossiper::targeted_backlog_requires_gossip(
        gossip_size,
        16
    ));
}

#[test]
fn seed_for_plane_changes_with_dataspace() {
    let base = 0xCAFE_BABE;
    let first =
        TransactionGossiper::seed_for_plane(base, DataSpaceId::new(1), GOSSIP_SEED_PUBLIC_DOMAIN);
    let second =
        TransactionGossiper::seed_for_plane(base, DataSpaceId::new(2), GOSSIP_SEED_PUBLIC_DOMAIN);
    assert_ne!(first, second, "dataspace should perturb the gossip seed");
}

#[test]
fn initial_target_seed_is_stable_and_peer_specific() {
    let chain_id: ChainId = "test-chain".parse().expect("chain id");
    let self_peer: PeerId = (*PEER_KEYPAIR).public_key().clone().into();
    let other_peer: PeerId = (*BOB_KEYPAIR).public_key().clone().into();
    let max_peer: PeerId = (*CARPENTER_KEYPAIR).public_key().clone().into();

    let seed = TransactionGossiper::initial_target_seed(
        &chain_id,
        &self_peer,
        &max_peer,
        GOSSIP_SEED_PUBLIC_DOMAIN,
    );
    assert_eq!(
        seed,
        TransactionGossiper::initial_target_seed(
            &chain_id,
            &self_peer,
            &max_peer,
            GOSSIP_SEED_PUBLIC_DOMAIN,
        ),
        "initial target seed should be stable for the same identity inputs"
    );
    assert_ne!(
        seed,
        TransactionGossiper::initial_target_seed(
            &chain_id,
            &self_peer,
            &max_peer,
            GOSSIP_SEED_RESTRICTED_DOMAIN,
        ),
        "public and restricted gossip planes should start from distinct seeds"
    );
    assert_ne!(
        seed,
        TransactionGossiper::initial_target_seed(
            &chain_id,
            &other_peer,
            &max_peer,
            GOSSIP_SEED_PUBLIC_DOMAIN,
        ),
        "local peer identity should perturb initial target seed"
    );
}

#[test]
fn gossip_target_seed_holds_until_reshuffle_period() {
    let now = Instant::now();
    let mut seed = GossipTargetSeed::new(0xA5A5_1234, Duration::from_secs(5), now);
    let first = seed.current(now);
    let still = seed.current(now + Duration::from_secs(4));
    assert_eq!(first, still, "seed should remain stable before reshuffle");
}

#[test]
fn gossip_target_seed_advances_after_reshuffle_period() {
    let now = Instant::now();
    let mut seed = GossipTargetSeed::new(0xBEEF_0001, Duration::from_secs(5), now);
    let first = seed.current(now);
    let updated = seed.current(now + Duration::from_secs(5));
    assert_eq!(
        updated,
        splitmix64(first),
        "seed should advance on reshuffle"
    );
}

#[test]
fn restricted_plan_caps_commit_topology() {
    let commit = vec![
        (*ALICE_KEYPAIR).public_key().clone().into(),
        (*BOB_KEYPAIR).public_key().clone().into(),
        (*PEER_KEYPAIR).public_key().clone().into(),
    ];
    let cap = NonZeroUsize::new(2);
    let seed = 0x5A5A_0F0F;

    let plan = TransactionGossiper::restricted_target_plan_with_targets(
        commit.clone(),
        commit.clone(),
        cap,
        DataspaceGossipFallback::UsePublicOverlay,
        RestrictedPublicPayload::Forward,
        3,
        seed,
    );

    match plan {
        RestrictedTargetPlan::Send {
            targets,
            fallback_used,
            fallback_surface,
            reason,
        } => {
            let unique: BTreeSet<_> = commit.into_iter().collect();
            assert_eq!(targets.len(), cap.unwrap().get());
            assert!(
                targets.iter().all(|peer| unique.contains(peer)),
                "targets must be drawn from the commit topology"
            );
            assert!(!fallback_used);
            assert!(fallback_surface.is_none());
            assert!(reason.is_none());
        }
        other => panic!("expected capped commit plan, got {other:?}"),
    }
}

#[test]
fn restricted_plan_dedups_commit_topology() {
    let duplicated = vec![
        (*ALICE_KEYPAIR).public_key().clone().into(),
        (*BOB_KEYPAIR).public_key().clone().into(),
        (*ALICE_KEYPAIR).public_key().clone().into(),
    ];
    let seed = 0x0102_0304;

    let plan = TransactionGossiper::restricted_target_plan_with_targets(
        duplicated.clone(),
        duplicated.clone(),
        None,
        DataspaceGossipFallback::UsePublicOverlay,
        RestrictedPublicPayload::Forward,
        1,
        seed,
    );

    match plan {
        RestrictedTargetPlan::Send { targets, .. } => {
            let mut expected = duplicated;
            expected.sort();
            expected.dedup();
            assert_eq!(targets, expected, "duplicates should be removed");
        }
        other => panic!("expected deduped commit plan, got {other:?}"),
    }
}

#[test]
fn restricted_plan_filters_commit_topology_to_online_peers() {
    let online_peer: PeerId = (*ALICE_KEYPAIR).public_key().clone().into();
    let offline_peer: PeerId = (*BOB_KEYPAIR).public_key().clone().into();
    let seed = 0xDEC0_1DED;

    let plan = TransactionGossiper::restricted_target_plan_with_targets(
        vec![online_peer.clone(), offline_peer],
        vec![online_peer.clone()],
        None,
        DataspaceGossipFallback::UsePublicOverlay,
        RestrictedPublicPayload::Forward,
        1,
        seed,
    );

    match plan {
        RestrictedTargetPlan::Send { targets, .. } => {
            assert_eq!(targets, vec![online_peer]);
        }
        other => panic!("expected filtered commit plan, got {other:?}"),
    }
}

#[test]
fn restricted_plan_caps_fallback_targets() {
    let fallback = vec![
        (*PEER_KEYPAIR).public_key().clone().into(),
        (*BOB_KEYPAIR).public_key().clone().into(),
        (*ALICE_KEYPAIR).public_key().clone().into(),
    ];
    let cap = NonZeroUsize::new(2);
    let seed = 0x0BAD_F00D;

    let plan = TransactionGossiper::restricted_target_plan_with_targets(
        Vec::new(),
        fallback.clone(),
        cap,
        DataspaceGossipFallback::UsePublicOverlay,
        RestrictedPublicPayload::Forward,
        2,
        seed,
    );

    match plan {
        RestrictedTargetPlan::Send {
            targets,
            fallback_used,
            fallback_surface,
            reason,
        } => {
            let unique: BTreeSet<_> = fallback.into_iter().collect();
            assert_eq!(targets.len(), cap.unwrap().get());
            assert!(
                targets.iter().all(|peer| unique.contains(peer)),
                "fallback targets must be drawn from available peers"
            );
            assert!(fallback_used);
            assert_eq!(fallback_surface, Some(SURFACE_PUBLIC_OVERLAY));
            assert_eq!(reason, Some(OUTCOME_PUBLIC_OVERLAY_FORWARD));
        }
        other => panic!("expected capped fallback plan, got {other:?}"),
    }
}

#[tokio::test(flavor = "current_thread")]
async fn gossip_accepts_valid_entries_with_invalid_routes_present() {
    let (_temp_dir, state) = test_state(World::new());
    install_active_single_lane_nexus(state.as_ref());
    let queue = test_queue();
    let gossiper = test_gossiper(
        Arc::clone(&state),
        Arc::clone(&queue),
        NonZeroU32::new(1).expect("nonzero size"),
        defaults::network::TRANSACTION_GOSSIP_RESEND_TICKS,
        Instant::now(),
    );

    let (invalid_signed, _) = build_transaction("invalid");
    let (valid_signed, _) = build_transaction("valid");
    let invalid_route = GossipRoute {
        lane_id: LaneId::new(9),
        dataspace_id: DataSpaceId::new(9),
    };
    let valid_route = default_route();
    gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
        txs: vec![invalid_signed.into(), valid_signed.into()],
        routes: vec![invalid_route, valid_route],
        plans: vec![plan_for_route(invalid_route), plan_for_route(valid_route)],
        plane: GossipPlane::Public,
    }));

    assert_eq!(queue.queued_len(), 1);
}

#[test]
fn gossip_accepts_valid_prefix_when_route_metadata_is_short() {
    let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
    let (valid, _) = build_transaction("valid-before-missing-route");
    let (missing_route, _) = build_transaction("missing-route");
    let route = default_route();

    gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
        txs: vec![valid.into(), missing_route.into()],
        routes: vec![route],
        plans: vec![default_plan(), default_plan()],
        plane: GossipPlane::Public,
    }));

    assert_eq!(
        gossiper.queue.queued_len(),
        1,
        "missing suffix route metadata must not suppress aligned valid entries"
    );
}

#[test]
fn gossip_accepts_valid_prefix_when_plan_metadata_is_short() {
    let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
    let (valid, _) = build_transaction("valid-before-missing-plan");
    let (missing_plan, _) = build_transaction("missing-plan");
    let route = default_route();

    gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
        txs: vec![valid.into(), missing_plan.into()],
        routes: vec![route, route],
        plans: vec![default_plan()],
        plane: GossipPlane::Public,
    }));

    assert_eq!(
        gossiper.queue.queued_len(),
        1,
        "missing suffix plan metadata must not suppress aligned valid entries"
    );
}

#[test]
fn gossip_drops_batch_with_extra_routing_metadata() {
    let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
    let (extra_route_tx, _) = build_transaction("extra-route-metadata");
    let route = default_route();

    gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
        txs: vec![extra_route_tx.into()],
        routes: vec![route, route],
        plans: vec![default_plan()],
        plane: GossipPlane::Public,
    }));

    assert_eq!(
        gossiper.queue.queued_len(),
        0,
        "unpaired extra route metadata must reject the whole gossip frame"
    );

    let (extra_plan_tx, _) = build_transaction("extra-plan-metadata");
    gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
        txs: vec![extra_plan_tx.into()],
        routes: vec![route],
        plans: vec![default_plan(), default_plan()],
        plane: GossipPlane::Public,
    }));

    assert_eq!(
        gossiper.queue.queued_len(),
        0,
        "unpaired extra plan metadata must reject the whole gossip frame"
    );
}

#[test]
fn gossip_drops_owned_batch_above_transaction_count_limit() {
    let mut gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
    gossiper.gossip_size = NonZeroU32::new(1).expect("nonzero batch limit");
    let (first, _) = build_transaction("owned-count-limit-first");
    let (second, _) = build_transaction("owned-count-limit-second");
    let route = default_route();

    gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
        txs: vec![first.into(), second.into()],
        routes: vec![route, route],
        plans: vec![default_plan(), default_plan()],
        plane: GossipPlane::Public,
    }));

    assert_eq!(gossiper.queue.queued_len(), 0);
}

#[test]
fn gossip_drops_shared_batch_above_transaction_count_limit_before_materialization() {
    let mut gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
    gossiper.gossip_size = NonZeroU32::new(1).expect("nonzero batch limit");
    let (first, _) = build_transaction("shared-count-limit-first");
    let (second, _) = build_transaction("shared-count-limit-second");
    let route = default_route();
    let decoded = decode_gossip_message(&TransactionGossip {
        txs: vec![first.into(), second.into()],
        routes: vec![route, route],
        plans: vec![default_plan(), default_plan()],
        plane: GossipPlane::Public,
    });
    assert!(
        decoded
            .txs
            .iter()
            .all(|transaction| !transaction.is_entrypoint_materialized())
    );
    let message = Arc::new(decoded);
    let retained = Arc::clone(&message);

    gossiper.handle_transaction_gossip(message);

    assert_eq!(gossiper.queue.queued_len(), 0);
    assert!(
        retained
            .txs
            .iter()
            .all(|transaction| !transaction.is_entrypoint_materialized()),
        "count rejection must happen before entrypoint decoding"
    );
}

#[test]
fn shared_gossip_accepts_valid_prefix_when_route_metadata_is_short() {
    let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
    let (valid, _) = build_transaction("shared-valid-before-missing-route");
    let (missing_route, _) = build_transaction("shared-missing-route");
    let route = default_route();
    let decoded = decode_gossip_message(&TransactionGossip {
        txs: vec![
            lazy_gossip_transaction(&valid),
            lazy_gossip_transaction(&missing_route),
        ],
        routes: vec![route],
        plans: vec![default_plan(), default_plan()],
        plane: GossipPlane::Public,
    });
    assert!(!decoded.txs[1].is_entrypoint_materialized());

    let retained = handle_shared_gossip(&gossiper, decoded);

    assert_eq!(
        gossiper.queue.queued_len(),
        1,
        "shared route-short gossip must keep aligned valid entries"
    );
    assert!(
        !retained.txs[1].is_entrypoint_materialized(),
        "missing route metadata must drop before entrypoint materialization"
    );
}

#[test]
fn shared_gossip_accepts_valid_prefix_when_plan_metadata_is_short() {
    let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
    let (valid, _) = build_transaction("shared-valid-before-missing-plan");
    let (missing_plan, _) = build_transaction("shared-missing-plan");
    let route = default_route();
    let decoded = decode_gossip_message(&TransactionGossip {
        txs: vec![
            lazy_gossip_transaction(&valid),
            lazy_gossip_transaction(&missing_plan),
        ],
        routes: vec![route, route],
        plans: vec![default_plan()],
        plane: GossipPlane::Public,
    });
    assert!(!decoded.txs[1].is_entrypoint_materialized());

    let retained = handle_shared_gossip(&gossiper, decoded);

    assert_eq!(
        gossiper.queue.queued_len(),
        1,
        "shared plan-short gossip must keep aligned valid entries"
    );
    assert!(
        !retained.txs[1].is_entrypoint_materialized(),
        "missing plan metadata must drop before entrypoint materialization"
    );
}

#[test]
fn shared_gossip_drops_batch_with_extra_routing_metadata_without_materialization() {
    let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
    let (valid, _) = build_transaction("shared-extra-routing-metadata");
    let route = default_route();
    let decoded = decode_gossip_message(&TransactionGossip {
        txs: vec![lazy_gossip_transaction(&valid)],
        routes: vec![route],
        plans: vec![default_plan(), default_plan()],
        plane: GossipPlane::Public,
    });
    assert!(!decoded.txs[0].is_entrypoint_materialized());

    let retained = handle_shared_gossip(&gossiper, decoded);

    assert_eq!(
        gossiper.queue.queued_len(),
        0,
        "shared gossip with unpaired extra metadata must reject the whole frame"
    );
    assert!(
        !retained.txs[0].is_entrypoint_materialized(),
        "extra routing metadata must drop before entrypoint materialization"
    );
}

#[test]
fn gossip_drops_unknown_native_amx_participant_plan_but_keeps_valid_entry() {
    let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
    let (invalid, _) = build_transaction("unknown-native-amx-participant");
    let (valid, _) = build_transaction("valid-after-unknown-native-amx-participant");
    let route = default_route();
    let invalid_participant = RoutingDecision::new(LaneId::new(7), DataSpaceId::new(7));
    let invalid_plan = RoutingPlan::native_amx(
        RoutingDecision::default(),
        vec![crate::queue::RouteLeg::new(
            invalid_participant,
            crate::queue::RouteLegRole::Participant,
        )],
    );

    gossiper.handle_transaction_gossip(Arc::new(TransactionGossip {
        txs: vec![invalid.into(), valid.into()],
        routes: vec![route, route],
        plans: vec![invalid_plan, default_plan()],
        plane: GossipPlane::Public,
    }));

    assert_eq!(
        gossiper.queue.queued_len(),
        1,
        "catalog-invalid Native AMX participant plan must not suppress valid entries"
    );
}

#[test]
fn shared_gossip_drops_unknown_native_amx_participant_plan_without_materialization() {
    let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
    let (invalid, _) = build_transaction("shared-unknown-native-amx-participant");
    let (valid, _) = build_transaction("shared-valid-after-unknown-native-amx-participant");
    let route = default_route();
    let invalid_participant = RoutingDecision::new(LaneId::new(7), DataSpaceId::new(7));
    let invalid_plan = RoutingPlan::native_amx(
        RoutingDecision::default(),
        vec![crate::queue::RouteLeg::new(
            invalid_participant,
            crate::queue::RouteLegRole::Participant,
        )],
    );
    let decoded = decode_gossip_message(&TransactionGossip {
        txs: vec![
            lazy_gossip_transaction(&invalid),
            lazy_gossip_transaction(&valid),
        ],
        routes: vec![route, route],
        plans: vec![invalid_plan, default_plan()],
        plane: GossipPlane::Public,
    });
    assert!(!decoded.txs[0].is_entrypoint_materialized());

    let retained = handle_shared_gossip(&gossiper, decoded);

    assert_eq!(
        gossiper.queue.queued_len(),
        1,
        "shared invalid Native AMX participant plan must keep valid entries"
    );
    assert!(
        !retained.txs[0].is_entrypoint_materialized(),
        "catalog-invalid Native AMX participant plan must drop before materialization"
    );
}

#[test]
fn shared_gossip_drops_forged_native_amx_digest_without_materialization() {
    let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
    let (invalid, _) = build_transaction("shared-forged-native-amx-digest");
    let (valid, _) = build_transaction("shared-valid-after-forged-native-amx-digest");
    let route = default_route();
    let mut forged_plan = RoutingPlan::native_amx(
        RoutingDecision::default(),
        vec![crate::queue::RouteLeg::new(
            RoutingDecision::default(),
            crate::queue::RouteLegRole::Participant,
        )],
    );
    let RoutingPlan::NativeAmx(plan) = &mut forged_plan else {
        panic!("expected Native AMX plan");
    };
    plan.plan_digest = Hash::new(b"forged-gossip-native-amx-plan-digest");
    let decoded = decode_gossip_message(&TransactionGossip {
        txs: vec![
            lazy_gossip_transaction(&invalid),
            lazy_gossip_transaction(&valid),
        ],
        routes: vec![route, route],
        plans: vec![forged_plan, default_plan()],
        plane: GossipPlane::Public,
    });
    assert!(!decoded.txs[0].is_entrypoint_materialized());

    let retained = handle_shared_gossip(&gossiper, decoded);

    assert_eq!(
        gossiper.queue.queued_len(),
        1,
        "shared forged Native AMX digest must keep valid entries"
    );
    assert!(
        !retained.txs[0].is_entrypoint_materialized(),
        "forged Native AMX digest must drop before materialization"
    );
}

#[test]
fn shared_gossip_drops_duplicate_native_amx_participants_without_materialization() {
    let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
    let (invalid, _) = build_transaction("shared-duplicate-native-amx-participants");
    let (valid, _) = build_transaction("shared-valid-after-duplicate-native-amx-participants");
    let route = default_route();
    let canonical_plan = RoutingPlan::native_amx(
        RoutingDecision::default(),
        vec![crate::queue::RouteLeg::new(
            RoutingDecision::default(),
            crate::queue::RouteLegRole::Participant,
        )],
    );
    let RoutingPlan::NativeAmx(native_plan) = canonical_plan else {
        panic!("expected Native AMX plan");
    };
    let duplicate_participant = native_plan.participants[0];
    let duplicate_plan = RoutingPlan::NativeAmx(crate::queue::NativeAmxRoutingPlan {
        plan_digest: native_plan.plan_digest,
        coordinator: native_plan.coordinator,
        participants: vec![duplicate_participant, duplicate_participant],
    });
    let decoded = decode_gossip_message(&TransactionGossip {
        txs: vec![
            lazy_gossip_transaction(&invalid),
            lazy_gossip_transaction(&valid),
        ],
        routes: vec![route, route],
        plans: vec![duplicate_plan, default_plan()],
        plane: GossipPlane::Public,
    });
    assert!(!decoded.txs[0].is_entrypoint_materialized());

    let retained = handle_shared_gossip(&gossiper, decoded);

    assert_eq!(
        gossiper.queue.queued_len(),
        1,
        "shared duplicate Native AMX participants must keep valid entries"
    );
    assert!(
        !retained.txs[0].is_entrypoint_materialized(),
        "duplicate Native AMX participants must drop before materialization"
    );
}

#[test]
fn shared_gossip_drops_noncanonical_single_plan_without_materialization() {
    let gossiper = closed_test_gossiper(NonZeroU32::new(1).expect("nonzero resend ticks"));
    let (invalid, _) = build_transaction("shared-noncanonical-single-plan");
    let (valid, _) = build_transaction("shared-valid-after-noncanonical-single-plan");
    let route = default_route();
    let noncanonical_plan = RoutingPlan::Single(crate::queue::RouteLeg::new(
        RoutingDecision::default(),
        crate::queue::RouteLegRole::Participant,
    ));
    let decoded = decode_gossip_message(&TransactionGossip {
        txs: vec![
            lazy_gossip_transaction(&invalid),
            lazy_gossip_transaction(&valid),
        ],
        routes: vec![route, route],
        plans: vec![noncanonical_plan, default_plan()],
        plane: GossipPlane::Public,
    });
    assert!(!decoded.txs[0].is_entrypoint_materialized());

    let retained = handle_shared_gossip(&gossiper, decoded);

    assert_eq!(
        gossiper.queue.queued_len(),
        1,
        "shared noncanonical routing plan must keep valid entries"
    );
    assert!(
        !retained.txs[0].is_entrypoint_materialized(),
        "noncanonical routing plan must drop before materialization"
    );
}
