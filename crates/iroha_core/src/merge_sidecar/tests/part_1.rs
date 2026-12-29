use super::*;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::merge::{MergeQuorumCertificate, MergeSignerProof};

#[test]
fn runtime_limit_constructors_reject_degenerate_and_overflowing_geometry() {
    use iroha_config::parameters::defaults::sumeragi as defaults;

    let valid = MergeSidecarLimits::defaults();
    assert!(MergeSidecarTransport::with_limits(1, valid).is_ok());
    assert!(MergeSidecarTransport::with_limits(usize::MAX, valid).is_err());

    let sidecar_limits = |inbound_sessions,
                          inbound_sessions_per_peer,
                          inbound_bytes,
                          inbound_bytes_per_peer,
                          deferred_blocks,
                          request_timeout,
                          outbound_sessions,
                          outbound_bytes,
                          request_gates| {
        MergeSidecarLimits::new(
            NonZeroUsize::new(inbound_sessions).expect("non-zero fixture"),
            NonZeroUsize::new(inbound_sessions_per_peer).expect("non-zero fixture"),
            NonZeroUsize::new(inbound_bytes).expect("non-zero fixture"),
            NonZeroUsize::new(inbound_bytes_per_peer).expect("non-zero fixture"),
            NonZeroUsize::new(deferred_blocks).expect("non-zero fixture"),
            defaults::V2_MERGE_SIDECAR_FUTURE_BLOCK_DISTANCE,
            request_timeout,
            NonZeroUsize::new(outbound_sessions).expect("non-zero fixture"),
            NonZeroUsize::new(outbound_bytes).expect("non-zero fixture"),
            NonZeroUsize::new(request_gates).expect("non-zero fixture"),
        )
    };
    let minimum_inbound = 2 * MAX_MERGE_LEDGER_ENTRY_BYTES;
    assert!(
        sidecar_limits(
            1,
            1,
            minimum_inbound,
            minimum_inbound,
            2,
            Duration::from_secs(1),
            1,
            MAX_MERGE_LEDGER_ENTRY_BYTES,
            1,
        )
        .is_err()
    );
    assert!(
        sidecar_limits(
            2,
            3,
            minimum_inbound,
            minimum_inbound,
            2,
            Duration::from_secs(1),
            1,
            MAX_MERGE_LEDGER_ENTRY_BYTES,
            1,
        )
        .is_err()
    );
    assert!(
        sidecar_limits(
            2,
            2,
            minimum_inbound - 1,
            minimum_inbound - 1,
            2,
            Duration::from_secs(1),
            1,
            MAX_MERGE_LEDGER_ENTRY_BYTES,
            1,
        )
        .is_err()
    );
    assert!(
        sidecar_limits(
            2,
            2,
            minimum_inbound,
            minimum_inbound,
            1,
            Duration::from_secs(1),
            1,
            MAX_MERGE_LEDGER_ENTRY_BYTES,
            1,
        )
        .is_err()
    );
    assert!(
        sidecar_limits(
            2,
            2,
            minimum_inbound,
            minimum_inbound,
            2,
            Duration::ZERO,
            1,
            MAX_MERGE_LEDGER_ENTRY_BYTES,
            1,
        )
        .is_err()
    );
    assert!(
        sidecar_limits(
            2,
            2,
            minimum_inbound,
            minimum_inbound,
            2,
            Duration::from_secs(1),
            1,
            MAX_MERGE_LEDGER_ENTRY_BYTES - 1,
            1,
        )
        .is_err()
    );
    assert!(
        sidecar_limits(
            2,
            2,
            minimum_inbound,
            minimum_inbound,
            2,
            Duration::from_secs(1),
            2,
            MAX_MERGE_LEDGER_ENTRY_BYTES,
            1,
        )
        .is_err()
    );

    let metadata_headroom =
        iroha_config::parameters::defaults::sumeragi::V2_MERGE_SIGNING_GUARD_METADATA_HEADROOM_BYTES;
    let minimum_record = MAX_MERGE_LEDGER_ENTRY_BYTES + metadata_headroom;
    assert!(
        MergeSigningGuardLimits::new(
            NonZeroUsize::new(1).expect("non-zero fixture"),
            NonZeroUsize::new(minimum_record - 1).expect("non-zero fixture"),
            NonZeroUsize::new(minimum_record + metadata_headroom).expect("non-zero fixture"),
        )
        .is_err()
    );
    assert!(
        MergeSigningGuardLimits::new(
            NonZeroUsize::new(1).expect("non-zero fixture"),
            NonZeroUsize::new(minimum_record).expect("non-zero fixture"),
            NonZeroUsize::new(minimum_record + metadata_headroom - 1).expect("non-zero fixture"),
        )
        .is_err()
    );
    assert!(
        MergeSigningGuardLimits::new(
            NonZeroUsize::new(1).expect("non-zero fixture"),
            NonZeroUsize::MAX,
            NonZeroUsize::MAX,
        )
        .is_err()
    );
}

#[test]
fn server_capacity_geometry_separates_streams_gates_and_attempts() {
    let limits = MergeSidecarLimits::defaults();
    let roster_capacity = 3;
    let source_capacity = 2;
    let transport = MergeSidecarTransport::with_limits_and_server_stream_capacity(
        source_capacity,
        limits,
        roster_capacity,
        unbound_test_merge_sidecar_roster_digest(),
    )
    .expect("bounded split server geometry");
    let expected_gates = roster_capacity * limits.inbound_sessions_per_peer;
    assert_eq!(transport.server_stream_capacity, roster_capacity);
    assert_eq!(transport.server_request_gate_capacity, expected_gates);
    assert_eq!(
        transport.server_request_attempt_capacity,
        expected_gates * source_capacity
    );
    assert!(
        MergeSidecarTransport::with_limits_and_server_stream_capacity(
            source_capacity,
            limits,
            0,
            unbound_test_merge_sidecar_roster_digest(),
        )
        .is_err()
    );
    assert!(
        MergeSidecarTransport::with_limits_and_server_stream_capacity(
            source_capacity,
            limits,
            MAX_CERTIFIED_MERGE_SEMANTIC_PEERS + 1,
            unbound_test_merge_sidecar_roster_digest(),
        )
        .is_err()
    );
}

#[test]
fn authenticated_source_quota_rejects_origin_churn_and_preserves_other_source() {
    let (_, _, _, base, now) = start_session(1, 1);
    let responder = base.responder.clone();
    let hub_a = peer(b"source quota hub a");
    let hub_b = peer(b"source quota hub b");
    let first_requester = peer(b"source quota first requester");
    let second_requester = peer(b"source quota second requester");
    let source_capacity = 2;
    let mut limits = MergeSidecarLimits::defaults();
    limits.outbound_sessions_per_source = 1;
    limits.server_request_gates_per_source = 2;
    let mut transport = MergeSidecarTransport::with_limits_and_server_stream_capacity(
        source_capacity,
        limits,
        2,
        unbound_test_merge_sidecar_roster_digest(),
    )
    .expect("bounded authenticated-source geometry");
    let mut routes =
        NetworkReplyRouteTestFixture::with_source_capacity(hub_a.clone(), source_capacity);

    for sequence in 1..=limits.server_request_gates_per_source {
        let mut request = routed_server_request(
            &base,
            first_requester.clone(),
            b"source quota first request",
            1,
        );
        request.semantic_sequence =
            semantic_sequence(u64::try_from(sequence).expect("bounded sequence"));
        request.bind_canonical_request_id();
        let route = routes.mint(first_requester.clone());
        transport
            .admit_server_request(&first_requester, &request, Some(&route), &responder, now)
            .expect("authenticated source stays inside its gate quota");
        let selected = next_materialization(&mut transport, now);
        transport.cancel_unmaterialized_server_request(&selected.requester, &selected.request);
    }
    let mut over_pair = routed_server_request(
        &base,
        first_requester.clone(),
        b"source quota over request",
        1,
    );
    over_pair.semantic_sequence = semantic_sequence(3);
    over_pair.bind_canonical_request_id();
    let over_route = routes.mint(first_requester.clone());
    assert!(matches!(
        transport.admit_server_request(
            &first_requester,
            &over_pair,
            Some(&over_route),
            &responder,
            now,
        ),
        Err(MergeSidecarError::Capacity("server request rate gate"))
    ));

    let origin_churn = routed_server_request(
        &base,
        second_requester.clone(),
        b"source quota origin churn request",
        1,
    );
    let same_hub_route = routes.mint(second_requester.clone());
    assert!(matches!(
        transport.admit_server_request(
            &second_requester,
            &origin_churn,
            Some(&same_hub_route),
            &responder,
            now,
        ),
        Err(MergeSidecarError::Capacity("server request rate gate"))
    ));

    let other_hub_route = routes.mint_via(second_requester.clone(), hub_b);
    transport
        .admit_server_request(
            &second_requester,
            &origin_churn,
            Some(&other_hub_route),
            &responder,
            now,
        )
        .expect("independent authenticated source retains its own gate quota");
    let source_a = ServerRequestSource::Authenticated(over_route.source_key());
    let source_b = ServerRequestSource::Authenticated(other_hub_route.source_key());
    assert_eq!(
        transport.source_gate_count(&source_a),
        limits.server_request_gates_per_source
    );
    assert_eq!(transport.source_gate_count(&source_b), 1);
    assert_eq!(transport.server_request_gates.len(), 3);
    assert_eq!(transport.server_gate_attempt_count(), 3);
}

fn peer(label: &[u8]) -> PeerId {
    PeerId::new(
        KeyPair::try_from_seed(label.to_vec(), Algorithm::BlsNormal)
            .expect("derive test key")
            .public_key()
            .clone(),
    )
}

fn read_lifecycle_pair(
    transport: &MergeSidecarTransport,
) -> (
    MergeSidecarLifecycleSnapshotV3,
    MergeSidecarLifecycleRootHighWaterV3,
) {
    transport
        .lifecycle_journal
        .as_ref()
        .expect("durable transport owns its lifecycle journal")
        .load_pair_strict()
        .expect("read an exact lifecycle state/root pair")
}

fn install_lifecycle_pair(
    journal: &MergeSidecarLifecycleJournal,
    mut snapshot: MergeSidecarLifecycleSnapshotV3,
) -> MergeSidecarLifecycleRootHighWaterV3 {
    snapshot.payload_hash = HashOf::new(&snapshot.payload);
    let marker = MergeSidecarLifecycleRootHighWaterV3::new(&snapshot);
    fs::write(
        journal.state_path_for_generation(snapshot.payload.root_generation),
        norito::to_bytes(&snapshot).expect("encode lifecycle test state"),
    )
    .expect("install lifecycle test state");
    MergeSidecarLifecycleJournal::sync_directory(&journal.directory)
        .expect("sync lifecycle test state");
    fs::write(
        journal.root_high_water_path(),
        norito::to_bytes(&marker).expect("encode lifecycle test root high-water"),
    )
    .expect("install lifecycle test root high-water");
    MergeSidecarLifecycleJournal::sync_directory(&journal.store_root)
        .expect("sync lifecycle test root high-water");
    marker
}

fn stream_epoch(value: u64) -> CertifiedMergeSidecarStreamEpochV1 {
    CertifiedMergeSidecarStreamEpochV1(
        NonZeroU64::new(value).expect("test stream epoch must be non-zero"),
    )
}

fn service_generation(value: u64) -> CertifiedMergeSidecarServiceGenerationV1 {
    CertifiedMergeSidecarServiceGenerationV1(
        NonZeroU64::new(value).expect("test service generation must be non-zero"),
    )
}

fn semantic_sequence(value: u64) -> CertifiedMergeSidecarSemanticSequenceV1 {
    CertifiedMergeSidecarSemanticSequenceV1(
        NonZeroU64::new(value).expect("test semantic sequence must be non-zero"),
    )
}

#[test]
fn semantic_sequence_norito_decode_rejects_zero() {
    let mut bytes = semantic_sequence(1).encode();
    let payload = bytes
        .len()
        .checked_sub(std::mem::size_of::<u64>())
        .expect("encoded semantic sequence contains its u64 payload");
    bytes[payload..].fill(0);

    assert!(matches!(
        CertifiedMergeSidecarSemanticSequenceV1::decode(&mut bytes.as_slice()),
        Err(norito::core::Error::InvalidNonZero)
    ));
}

fn successor_stream_epoch(
    epoch: CertifiedMergeSidecarStreamEpochV1,
) -> CertifiedMergeSidecarStreamEpochV1 {
    stream_epoch(
        epoch
            .get()
            .checked_add(1)
            .expect("test stream epoch has a successor"),
    )
}

fn generation_hint_for_request(
    request: &CertifiedMergeSidecarRequestV1,
    current_generation: CertifiedMergeSidecarServiceGenerationV1,
) -> CertifiedMergeSidecarGenerationHintV1 {
    let mut hint = CertifiedMergeSidecarGenerationHintV1 {
        version: CERTIFIED_MERGE_SIDECAR_VERSION_V1,
        observed_generation: request.service_generation,
        current_generation,
        observed_message_hash: HashOf::new(request).into(),
        hint_id: Hash::prehashed([0; Hash::LENGTH]),
        requester: request.requester.clone(),
        responder: request.responder.clone(),
    };
    hint.bind_canonical_hint_id();
    hint
}

fn close_for_request(request: &CertifiedMergeSidecarRequestV1) -> CertifiedMergeSidecarCloseV1 {
    let mut close = CertifiedMergeSidecarCloseV1 {
        version: request.version,
        service_generation: request.service_generation,
        stream_epoch: request.stream_epoch,
        closed_through: request.semantic_sequence.get(),
        close_id: Hash::prehashed([0; Hash::LENGTH]),
        requester: request.requester.clone(),
        responder: request.responder.clone(),
    };
    close.bind_canonical_close_id();
    close
}

fn signing_candidate(context: &MergeSigningContextV1, label: &[u8]) -> MergeLedgerCandidate {
    MergeLedgerCandidate {
        version: MergeLedgerCandidate::VERSION,
        epoch_id: context.epoch_id,
        view: context.view,
        carrier_height: context.carrier_height,
        carrier_parent_hash: context.parent_hash,
        lane_catalog_hash: Hash::new_from_chunks(&[b"catalog", label]),
        active_lanes: Vec::new(),
        incarnation_root: Hash::new_from_chunks(&[b"incarnations", label]),
        activation_root: Hash::new_from_chunks(&[b"activations", label]),
        lane_snapshots: Vec::new(),
        execution_batch: None,
        lane_drain_certificates: Vec::new(),
        queue_plan_admissions: Vec::new(),
        global_state_root: Hash::new_from_chunks(&[b"state", label]),
    }
}

fn reference(encoded_len: usize, holders: usize) -> CertifiedMergeLedgerReference {
    let validator_set = (0..holders)
        .map(|index| peer(format!("holder-{index}").as_bytes()))
        .collect::<Vec<_>>();
    let bitmap_len = validator_set.len().div_ceil(8);
    let mut bitmap = vec![0_u8; bitmap_len];
    for index in 0..validator_set.len() {
        bitmap[index / 8] |= 1 << (index % 8);
    }
    CertifiedMergeLedgerReference {
        version: 1,
        entry_hash: HashOf::from_untyped_unchecked(Hash::new(b"entry")),
        encoded_len: encoded_len as u64,
        epoch_id: 7,
        execution_batch_hash: None,
        entrypoint_count: None,
        entrypoint_merkle_root: None,
        result_merkle_root: None,
        base_state_height: None,
        base_state_hash: None,
        merge_qc: MergeQuorumCertificate::new(
            3,
            7,
            2,
            HashOf::from_untyped_unchecked(Hash::new(b"carrier-parent")),
            Hash::new(b"chain"),
            1,
            HashOf::new(&validator_set),
            validator_set,
            bitmap,
            Vec::<MergeSignerProof>::new(),
            vec![0; 96],
            Hash::new(b"message"),
        ),
    }
}

fn start_session(
    len: usize,
    holders: usize,
) -> (
    MergeSidecarTransport,
    PeerId,
    CertifiedMergeLedgerReference,
    CertifiedMergeSidecarRequestV1,
    Instant,
) {
    let now = Instant::now();
    let requester = peer(b"requester");
    let reference = reference(len, holders);
    let block_hash = HashOf::from_untyped_unchecked(Hash::new(b"block"));
    let mut transport = MergeSidecarTransport::new();
    let post = transport
        .defer_block(block_hash, 2, 0, reference.clone(), &requester, 1, now)
        .expect("defer")
        .expect("request");
    let CertifiedMergeSidecarMessage::Request(request) = Arc::unwrap_or_clone(post.message) else {
        panic!("expected request")
    };
    (transport, requester, reference, request, now)
}

fn chunks(
    request: &CertifiedMergeSidecarRequestV1,
    bytes: &[u8],
) -> Vec<CertifiedMergeSidecarChunkV1> {
    let count = bytes.len().div_ceil(MAX_CERTIFIED_MERGE_CHUNK_BYTES);
    bytes
        .chunks(MAX_CERTIFIED_MERGE_CHUNK_BYTES)
        .enumerate()
        .map(|(index, chunk)| CertifiedMergeSidecarChunkV1 {
            version: CERTIFIED_MERGE_SIDECAR_VERSION_V1,
            service_generation: request.service_generation,
            stream_epoch: request.stream_epoch,
            semantic_sequence: request.semantic_sequence,
            request_id: request.request_id,
            entry_hash: request.entry_hash,
            encoded_len: request.encoded_len,
            epoch_id: request.epoch_id,
            reference_digest: request.reference_digest,
            requester: request.requester.clone(),
            responder: request.responder.clone(),
            chunk_index: index as u32,
            chunk_count: count as u32,
            bytes: chunk.to_vec(),
        })
        .collect()
}

fn reply_chunk_admission(post: &MergeSidecarPost) -> CertifiedMergeSidecarChunkAdmission {
    reply_chunk_admission_at_attempt(post, 0)
}

fn reply_chunk_admission_at_attempt(
    post: &MergeSidecarPost,
    reply_writer_timeout_attempt: u8,
) -> CertifiedMergeSidecarChunkAdmission {
    let route = post
        .reply_route
        .as_ref()
        .expect("response chunk must retain its authenticated reply route");
    let CertifiedMergeSidecarMessage::Chunk(_) = post.message.as_ref() else {
        panic!("expected a certified merge-sidecar response chunk")
    };
    let canonical_post = Post {
        data: crate::NetworkMessage::CertifiedMergeSidecar(Arc::clone(&post.message)),
        peer_id: post.peer.clone(),
        priority: Priority::High,
    };
    let (mut flush_control, flush_ack) = NetworkReplyFlushAckTestFixture::for_reply_at_attempt(
        &canonical_post,
        route,
        reply_writer_timeout_attempt,
    );
    assert!(flush_control.flush(), "publish exact test writer flush");
    let mut admission = CertifiedMergeSidecarChunkAdmission::from_admitted_reply(
        &canonical_post,
        route,
        0,
        1,
        flush_ack.identity(),
    )
    .expect("bind exact admitted response chunk");
    let trace = crate::sumeragi::v2_worker::reliable_flush_trace_projection(
        &admission,
        iroha_p2p::network::NetworkReplyFlushAckStatus::Flushed,
        1,
        0,
        0,
        1,
        1,
    )
    .expect("project a successful worker flush for the test admission");
    assert!(production_reliable_flush_trace_refines_outbound_ownership_kernel(trace));
    admission
        .bind_confirmed_worker_trace(trace)
        .expect("bind the kernel-accepted test worker transition once");
    admission
}

fn acknowledge_reply_chunk(
    server: &mut MergeSidecarTransport,
    post: &MergeSidecarPost,
    now: Instant,
) -> bool {
    server
        .acknowledge_outbound_chunk(&reply_chunk_admission(post), now)
        .expect("acknowledge exact admitted response chunk")
}

fn routed_server_request(
    base: &CertifiedMergeSidecarRequestV1,
    requester: PeerId,
    _request_label: &[u8],
    encoded_len: usize,
) -> CertifiedMergeSidecarRequestV1 {
    let mut request = base.clone();
    request.requester = requester;
    request.semantic_sequence = semantic_sequence(1);
    request.closed_through = 0;
    request.encoded_len = encoded_len as u64;
    request.bind_canonical_request_id();
    request
}

fn admit_request(
    server: &mut MergeSidecarTransport,
    requester: &PeerId,
    request: &CertifiedMergeSidecarRequestV1,
    route: Option<&NetworkReplyRoute>,
    responder: &PeerId,
    now: Instant,
) -> ServerRequestAdmission {
    server
        .admit_server_request(requester, request, route, responder, now)
        .expect("admit fixture server request")
}

fn admit_materialize(
    server: &mut MergeSidecarTransport,
    request: &CertifiedMergeSidecarRequestV1,
    route: Option<&NetworkReplyRoute>,
    now: Instant,
) {
    assert!(matches!(
        admit_request(
            server,
            &request.requester,
            request,
            route,
            &request.responder,
            now,
        ),
        ServerRequestAdmission::Materialize
    ));
}

fn enqueue_test_response(
    server: &mut MergeSidecarTransport,
    request: CertifiedMergeSidecarRequestV1,
    route: Option<NetworkReplyRoute>,
    bytes: Vec<u8>,
    now: Instant,
) {
    server
        .enqueue_response(request, route, bytes, now)
        .expect("materialize fixture response")
}

fn durable_transport(root: &std::path::Path, limits: MergeSidecarLimits) -> MergeSidecarTransport {
    MergeSidecarTransport::open_durable(root, DEFAULT_REPLY_SOURCE_CAPACITY, limits)
        .expect("open fixture lifecycle journal")
}

fn default_durable_transport(root: &std::path::Path) -> MergeSidecarTransport {
    durable_transport(root, MergeSidecarLimits::defaults())
}

fn assert_durable_lifecycle_error(
    root: &std::path::Path,
    limits: MergeSidecarLimits,
    expected: &str,
) {
    assert!(matches!(
        MergeSidecarTransport::open_durable(root, DEFAULT_REPLY_SOURCE_CAPACITY, limits),
        Err(MergeSidecarError::LifecycleJournal(ref error)) if error.contains(expected)
    ));
}

fn lifecycle_snapshot(transport: &MergeSidecarTransport) -> MergeSidecarLifecycleSnapshotV3 {
    transport
        .lifecycle_snapshot()
        .expect("snapshot fixture lifecycle state")
}

fn drain_one(server: &mut MergeSidecarTransport, now: Instant) -> MergeSidecarPost {
    server
        .drain_outbound_chunks(1, now)
        .pop()
        .expect("drain one fixture response")
}

fn drain_one_durable(server: &mut MergeSidecarTransport, now: Instant) -> MergeSidecarPost {
    server
        .drain_outbound_chunks_durable(1, now)
        .expect("persist one fixture response drain")
        .pop()
        .expect("drain one durable fixture response")
}

fn next_materialization(
    server: &mut MergeSidecarTransport,
    now: Instant,
) -> ServerRequestMaterialization {
    server
        .next_server_request_materialization(now)
        .expect("inspect fixture materialization queue")
        .expect("fixture has a materialization candidate")
}

fn persist_lifecycle(transport: &mut MergeSidecarTransport) {
    transport
        .persist_lifecycle_state()
        .expect("persist fixture lifecycle state");
}

#[test]
fn responder_roster_digest_is_order_and_duplicate_independent() {
    let first = peer(b"canonical roster first");
    let second = peer(b"canonical roster second");
    let replacement = peer(b"canonical roster replacement");
    assert_eq!(
        canonical_merge_sidecar_roster_digest(&[second.clone(), first.clone(), second.clone(),]),
        canonical_merge_sidecar_roster_digest(&[first.clone(), second.clone()])
    );
    assert_ne!(
        canonical_merge_sidecar_roster_digest(&[first.clone(), second]),
        canonical_merge_sidecar_roster_digest(&[first, replacement])
    );
}

#[test]
fn same_roster_identity_preserves_server_state_and_changed_size_rolls_once() {
    let (_, requester, _, request, now) = start_session(1, 1);
    let local_peer = request.responder.clone();
    let source_capacity = 2;
    let limits = MergeSidecarLimits::defaults();
    let initial_roster = vec![requester.clone()];
    let grown_roster = vec![
        requester.clone(),
        peer(b"grown roster second"),
        peer(b"grown roster third"),
    ];
    let shrunk_roster = vec![requester.clone(), peer(b"shrunk roster replacement")];
    let initial_digest = canonical_merge_sidecar_roster_digest(&initial_roster);
    let grown_digest = canonical_merge_sidecar_roster_digest(&grown_roster);
    let shrunk_digest = canonical_merge_sidecar_roster_digest(&shrunk_roster);
    let mut transport = MergeSidecarTransport::with_limits_and_server_stream_capacity(
        source_capacity,
        limits,
        initial_roster.len(),
        initial_digest.clone(),
    )
    .expect("construct the initial roster geometry");
    admit_materialize(&mut transport, &request, None, now);

    let mut transport = transport
        .rehydrate_with_exact_geometry(
            source_capacity,
            limits,
            initial_roster.len(),
            initial_digest,
            now,
        )
        .expect("an equal roster identity retains process-local state");
    assert_eq!(
        transport.server_service_generation,
        CertifiedMergeSidecarServiceGenerationV1::INITIAL
    );
    assert_eq!(transport.server_streams.len(), 1);
    assert_eq!(transport.server_request_gates.len(), 1);

    transport.cancel_unmaterialized_server_request(&requester, &request);
    assert!(matches!(
        transport.transition_server_service_generation(grown_roster.len(), grown_digest.clone(),),
        Err(MergeSidecarError::Capacity(
            "server semantic requester geometry"
        ))
    ));
    let close = close_for_request(&request);
    transport
        .admit_server_close(&requester, &close, None, &local_peer)
        .expect("the exact close makes the old roster stream terminal");
    assert_eq!(transport.drain_closed_server_prefixes().len(), 1);
    transport.confirm_closed_server_prefix_handoff();
    let transport = transport
        .rehydrate_with_exact_geometry(
            source_capacity,
            limits,
            grown_roster.len(),
            grown_digest,
            now,
        )
        .expect("growing to a different roster advances one generation");
    assert_eq!(transport.server_service_generation, service_generation(2));
    assert_eq!(transport.server_stream_capacity, grown_roster.len());
    assert_eq!(
        transport.server_request_gate_capacity,
        grown_roster.len() * limits.inbound_sessions_per_peer
    );
    assert_eq!(
        transport.server_request_attempt_capacity,
        grown_roster.len() * limits.inbound_sessions_per_peer * source_capacity
    );
    assert!(transport.server_streams.is_empty());
    assert!(transport.server_request_gates.is_empty());

    let mut transport = transport;
    assert_eq!(transport.drain_closed_server_prefixes().len(), 1);
    transport.confirm_closed_server_prefix_handoff();
    let transport = transport
        .rehydrate_with_exact_geometry(
            source_capacity,
            limits,
            shrunk_roster.len(),
            shrunk_digest.clone(),
            now,
        )
        .expect("shrinking to another roster advances exactly once");
    assert_eq!(transport.server_service_generation, service_generation(3));
    assert_eq!(transport.server_stream_capacity, shrunk_roster.len());
    assert_eq!(
        transport.server_request_gate_capacity,
        shrunk_roster.len() * limits.inbound_sessions_per_peer
    );
    assert_eq!(
        transport.server_request_attempt_capacity,
        shrunk_roster.len() * limits.inbound_sessions_per_peer * source_capacity
    );

    assert!(matches!(
        transport.rehydrate_with_exact_geometry(source_capacity, limits, 1, shrunk_digest, now,),
        Err(MergeSidecarError::Capacity(
            "merge-sidecar retained-height roster capacity drift"
        ))
    ));
}

#[test]
fn same_cardinality_roster_replacement_reclaims_inactive_output_and_preserves_requester_state() {
    let (_, _, _, base, now) = start_session(1, 1);
    let local_peer = base.responder.clone();
    let stable = peer(b"same-cardinality stable roster peer");
    let retained_requester = stable.clone();
    let retired_roster_peer = peer(b"same-cardinality retired roster peer");
    let replacement = peer(b"same-cardinality replacement roster peer");
    let old_roster = vec![stable.clone(), retired_roster_peer];
    let new_roster = vec![stable, replacement];
    let old_digest = canonical_merge_sidecar_roster_digest(&old_roster);
    let new_digest = canonical_merge_sidecar_roster_digest(&new_roster);
    assert_ne!(old_digest, new_digest);

    let source_capacity = 2;
    let limits = MergeSidecarLimits::defaults();
    let mut server = MergeSidecarTransport::with_limits_and_server_stream_capacity(
        source_capacity,
        limits,
        old_roster.len(),
        old_digest,
    )
    .expect("construct the old same-cardinality roster");

    let requester_side_reference = reference(1, 1);
    let requester_side_key = (
        requester_side_reference.entry_hash,
        certified_merge_reference_digest(&requester_side_reference),
    );
    let requester_side_local_peer = peer(b"requester-side local peer");
    let requester_side_post = server
        .defer_block(
            HashOf::from_untyped_unchecked(Hash::new(b"same-cardinality requester-side block")),
            2,
            0,
            requester_side_reference,
            &requester_side_local_peer,
            1,
            now,
        )
        .expect("retain an inbound requester-side assembly")
        .expect("emit its first request");
    let CertifiedMergeSidecarMessage::Request(requester_side_request) =
        Arc::unwrap_or_clone(requester_side_post.message)
    else {
        panic!("requester-side state emits a request")
    };
    let requester_streams_before = lifecycle_snapshot(&server).payload.request_streams;
    let next_stream_epoch_before = server.next_stream_epoch;

    let request = routed_server_request(
        &base,
        retained_requester.clone(),
        b"same-cardinality old request",
        1,
    );
    let hub = peer(b"same-cardinality reply hub");
    let mut routes = NetworkReplyRouteTestFixture::with_source_capacity(hub, source_capacity);
    let route = routes.mint(retained_requester.clone());
    admit_materialize(&mut server, &request, Some(&route), now);
    enqueue_test_response(
        &mut server,
        request.clone(),
        Some(route.clone()),
        vec![0x51],
        now,
    );
    assert_eq!(server.outbound.len(), 1);
    assert!(routes.retire(&route));
    assert!(matches!(
        server.transition_server_service_generation(new_roster.len(), new_digest.clone(),),
        Err(MergeSidecarError::Capacity(
            "server semantic requester geometry"
        ))
    ));
    assert_eq!(
        server.server_service_generation,
        CertifiedMergeSidecarServiceGenerationV1::INITIAL
    );
    assert_eq!(server.outbound.len(), 1);

    let close = close_for_request(&request);
    server
        .admit_server_close(&retained_requester, &close, None, &local_peer)
        .expect("an authenticated close terminally releases inactive old-roster output");
    assert_eq!(server.drain_closed_server_prefixes().len(), 1);
    server.confirm_closed_server_prefix_handoff();

    let mut transitioned = server
        .rehydrate_with_exact_geometry(
            source_capacity,
            limits,
            new_roster.len(),
            new_digest.clone(),
            now,
        )
        .expect("closed inactive output permits the roster transition");
    assert_eq!(
        transitioned.server_service_generation,
        service_generation(2)
    );
    assert_eq!(transitioned.server_roster_digest, new_digest);
    assert_eq!(transitioned.server_stream_capacity, old_roster.len());
    assert!(transitioned.server_streams.is_empty());
    assert!(transitioned.server_request_gates.is_empty());
    assert!(transitioned.outbound.is_empty());
    assert!(transitioned.outbound_order.is_empty());
    assert_eq!(transitioned.next_stream_epoch, next_stream_epoch_before);
    assert_eq!(
        lifecycle_snapshot(&transitioned).payload.request_streams,
        requester_streams_before
    );
    let retained_inbound = transitioned
        .inbound
        .get(&requester_side_key)
        .expect("roster transition preserves the inbound assembly");
    assert_eq!(
        retained_inbound.current.as_ref().map(|attempt| attempt.id),
        Some(requester_side_request.request_id)
    );

    assert_eq!(
        transitioned.drain_closed_server_prefixes(),
        vec![CertifiedMergeSidecarClosedPrefix {
            requester: retained_requester.clone(),
            service_generation: CertifiedMergeSidecarServiceGenerationV1::INITIAL,
            stream_epoch: request.stream_epoch,
            closed_through: request.semantic_sequence.get(),
        }]
    );
    let mut stale_routes =
        NetworkReplyRouteTestFixture::new(peer(b"roster transition stale reply hub"));
    let stale_route = stale_routes.mint(retained_requester.clone());
    let admission = transitioned
        .admit_server_request(
            &retained_requester,
            &request,
            Some(&stale_route),
            &local_peer,
            now,
        )
        .expect("the old-roster request receives the successor fence");
    let ServerRequestAdmission::GenerationHint(post) = admission else {
        panic!("stale old-roster traffic must receive a generation Hint")
    };
    let CertifiedMergeSidecarMessage::GenerationHint(hint) = post.message.as_ref() else {
        panic!("stale old-roster traffic must not allocate output")
    };
    assert_eq!(hint.observed_generation, request.service_generation);
    assert_eq!(hint.current_generation, service_generation(2));
    assert_eq!(hint.observed_message_hash, HashOf::new(&request).into());
    assert!(
        post.reply_route
            .as_ref()
            .is_some_and(|route| route.same_delivery(&stale_route))
    );
    assert!(transitioned.server_streams.is_empty());
    assert!(transitioned.server_request_gates.is_empty());
    assert!(transitioned.outbound.is_empty());
}

#[test]
fn roster_transition_rejects_authorized_or_active_output() {
    let (_, requester, _, request, now) = start_session(1, 1);
    let old_roster = vec![requester.clone()];
    let new_roster = vec![peer(b"active-output replacement requester")];
    let old_digest = canonical_merge_sidecar_roster_digest(&old_roster);
    let new_digest = canonical_merge_sidecar_roster_digest(&new_roster);
    let source_capacity = 2;
    let limits = MergeSidecarLimits::defaults();
    let mut routes = NetworkReplyRouteTestFixture::with_source_capacity(
        peer(b"active-output reply hub"),
        source_capacity,
    );
    let route = routes.mint(requester.clone());
    let mut server = MergeSidecarTransport::with_limits_and_server_stream_capacity(
        source_capacity,
        limits,
        old_roster.len(),
        old_digest.clone(),
    )
    .expect("construct the active-output roster fixture");
    admit_materialize(&mut server, &request, Some(&route), now);

    assert!(matches!(
        server.transition_server_service_generation(new_roster.len(), new_digest.clone()),
        Err(MergeSidecarError::Capacity(
            "server semantic requester geometry"
        ))
    ));
    assert_eq!(
        server.server_service_generation,
        CertifiedMergeSidecarServiceGenerationV1::INITIAL
    );
    assert_eq!(server.server_roster_digest, old_digest);
    assert_eq!(server.server_request_gates.len(), 1);
    assert!(server.outbound.is_empty());

    enqueue_test_response(&mut server, request, Some(route), vec![0x61], now);
    assert!(matches!(
        server.transition_server_service_generation(new_roster.len(), new_digest.clone()),
        Err(MergeSidecarError::Capacity(
            "server semantic requester geometry"
        ))
    ));
    assert_eq!(
        server.server_service_generation,
        CertifiedMergeSidecarServiceGenerationV1::INITIAL
    );
    assert_eq!(server.server_roster_digest, old_digest);
    assert_eq!(server.outbound.len(), 1);
    assert!(matches!(
        server.transition_server_service_generation_after_exact_output_fence(
            new_roster.len(),
            new_digest,
        ),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("requires a durable lifecycle journal")
    ));
    assert_eq!(
        server.server_service_generation,
        CertifiedMergeSidecarServiceGenerationV1::INITIAL
    );
    assert_eq!(server.server_roster_digest, old_digest);
    assert_eq!(server.server_request_gates.len(), 1);
    assert_eq!(server.outbound.len(), 1);
}

#[test]
fn durable_roster_replacement_restores_prior_geometry_then_fences_once() {
    let temp = tempfile::tempdir().expect("temp dir");
    let now = Instant::now();
    let source_capacity = 2;
    let limits = MergeSidecarLimits::defaults();
    let retained_requester = peer(b"durable retained roster requester");
    let old_roster = vec![
        retained_requester.clone(),
        peer(b"durable retired roster requester"),
    ];
    let new_roster = vec![
        retained_requester.clone(),
        peer(b"durable replacement roster requester"),
        peer(b"durable grown roster requester"),
    ];
    let old_digest = canonical_merge_sidecar_roster_digest(&old_roster);
    let new_digest = canonical_merge_sidecar_roster_digest(&new_roster);
    let mut server = MergeSidecarTransport::open_durable_with_server_stream_capacity(
        temp.path(),
        source_capacity,
        limits,
        old_roster.len(),
        old_digest.clone(),
    )
    .expect("open the old durable roster");

    let requester_side_local_peer = peer(b"durable roster requester-side local peer");
    let requester_side_post = server
        .defer_block(
            HashOf::from_untyped_unchecked(Hash::new(b"durable roster requester-side block")),
            2,
            0,
            reference(1, 1),
            &requester_side_local_peer,
            1,
            now,
        )
        .expect("persist requester-side lifecycle")
        .expect("emit the requester-side occurrence");
    let CertifiedMergeSidecarMessage::Request(requester_side_request) =
        Arc::unwrap_or_clone(requester_side_post.message)
    else {
        panic!("requester-side lifecycle emits a request")
    };
    server
        .release_unsent_request(&requester_side_request)
        .expect("persist a terminal requester-side occurrence");
    let requester_streams_before = lifecycle_snapshot(&server).payload.request_streams;

    let (_, _, _, base, _) = start_session(1, 1);
    let local_peer = base.responder.clone();
    let old_request = routed_server_request(
        &base,
        retained_requester.clone(),
        b"durable old-roster request",
        1,
    );
    let mut routes = NetworkReplyRouteTestFixture::with_source_capacity(
        peer(b"durable roster reply hub"),
        source_capacity,
    );
    let route = routes.mint(retained_requester.clone());
    admit_materialize(&mut server, &old_request, Some(&route), now);
    persist_lifecycle(&mut server);
    let predecessor_snapshot = lifecycle_snapshot(&server);
    let predecessor_root_path = server.lifecycle_root_high_water_path_for_test();
    let predecessor_root =
        fs::read(&predecessor_root_path).expect("read the active predecessor V3 root");
    drop(server);

    let mut restarted = MergeSidecarTransport::open_durable_with_server_stream_capacity(
        temp.path(),
        source_capacity,
        limits,
        new_roster.len(),
        new_digest.clone(),
    )
    .expect("restart fences active predecessor ownership into the certified new roster");
    assert_eq!(restarted.server_service_generation, service_generation(2));
    assert_eq!(restarted.server_roster_digest, new_digest.clone());
    assert_eq!(restarted.server_stream_capacity, new_roster.len());
    assert!(restarted.server_streams.is_empty());
    assert!(restarted.server_request_gates.is_empty());
    assert!(restarted.outbound.is_empty());
    assert!(restarted.outbound_order.is_empty());
    assert!(restarted.pending_server_closures.is_empty());
    assert!(!restarted.server_closure_handoff_pending);
    let successor_snapshot = lifecycle_snapshot(&restarted);
    assert_ne!(
        successor_snapshot, predecessor_snapshot,
        "changed-roster restart publishes a new durable generation fence"
    );
    assert_ne!(
        fs::read(&predecessor_root_path).expect("read successor V3 root"),
        predecessor_root
    );
    assert_eq!(
        successor_snapshot.payload.request_streams,
        requester_streams_before
    );
    assert_eq!(
        restarted
            .lifecycle_journal
            .as_ref()
            .expect("restarted transport retains its journal")
            .load()
            .expect("load the roster-transition snapshot")
            .expect("the roster-transition snapshot is durable"),
        successor_snapshot
    );
    let (_, protocol_max_attempts) = MergeSidecarTransport::derive_server_request_capacities(
        source_capacity,
        limits,
        MAX_CERTIFIED_MERGE_SEMANTIC_PEERS,
    )
    .expect("derive the protocol-maximum request geometry");
    assert_eq!(
        restarted
            .lifecycle_journal
            .as_ref()
            .expect("restarted transport retains its journal")
            .max_snapshot_bytes,
        MergeSidecarTransport::lifecycle_max_snapshot_bytes_for_attempt_capacity(
            protocol_max_attempts,
        )
        .expect("derive the protocol-maximum lifecycle bound")
    );
    assert!(
        restarted.drain_closed_server_prefixes().is_empty(),
        "forced fencing must not forge requester-authenticated close prefixes"
    );

    let admission = restarted
        .admit_server_request(
            &retained_requester,
            &old_request,
            Some(&route),
            &local_peer,
            now,
        )
        .expect("stale durable old-roster traffic receives a Hint");
    let ServerRequestAdmission::GenerationHint(post) = admission else {
        panic!("stale predecessor traffic must receive the successor fence")
    };
    let CertifiedMergeSidecarMessage::GenerationHint(hint) = post.message.as_ref() else {
        panic!("successor fence must be encoded as a GenerationHint")
    };
    assert_eq!(hint.current_generation, service_generation(2));
    assert_eq!(hint.observed_message_hash, HashOf::new(&old_request).into());
    assert!(
        post.reply_route
            .as_ref()
            .is_some_and(|retained| retained.same_delivery(&route)),
        "stale traffic retains its exact triggering reply delivery"
    );
    assert!(restarted.server_streams.is_empty());
    assert!(restarted.server_request_gates.is_empty());
    drop(restarted);

    let restarted_again = MergeSidecarTransport::open_durable_with_server_stream_capacity(
        temp.path(),
        source_capacity,
        limits,
        new_roster.len(),
        new_digest,
    )
    .expect("an equal-roster restart must not roll again");
    assert_eq!(
        restarted_again.server_service_generation,
        service_generation(2)
    );
    assert_eq!(
        lifecycle_snapshot(&restarted_again).payload.request_streams,
        requester_streams_before
    );
}

#[test]
fn durable_exact_output_fence_clears_unconfirmed_debt_without_forging_close() {
    let temp = tempfile::tempdir().expect("temp dir");
    let now = Instant::now();
    let source_capacity = 2;
    let limits = MergeSidecarLimits::defaults();
    let (_, requester, _, request, _) = start_session(1, 1);
    let responder = request.responder.clone();
    let old_roster = vec![requester.clone()];
    let new_roster = vec![peer(b"authority-fenced replacement requester")];
    let old_digest = canonical_merge_sidecar_roster_digest(&old_roster);
    let new_digest = canonical_merge_sidecar_roster_digest(&new_roster);
    let mut routes = NetworkReplyRouteTestFixture::with_source_capacity(
        peer(b"authority-fenced reply hub"),
        source_capacity,
    );
    let route = routes.mint(requester.clone());
    let mut server = MergeSidecarTransport::open_durable_with_server_stream_capacity(
        temp.path(),
        source_capacity,
        limits,
        old_roster.len(),
        old_digest,
    )
    .expect("open authority-fenced durable responder");
    admit_materialize(&mut server, &request, Some(&route), now);
    server.record_server_closure(
        &requester,
        request.service_generation,
        request.stream_epoch,
        request.semantic_sequence.get(),
    );
    server.server_closure_handoff_pending = true;

    server
        .transition_server_service_generation_after_exact_output_fence(
            new_roster.len(),
            new_digest.clone(),
        )
        .expect("durable exact-output fence supersedes requester-controlled debt");
    assert_eq!(server.server_service_generation, service_generation(2));
    assert_eq!(server.server_roster_digest, new_digest);
    assert!(server.server_streams.is_empty());
    assert!(server.server_request_gates.is_empty());
    assert!(server.outbound.is_empty());
    assert!(server.outbound_order.is_empty());
    assert!(server.pending_server_closures.is_empty());
    assert!(!server.server_closure_handoff_pending);
    assert!(
        server.drain_closed_server_prefixes().is_empty(),
        "supersession cannot convert an unconfirmed occurrence into authenticated closure"
    );

    let ServerRequestAdmission::GenerationHint(post) = server
        .admit_server_request(&requester, &request, Some(&route), &responder, now)
        .expect("stale occurrence receives the durable successor fence")
    else {
        panic!("stale predecessor request must receive a GenerationHint")
    };
    assert!(
        post.reply_route
            .as_ref()
            .is_some_and(|retained| retained.same_delivery(&route))
    );
    let CertifiedMergeSidecarMessage::GenerationHint(hint) = post.message.as_ref() else {
        panic!("successor fence must be a GenerationHint")
    };
    assert_eq!(hint.current_generation, service_generation(2));
    assert_eq!(hint.observed_generation, request.service_generation);
}

#[test]
fn durable_exact_output_fence_rejects_service_generation_exhaustion_before_mutation() {
    let temp = tempfile::tempdir().expect("temp dir");
    let source_capacity = 2;
    let limits = MergeSidecarLimits::defaults();
    let old_roster = vec![peer(b"maximum service generation requester")];
    let new_roster = vec![peer(b"maximum service generation replacement")];
    let old_digest = canonical_merge_sidecar_roster_digest(&old_roster);
    let new_digest = canonical_merge_sidecar_roster_digest(&new_roster);
    let mut server = MergeSidecarTransport::open_durable_with_server_stream_capacity(
        temp.path(),
        source_capacity,
        limits,
        old_roster.len(),
        old_digest.clone(),
    )
    .expect("open maximum service-generation fixture");
    server.server_service_generation = service_generation(u64::MAX);
    persist_lifecycle(&mut server);
    let state_path = server.lifecycle_journal_state_path_for_test();
    let root_path = server.lifecycle_root_high_water_path_for_test();
    let state_bytes = fs::read(&state_path).expect("read maximum-generation state");
    let root_bytes = fs::read(&root_path).expect("read maximum-generation root");

    assert!(matches!(
        server.transition_server_service_generation_after_exact_output_fence(
            new_roster.len(),
            new_digest,
        ),
        Err(MergeSidecarError::Capacity(
            "server service generation exhausted"
        ))
    ));
    assert_eq!(
        server.server_service_generation,
        service_generation(u64::MAX)
    );
    assert_eq!(server.server_roster_digest, old_digest);
    assert_eq!(
        fs::read(state_path).expect("reread unchanged maximum-generation state"),
        state_bytes
    );
    assert_eq!(
        fs::read(root_path).expect("reread unchanged maximum-generation root"),
        root_bytes
    );
}

#[test]
fn durable_roster_transition_failure_preserves_predecessor_then_commits_successor() {
    let temp = tempfile::tempdir().expect("temp dir");
    let source_capacity = 2;
    let limits = MergeSidecarLimits::defaults();
    let old_roster = vec![peer(b"atomic old roster requester")];
    let new_roster = vec![peer(b"atomic new roster requester")];
    let old_digest = canonical_merge_sidecar_roster_digest(&old_roster);
    let new_digest = canonical_merge_sidecar_roster_digest(&new_roster);
    let mut server = MergeSidecarTransport::open_durable_with_server_stream_capacity(
        temp.path(),
        source_capacity,
        limits,
        old_roster.len(),
        old_digest.clone(),
    )
    .expect("open the durable atomic roster fixture");
    let (_, _, _, base, now) = start_session(1, 1);
    let responder = base.responder.clone();
    let active_request = routed_server_request(
        &base,
        old_roster[0].clone(),
        b"atomic active predecessor request",
        1,
    );
    assert!(matches!(
        server
            .admit_server_request(&old_roster[0], &active_request, None, &responder, now,)
            .expect("persist active predecessor ownership"),
        ServerRequestAdmission::Materialize
    ));
    let predecessor_snapshot = lifecycle_snapshot(&server);
    let state_temp_path = server
        .lifecycle_journal
        .as_ref()
        .expect("durable fixture owns its journal")
        .temp_path();
    server.obstruct_lifecycle_journal_temp_for_test();

    assert!(matches!(
        server.transition_server_service_generation_after_exact_output_fence(
            new_roster.len(),
            new_digest.clone(),
        ),
        Err(MergeSidecarError::LifecycleJournal(_))
    ));
    assert_eq!(
        server.server_service_generation,
        CertifiedMergeSidecarServiceGenerationV1::INITIAL
    );
    assert_eq!(server.server_roster_digest, old_digest);
    assert_eq!(server.server_streams.len(), 1);
    assert_eq!(server.server_request_gates.len(), 1);
    assert!(matches!(
        server
            .lifecycle_journal
            .as_ref()
            .expect("failed transition retains its journal")
            .load(),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("unsafe lifecycle journal temp artifact")
    ));
    fs::remove_dir(state_temp_path).expect("remove the injected state obstruction");
    assert_eq!(
        server
            .lifecycle_journal
            .as_ref()
            .expect("failed transition retains its journal")
            .load()
            .expect("load the durable predecessor")
            .expect("the predecessor snapshot remains durable"),
        predecessor_snapshot
    );
    drop(server);

    let restarted = MergeSidecarTransport::open_durable_with_server_stream_capacity(
        temp.path(),
        source_capacity,
        limits,
        new_roster.len(),
        new_digest.clone(),
    )
    .expect("restart from the predecessor and commit the complete successor");
    let successor_snapshot = lifecycle_snapshot(&restarted);
    assert_eq!(
        successor_snapshot.payload.server_service_generation,
        service_generation(2)
    );
    assert_eq!(
        successor_snapshot.payload.geometry.server_roster_digest,
        new_digest
    );
    assert!(successor_snapshot.payload.server_streams.is_empty());
    assert!(successor_snapshot.payload.server_request_gates.is_empty());
    assert!(restarted.pending_server_closures.is_empty());
    assert_eq!(
        restarted
            .lifecycle_journal
            .as_ref()
            .expect("restarted transition retains its journal")
            .load()
            .expect("load the durable successor")
            .expect("the successor snapshot is durable"),
        successor_snapshot
    );
}

#[test]
fn durable_roster_change_rejects_non_roster_geometry_drift() {
    let temp = tempfile::tempdir().expect("temp dir");
    let source_capacity = 2;
    let limits = MergeSidecarLimits::defaults();
    let old_roster = vec![peer(b"geometry-drift old roster requester")];
    let new_roster = vec![peer(b"geometry-drift new roster requester")];
    let old_digest = canonical_merge_sidecar_roster_digest(&old_roster);
    let new_digest = canonical_merge_sidecar_roster_digest(&new_roster);
    let mut server = MergeSidecarTransport::open_durable_with_server_stream_capacity(
        temp.path(),
        source_capacity,
        limits,
        old_roster.len(),
        old_digest,
    )
    .expect("open the durable geometry-drift fixture");
    let journal = server
        .lifecycle_journal
        .as_mut()
        .expect("durable fixture owns its journal");
    let snapshot = journal
        .load()
        .expect("load the valid roster snapshot")
        .expect("the initialized journal has a snapshot");
    let mut snapshot = snapshot;
    snapshot.payload.geometry.runtime.future_block_distance = snapshot
        .payload
        .geometry
        .runtime
        .future_block_distance
        .checked_add(1)
        .expect("test geometry remains representable");
    snapshot.payload_hash = HashOf::new(&snapshot.payload);
    journal
        .persist_next(snapshot)
        .expect("persist canonical non-roster geometry corruption");
    drop(server);

    assert!(matches!(
        MergeSidecarTransport::open_durable_with_server_stream_capacity(
            temp.path(),
            source_capacity,
            limits,
            new_roster.len(),
            new_digest,
        ),
        Err(MergeSidecarError::LifecycleJournal(ref error))
            if error.contains("non-roster geometry drift")
    ));
}

#[test]
fn holder_derivation_rejects_noncanonical_qc_rosters_and_bitmaps() {
    let canonical = reference(1, 3);
    assert_eq!(
        certified_merge_sidecar_holders(&canonical).expect("canonical holders"),
        canonical.merge_qc.validator_set.clone()
    );

    let mut wrong_reference_version = canonical.clone();
    wrong_reference_version.version += 1;
    assert!(matches!(
        certified_merge_sidecar_holders(&wrong_reference_version),
        Err(MergeSidecarError::UnsupportedVersion(_))
    ));

    let mut wrong_hash_version = canonical.clone();
    wrong_hash_version.merge_qc.validator_set_hash_version += 1;
    assert!(matches!(
        certified_merge_sidecar_holders(&wrong_hash_version),
        Err(MergeSidecarError::MalformedReference(_))
    ));

    let mut wrong_roster_hash = canonical.clone();
    wrong_roster_hash.merge_qc.validator_set_hash = HashOf::new(&Vec::<PeerId>::new());
    assert!(matches!(
        certified_merge_sidecar_holders(&wrong_roster_hash),
        Err(MergeSidecarError::MalformedReference(_))
    ));

    let mut duplicate_roster = canonical.clone();
    let duplicate = duplicate_roster.merge_qc.validator_set[0].clone();
    duplicate_roster.merge_qc.validator_set[1] = duplicate;
    duplicate_roster.merge_qc.validator_set_hash =
        HashOf::new(&duplicate_roster.merge_qc.validator_set);
    assert!(matches!(
        certified_merge_sidecar_holders(&duplicate_roster),
        Err(MergeSidecarError::MalformedReference(_))
    ));

    let mut wrong_bitmap_len = canonical.clone();
    wrong_bitmap_len.merge_qc.signers_bitmap.clear();
    assert!(matches!(
        certified_merge_sidecar_holders(&wrong_bitmap_len),
        Err(MergeSidecarError::MalformedReference(_))
    ));

    let mut nonzero_padding = canonical;
    nonzero_padding.merge_qc.signers_bitmap[0] |= 0b1000_0000;
    assert!(matches!(
        certified_merge_sidecar_holders(&nonzero_padding),
        Err(MergeSidecarError::MalformedReference(_))
    ));
}

#[test]
fn unsolicited_and_wrong_sender_chunks_are_rejected() {
    let now = Instant::now();
    let request = peer(b"requester");
    let responder = peer(b"responder");
    let mut transport = MergeSidecarTransport::new();
    let chunk = CertifiedMergeSidecarChunkV1 {
        version: 1,
        service_generation: CertifiedMergeSidecarServiceGenerationV1::INITIAL,
        stream_epoch: stream_epoch(1),
        semantic_sequence: semantic_sequence(1),
        request_id: Hash::new(b"request"),
        entry_hash: HashOf::from_untyped_unchecked(Hash::new(b"entry")),
        encoded_len: 1,
        epoch_id: 1,
        reference_digest: Hash::new(b"reference"),
        requester: request,
        responder: responder.clone(),
        chunk_index: 0,
        chunk_count: 1,
        bytes: vec![1],
    };
    assert_eq!(
        transport.ingest_chunk(&responder, chunk, now),
        Err(MergeSidecarError::UnsolicitedResponse)
    );

    let (mut transport, _, _, request, now) = start_session(1, 2);
    let mut chunk = chunks(&request, &[1]).remove(0);
    let attacker = peer(b"attacker");
    chunk.responder = attacker.clone();
    assert_eq!(
        transport.ingest_chunk(&attacker, chunk, now),
        Err(MergeSidecarError::UnexpectedResponder)
    );
}

#[test]
fn request_id_hash_length_and_epoch_mismatches_are_rejected() {
    let (mut transport, _, _, request, now) = start_session(1, 2);
    let responder = request.responder.clone();
    let base = chunks(&request, &[9]).remove(0);

    let mut wrong = base.clone();
    wrong.request_id = Hash::new(b"wrong-request");
    assert_eq!(
        transport.ingest_chunk(&responder, wrong, now),
        Err(MergeSidecarError::RequestIdMismatch)
    );
    let mut wrong_stream_epoch = base.clone();
    wrong_stream_epoch.stream_epoch = successor_stream_epoch(base.stream_epoch);
    assert_eq!(
        transport.ingest_chunk(&responder, wrong_stream_epoch, now),
        Err(MergeSidecarError::MetadataMismatch)
    );
    for mutate in [0_u8, 1, 2] {
        let mut wrong = base.clone();
        match mutate {
            0 => wrong.entry_hash = HashOf::from_untyped_unchecked(Hash::new(b"wrong-entry")),
            1 => wrong.encoded_len = 2,
            _ => wrong.epoch_id += 1,
        }
        assert!(transport.ingest_chunk(&responder, wrong, now).is_err());
    }
}

#[test]
fn request_id_binds_occurrence_but_excludes_monotonic_close_floor() {
    let (_, _, _, mut base, _) = start_session(1, 1);
    base.semantic_sequence = semantic_sequence(2);
    base.bind_canonical_request_id();
    let mut variants = Vec::new();

    let mut generation = base.clone();
    generation.service_generation = service_generation(2);
    variants.push(generation);

    let mut epoch = base.clone();
    epoch.stream_epoch = successor_stream_epoch(base.stream_epoch);
    variants.push(epoch);

    let mut sequence = base.clone();
    sequence.semantic_sequence = semantic_sequence(3);
    variants.push(sequence);

    let ids = variants
        .iter()
        .map(CertifiedMergeSidecarRequestV1::canonical_request_id)
        .collect::<BTreeSet<_>>();
    assert_eq!(ids.len(), variants.len());
    assert!(
        ids.iter().all(|request_id| request_id != &base.request_id),
        "generation, stream epoch, and sequence each identify a distinct occurrence"
    );
    let mut close_floor = base.clone();
    close_floor.closed_through = 1;
    assert_eq!(
        close_floor.canonical_request_id(),
        base.request_id,
        "the cumulative close floor may advance without rematerializing the occurrence"
    );
    assert_eq!(base.request_id, base.canonical_request_id());
}

#[test]
fn oversized_counts_payloads_and_duplicate_chunks_are_rejected() {
    let (mut transport, _, _, request, now) = start_session(MAX_CERTIFIED_MERGE_CHUNK_BYTES + 1, 2);
    let responder = request.responder.clone();
    let bytes = vec![7_u8; MAX_CERTIFIED_MERGE_CHUNK_BYTES + 1];
    let mut all = chunks(&request, &bytes);

    let mut wrong_count = all[0].clone();
    wrong_count.chunk_count = (MAX_CERTIFIED_MERGE_CHUNKS + 1) as u32;
    assert!(matches!(
        transport.ingest_chunk(&responder, wrong_count, now),
        Err(MergeSidecarError::InvalidChunk(_))
    ));
    let mut oversized = all[0].clone();
    oversized.bytes.push(0);
    assert!(matches!(
        transport.ingest_chunk(&responder, oversized, now),
        Err(MergeSidecarError::InvalidChunk(_))
    ));
    assert!(matches!(
        transport.ingest_chunk(&responder, all.remove(0).clone(), now),
        Ok(ChunkIngestOutcome::Accepted)
    ));
    assert_eq!(
        transport.ingest_chunk(&responder, chunks(&request, &bytes).remove(0), now),
        Err(MergeSidecarError::DuplicateChunk(0))
    );
}

#[test]
fn out_of_order_chunks_complete_and_release_exact_deferred_block() {
    let len = MAX_CERTIFIED_MERGE_CHUNK_BYTES * 2 + 17;
    let (mut transport, requester, reference, request, now) = start_session(len, 3);
    let responder = request.responder.clone();
    let bytes = (0..len)
        .map(|index| (index % 251) as u8)
        .collect::<Vec<_>>();
    let all = chunks(&request, &bytes);
    assert!(matches!(
        transport.ingest_chunk(&responder, all[2].clone(), now),
        Ok(ChunkIngestOutcome::Accepted)
    ));
    assert!(matches!(
        transport.ingest_chunk(&responder, all[0].clone(), now),
        Ok(ChunkIngestOutcome::Accepted)
    ));
    let complete = transport
        .ingest_chunk(&responder, all[1].clone(), now)
        .expect("final chunk");
    let ChunkIngestOutcome::Complete(complete) = complete else {
        panic!("expected complete")
    };
    assert_eq!(complete.reference, reference);
    assert_eq!(complete.bytes, bytes);
    let (deferred, retry) = transport
        .finish_completed(
            reference.entry_hash,
            certified_merge_reference_digest(&reference),
            true,
            &requester,
            now,
        )
        .expect("persist completed request lifecycle");
    assert_eq!(deferred.len(), 1);
    assert!(retry.is_none());
    assert_eq!(transport.inbound_len(), 0);
}

#[test]
fn failed_response_rotation_persists_close_before_sequence_exhaustion() {
    let temp = tempfile::tempdir().expect("temp dir");
    let now = Instant::now();
    let requester = peer(b"exhausted rotation requester");
    let reference = reference(1, 1);
    let key = (
        reference.entry_hash,
        certified_merge_reference_digest(&reference),
    );
    let mut transport = default_durable_transport(temp.path());
    let post = transport
        .defer_block(
            HashOf::from_untyped_unchecked(Hash::new(b"exhausted rotation block")),
            2,
            0,
            reference,
            &requester,
            1,
            now,
        )
        .expect("admit durable request")
        .expect("emit durable request");
    let CertifiedMergeSidecarMessage::Request(request) = Arc::unwrap_or_clone(post.message) else {
        panic!("rotation fixture emits a request")
    };
    transport
        .request_streams
        .get_mut(&request.responder)
        .expect("request stream exists")
        .next_sequence = u64::MAX;
    persist_lifecycle(&mut transport);

    assert!(matches!(
        transport.finish_completed(key.0, key.1, false, &requester, now),
        Err(MergeSidecarError::Capacity(
            "semantic request sequence exhausted"
        ))
    ));
    assert!(
        transport.inbound[&key].current.is_none(),
        "the failed occurrence is durably idle after release"
    );
    let memory = lifecycle_snapshot(&transport);
    let durable = transport
        .lifecycle_journal
        .as_ref()
        .expect("durable fixture owns its journal")
        .load()
        .expect("load released occurrence")
        .expect("released occurrence has a durable snapshot");
    assert_eq!(durable, memory);
    let stream = memory
        .payload
        .request_streams
        .iter()
        .find(|stream| stream.responder == request.responder)
        .expect("released stream remains durable");
    assert_eq!(stream.next_sequence, u64::MAX);
    assert_eq!(stream.closed_through, u64::MAX);
}

#[test]
fn timeout_rotates_to_another_qc_holder() {
    let (mut transport, requester, reference, first, now) = start_session(1, 3);
    let posts = transport
        .tick_bounded(&requester, now + REQUEST_TIMEOUT, usize::MAX)
        .expect("rotate timed-out request");
    let next = posts
        .into_iter()
        .find_map(|post| match Arc::unwrap_or_clone(post.message) {
            CertifiedMergeSidecarMessage::Request(request) => Some(request),
            CertifiedMergeSidecarMessage::Close(_)
            | CertifiedMergeSidecarMessage::CloseAck(_)
            | CertifiedMergeSidecarMessage::GenerationHint(_)
            | CertifiedMergeSidecarMessage::Chunk(_) => None,
        })
        .expect("rotated request");
    assert_ne!(next.request_id, first.request_id);
    assert_ne!(next.responder, first.responder);
    assert_eq!(next.entry_hash, reference.entry_hash);
}

#[test]
fn all_holders_can_withhold_past_session_horizon_then_recovery_resumes_block() {
    let (mut transport, requester, reference, mut request, started_at) = start_session(1, 3);
    let block_hash = HashOf::from_untyped_unchecked(Hash::new(b"block"));
    let pending_blocks = BTreeSet::from([block_hash]);
    let mut now = started_at;

    // Ignore enough requests to cross the former five-minute session TTL.
    // Each timeout rotates the exact QC holder and backs off to a bounded
    // maximum interval; the deferred carrier identity must remain present.
    for attempt in 1..=8 {
        now += retry_timeout(REQUEST_TIMEOUT, attempt);
        transport
            .retain_pending_blocks(&pending_blocks, 1)
            .expect("persist retained carrier lifecycle");
        request = transport
            .tick_bounded(&requester, now, usize::MAX)
            .expect("service retained request")
            .into_iter()
            .find_map(|post| match Arc::unwrap_or_clone(post.message) {
                CertifiedMergeSidecarMessage::Request(request) => Some(request),
                CertifiedMergeSidecarMessage::Close(_)
                | CertifiedMergeSidecarMessage::CloseAck(_)
                | CertifiedMergeSidecarMessage::GenerationHint(_)
                | CertifiedMergeSidecarMessage::Chunk(_) => None,
            })
            .expect("withheld holder must be retried indefinitely");
    }
    assert!(now.duration_since(started_at) > Duration::from_secs(5 * 60));
    assert_eq!(transport.inbound_len(), 1);

    let responder = request.responder.clone();
    let complete = transport
        .ingest_chunk(&responder, chunks(&request, &[1]).remove(0), now)
        .expect("eventually available holder response");
    assert!(matches!(complete, ChunkIngestOutcome::Complete(_)));
    let (deferred, retry) = transport
        .finish_completed(
            reference.entry_hash,
            certified_merge_reference_digest(&reference),
            true,
            &requester,
            now,
        )
        .expect("persist completed request lifecycle");
    assert_eq!(deferred, vec![(block_hash, 2, 0)]);
    assert!(retry.is_none());
    assert_eq!(transport.inbound_len(), 0);
}

#[test]
fn pending_pruning_keeps_only_authoritative_live_carrier_identities() {
    let (mut transport, requester, reference, request, now) = start_session(1, 2);
    let original = HashOf::from_untyped_unchecked(Hash::new(b"block"));
    let replacement = HashOf::from_untyped_unchecked(Hash::new(b"replacement-block"));
    transport
        .defer_block(replacement, 2, 1, reference.clone(), &requester, 1, now)
        .expect("share exact sidecar session");

    transport
        .retain_pending_blocks(&BTreeSet::from([replacement]), 1)
        .expect("persist replacement carrier lifecycle");
    let responder = request.responder.clone();
    assert!(matches!(
        transport
            .ingest_chunk(&responder, chunks(&request, &[1]).remove(0), now)
            .expect("complete retained fetch"),
        ChunkIngestOutcome::Complete(_)
    ));
    let (deferred, _) = transport
        .finish_completed(
            reference.entry_hash,
            certified_merge_reference_digest(&reference),
            true,
            &requester,
            now,
        )
        .expect("persist completed replacement lifecycle");
    assert_eq!(deferred, vec![(replacement, 2, 1)]);
    assert!(!deferred.iter().any(|(hash, _, _)| *hash == original));

    let (mut transport, _, _, _, _) = start_session(1, 2);
    transport
        .retain_pending_blocks(&BTreeSet::from([original]), 2)
        .expect("persist retired carrier lifecycle");
    assert_eq!(transport.inbound_len(), 0);
}

#[test]
fn progressive_max_size_response_does_not_expire_while_chunks_advance() {
    let len = MAX_MERGE_LEDGER_ENTRY_BYTES;
    let (_, requester, _, request, started_at) = start_session(len, 3);
    let local_peer = request.responder.clone();
    let mut routes = NetworkReplyRouteTestFixture::new(peer(b"progressive response hub"));
    let route = routes.mint(requester.clone());
    let mut server = MergeSidecarTransport::new();
    server
        .admit_server_request(&requester, &request, Some(&route), &local_peer, started_at)
        .expect("admit exact authenticated request");
    enqueue_test_response(
        &mut server,
        request,
        Some(route.clone()),
        vec![0x5A; len],
        started_at,
    );

    let expected_chunks = len.div_ceil(MAX_CERTIFIED_MERGE_CHUNK_BYTES);
    let mut seen = 0usize;
    for tick in 0..expected_chunks {
        let elapsed_secs = u64::try_from(tick).expect("chunk count fits u64") * 2;
        let now = started_at + Duration::from_secs(elapsed_secs);
        let post = server
            .drain_outbound_chunks(8, now)
            .pop()
            .expect("one source owns one in-flight response chunk");
        let CertifiedMergeSidecarMessage::Chunk(chunk) = post.message.as_ref() else {
            panic!("outbound response emitted a request")
        };
        assert_eq!(usize::try_from(chunk.chunk_index).unwrap(), seen);
        assert!(acknowledge_reply_chunk(&mut server, &post, now));
        seen += 1;
        if seen == expected_chunks {
            assert!(now.duration_since(started_at) > Duration::from_secs(30));
            break;
        }
    }
    assert_eq!(seen, expected_chunks);
}

#[test]
fn exact_active_delivery_retry_preserves_decreasing_chunk_rank() {
    let len = MAX_CERTIFIED_MERGE_CHUNK_BYTES + 1;
    let (_, requester, _, request, now) = start_session(len, 3);
    let local_peer = request.responder.clone();
    let hub = peer(b"exact retry hub");
    let mut routes = NetworkReplyRouteTestFixture::new(hub);
    let route = routes.mint(requester.clone());
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, Some(&route), now);
    enqueue_test_response(
        &mut server,
        request.clone(),
        Some(route.clone()),
        vec![0xA5; len],
        now,
    );
    let first = drain_one(&mut server, now);
    assert!(matches!(
        first.message.as_ref(),
        CertifiedMergeSidecarMessage::Chunk(chunk) if chunk.chunk_index == 0
    ));

    assert!(matches!(
        server
            .admit_server_request(&requester, &request, Some(&route), &local_peer, now)
            .expect("deduplicate the exact active delivery"),
        ServerRequestAdmission::Existing
    ));
    assert!(
        server.drain_outbound_chunks(1, now).is_empty(),
        "an exact duplicate must neither reset nor requeue the in-flight chunk"
    );
    assert!(acknowledge_reply_chunk(&mut server, &first, now));
    let continued = drain_one(&mut server, now);
    assert!(matches!(
        &continued,
        MergeSidecarPost {
            reply_route: Some(emitted),
            message,
            ..
        } if emitted.same_delivery(&route)
            && matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk) if chunk.chunk_index == 1)
    ));
    assert!(acknowledge_reply_chunk(&mut server, &continued, now));
    assert!(server.outbound.is_empty());
    assert!(server.outbound_order.is_empty());
}

#[test]
fn alternate_source_progress_and_reconnect_preserve_independent_cursors() {
    let len = MAX_CERTIFIED_MERGE_CHUNK_BYTES + 1;
    let (_, requester, _, request, now) = start_session(len, 3);
    let local_peer = request.responder.clone();
    let hub_a = peer(b"independent cursor hub a");
    let hub_b = peer(b"independent cursor hub b");
    let mut routes = NetworkReplyRouteTestFixture::new(hub_a.clone());
    let route_a = routes.mint_via(requester.clone(), hub_a.clone());
    let route_b = routes.mint_via(requester.clone(), hub_b);
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, Some(&route_a), now);
    enqueue_test_response(
        &mut server,
        request.clone(),
        Some(route_a.clone()),
        vec![0xA5; len],
        now,
    );
    let first_a = drain_one(&mut server, now);
    assert!(matches!(
        &first_a,
        MergeSidecarPost {
            message,
            ..
        } if matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk) if chunk.chunk_index == 0)
    ));
    assert!(acknowledge_reply_chunk(&mut server, &first_a, now));

    assert!(matches!(
        server
            .admit_server_request(&requester, &request, Some(&route_b), &local_peer, now)
            .expect("attach independent source B to shared bytes"),
        ServerRequestAdmission::Existing
    ));
    assert_eq!(
        server.outbound[&(requester.clone(), request.request_id)]
            .attempts
            .len(),
        2
    );

    assert!(routes.retire(&route_a));
    let first_b = drain_one(&mut server, now);
    assert!(matches!(
        &first_b,
        MergeSidecarPost {
            reply_route: Some(route),
            message,
            ..
        } if route.same_delivery(&route_b)
            && matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk) if chunk.chunk_index == 0)
    ));
    assert!(
        Arc::ptr_eq(&first_a.message, &first_b.message),
        "independent sources must share the materialized chunk-zero carrier"
    );
    assert!(acknowledge_reply_chunk(&mut server, &first_b, now));

    let reconnected_a = routes.mint_via(requester.clone(), hub_a);
    assert!(matches!(
        server
            .admit_server_request(&requester, &request, Some(&reconnected_a), &local_peer, now,)
            .expect("reattach source A at its retained source cursor"),
        ServerRequestAdmission::Existing
    ));
    let continued = server.drain_outbound_chunks(2, now);
    assert!(matches!(
        continued.as_slice(),
        [
            MergeSidecarPost {
                reply_route: Some(route_b_post),
                message: message_b,
                ..
            },
            MergeSidecarPost {
                reply_route: Some(route_a_post),
                message: message_a,
                ..
            }
        ] if route_b_post.same_delivery(&route_b)
            && route_a_post.same_delivery(&reconnected_a)
            && matches!(message_b.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk) if chunk.chunk_index == 1)
            && matches!(message_a.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk) if chunk.chunk_index == 1)
    ));
    assert!(
        Arc::ptr_eq(&continued[0].message, &continued[1].message),
        "independent source cursors must share the same cached chunk carrier"
    );
    assert!(
        !Arc::ptr_eq(&first_b.message, &continued[0].message),
        "distinct fixed-boundary chunks must retain distinct carriers"
    );
    assert!(acknowledge_reply_chunk(&mut server, &continued[0], now));
    assert!(acknowledge_reply_chunk(&mut server, &continued[1], now));
    assert!(server.outbound.is_empty());
    assert!(server.outbound_order.is_empty());
}

#[test]
fn height_rollover_retries_only_each_sources_current_in_flight_chunk() {
    let len = MAX_CERTIFIED_MERGE_CHUNK_BYTES + 1;
    let (_, requester, _, request, now) = start_session(len, 3);
    let local_peer = request.responder.clone();
    let hub_a = peer(b"height rollover hub a");
    let hub_b = peer(b"height rollover hub b");
    let mut routes = NetworkReplyRouteTestFixture::new(hub_a.clone());
    let route_a = routes.mint_via(requester.clone(), hub_a);
    let route_b = routes.mint_via(requester.clone(), hub_b);
    let source_a = ServerRequestSource::Authenticated(route_a.source_key());
    let source_b = ServerRequestSource::Authenticated(route_b.source_key());
    let key = (requester.clone(), request.request_id);
    let mut server = MergeSidecarTransport::new();

    admit_materialize(&mut server, &request, Some(&route_a), now);
    assert!(matches!(
        server
            .admit_server_request(&requester, &request, Some(&route_b), &local_peer, now)
            .expect("attach source B"),
        ServerRequestAdmission::Existing
    ));
    enqueue_test_response(
        &mut server,
        request,
        Some(route_a.clone()),
        vec![0xC7; len],
        now,
    );

    let first = server.drain_outbound_chunks(2, now);
    let first_a = first
        .iter()
        .find(|post| {
            post.reply_route
                .as_ref()
                .is_some_and(|route| route.same_delivery(&route_a))
        })
        .expect("source A receives chunk zero");
    let first_b = first
        .iter()
        .find(|post| {
            post.reply_route
                .as_ref()
                .is_some_and(|route| route.same_delivery(&route_b))
        })
        .expect("source B receives chunk zero");
    assert!(matches!(
        first_b.message.as_ref(),
        CertifiedMergeSidecarMessage::Chunk(chunk) if chunk.chunk_index == 0
    ));
    assert!(acknowledge_reply_chunk(&mut server, first_a, now));

    let second_a = drain_one(&mut server, now);
    assert!(matches!(
        &second_a,
        MergeSidecarPost {
            reply_route: Some(route),
            message,
            ..
        } if route.same_delivery(&route_a)
            && matches!(message.as_ref(), CertifiedMergeSidecarMessage::Chunk(chunk) if chunk.chunk_index == 1)
    ));
    assert_eq!(
        server.outbound[&key].attempts[&source_a].in_flight_chunk,
        Some(1)
    );
    assert_eq!(
        server.outbound[&key].attempts[&source_b].in_flight_chunk,
        Some(0)
    );

    let mut rehydrated = server
        .rehydrate_with_exact_geometry(
            DEFAULT_REPLY_SOURCE_CAPACITY,
            MergeSidecarLimits::defaults(),
            MAX_CERTIFIED_MERGE_SEMANTIC_PEERS,
            unbound_test_merge_sidecar_roster_digest(),
            now,
        )
        .expect("retain exact source geometry across height rollover");
    assert_eq!(rehydrated.outbound[&key].attempts[&source_a].next_chunk, 1);
    assert_eq!(rehydrated.outbound[&key].attempts[&source_b].next_chunk, 0);
    assert_eq!(
        rehydrated.outbound[&key].attempts[&source_a].in_flight_chunk,
        None
    );
    assert_eq!(
        rehydrated.outbound[&key].attempts[&source_b].in_flight_chunk,
        None
    );

    let retried = rehydrated.drain_outbound_chunks(2, now);
    assert_eq!(retried.len(), 2);
    assert!(retried.iter().any(|post| {
        post.reply_route
            .as_ref()
            .is_some_and(|route| route.same_delivery(&route_a))
            && matches!(
                post.message.as_ref(),
                CertifiedMergeSidecarMessage::Chunk(chunk) if chunk.chunk_index == 1
            )
    }));
    assert!(retried.iter().any(|post| {
        post.reply_route
            .as_ref()
            .is_some_and(|route| route.same_delivery(&route_b))
            && matches!(
                post.message.as_ref(),
                CertifiedMergeSidecarMessage::Chunk(chunk) if chunk.chunk_index == 0
            )
    }));
}

#[test]
fn cached_sidecar_payload_objects_scale_with_chunks_not_sources() {
    let source_count = DEFAULT_REPLY_SOURCE_CAPACITY;
    let response_len = MAX_CERTIFIED_MERGE_CHUNK_BYTES * 2 + 1;
    let (_, requester, _, request, now) = start_session(response_len, 3);
    let local_peer = request.responder.clone();
    let hubs = (0..source_count)
        .map(|index| peer(format!("cached chunk hub {index}").as_bytes()))
        .collect::<Vec<_>>();
    let mut routes = NetworkReplyRouteTestFixture::new(hubs[0].clone());
    let reply_routes = hubs
        .into_iter()
        .map(|hub| routes.mint_via(requester.clone(), hub))
        .collect::<Vec<_>>();
    let mut server = MergeSidecarTransport::new();

    for (index, route) in reply_routes.iter().enumerate() {
        let admission = server
            .admit_server_request(&requester, &request, Some(route), &local_peer, now)
            .expect("admit one independent authenticated source");
        if index == 0 {
            assert!(matches!(admission, ServerRequestAdmission::Materialize));
        } else {
            assert!(matches!(admission, ServerRequestAdmission::Existing));
        }
    }
    enqueue_test_response(
        &mut server,
        request,
        Some(reply_routes[0].clone()),
        vec![0xA7; response_len],
        now,
    );

    let expected_chunks = response_len.div_ceil(MAX_CERTIFIED_MERGE_CHUNK_BYTES);
    let mut unique_payloads = BTreeSet::new();
    let mut emitted = 0usize;
    for chunk_index in 0..expected_chunks {
        let posts = server.drain_outbound_chunks(source_count, now);
        assert_eq!(posts.len(), source_count);
        let first = &posts[0].message;
        for post in &posts {
            assert!(
                Arc::ptr_eq(first, &post.message),
                "all source-local cursors at one boundary must share one carrier"
            );
            assert!(matches!(
                post.message.as_ref(),
                CertifiedMergeSidecarMessage::Chunk(chunk)
                    if usize::try_from(chunk.chunk_index).ok() == Some(chunk_index)
            ));
            unique_payloads.insert(Arc::as_ptr(&post.message) as usize);
            let admission = reply_chunk_admission(post);
            let strong_count = Arc::strong_count(&post.message);
            assert!(admission.matches_materialized_chunk(&post.message));
            assert_eq!(
                Arc::strong_count(&post.message),
                strong_count,
                "matching must borrow the cached carrier without retaining another owner"
            );
            assert!(
                server
                    .acknowledge_outbound_chunk(&admission, now)
                    .expect("acknowledge the cached response")
            );
            emitted += 1;
        }
    }

    assert_eq!(emitted, source_count * expected_chunks);
    assert_eq!(unique_payloads.len(), expected_chunks);
    assert!(server.outbound.is_empty());
}

#[test]
fn sidecar_admission_matches_the_cached_arc_without_changing_ownership() {
    let response = vec![0x5A; 64];
    let (_, requester, _, request, now) = start_session(response.len(), 1);
    let hub = peer(b"cached admission hub");
    let mut routes = NetworkReplyRouteTestFixture::new(hub.clone());
    let route = routes.mint_via(requester.clone(), hub);
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, Some(&route), now);
    enqueue_test_response(&mut server, request, Some(route), response, now);
    let post = drain_one(&mut server, now);
    let admission = reply_chunk_admission(&post);
    let strong_count = Arc::strong_count(&post.message);

    assert!(admission.matches_materialized_chunk(&post.message));
    assert_eq!(
        Arc::strong_count(&post.message),
        strong_count,
        "matching must borrow the cached carrier without retaining another owner"
    );

    let mut altered = post.message.as_ref().clone();
    let CertifiedMergeSidecarMessage::Chunk(chunk) = &mut altered else {
        panic!("response fixture must be a chunk")
    };
    chunk.bytes[0] ^= 0xFF;
    assert!(!admission.matches_materialized_chunk(&Arc::new(altered)));
    assert!(
        server
            .acknowledge_outbound_chunk(&admission, now)
            .expect("acknowledge the cached response")
    );
    assert!(server.outbound.is_empty());
}

#[test]
fn sidecar_flush_refinement_advances_only_exact_source_chunk() {
    let len = MAX_CERTIFIED_MERGE_CHUNK_BYTES + 1;
    let (_, requester, _, request, now) = start_session(len, 3);
    let local_peer = request.responder.clone();
    let hub_a = peer(b"flush refinement hub a");
    let hub_b = peer(b"flush refinement hub b");
    let mut routes = NetworkReplyRouteTestFixture::new(hub_a.clone());
    let route_a = routes.mint_via(requester.clone(), hub_a);
    let route_b = routes.mint_via(requester.clone(), hub_b);
    let source_a = ServerRequestSource::Authenticated(route_a.source_key());
    let source_b = ServerRequestSource::Authenticated(route_b.source_key());
    let key = (requester.clone(), request.request_id);
    let mut server = MergeSidecarTransport::new();

    admit_materialize(&mut server, &request, Some(&route_a), now);
    enqueue_test_response(
        &mut server,
        request.clone(),
        Some(route_a.clone()),
        vec![0xA6; len],
        now,
    );
    assert!(matches!(
        server
            .admit_server_request(&requester, &request, Some(&route_b), &local_peer, now)
            .expect("source B attaches its independent cursor to shared bytes"),
        ServerRequestAdmission::Existing
    ));
    let first = server.drain_outbound_chunks(2, now);
    let first_a = first
        .iter()
        .find(|post| {
            post.reply_route
                .as_ref()
                .is_some_and(|route| route.same_delivery(&route_a))
        })
        .expect("source A receives chunk zero");
    let first_b = first
        .iter()
        .find(|post| {
            post.reply_route
                .as_ref()
                .is_some_and(|route| route.same_delivery(&route_b))
        })
        .expect("source B receives chunk zero");
    let admission_a = reply_chunk_admission(first_a);
    let admission_b = reply_chunk_admission(first_b);
    assert_eq!(server.outbound[&key].response_len, len);
    assert_eq!(server.outbound[&key].attempts[&source_a].next_chunk, 0);
    assert_eq!(server.outbound[&key].attempts[&source_b].next_chunk, 0);

    let mut missing_worker_trace = admission_a.clone();
    missing_worker_trace.confirmed_worker_trace = None;
    let mut disconnected_worker_trace = admission_a.clone();
    let disconnected_delivery_ordinal = disconnected_worker_trace
        .confirmed_worker_trace
        .expect("test admission carries its accepted worker transition")
        .delivery_ordinal_low
        .wrapping_add(1);
    disconnected_worker_trace
        .confirmed_worker_trace
        .as_mut()
        .expect("test admission carries its accepted worker transition")
        .delivery_ordinal_low = disconnected_delivery_ordinal;
    assert!(
        production_reliable_flush_trace_refines_outbound_ownership_kernel(
            disconnected_worker_trace
                .confirmed_worker_trace
                .expect("mutated trace remains present")
        ),
        "the mutation must preserve the worker leaf while breaking only the two-phase link"
    );
    let mut disconnected_source_owner = admission_a.clone();
    disconnected_source_owner
        .confirmed_worker_trace
        .as_mut()
        .expect("test admission carries its accepted worker transition")
        .source_key_identity
        .word0 ^= 1;
    let mut disconnected_delivery_route = admission_a.clone();
    disconnected_delivery_route
        .confirmed_worker_trace
        .as_mut()
        .expect("test admission carries its accepted worker transition")
        .delivery_route_identity
        .word0 ^= 1;
    let mut disconnected_writer_occurrence = admission_a.clone();
    disconnected_writer_occurrence
        .confirmed_worker_trace
        .as_mut()
        .expect("test admission carries its accepted worker transition")
        .writer_occurrence_identity
        .word0 ^= 1;
    let mut disconnected_timeout_attempt = admission_a.clone();
    let timeout_attempt = disconnected_timeout_attempt
        .confirmed_worker_trace
        .expect("test admission carries its accepted worker transition")
        .reply_writer_timeout_attempt
        .saturating_add(1);
    disconnected_timeout_attempt
        .confirmed_worker_trace
        .as_mut()
        .expect("test admission carries its accepted worker transition")
        .reply_writer_timeout_attempt = timeout_attempt;
    for (label, disconnected) in [
        ("source owner", &disconnected_source_owner),
        ("delivery route", &disconnected_delivery_route),
        ("writer occurrence", &disconnected_writer_occurrence),
        ("timeout attempt", &disconnected_timeout_attempt),
    ] {
        assert!(
            production_reliable_flush_trace_refines_outbound_ownership_kernel(
                disconnected
                    .confirmed_worker_trace
                    .expect("mutated trace remains present")
            ),
            "the {label} mutation must preserve the worker leaf while breaking the link"
        );
    }
    let mut wrong_bind = admission_a.clone();
    wrong_bind.confirmed_worker_trace = None;
    let wrong_bind_trace = disconnected_writer_occurrence
        .confirmed_worker_trace
        .expect("mutated trace remains present");
    assert!(matches!(
        wrong_bind.bind_confirmed_worker_trace(wrong_bind_trace),
        Err(MergeSidecarError::FlushIdentityMismatch(_))
    ));
    let mut source_owner_projection_mismatch = admission_a.clone();
    source_owner_projection_mismatch
        .projection
        .source_key_identity = Hash::new(b"foreign process-local source owner");
    let mut delivery_route_projection_mismatch = admission_a.clone();
    delivery_route_projection_mismatch
        .projection
        .delivery_route_identity = Hash::new(b"substituted exact delivery route");
    let mut writer_occurrence_projection_mismatch = admission_a.clone();
    writer_occurrence_projection_mismatch
        .projection
        .writer_occurrence_identity = Hash::new(b"rebuilt writer completion claim");
    let mut source_mismatch = admission_a.clone();
    source_mismatch.projection.authenticated_source =
        admission_b.projection.authenticated_source.clone();
    source_mismatch.source_key = admission_b.source_key.clone();
    let mut tenure_mismatch = admission_a.clone();
    tenure_mismatch.projection.connection_tenure_ordinal = tenure_mismatch
        .projection
        .connection_tenure_ordinal
        .saturating_add(1);
    let mut delivery_mismatch = admission_a.clone();
    delivery_mismatch.projection.delivery_ordinal = delivery_mismatch
        .projection
        .delivery_ordinal
        .saturating_add(1);
    let mut ticket_mismatch = admission_a.clone();
    ticket_mismatch.projection.ticket_id = ticket_mismatch.projection.ticket_id.saturating_add(1);
    let mut ticket_rank_mismatch = admission_a.clone();
    ticket_rank_mismatch.projection.ticket_rank = ticket_rank_mismatch
        .projection
        .ticket_rank
        .saturating_add(1);
    let mut ticket_topic_mismatch = admission_a.clone();
    ticket_topic_mismatch.projection.ticket_topic = Topic::Consensus;
    let mut timeout_attempt_mismatch = admission_a.clone();
    timeout_attempt_mismatch
        .projection
        .reply_writer_timeout_attempt = timeout_attempt_mismatch
        .projection
        .reply_writer_timeout_attempt
        .saturating_add(1);
    let mut ticket_digest_mismatch = admission_a.clone();
    ticket_digest_mismatch.projection.canonical_request_digest =
        Hash::new(b"mutated actor request digest");
    let mut stream_charge_mismatch = admission_a.clone();
    stream_charge_mismatch.projection.stream_wire_bytes = stream_charge_mismatch
        .projection
        .stream_wire_bytes
        .saturating_add(1);
    let mut payload_mismatch = admission_a.clone();
    payload_mismatch.projection.payload_digest = Hash::new(b"mutated sidecar payload");
    let mut request_mismatch = admission_a.clone();
    request_mismatch.projection.request_id = Hash::new(b"mutated sidecar request");
    let mut chunk_mismatch = admission_a.clone();
    chunk_mismatch.projection.chunk_index = 1;
    let mut cursor_mismatch = admission_a.clone();
    cursor_mismatch.projection.chunk_cursor_after = 2;
    let mut message_cursor_mismatch = admission_a.clone();
    message_cursor_mismatch.projection.message_cursor_after = 2;

    for (label, mismatched) in [
        ("missing worker trace", missing_worker_trace),
        ("disconnected worker trace", disconnected_worker_trace),
        ("disconnected source owner", disconnected_source_owner),
        ("disconnected delivery route", disconnected_delivery_route),
        (
            "disconnected writer occurrence",
            disconnected_writer_occurrence,
        ),
        ("disconnected timeout attempt", disconnected_timeout_attempt),
        ("source-owner projection", source_owner_projection_mismatch),
        (
            "delivery-route projection",
            delivery_route_projection_mismatch,
        ),
        (
            "writer-occurrence projection",
            writer_occurrence_projection_mismatch,
        ),
        ("source", source_mismatch),
        ("tenure", tenure_mismatch),
        ("delivery", delivery_mismatch),
        ("ticket", ticket_mismatch),
        ("ticket rank", ticket_rank_mismatch),
        ("ticket topic", ticket_topic_mismatch),
        ("timeout attempt", timeout_attempt_mismatch),
        ("ticket digest", ticket_digest_mismatch),
        ("stream charge", stream_charge_mismatch),
        ("payload", payload_mismatch),
        ("request", request_mismatch),
        ("chunk", chunk_mismatch),
        ("chunk cursor", cursor_mismatch),
        ("message cursor", message_cursor_mismatch),
    ] {
        assert_ne!(
            server.acknowledge_outbound_chunk(&mismatched, now),
            Ok(true),
            "{label} substitution must not advance any source"
        );
        assert_eq!(
            server.outbound[&key].attempts[&source_a].next_chunk, 0,
            "{label} substitution changed source A"
        );
        assert_eq!(
            server.outbound[&key].attempts[&source_b].next_chunk, 0,
            "{label} substitution changed source B"
        );
    }

    let exact_source_a_route = server.outbound[&key].attempts[&source_a]
        .reply_route
        .clone()
        .expect("source A retains its exact writer route");
    server
        .outbound
        .get_mut(&key)
        .expect("shared response remains materialized")
        .attempts
        .get_mut(&source_a)
        .expect("source A remains retained")
        .reply_route = Some(route_b.clone());
    assert_eq!(
        server.acknowledge_outbound_chunk(&admission_a, now),
        Ok(false),
        "a post-marker foreign route must fail before consuming the writer claim"
    );
    server
        .outbound
        .get_mut(&key)
        .expect("shared response remains materialized")
        .attempts
        .get_mut(&source_a)
        .expect("source A remains retained")
        .reply_route = Some(exact_source_a_route);
    server
        .outbound_order
        .push_back((key.clone(), source_a.clone()));
    server
        .outbound_order
        .push_back((key.clone(), source_a.clone()));
    assert!(matches!(
        server.acknowledge_outbound_chunk(&admission_a, now),
        Err(MergeSidecarError::FlushIdentityMismatch(_))
    ));
    server
        .outbound_order
        .retain(|(queued_key, queued_source)| queued_key != &key || queued_source != &source_a);

    assert!(
        server
            .acknowledge_outbound_chunk(&admission_a, now)
            .expect("the same exact source A claim remains usable after preflight rejection")
    );
    assert_eq!(server.outbound[&key].attempts[&source_a].next_chunk, 1);
    assert_eq!(server.outbound[&key].attempts[&source_b].next_chunk, 0);
    assert_eq!(
        server.outbound[&key].attempts[&source_b].in_flight_chunk,
        Some(0),
        "source A completion must not erase source B's current chunk"
    );
    assert!(
        server
            .acknowledge_outbound_chunk(&admission_b, now)
            .expect("exact source B acknowledgement")
    );
    assert_eq!(server.outbound[&key].attempts[&source_a].next_chunk, 1);
    assert_eq!(server.outbound[&key].attempts[&source_b].next_chunk, 1);
}

#[test]
fn sidecar_flush_admission_retains_timeout_attempt_identity() {
    let (_, requester, _, request, now) = start_session(1, 1);
    let mut routes = NetworkReplyRouteTestFixture::new(peer(b"timeout-attempt sidecar hub"));
    let route = routes.mint(requester.clone());
    let mut server = MergeSidecarTransport::new();
    admit_materialize(&mut server, &request, Some(&route), now);
    enqueue_test_response(&mut server, request, Some(route), vec![0xA7], now);
    let post = drain_one(&mut server, now);

    let admission = reply_chunk_admission_at_attempt(&post, 2);
    assert_eq!(admission.projection.reply_writer_timeout_attempt, 2);
    assert!(admission.matches_ack_identity(&admission.flush_identity));
    let trace = admission
        .confirmed_worker_trace
        .expect("fixture binds its exact worker trace");
    let application = reliable_flush_application_occurrence_projection(&admission)
        .expect("project the exact lane occurrence");
    assert_eq!(trace.reply_writer_timeout_attempt, 2);
    assert_eq!(application.reply_writer_timeout_attempt, 2);
    assert!(production_reliable_flush_two_phase_link_kernel(
        trace,
        application
    ));

    let mut mismatched = admission.clone();
    mismatched.projection.reply_writer_timeout_attempt = 3;
    assert!(
        !mismatched.matches_ack_identity(&mismatched.flush_identity),
        "a sidecar admission must reject a substituted timeout generation"
    );

    let service_generation = CertifiedMergeSidecarServiceGenerationV1(
        NonZeroU64::new(29).expect("non-zero service generation"),
    );
    let stream_epoch =
        CertifiedMergeSidecarStreamEpochV1(NonZeroU64::new(73).expect("non-zero stream epoch"));
    let sequence = semantic_sequence(11);
    let mut coordinate_admission = admission.clone();
    coordinate_admission.projection.service_generation = service_generation;
    coordinate_admission.projection.stream_epoch = stream_epoch;
    coordinate_admission.projection.semantic_sequence = sequence;
    let mut coordinate_worker = coordinate_admission
        .confirmed_worker_trace
        .expect("fixture binds its exact worker trace");
    coordinate_worker.service_generation = service_generation.get();
    coordinate_worker.stream_epoch = stream_epoch.get();
    coordinate_worker.semantic_sequence = sequence.get();

    let mut coordinate_application =
        reliable_flush_application_occurrence_projection(&coordinate_admission)
            .expect("project the distinct lane occurrence");
    assert_eq!(coordinate_application.service_generation, 29);
    assert_eq!(coordinate_application.stream_epoch, 73);
    assert_eq!(coordinate_application.semantic_sequence, 11);
    assert_eq!(coordinate_application.marker_service_generation, 29);
    assert_eq!(coordinate_application.marker_stream_epoch, 73);
    assert_eq!(coordinate_application.marker_semantic_sequence, 11);

    let mut marker = ServerPendingChunkIdentity::from_message(&post.message)
        .expect("the response fixture contains one sidecar chunk");
    marker.service_generation = CertifiedMergeSidecarServiceGenerationV1(
        NonZeroU64::new(31).expect("non-zero divergent service generation"),
    );
    marker.stream_epoch = CertifiedMergeSidecarStreamEpochV1(
        NonZeroU64::new(79).expect("non-zero divergent stream epoch"),
    );
    marker.semantic_sequence = semantic_sequence(13);
    project_reliable_flush_marker(&mut coordinate_application, &marker);
    assert_eq!(coordinate_application.service_generation, 29);
    assert_eq!(coordinate_application.stream_epoch, 73);
    assert_eq!(coordinate_application.semantic_sequence, 11);
    assert_eq!(coordinate_application.marker_service_generation, 31);
    assert_eq!(coordinate_application.marker_stream_epoch, 79);
    assert_eq!(coordinate_application.marker_semantic_sequence, 13);
    assert!(
        !production_reliable_flush_two_phase_link_kernel(coordinate_worker, coordinate_application),
        "a retained marker from another durable occurrence must break the two-phase link"
    );

    marker.service_generation = service_generation;
    marker.stream_epoch = stream_epoch;
    marker.semantic_sequence = sequence;
    project_reliable_flush_marker(&mut coordinate_application, &marker);
    assert!(
        production_reliable_flush_two_phase_link_kernel(coordinate_worker, coordinate_application),
        "pairwise-distinct matching coordinates must retain the exact two-phase link"
    );
}
