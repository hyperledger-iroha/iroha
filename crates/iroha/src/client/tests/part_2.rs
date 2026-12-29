fn sample_commit_qc(block_header: &BlockHeader) -> Qc {
    let validator_set: Vec<PeerId> = Vec::new();
    Qc {
        phase: CertPhase::Commit,
        subject_block_hash: block_header.hash(),
        parent_state_root: Hash::prehashed([0xEA; Hash::LENGTH]),
        post_state_root: Hash::prehashed([0xEE; Hash::LENGTH]),
        height: block_header.height().get(),
        view: block_header.view_change_index(),
        epoch: 1,
        chain_order_hash: default_chain_order_hash(),
        rechain_seq: 0,
        mode_tag: PERMISSIONED_TAG.to_string(),
        highest_qc: None,
        validator_set_hash: HashOf::new(&validator_set),
        validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
        validator_set,
        aggregate: QcAggregate {
            signers_bitmap: vec![0b1010_0001],
            bls_aggregate_signature: vec![0xAB; 48],
        },
    }
}

fn sample_sumeragi_v2_status(height: u64, view: u64, leader: u32) -> SumeragiV2Status {
    SumeragiV2Status {
        protocol_version: PROTOCOL_VERSION,
        node_fingerprint: Hash::new(b"client-status-node"),
        build_fingerprint: Hash::new(b"client-status-build"),
        config_fingerprint: Hash::new(b"client-status-config"),
        restart_required: false,
        height_context_id: HeightContextId(HashOf::from_untyped_unchecked(Hash::new(
            b"client-status-height-context",
        ))),
        height,
        view,
        phase: SumeragiV2StatusPhase::AwaitingProposal,
        leader,
        locked_prepare_qc: None,
        highest_prepare_qc: None,
        last_timeout_certificate: None,
        body_state: SumeragiV2BodyState::Missing,
        pending_persistence_id: None,
        last_committed_height: height.saturating_sub(1),
        last_committed_subject: None,
        height_context: SumeragiV2HeightContextStatus {
            epoch: 1,
            epoch_end_height: height.saturating_add(100),
            mode: ConsensusMode::Permissioned,
            epoch_seed: [0xA5; 32],
            validator_count: 4,
            quorum: DualQuorum {
                min_signers: 3,
                total_power: 4,
            },
        },
        last_commit_qc: None,
        liveness: SumeragiV2LivenessStatus::default(),
    }
}

fn sample_sumeragi_status_with_relay() -> (SumeragiDiagnosticsStatus, LaneRelayEnvelope) {
    let settlement = LaneBlockCommitment {
        block_height: 12,
        lane_id: LaneId::new(1),
        dataspace_id: DataSpaceId::new(7),
        lane_incarnation: Hash::new(b"client-lane-payload-incarnation"),
        tx_count: 1,
        total_local_amount: "0.5".parse().expect("valid settlement quantity"),
        total_xor_due: "0.25".parse().expect("valid settlement quantity"),
        total_xor_after_haircut: "0.24".parse().expect("valid settlement quantity"),
        total_xor_variance: "0.01".parse().expect("valid settlement quantity"),
        swap_metadata: Some(LaneSwapMetadata {
            epsilon_bps: 35,
            twap_window_seconds: 120,
            liquidity_profile: LaneLiquidityProfile::Tier2,
            twap_local_per_xor: "123.456".parse().expect("canonical TWAP"),
            volatility_class: LaneVolatilityClass::Elevated,
        }),
        receipts: vec![LaneSettlementReceipt {
            source_id: [0x11; 32],
            local_amount: "0.5".parse().expect("valid settlement quantity"),
            xor_due: "0.25".parse().expect("valid settlement quantity"),
            xor_after_haircut: "0.24".parse().expect("valid settlement quantity"),
            xor_variance: "0.01".parse().expect("valid settlement quantity"),
            timestamp_ms: 1_724_000_000_000,
        }],
        nexus_fee_receipts: Vec::new(),
        native_amx_receipts: Vec::new(),
    };
    let da_hash = Some(HashOf::from_untyped_unchecked(Hash::prehashed(
        [0xDD; Hash::LENGTH],
    )));
    let mut block_header = BlockHeader::new(
        NonZeroU64::new(12).expect("nonzero height"),
        None,
        None,
        None,
        1_700_000_000_000,
        0,
    );
    block_header.set_da_commitments_hash(da_hash);
    let commit_qc = sample_commit_qc(&block_header);
    let relay_envelope = LaneRelayEnvelope::new(
        block_header,
        Some(commit_qc),
        da_hash,
        settlement.clone(),
        256,
    )
    .expect("construct lane relay envelope");
    let status = SumeragiDiagnosticsStatus {
        pipeline_execution: SumeragiPipelineExecutionStatus::default(),
        tx_queue_depth: 7,
        tx_queue_capacity: 20,
        tx_queue_retained_bytes: 3_072,
        tx_queue_max_retained_bytes: 4_096,
        tx_queue_saturated: true,
        tx_queue_saturated_by_count: false,
        tx_queue_saturated_by_bytes: true,
        tx_queue_saturated_by_age: true,
        tx_queue_oldest_queued_age_ms: 1_250,
        npos: None,
        lane_commitments: Vec::new(),
        dataspace_commitments: Vec::new(),
        lane_settlement_commitments: vec![settlement],
        lane_relay_envelopes: vec![relay_envelope.clone()],
        lane_payload_ownerships: Vec::new(),
        committed_lane_blocks: Vec::new(),
        lane_block_sessions: Vec::new(),
        lane_governance_sealed_total: 0,
        lane_governance_sealed_aliases: Vec::new(),
        lane_governance: Vec::new(),
        native_amx_participant_applications: Vec::new(),
        autonomous_lane_executions: Vec::new(),
    };
    (status, relay_envelope)
}

fn make_lane_relay_for_status(
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    block_height: u64,
    timestamp_ms: u64,
) -> LaneRelayEnvelope {
    let settlement = LaneBlockCommitment {
        block_height,
        lane_id,
        lane_incarnation: iroha_crypto::Hash::new(b"lane-block-commitment-incarnation"),
        dataspace_id,
        tx_count: 1,
        total_local_amount: "0.00001".parse().expect("valid settlement quantity"),
        total_xor_due: "0.000005".parse().expect("valid settlement quantity"),
        total_xor_after_haircut: "0.000004".parse().expect("valid settlement quantity"),
        total_xor_variance: "0.000001".parse().expect("valid settlement quantity"),
        swap_metadata: None,
        receipts: Vec::new(),
        nexus_fee_receipts: Vec::new(),
        native_amx_receipts: Vec::new(),
    };
    let block_header = BlockHeader::new(
        NonZeroU64::new(block_height).expect("nonzero height"),
        None,
        None,
        None,
        timestamp_ms,
        0,
    );
    LaneRelayEnvelope::new(block_header, None, None, settlement, 0).expect("lane relay")
}

fn config_factory() -> Config {
    let (account_id, key_pair) = gen_account_in("wonderland");
    Config {
        chain: ChainId::from("00000000-0000-0000-0000-000000000000"),
        key_pair,
        account: account_id,
        account_chain_discriminant: iroha_config::parameters::defaults::common::chain_discriminant(
        ),
        torii_api_url: "http://127.0.0.1:8080".parse().unwrap(),
        torii_request_timeout: crate::config::DEFAULT_TORII_REQUEST_TIMEOUT,
        basic_auth: None,
        transaction_add_nonce: false,
        transaction_ttl: Duration::from_secs(5),
        transaction_status_timeout: Duration::from_secs(10),
        connect_queue_root: crate::config::default_connect_queue_root(),
        soracloud_http_witness_file: None,
        sorafs_alias_cache: default_alias_policy(),
        sorafs_anonymity_policy: AnonymityPolicy::GuardPq,
        sorafs_rollout_phase: SorafsRolloutPhase::Canary,
    }
}

#[test]
fn events_ws_flow_uses_framed_norito() {
    use crate::data_model::events::{
        EventBox, EventFilterBox,
        pipeline::{
            PipelineEventBox, PipelineEventFilterBox, PipelineWarning, TransactionEventFilter,
        },
        stream::{EventMessage, EventSubscriptionRequest},
    };

    let filters = vec![EventFilterBox::Pipeline(
        PipelineEventFilterBox::Transaction(TransactionEventFilter::default()),
    )];
    let init = events_api::flow::Init::new(
        filters.clone(),
        HashMap::new(),
        "http://127.0.0.1:8080".parse().expect("valid url"),
    )
    .expect("init events handler");
    let init_data = <events_api::flow::Init as crate::http::ws::conn_flow::Init<
        crate::http_default::DefaultWebSocketRequestBuilder,
    >>::init(init);
    let decoded: EventSubscriptionRequest = norito::decode_from_bytes(&init_data.first_message)
        .expect("decode event subscription request");
    assert_eq!(decoded.filters, filters);
    assert!(decoded.proof_backend.is_none());
    assert!(decoded.proof_call_hash.is_none());
    assert!(decoded.proof_envelope_hash.is_none());

    let header = BlockHeader::new(NonZeroU64::new(1).expect("height"), None, None, None, 0, 0);
    let warning = PipelineWarning {
        header,
        kind: "test".to_string(),
        details: "details".to_string(),
    };
    let event = EventBox::Pipeline(PipelineEventBox::Warning(warning));
    let bytes = norito::to_bytes(&EventMessage(event.clone())).expect("encode event message");
    let decoded_event = events_api::flow::Events
        .message(bytes)
        .expect("decode event message");
    assert_eq!(decoded_event, event);
}

#[test]
fn canonical_websocket_headers_bind_the_norito_subprotocol() {
    let mut headers = HashMap::from([("X-API-Token".to_owned(), "secret".to_owned())]);
    headers.insert(
        "sec-websocket-protocol".to_owned(),
        NORITO_V1_WEBSOCKET_SUBPROTOCOL.to_owned(),
    );
    let headers = canonical_norito_websocket_headers(headers).expect("canonical headers");
    assert_eq!(
        headers.get("Sec-WebSocket-Protocol").map(String::as_str),
        Some(NORITO_V1_WEBSOCKET_SUBPROTOCOL)
    );
    assert_eq!(
        headers.get("X-API-Token").map(String::as_str),
        Some("secret")
    );
    assert_eq!(
        headers
            .keys()
            .filter(|name| name.eq_ignore_ascii_case("sec-websocket-protocol"))
            .count(),
        1
    );
}

#[test]
fn canonical_websocket_headers_reject_conflicts_and_resume_headers() {
    let conflicting = HashMap::from([(
        "Sec-WebSocket-Protocol".to_owned(),
        "other-protocol".to_owned(),
    )]);
    let error = canonical_norito_websocket_headers(conflicting)
        .expect_err("conflicting protocol must fail");
    assert!(
        error
            .to_string()
            .contains("conflicting Sec-WebSocket-Protocol")
    );

    let resume = HashMap::from([("LAST-EVENT-ID".to_owned(), "cursor".to_owned())]);
    let error = canonical_norito_websocket_headers(resume)
        .expect_err("SSE resume header must fail on WebSocket");
    assert_error_contains(&error, "Last-Event-ID is unsupported");
}

#[test]
fn events_websocket_rejects_empty_filter_set_before_connecting() {
    let error = match events_api::flow::Init::new(
        Vec::new(),
        HashMap::new(),
        "http://127.0.0.1:8080/v1/events/ws"
            .parse()
            .expect("valid URL"),
    ) {
        Ok(_) => panic!("empty filter set must fail"),
        Err(error) => error,
    };
    assert_error_contains(&error, "at least one filter");
}

#[test]
fn blocks_ws_flow_uses_framed_norito() {
    use crate::{
        crypto::{PrivateKey, PublicKey},
        data_model::{
            block::{SignedBlock, stream::BlockMessage, stream::BlockSubscriptionRequest},
            prelude::{AccountId, ChainId, DomainId, TransactionBuilder},
        },
    };

    let height = NonZeroU64::new(1).expect("height");
    let init = blocks_api::flow::Init::new(
        height,
        HashMap::new(),
        "http://127.0.0.1:8080".parse().expect("valid url"),
    )
    .expect("init blocks handler");
    let init_data = <blocks_api::flow::Init as crate::http::ws::conn_flow::Init<
        crate::http_default::DefaultWebSocketRequestBuilder,
    >>::init(init);
    let decoded: BlockSubscriptionRequest = norito::decode_from_bytes(&init_data.first_message)
        .expect("decode block subscription request");
    assert_eq!(decoded.0, height);

    let chain: ChainId = "00000000-0000-0000-0000-000000000000"
        .parse()
        .expect("chain id");
    let _domain: DomainId = DomainId::try_new("wonderland", "universal").expect("domain id");
    let public_key: PublicKey =
        "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"
            .parse()
            .expect("public key");
    let private_key: PrivateKey =
        "802620CCF31D85E3B32A4BEA59987CE0C78E3B8E2DB93881468AB2435FE45D5C9DCD53"
            .parse()
            .expect("private key");
    let authority = AccountId::new(public_key);
    let tx = TransactionBuilder::new(
        chain,
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .try_sign(&private_key)
    .expect("block stream fixture transaction should sign");
    let block = SignedBlock::genesis(vec![tx], &private_key, None, None);

    let bytes = norito::to_bytes(&BlockMessage(block.clone())).expect("encode block message");
    let decoded_block = blocks_api::flow::Events
        .message(bytes)
        .expect("decode block message");
    assert_eq!(decoded_block, block);
}

#[test]
fn build_da_ingest_request_uses_client_context() {
    let client = client_with_base_url(base_url());
    let params = DaIngestParams {
        lane_id: LaneId::new(7),
        epoch: 11,
        ..DaIngestParams::default()
    };
    let metadata = ExtraMetadata::default();
    let manifest_bytes = Some(vec![0xAA, 0xBB]);
    let payload = vec![0x10, 0x20, 0x30, 0x40];
    let request = client
        .build_da_ingest_request(
            payload.clone(),
            &params,
            metadata.clone(),
            manifest_bytes.clone(),
        )
        .expect("build DA ingest request");
    assert_eq!(request.payload, payload);
    assert_eq!(request.metadata, metadata);
    assert_eq!(request.norito_manifest, manifest_bytes);
    assert_eq!(request.lane_id, params.lane_id);
    assert_eq!(request.submitter, client.key_pair.public_key().clone());
    let expected_blob = blake3::hash(&payload);
    assert_eq!(request.client_blob_id.as_ref(), expected_blob.as_bytes());
}

fn inline_chunk_profile() -> sorafs_manifest::ChunkingProfileV1 {
    use sorafs_manifest::{ChunkingProfileV1, ProfileId, chunker_registry};

    ChunkingProfileV1 {
        profile_id: ProfileId(0),
        namespace: "inline".into(),
        name: "inline".into(),
        semver: "0.0.0".into(),
        min_size: 512,
        target_size: 512,
        max_size: 512,
        break_mask: 1,
        multihash_code: chunker_registry::DEFAULT_MULTIHASH_CODE,
        aliases: vec!["inline.inline@0.0.0".into()],
    }
}

fn inline_pdp_commitment(
    manifest_digest: [u8; 32],
    payload: &[u8],
    sample_window: u64,
    sealed_at: u64,
) -> sorafs_manifest::pdp::PdpCommitmentV1 {
    use sorafs_manifest::pdp::{PdpCommitmentV1, PdpMerkleTreeV1};

    let tree = PdpMerkleTreeV1::from_bytes(payload).expect("build inline PDP tree");
    PdpCommitmentV1::from_tree(
        &tree,
        manifest_digest,
        inline_chunk_profile(),
        u16::try_from(sample_window).expect("sample window should fit in commitment layout"),
        sealed_at,
    )
    .expect("build canonical inline PDP commitment")
}

fn sample_ingest_receipt() -> DaIngestReceipt {
    DaIngestReceipt {
        client_blob_id: BlobDigest::new([0x11; 32]),
        lane_id: LaneId::new(0),
        epoch: 0,
        blob_hash: BlobDigest::new([0x22; 32]),
        chunk_root: BlobDigest::new([0x33; 32]),
        manifest_hash: BlobDigest::new([0x44; 32]),
        storage_ticket: StorageTicketId::new([0x55; 32]),
        pdp_commitment: None,
        stripe_layout: DaStripeLayout {
            total_stripes: 1,
            shards_per_stripe: 1,
            row_parity_stripes: 0,
        },
        queued_at_unix: 1,
        rent_quote: DaRentQuote::default(),
        operator_signature: iroha_crypto::Signature::try_from_bytes(&[0x42u8; 64])
            .expect("nonzero DA receipt signature fixture"),
    }
}

#[test]
fn submit_da_blob_posts_payload_and_parses_response() {
    let client = client_with_base_url(base_url());
    let params = DaIngestParams::default();
    let metadata = ExtraMetadata::default();
    let payload = vec![0xAB, 0xCD, 0xEF];

    let commitment_b64 = base64::engine::general_purpose::STANDARD.encode(
        norito::to_bytes(&inline_pdp_commitment([1u8; 32], &payload, 1, 1))
            .expect("encode commitment"),
    );
    let receipt = sample_ingest_receipt();
    let response_payload = DaIngestResponsePayload {
        status: "accepted".into(),
        duplicate: false,
        receipt: Some(receipt.clone()),
    };
    let response_body = norito::json::to_vec(&response_payload).expect("encode response payload");
    let response = HttpResponse::builder()
        .status(StatusCode::ACCEPTED)
        .header("content-type", APPLICATION_JSON)
        .header(PDP_COMMITMENT_HEADER, commitment_b64)
        .body(response_body.clone())
        .expect("response build");

    let (result, snapshot) = capture_single_request(response, || {
        client.submit_da_blob(payload.clone(), &params, metadata.clone(), None)
    });
    let result = result.expect("submit da blob");
    assert_eq!(result.status, "accepted");
    assert!(!result.duplicate);
    assert_eq!(result.payload_len, payload.len());
    let expected_blob = BlobDigest::from_hash(blake3::hash(&payload));
    assert_eq!(result.client_blob_id, expected_blob);
    assert_eq!(result.receipt, Some(receipt));
    let receipt_json = result.receipt_json.expect("receipt json");
    assert!(receipt_json.contains("queued_at_unix"));
    assert!(result.pdp_commitment.is_some());
    assert_eq!(
        result.client_blob_id.as_ref(),
        blake3::hash(&payload).as_bytes()
    );

    assert_route(&snapshot, HttpMethod::POST, "/v1/da/ingest");
    assert!(
        snapshot
            .headers
            .iter()
            .any(|(name, value)| name.eq_ignore_ascii_case("accept") && value == APPLICATION_JSON),
        "missing Accept header"
    );
    let echoed: DaIngestRequest =
        norito::json::from_slice(&snapshot.body).expect("decode echoed request");
    assert_eq!(echoed.payload, payload);
    assert_eq!(echoed.lane_id, params.lane_id);
}

#[test]
fn write_da_ingest_request_persists_request_files() {
    let client = client_with_base_url(base_url());
    let params = DaIngestParams::default();
    let dir = tempdir().expect("tempdir");

    let paths = client
        .write_da_ingest_request(
            vec![0xDE, 0xAD],
            &params,
            ExtraMetadata::default(),
            None,
            dir.path(),
        )
        .expect("persist DA request");

    assert!(paths.request_raw.exists());
    assert!(paths.request_json.exists());
    assert!(paths.receipt_raw.is_none());
    assert!(paths.receipt_json.is_none());
    assert!(paths.response_headers_json.is_none());

    let raw_bytes = fs::read(&paths.request_raw).expect("read request bytes");
    let decoded: DaIngestRequest = decode_from_bytes(&raw_bytes).expect("decode persisted request");
    assert_eq!(decoded.chunk_size, params.chunk_size);
    let lane_id = decoded.lane_id;
    assert_eq!(lane_id.as_u32(), params.lane_id.as_u32());

    let request_json = fs::read(&paths.request_json).expect("read request json");
    let value: JsonValue = norito::json::from_slice(&request_json).expect("parse request json");
    assert_json_u64(&value, "total_size", 2);
}

#[test]
fn submit_da_blob_to_dir_persists_cli_artifacts() {
    let client = client_with_base_url(base_url());
    let params = DaIngestParams::default();
    let payload = vec![0x01, 0x02, 0x03];
    let dir = tempdir().expect("tempdir");

    let commitment = inline_pdp_commitment([0xAA; 32], &payload, 2, 99);
    let commitment_b64 = base64::engine::general_purpose::STANDARD
        .encode(norito::to_bytes(&commitment).expect("encode commitment"));
    let receipt = sample_ingest_receipt();
    let response_payload = DaIngestResponsePayload {
        status: "accepted".into(),
        duplicate: false,
        receipt: Some(receipt.clone()),
    };
    let response_body = norito::json::to_vec(&response_payload).expect("encode response payload");
    let response = HttpResponse::builder()
        .status(StatusCode::ACCEPTED)
        .header("content-type", APPLICATION_JSON)
        .header(PDP_COMMITMENT_HEADER, commitment_b64.clone())
        .body(response_body.clone())
        .expect("response build");

    let (result, snapshot) = capture_single_request(response, || {
        client.submit_da_blob_to_dir(
            payload.clone(),
            &params,
            ExtraMetadata::default(),
            None,
            dir.path(),
        )
    });
    let (result, paths) = result.expect("submit da blob");

    assert!(paths.request_raw.exists());
    assert!(paths.request_json.exists());
    assert!(paths.receipt_raw.as_ref().is_some_and(|path| path.exists()));
    assert!(
        paths
            .receipt_json
            .as_ref()
            .is_some_and(|path| path.exists())
    );
    assert!(
        paths
            .response_headers_json
            .as_ref()
            .is_some_and(|path| path.exists())
    );

    let receipt_bytes =
        fs::read(paths.receipt_raw.as_ref().expect("receipt path")).expect("read receipt");
    let decoded: DaIngestReceipt =
        decode_from_bytes(&receipt_bytes).expect("decode persisted receipt");
    assert_eq!(decoded.client_blob_id, receipt.client_blob_id);

    let header_path = paths
        .response_headers_json
        .as_ref()
        .expect("headers path present");
    let header_json: JsonValue =
        norito::json::from_slice(&fs::read(header_path).expect("read headers json"))
            .expect("parse header json");
    assert_json_str(&header_json, PDP_COMMITMENT_HEADER, &commitment_b64);
    assert_eq!(result.receipt, Some(receipt));

    assert_eq!(snapshot.url.path(), "/v1/da/ingest");
}

#[test]
fn build_da_proof_summary_from_session_emits_proofs() {
    let payload = vec![0xAB, 0xCD, 0xEF, 0x01];
    let bundle = manifest_bundle_from_payload(&payload);
    let session = sample_fetch_session(&payload);
    let (summary, applied) =
        Client::build_da_proof_summary_from_session(&bundle, &session, &DaProofConfig::default())
            .expect("proof summary");
    assert_eq!(applied.sample_count, DaProofConfig::default().sample_count);
    let expected_hash = hex::encode(blake3::hash(&payload).as_bytes());
    assert_json_str(&summary, "blob_hash", expected_hash.as_str());
    assert!(summary.get("proofs").is_some());
}

#[test]
fn build_da_car_plan_matches_manifest() {
    let (bundle, payload) = sample_da_manifest_bundle();
    let manifest = bundle.decode_manifest().expect("manifest decode");
    let plan = Client::build_da_car_plan(&bundle).expect("car plan");
    assert_eq!(plan.chunk_profile.min_size, manifest.chunk_size as usize);
    assert_eq!(plan.chunk_profile.target_size, manifest.chunk_size as usize);
    assert_eq!(plan.chunk_profile.max_size, manifest.chunk_size as usize);
    assert_eq!(plan.content_length, manifest.total_size);
    assert_eq!(plan.content_length, payload.len() as u64);
    assert_eq!(plan.chunks.len(), manifest.chunks.len());
    let first_chunk = plan.chunks.first().expect("chunk entry");
    let expected_chunk = manifest.chunks.first().expect("manifest chunk");
    assert_eq!(first_chunk.offset, expected_chunk.offset);
    assert_eq!(first_chunk.length, expected_chunk.length);
    assert_eq!(first_chunk.digest, *expected_chunk.commitment.as_ref());
    assert_eq!(plan.files.len(), 1);
    let file = &plan.files[0];
    assert_eq!(file.path, vec!["payload.bin".to_owned()]);
    assert_eq!(file.chunk_count, manifest.chunks.len());
    assert_eq!(file.size, manifest.total_size);
}

#[test]
fn prove_da_payload_validates_payload_and_emits_summary() {
    let (bundle, payload) = sample_da_manifest_bundle();
    let summary =
        Client::prove_da_payload(&bundle, &payload, &DaProofConfig::default()).expect("proof");
    let expected_hash = hex::encode(blake3::hash(&payload).as_bytes());
    assert_json_str(&summary, "blob_hash", expected_hash.as_str());
    assert!(summary.get("proofs").is_some());
}

#[test]
fn prove_da_payload_rejects_mismatched_payload() {
    let (bundle, payload) = sample_da_manifest_bundle();
    let mut corrupted = payload.clone();
    if let Some(first) = corrupted.first_mut() {
        *first ^= 0xFF;
    } else {
        panic!("non-empty payload");
    }
    let err = Client::prove_da_payload(&bundle, &corrupted, &DaProofConfig::default())
        .expect_err("payload mismatch should fail");
    let msg = err.to_string();
    assert!(
        msg.contains("payload hash mismatch") || msg.contains("ingest payload"),
        "unexpected error: {msg}"
    );
}

#[test]
fn get_da_manifest_bundle_fetches_without_query_parameters() {
    let (mut bundle, _) = sample_da_manifest_bundle();
    let response = manifest_bundle_response(&mut bundle);
    let client = client_with_base_url(base_url());

    let (fetched, snapshot) = capture_single_request(response, || {
        client.get_da_manifest_bundle(&bundle.storage_ticket_hex)
    });
    let fetched = fetched.expect("fetch manifest");
    assert_eq!(
        snapshot.url.path(),
        format!("/v1/da/manifests/{}", bundle.storage_ticket_hex)
    );
    assert_eq!(snapshot.url.query(), None);
    assert_eq!(fetched.storage_ticket_hex, bundle.storage_ticket_hex);
}

fn sample_gateway_fetch_inputs(
    bundle: &DaManifestBundle,
) -> (
    SorafsGatewayFetchConfig,
    Vec<SorafsGatewayProviderInput>,
    SorafsGatewayFetchOptions,
) {
    let gateway_config = SorafsGatewayFetchConfig {
        manifest_id_hex: bundle.storage_ticket_hex.clone(),
        chunker_handle: "sorafs.sf1@1.0.0".into(),
        manifest_envelope_b64: None,
        client_id: Some("sdk-tests".into()),
        expected_manifest_cid_hex: None,
        blinded_cid_b64: None,
        salt_epoch: None,
        expected_cache_version: None,
    };
    let providers = vec![SorafsGatewayProviderInput {
        name: "provider-1".into(),
        provider_id_hex: hex::encode([0x11u8; 32]),
        gateway_public_key_hex: hex::encode([0x22u8; 32]),
        base_url: "https://gateway.test".into(),
        stream_token_b64: base64::engine::general_purpose::STANDARD.encode(b"stream-token"),
        privacy_events_url: None,
    }];
    let options = SorafsGatewayFetchOptions {
        telemetry_region: Some("test-region".into()),
        ..SorafsGatewayFetchOptions::default()
    };
    (gateway_config, providers, options)
}

#[test]
fn prove_da_availability_uses_gateway_fetch_hook() {
    type FetchCall = (u64, usize, String, Option<String>, usize);

    let (mut bundle, payload) = sample_da_manifest_bundle();
    let response = manifest_bundle_response(&mut bundle);
    let client = client_with_base_url(base_url());

    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let fetch_calls: Arc<Mutex<Vec<FetchCall>>> = Arc::new(Mutex::new(Vec::new()));
    let (gateway_config, providers, options) = sample_gateway_fetch_inputs(&bundle);

    let proof = with_mock_http(respond_with(&snapshots, response), || {
        with_mock_sorafs_fetch(
            {
                let payload = payload.clone();
                let fetch_calls = Arc::clone(&fetch_calls);
                move |plan, cfg, provider_inputs, opts| {
                    fetch_calls.lock().expect("lock fetch calls").push((
                        plan.content_length,
                        plan.chunks.len(),
                        cfg.manifest_id_hex.clone(),
                        opts.telemetry_region.clone(),
                        provider_inputs.len(),
                    ));
                    Ok(sample_fetch_session(&payload))
                }
            },
            || {
                tokio::runtime::Runtime::new().expect("runtime").block_on(
                    client.prove_da_availability(
                        &bundle.storage_ticket_hex,
                        gateway_config.clone(),
                        providers.clone(),
                        options.clone(),
                        DaProofConfig::default(),
                    ),
                )
            },
        )
    })
    .expect("availability proof");

    assert_eq!(proof.manifest.storage_ticket_hex, bundle.storage_ticket_hex);
    assert_eq!(
        proof
            .fetch_session
            .outcome
            .chunks
            .first()
            .expect("chunk")
            .as_slice(),
        payload.as_slice()
    );
    let expected_hash = hex::encode(blake3::hash(&payload).as_bytes());
    assert_json_str(&proof.proof_summary, "blob_hash", &expected_hash);

    let calls = fetch_calls.lock().expect("lock fetch calls");
    assert_eq!(calls.len(), 1);
    let (content_length, chunk_count, manifest_id, region, provider_count) = &calls[0];
    assert_eq!(*content_length, payload.len() as u64);
    assert_eq!(*chunk_count, 1);
    assert_eq!(manifest_id, &gateway_config.manifest_id_hex);
    assert_eq!(region.as_deref(), Some("test-region"));
    assert_eq!(*provider_count, providers.len());

    let store = snapshots.lock().expect("lock snapshot store");
    assert_eq!(store.len(), 1);
    assert!(
        store[0]
            .url
            .path()
            .ends_with(&format!("/v1/da/manifests/{}", bundle.storage_ticket_hex))
    );
}

#[test]
fn prove_da_availability_to_dir_persists_artifacts() {
    let (mut bundle, payload) = sample_da_manifest_bundle();
    let response = manifest_bundle_response(&mut bundle);
    let client = client_with_base_url(base_url());
    let dir = tempdir().expect("tempdir");
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));

    let (gateway_config, providers, _) = sample_gateway_fetch_inputs(&bundle);
    let proof_config = DaProofConfig {
        sample_count: 2,
        sample_seed: 99,
        leaf_indexes: vec![0],
    };

    let (proof, paths) = with_mock_http(respond_with(&snapshots, response), || {
        with_mock_sorafs_fetch(
            {
                let payload = payload.clone();
                move |_plan, _cfg, _providers, _opts| Ok(sample_fetch_session(&payload))
            },
            || {
                tokio::runtime::Runtime::new().expect("runtime").block_on(
                    client.prove_da_availability_to_dir(
                        &bundle.storage_ticket_hex,
                        gateway_config.clone(),
                        providers.clone(),
                        SorafsGatewayFetchOptions::default(),
                        proof_config.clone(),
                        dir.path(),
                    ),
                )
            },
        )
    })
    .expect("persisted proof");

    assert!(paths.manifest.manifest_raw.exists());
    assert!(paths.manifest.manifest_json.exists());
    assert!(paths.manifest.chunk_plan.exists());
    assert!(paths.payload_path.exists());
    assert!(paths.proof_summary_path.exists());

    let payload_disk = fs::read(&paths.payload_path).expect("read payload");
    assert_eq!(payload_disk, payload);

    let summary_json = fs::read_to_string(&paths.proof_summary_path).expect("summary json");
    let summary: JsonValue =
        norito::json::from_str(&summary_json).expect("parse proof summary json");
    let expected_manifest_path = paths.manifest.manifest_raw.display().to_string();
    assert_json_str(&summary, "manifest_path", expected_manifest_path.as_str());
    assert_eq!(proof.proof_config.sample_count, proof_config.sample_count);
    assert!(
        summary
            .get("proofs")
            .and_then(JsonValue::as_array)
            .is_some()
    );
    let expected_scoreboard = dir.path().join("scoreboard.json");
    assert_eq!(
        paths.scoreboard_path.as_deref(),
        Some(expected_scoreboard.as_path())
    );
}

#[test]
fn prove_da_availability_to_dir_honours_existing_scoreboard_path() {
    let (mut bundle, payload) = sample_da_manifest_bundle();
    let response = manifest_bundle_response(&mut bundle);
    let client = client_with_base_url(base_url());
    let dir = tempdir().expect("tempdir");
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));

    let (gateway_config, providers, _) = sample_gateway_fetch_inputs(&bundle);
    let scoreboard_override = dir.path().join("custom_scoreboard.json");
    let fetch_options = SorafsGatewayFetchOptions {
        scoreboard: Some(SorafsGatewayScoreboardOptions {
            persist_path: Some(scoreboard_override.clone()),
            now_unix_secs: Some(7),
            metadata: None,
            telemetry_source_label: Some("custom".into()),
        }),
        ..Default::default()
    };

    let (_proof, paths) = with_mock_http(respond_with(&snapshots, response), || {
        with_mock_sorafs_fetch(
            {
                let payload = payload.clone();
                let scoreboard_override = scoreboard_override.clone();
                move |_plan, _cfg, _providers, options| {
                    assert_eq!(
                        options
                            .scoreboard
                            .as_ref()
                            .and_then(|opt| opt.persist_path.as_ref()),
                        Some(&scoreboard_override)
                    );
                    Ok(sample_fetch_session(&payload))
                }
            },
            || {
                tokio::runtime::Runtime::new().expect("runtime").block_on(
                    client.prove_da_availability_to_dir(
                        &bundle.storage_ticket_hex,
                        gateway_config.clone(),
                        providers.clone(),
                        fetch_options.clone(),
                        DaProofConfig::default(),
                        dir.path(),
                    ),
                )
            },
        )
    })
    .expect("prove da availability with scoreboard override");

    assert_eq!(
        paths.scoreboard_path.as_deref(),
        Some(scoreboard_override.as_path())
    );
}

#[test]
fn fetch_da_manifest_to_dir_persists_outputs() {
    let (mut bundle, _) = sample_da_manifest_bundle();
    let response = manifest_bundle_response(&mut bundle);

    let client = client_with_base_url(base_url());
    let dir = tempdir().expect("tempdir");
    let (paths, snapshot) = capture_single_request(response, || {
        client.fetch_da_manifest_to_dir(&format!("0x{}", bundle.storage_ticket_hex), dir.path())
    });
    let paths = paths.expect("persist manifest bundle");

    assert!(paths.manifest_raw.exists());
    assert!(paths.manifest_json.exists());
    assert!(paths.chunk_plan.exists());
    assert_eq!(
        fs::read(&paths.manifest_raw).expect("read manifest"),
        bundle.manifest_bytes
    );
    let manifest_json = fs::read_to_string(&paths.manifest_json).expect("read manifest json");
    let manifest_value: JsonValue =
        norito::json::from_slice(manifest_json.as_bytes()).expect("manifest json parses");
    assert!(manifest_value.is_object());
    let chunk_plan_json = fs::read_to_string(&paths.chunk_plan).expect("read chunk plan");
    let chunk_plan_value: JsonValue =
        norito::json::from_slice(chunk_plan_json.as_bytes()).expect("chunk plan json parses");
    assert!(chunk_plan_value.is_object());

    assert!(
        snapshot
            .url
            .path()
            .ends_with(&format!("/v1/da/manifests/{}", bundle.storage_ticket_hex))
    );
}

#[derive(Clone, Copy, Debug)]
enum DaHttpCase {
    ProofPolicies,
    ProofPolicySnapshot,
    ListCommitments,
    ProveCommitment,
    VerifyCommitment,
    ListPinIntents,
    ProvePinIntent,
    VerifyPinIntent,
}

fn run_da_http_case(case: DaHttpCase) {
    let commitment_query = DaCommitmentProofRequest {
        manifest_hash: Some(ManifestDigest::new([0x20; 32])),
        lane_id: None,
        epoch: None,
        sequence: None,
    };
    let pin_query = DaPinIntentQueryRequest {
        manifest_hash: None,
        storage_ticket: Some(StorageTicketId::new([0x42; 32])),
        alias: None,
        lane_id: None,
        epoch: None,
        sequence: None,
    };
    let commitment_list = DaCommitmentListRequest {
        limit: std::num::NonZeroU64::new(3),
        cursor: None,
    };
    let pin_list = DaPinIntentListRequest {
        limit: std::num::NonZeroU64::new(5),
        cursor: None,
    };
    let commitment_proof = sample_da_commitment_proof();
    let pin_proof = sample_da_pin_intent_proof();
    let expected_body = match case {
        DaHttpCase::ProofPolicies | DaHttpCase::ProofPolicySnapshot => {
            norito::json::to_vec(&sample_da_proof_policy_bundle())
        }
        DaHttpCase::ListCommitments => norito::json::to_vec(&DaCommitmentListResponse {
            policies: sample_da_proof_policy_bundle(),
            commitments: vec![sample_da_commitment_with_location()],
            next_cursor: None,
        }),
        DaHttpCase::ProveCommitment => norito::json::to_vec(&Some(DaCommitmentProofResponse {
            policies: sample_da_proof_policy_bundle(),
            proof: commitment_proof.clone(),
        })),
        DaHttpCase::VerifyCommitment => norito::json::to_vec(&DaCommitmentVerifyResponse {
            valid: true,
            error: None,
        }),
        DaHttpCase::ListPinIntents => norito::json::to_vec(&DaPinIntentListResponse {
            intents: vec![sample_da_pin_intent_with_location()],
            next_cursor: None,
        }),
        DaHttpCase::ProvePinIntent => norito::json::to_vec(&Some(pin_proof.clone())),
        DaHttpCase::VerifyPinIntent => norito::json::to_vec(&DaPinIntentVerifyResponse {
            valid: true,
            error: None,
        }),
    }
    .expect("encode DA HTTP response");
    let response = ok_content_response(APPLICATION_JSON, expected_body.clone());
    let client = client_with_base_url(base_url());
    let (actual_body, snapshot) = capture_single_request(response, || match case {
        DaHttpCase::ProofPolicies => client
            .get_da_proof_policies()
            .map(|value| norito::json::to_vec(&value).expect("re-encode decoded DA response")),
        DaHttpCase::ProofPolicySnapshot => client
            .get_da_proof_policy_snapshot()
            .map(|value| norito::json::to_vec(&value).expect("re-encode decoded DA response")),
        DaHttpCase::ListCommitments => client
            .list_da_commitments(&commitment_list)
            .map(|value| norito::json::to_vec(&value).expect("re-encode decoded DA response")),
        DaHttpCase::ProveCommitment => client
            .prove_da_commitment(&commitment_query)
            .map(|value| norito::json::to_vec(&value).expect("re-encode decoded DA response")),
        DaHttpCase::VerifyCommitment => client
            .verify_da_commitment(&commitment_proof)
            .map(|value| norito::json::to_vec(&value).expect("re-encode decoded DA response")),
        DaHttpCase::ListPinIntents => client
            .list_da_pin_intents(&pin_list)
            .map(|value| norito::json::to_vec(&value).expect("re-encode decoded DA response")),
        DaHttpCase::ProvePinIntent => client
            .prove_da_pin_intent(&pin_query)
            .map(|value| norito::json::to_vec(&value).expect("re-encode decoded DA response")),
        DaHttpCase::VerifyPinIntent => client
            .verify_da_pin_intent(&pin_proof)
            .map(|value| norito::json::to_vec(&value).expect("re-encode decoded DA response")),
    });
    let actual_body = actual_body.expect(match case {
        DaHttpCase::ProofPolicies => "fetch proof policies",
        DaHttpCase::ProofPolicySnapshot => "fetch proof policy snapshot",
        DaHttpCase::ListCommitments => "list commitments",
        DaHttpCase::ProveCommitment => "prove commitment",
        DaHttpCase::VerifyCommitment => "verify commitment",
        DaHttpCase::ListPinIntents => "list pin intents",
        DaHttpCase::ProvePinIntent => "prove pin intent",
        DaHttpCase::VerifyPinIntent => "verify pin intent",
    });
    assert_eq!(actual_body, expected_body);
    let (method, path) = match case {
        DaHttpCase::ProofPolicies => (HttpMethod::GET, "/v1/da/proof-policies"),
        DaHttpCase::ProofPolicySnapshot => (HttpMethod::GET, "/v1/da/proof-policies/snapshot"),
        DaHttpCase::ListCommitments => (HttpMethod::POST, "/v1/da/commitments"),
        DaHttpCase::ProveCommitment => (HttpMethod::POST, "/v1/da/commitments/prove"),
        DaHttpCase::VerifyCommitment => (HttpMethod::POST, "/v1/da/commitments/verify"),
        DaHttpCase::ListPinIntents => (HttpMethod::POST, "/v1/da/pin-intents"),
        DaHttpCase::ProvePinIntent => (HttpMethod::POST, "/v1/da/pin-intents/prove"),
        DaHttpCase::VerifyPinIntent => (HttpMethod::POST, "/v1/da/pin-intents/verify"),
    };
    assert_route(&snapshot, method, path);
    match case {
        DaHttpCase::ListCommitments => {
            let posted: DaCommitmentListRequest =
                norito::json::from_slice(&snapshot.body).expect("decode posted request");
            assert_eq!(posted, commitment_list);
        }
        DaHttpCase::VerifyCommitment => {
            let posted: DaCommitmentProof =
                norito::json::from_slice(&snapshot.body).expect("decode posted proof");
            assert_eq!(posted, commitment_proof);
        }
        DaHttpCase::ListPinIntents => {
            let posted: DaPinIntentListRequest =
                norito::json::from_slice(&snapshot.body).expect("decode posted pin query");
            assert_eq!(posted, pin_list);
        }
        DaHttpCase::VerifyPinIntent => {
            let posted: DaPinIntentProof =
                norito::json::from_slice(&snapshot.body).expect("decode posted pin proof");
            assert_eq!(posted, pin_proof);
        }
        _ => {}
    }
}

#[test]
fn da_http_routes_preserve_typed_requests_and_responses() {
    for case in [
        DaHttpCase::ProofPolicies,
        DaHttpCase::ProofPolicySnapshot,
        DaHttpCase::ListCommitments,
        DaHttpCase::ProveCommitment,
        DaHttpCase::VerifyCommitment,
        DaHttpCase::ListPinIntents,
        DaHttpCase::ProvePinIntent,
        DaHttpCase::VerifyPinIntent,
    ] {
        eprintln!("case: {case:?}");
        run_da_http_case(case);
    }
}

#[test]
fn decode_da_ingest_response_handles_missing_receipt() {
    let payload = DaIngestResponsePayload {
        status: "queued".into(),
        duplicate: true,
        receipt: None,
    };
    let bytes = norito::json::to_vec(&payload).expect("encode response payload");
    let (decoded, receipt_json, pdp_commitment) =
        Client::decode_da_ingest_response(&bytes, None).expect("decode response");
    assert_eq!(decoded.status, "queued");
    assert!(decoded.duplicate);
    assert!(decoded.receipt.is_none());
    assert!(receipt_json.is_none());
    assert!(pdp_commitment.is_none());
}
#[test]
fn sorafs_gateway_fetch_config_defaults_apply_chain_region() {
    let client = Client::new(config_factory());
    let options = SorafsGatewayFetchOptions::default();
    let (config, max_peers) = client.build_sorafs_gateway_fetch_config(&options);
    let expected_region = client.chain.to_string();
    let default_retry = OrchestratorConfig::default().fetch.per_chunk_retry_limit;
    assert_eq!(
        config.telemetry_region.as_deref(),
        Some(expected_region.as_str())
    );
    assert_eq!(config.fetch.per_chunk_retry_limit, default_retry);
    assert!(max_peers.is_none());
    assert_eq!(config.anonymity_policy, AnonymityPolicy::GuardPq);
    assert_eq!(config.write_mode, WriteModeHint::ReadOnly);
}

#[test]
fn sorafs_gateway_fetch_config_uses_config_stage() {
    let mut cfg = config_factory();
    cfg.sorafs_anonymity_policy = AnonymityPolicy::MajorityPq;
    let client = Client::new(cfg);
    let options = SorafsGatewayFetchOptions::default();
    let (config, _) = client.build_sorafs_gateway_fetch_config(&options);
    assert_eq!(config.anonymity_policy, AnonymityPolicy::MajorityPq);
}

#[test]
fn sorafs_gateway_fetch_config_applies_overrides() {
    let client = Client::new(config_factory());
    let options = SorafsGatewayFetchOptions {
        retry_budget: Some(5),
        max_peers: Some(3),
        telemetry_region: Some("sea".to_string()),
        transport_policy: Some(TransportPolicy::DirectOnly),
        anonymity_policy: Some(AnonymityPolicy::StrictPq),
        ..SorafsGatewayFetchOptions::default()
    };
    let (config, max_peers) = client.build_sorafs_gateway_fetch_config(&options);
    assert_eq!(config.fetch.per_chunk_retry_limit, Some(5));
    assert_eq!(config.telemetry_region.as_deref(), Some("sea"));
    assert_eq!(max_peers, Some(3));
    assert_eq!(config.transport_policy, TransportPolicy::DirectOnly);
    assert_eq!(config.anonymity_policy, AnonymityPolicy::StrictPq);
}

#[test]
fn sorafs_gateway_fetch_config_sanitises_zero_values() {
    let client = Client::new(config_factory());
    let options = SorafsGatewayFetchOptions {
        retry_budget: Some(0),
        max_peers: Some(0),
        ..SorafsGatewayFetchOptions::default()
    };
    let (config, max_peers) = client.build_sorafs_gateway_fetch_config(&options);
    let expected_region = client.chain.to_string();
    assert_eq!(
        config.telemetry_region.as_deref(),
        Some(expected_region.as_str())
    );
    assert_eq!(config.fetch.per_chunk_retry_limit, None);
    assert!(max_peers.is_none());
    assert_eq!(config.transport_policy, TransportPolicy::SoranetPreferred);
}

#[test]
fn sorafs_gateway_fetch_config_enforces_pq_only_for_uploads() {
    let client = Client::new(config_factory());
    let options = SorafsGatewayFetchOptions {
        write_mode_hint: Some(WriteModeHint::UploadPqOnly),
        ..SorafsGatewayFetchOptions::default()
    };
    let (config, _) = client.build_sorafs_gateway_fetch_config(&options);
    assert_eq!(config.write_mode, WriteModeHint::UploadPqOnly);
    assert_eq!(config.transport_policy, TransportPolicy::SoranetStrict);
    assert_eq!(config.anonymity_policy, AnonymityPolicy::StrictPq);
}

#[test]
fn sorafs_gateway_fetch_config_respects_explicit_policy_with_write_mode() {
    let client = Client::new(config_factory());
    let options = SorafsGatewayFetchOptions {
        transport_policy: Some(TransportPolicy::SoranetPreferred),
        anonymity_policy: Some(AnonymityPolicy::MajorityPq),
        write_mode_hint: Some(WriteModeHint::UploadPqOnly),
        ..SorafsGatewayFetchOptions::default()
    };
    let (config, _) = client.build_sorafs_gateway_fetch_config(&options);
    assert_eq!(config.write_mode, WriteModeHint::UploadPqOnly);
    assert_eq!(config.transport_policy, TransportPolicy::SoranetPreferred);
    assert_eq!(config.anonymity_policy, AnonymityPolicy::MajorityPq);
}

#[test]
fn sorafs_gateway_fetch_config_includes_policy_override() {
    let client = Client::new(config_factory());
    let options = SorafsGatewayFetchOptions {
        policy_override: PolicyOverride::new(
            Some(TransportPolicy::SoranetStrict),
            Some(AnonymityPolicy::StrictPq),
        ),
        ..SorafsGatewayFetchOptions::default()
    };
    let (config, _) = client.build_sorafs_gateway_fetch_config(&options);
    assert_eq!(
        config.policy_override.transport_policy,
        Some(TransportPolicy::SoranetStrict)
    );
    assert_eq!(
        config.policy_override.anonymity_policy,
        Some(AnonymityPolicy::StrictPq)
    );
}

#[test]
fn sorafs_gateway_fetch_config_matches_policy_override_fixture() {
    let fixture_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("fixtures/sorafs_gateway/policy_override/override.json");
    let fixture_bytes = std::fs::read(&fixture_path).expect("read policy override fixture");
    let fixture: norito::json::Value =
        norito::json::from_slice(&fixture_bytes).expect("parse policy override fixture");
    let expected = fixture
        .get("policy_override")
        .cloned()
        .expect("fixture policy_override");

    let client = Client::new(config_factory());
    let options = SorafsGatewayFetchOptions {
        policy_override: PolicyOverride::new(
            Some(TransportPolicy::SoranetStrict),
            Some(AnonymityPolicy::StrictPq),
        ),
        ..SorafsGatewayFetchOptions::default()
    };
    let (config, _) = client.build_sorafs_gateway_fetch_config(&options);
    let serialized = sorafs_orchestrator::bindings::config_to_json(&config);
    let actual = serialized
        .get("policy_override")
        .cloned()
        .expect("config policy_override");
    assert_eq!(actual, expected);
}

#[test]
fn sorafs_gateway_fetch_config_applies_scoreboard_overrides() {
    let client = Client::new(config_factory());
    let persist_path = PathBuf::from("/tmp/sorafs_scoreboard.json");
    let metadata = norito::json!({
        "capture_id": "unit-test",
        "fixture": "multi_peer_parity_v1"
    });
    let options = SorafsGatewayFetchOptions {
        scoreboard: Some(SorafsGatewayScoreboardOptions {
            persist_path: Some(persist_path.clone()),
            now_unix_secs: Some(42),
            metadata: Some(metadata.clone()),
            telemetry_source_label: None,
        }),
        ..SorafsGatewayFetchOptions::default()
    };
    let (config, _) = client.build_sorafs_gateway_fetch_config(&options);
    assert_eq!(config.scoreboard.persist_path.as_ref(), Some(&persist_path));
    assert_eq!(config.scoreboard.now_unix_secs, 42);
    let persisted = config
        .scoreboard
        .persist_metadata
        .clone()
        .expect("metadata persisted");
    let object = persisted
        .as_object()
        .expect("metadata should remain a JSON object");
    assert_eq!(
        object.get("capture_id"),
        metadata.as_object().and_then(|obj| obj.get("capture_id"))
    );
    assert_eq!(
        object.get("fixture"),
        metadata.as_object().and_then(|obj| obj.get("fixture"))
    );
    assert_json_str(
        &persisted,
        "telemetry_source",
        "chain:00000000-0000-0000-0000-000000000000",
    );
    assert_json_u64(&persisted, "assume_now", 42);
}

#[test]
fn gateway_scoreboard_metadata_records_manifest_context() {
    let mut metadata = ensure_scoreboard_metadata(None, Some("region:test"), 0);
    let config = SorafsGatewayFetchConfig {
        manifest_id_hex: "ABCDEF00ABCDEF00ABCDEF00ABCDEF00ABCDEF00ABCDEF00ABCDEF00ABCDEF00".into(),
        chunker_handle: "sorafs.sf1@1.0.0".into(),
        manifest_envelope_b64: Some("ZW52ZWxvcGU=".into()),
        client_id: Some("sdk".into()),
        expected_manifest_cid_hex: Some("C0FFEE".into()),
        blinded_cid_b64: Some("YmFzZQ".into()),
        salt_epoch: Some(7),
        expected_cache_version: None,
    };

    annotate_scoreboard_with_gateway_context(&mut metadata, &config);

    metadata
        .as_object()
        .expect("metadata should stay a JSON object");
    assert_json_str(
        &metadata,
        "gateway_manifest_id",
        "abcdef00abcdef00abcdef00abcdef00abcdef00abcdef00abcdef00abcdef00",
    );
    assert_json_str(&metadata, "gateway_manifest_cid", "c0ffee");
    assert_json_bool(&metadata, "gateway_manifest_provided", true);
}

#[test]
fn gateway_scoreboard_metadata_handles_missing_envelope_and_cid() {
    let mut metadata = ensure_scoreboard_metadata(None, Some("region:test"), 0);
    let config = SorafsGatewayFetchConfig {
        manifest_id_hex: "feedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedface".into(),
        chunker_handle: "sorafs.sf1@1.0.0".into(),
        manifest_envelope_b64: None,
        client_id: None,
        expected_manifest_cid_hex: None,
        blinded_cid_b64: None,
        salt_epoch: None,
        expected_cache_version: None,
    };

    annotate_scoreboard_with_gateway_context(&mut metadata, &config);

    metadata
        .as_object()
        .expect("metadata should stay a JSON object");
    assert_json_str(
        &metadata,
        "gateway_manifest_id",
        "feedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedface",
    );
    assert!(
        metadata
            .get("gateway_manifest_cid")
            .is_some_and(JsonValue::is_null)
    );
    assert_json_bool(&metadata, "gateway_manifest_provided", false);
}

#[test]
fn get_uaid_portfolio_parses_payload() {
    let client = client_with_base_url(base_url());
    let uaid_hex = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let payload = format!(
        r#"{{
  "uaid":"uaid:{uaid_hex}",
  "totals":{{"accounts":2,"positions":3}},
  "dataspaces":[
    {{
      "dataspace_id":7,
      "dataspace_alias":"retail",
      "accounts":[
        {{
          "account_id":"sorauﾛ1PﾉｳﾇmEｴWｵebHﾑ6ﾔﾙｲヰiwuCWErJ7uｽoPGｱﾔnjﾑKﾋTCW2PV",
          "label":"primary",
          "assets":[
            {{
              "asset_id":"62Fk4FPcMuLvW5QjDGNF2a4jAmjM",
              "asset_definition_id":"62Fk4FPcMuLvW5QjDGNF2a4jAmjM",
              "quantity":"500"
            }}
          ]
        }}
      ]
    }}
  ]
}}"#
    );
    let uaid_upper = uaid_hex.to_uppercase();
    let response = json_response(StatusCode::OK, &payload);
    let (result, snapshot) = capture_single_request(response, || {
        client.get_uaid_portfolio(&format!("UAID:{uaid_upper}"))
    });
    let result = result.expect("portfolio call succeeds");

    assert_eq!(result.uaid, format!("uaid:{uaid_hex}"));
    assert_eq!(result.totals.accounts, 2);
    assert_eq!(result.totals.positions, 3);
    assert_eq!(result.dataspaces.len(), 1);
    let dataspace = &result.dataspaces[0];
    assert_eq!(dataspace.dataspace_id, 7);
    assert_eq!(dataspace.dataspace_alias.as_deref(), Some("retail"));
    assert_eq!(dataspace.accounts.len(), 1);
    assert_eq!(dataspace.accounts[0].assets.len(), 1);
    assert_eq!(
        dataspace.accounts[0].assets[0].asset_id,
        "62Fk4FPcMuLvW5QjDGNF2a4jAmjM"
    );
    assert_eq!(
        dataspace.accounts[0].assets[0].asset_definition_id,
        "62Fk4FPcMuLvW5QjDGNF2a4jAmjM"
    );
    assert_eq!(dataspace.accounts[0].assets[0].quantity, "500");

    assert_route(
        &snapshot,
        HttpMethod::GET,
        &format!("/v1/accounts/uaid:{uaid_hex}/portfolio"),
    );
    assert!(
        snapshot
            .headers
            .iter()
            .any(|(name, value)| name.eq_ignore_ascii_case("accept") && value == APPLICATION_JSON),
        "missing Accept header"
    );
}

#[test]
fn get_uaid_portfolio_with_query_encodes_asset_id_filter() {
    let client = client_with_base_url(base_url());
    let uaid_hex = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543211";
    let asset_definition = iroha_data_model::asset::AssetDefinitionId::parse_address_literal(
        "62Fk4FPcMuLvW5QjDGNF2a4jAmjM",
    )
    .expect("asset definition literal");
    let asset_account = client.account.clone();
    let asset_id =
        iroha_data_model::asset::AssetId::new(asset_definition, asset_account).to_string();
    let payload = format!(
        r#"{{
  "uaid":"uaid:{uaid_hex}",
  "totals":{{"accounts":0,"positions":0}},
  "dataspaces":[]
}}"#
    );
    let response = json_response(StatusCode::OK, &payload);
    let (result, snapshot) = capture_single_request(response, || {
        client.get_uaid_portfolio_with_query(
            &format!("uaid:{uaid_hex}"),
            Some(UaidPortfolioQuery {
                asset_id: Some(asset_id.clone()),
            }),
        )
    });
    result.expect("portfolio call succeeds");
    assert_eq!(snapshot.method, HttpMethod::GET);
    assert!(
        snapshot
            .url
            .query_pairs()
            .any(|(name, value)| name == "asset_id" && value == asset_id)
    );
}

#[test]
fn get_uaid_bindings_parses_payload() {
    let client = client_with_base_url(base_url());
    let uaid_hex = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaab";
    let payload = format!(
        r#"{{
  "uaid":"uaid:{uaid_hex}",
  "dataspaces":[
    {{
      "dataspace_id":0,
      "dataspace_alias":"universal",
      "accounts":["sorauﾛ1PﾉｳﾇmEｴWｵebHﾑ6ﾔﾙｲヰiwuCWErJ7uｽoPGｱﾔnjﾑKﾋTCW2PV"]
    }},
    {{
      "dataspace_id":11,
      "dataspace_alias":"cbdc",
      "accounts":[
        "sorauﾛ1NfｷgﾉﾓﾉBｦKﾌﾘﾒoﾇﾂﾛrG81ﾋjWﾎﾕVncwﾌSｱ3pﾘﾋﾉhUS9Q76",
        "sorauﾛ1NｲﾘｳdPBeｼRoｸQ2ﾔgｼQqeｶﾍｽﾁhRW2ｺｿZ9ﾕｦUﾅRX5NJYH53"
      ]
    }}
  ]
}}"#
    );
    let response = json_response(StatusCode::OK, &payload);
    let (result, snapshot) = capture_single_request(response, || {
        client.get_uaid_bindings(&format!("uaid:{uaid_hex}"))
    });
    let result = result.expect("bindings call succeeds");
    assert_eq!(result.dataspaces.len(), 2);
    assert_eq!(result.dataspaces[1].accounts.len(), 2);

    assert_eq!(
        snapshot.url.path(),
        format!("/v1/space-directory/uaids/uaid:{uaid_hex}")
    );
}

#[test]
fn get_uaid_manifests_supports_query_and_parsing() {
    let client = client_with_base_url(base_url());
    let uaid_hex = "0f4d86b20839a8ddbe8a1a3d21cf1c502d49f3f79f0fa1cd88d5f24c56c0ab11";
    let manifest_hash = "b1".repeat(32);
    let manifest_json = include_str!(
        "../../../../fixtures/space_directory/capability/cbdc_wholesale.manifest.json"
    );
    let payload = format!(
        r#"{{
  "uaid":"uaid:{uaid}",
  "total":1,
  "manifests":[
    {{
      "dataspace_id":11,
      "dataspace_alias":"cbdc",
      "manifest_hash":"{hash}",
      "status":"Active",
      "lifecycle":{{"activated_epoch":4097,"expired_epoch":null,"revocation":null}},
      "accounts":["sorauﾛ1NfｷgﾉﾓﾉBｦKﾌﾘﾒoﾇﾂﾛrG81ﾋjWﾎﾕVncwﾌSｱ3pﾘﾋﾉhUS9Q76"],
      "manifest":{manifest}
    }}
  ]
}}"#,
        manifest = manifest_json.trim(),
        uaid = uaid_hex,
        hash = manifest_hash.as_str()
    );
    let response = json_response(StatusCode::OK, &payload);
    let query = UaidManifestQuery {
        dataspace_id: Some(11),
        status: Some(UaidManifestStatusFilter::Inactive),
        limit: Some(5),
        offset: Some(2),
    };
    let (result, snapshot) = capture_single_request(response, || {
        client.get_uaid_manifests(&format!("uaid:{uaid_hex}"), Some(query))
    });
    let result = result.expect("manifests call succeeds");

    assert_eq!(result.total, Some(1));
    assert_eq!(result.manifests.len(), 1);
    let record = &result.manifests[0];
    assert_eq!(record.status, UaidManifestStatus::Active);
    assert_eq!(record.manifest.entries.len(), 2);
    assert_eq!(record.lifecycle.activated_epoch, Some(4097));
    assert_eq!(record.manifest_hash, manifest_hash);

    assert_eq!(
        snapshot.url.path(),
        format!("/v1/space-directory/uaids/uaid:{uaid_hex}/manifests")
    );
    assert_eq!(
        snapshot.url.query(),
        Some("dataspace=11&status=inactive&limit=5&offset=2")
    );
}

#[test]
fn get_public_lane_validators_omits_query_params() {
    let client = client_with_base_url(base_url());
    let response = json_response(StatusCode::OK, r#"{"lane_id":7,"total":0,"items":[]}"#);
    let (payload, snapshot) = capture_single_request(response, || {
        client.get_public_lane_validators(LaneId::new(7))
    });
    let payload = payload.expect("request succeeds");
    assert_eq!(payload["lane_id"].as_u64(), Some(7));
    assert_eq!(snapshot.url.path(), "/v1/nexus/public-lanes/7/validators");
    assert_eq!(snapshot.url.query(), None);
}

#[test]
fn get_lane_lifecycle_status_requests_typed_negotiated_snapshot() {
    let client = client_with_base_url(base_url());
    let expected = lifecycle_status_fixture(true);
    let body = norito::json::to_string(&expected).expect("lifecycle status JSON");
    let response = json_response(StatusCode::OK, &body);
    let (actual, snapshot) =
        capture_single_request(response, || client.get_lane_lifecycle_status());
    let actual = actual.expect("lifecycle status request succeeds");
    assert_eq!(actual, expected);
    assert_eq!(snapshot.url.path(), torii_uri::NEXUS_LANE_LIFECYCLE);
    assert!(snapshot.headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("accept")
            && value == client.wire_format_preference.accept_header()
    }));
}

#[test]
fn submit_lane_lifecycle_rejects_disabled_status_without_posting_transaction() {
    let client = client_with_base_url(base_url());
    let status = lifecycle_status_fixture(false);
    let body = norito::json::to_string(&status).expect("lifecycle status JSON");
    let response = json_response(StatusCode::OK, &body);
    let (error, _) = capture_single_request(response, || {
        client.submit_lane_lifecycle_blocking(LaneLifecyclePlan::default())
    });
    let error = error.expect_err("disabled Nexus must fail before transaction submission");
    assert_error_contains(&error, "disabled");
}

#[test]
fn get_public_lane_stake_filters_validator() {
    let client = client_with_base_url(base_url());
    let response = json_response(StatusCode::OK, r#"{"lane_id":1,"total":0,"items":[]}"#);
    let (payload, snapshot) = capture_single_request(response, || {
        client.get_public_lane_stake(
            LaneId::new(1),
            Some("sorauﾛ1NﾗhBUd2BﾂｦﾄiﾔﾆﾂﾇKSﾃaﾘﾒﾓQﾗrﾒoﾘﾅnｳﾘbQｳQJﾆLJ5HSE"),
        )
    });
    let payload = payload.expect("request succeeds");
    assert_eq!(payload["total"].as_u64(), Some(0));
    assert_eq!(snapshot.url.path(), "/v1/nexus/public-lanes/1/stake");
    assert!(snapshot.url.query_pairs().any(|pair| pair
        == (
            "validator".into(),
            "sorauﾛ1NﾗhBUd2BﾂｦﾄiﾔﾆﾂﾇKSﾃaﾘﾒﾓQﾗrﾒoﾘﾅnｳﾘbQｳQJﾆLJ5HSE".into()
        )));
}

#[test]
fn get_public_lane_pending_rewards_sets_filters() {
    let client = client_with_base_url(base_url());
    let response = json_response(StatusCode::OK, r#"{"lane_id":0,"total":0,"items":[]}"#);
    let (payload, snapshot) = capture_single_request(response, || {
        client.get_public_lane_pending_rewards(
            LaneId::new(0),
            "sorauﾛ1NﾗhBUd2BﾂｦﾄiﾔﾆﾂﾇKSﾃaﾘﾒﾓQﾗrﾒoﾘﾅnｳﾘbQｳQJﾆLJ5HSE",
            Some(5),
        )
    });
    let payload = payload.expect("request succeeds");
    assert_eq!(payload["total"].as_u64(), Some(0));
    assert_eq!(
        snapshot.url.path(),
        "/v1/nexus/public-lanes/0/rewards/pending"
    );
    let pairs: Vec<_> = snapshot.url.query_pairs().collect();
    assert!(pairs.contains(&(
        "account".into(),
        "sorauﾛ1NﾗhBUd2BﾂｦﾄiﾔﾆﾂﾇKSﾃaﾘﾒﾓQﾗrﾒoﾘﾅnｳﾘbQｳQJﾆLJ5HSE".into()
    )));
    assert!(pairs.contains(&("upto_epoch".into(), "5".into())));
}

#[test]
fn get_explorer_account_qr_parses_payload_and_omits_query_params() {
    let account_id = ALICE_ID.to_string();
    let address = AccountAddress::from_account_id(&ALICE_ID).expect("address from account");
    let i105_literal = address.to_i105().expect("i105 literal");
    let client = client_with_base_url(base_url());
    let payload = format!(
        r#"{{
  "canonical_id":"{account_id}",
  "literal":"{i105_literal}",
  "network_prefix":73,
  "error_correction":"M",
  "modules":192,
  "qr_version":5,
  "svg":"<svg i105 />"
}}"#
    );
    let response = json_response(StatusCode::OK, &payload);
    let (qr, snapshot) =
        capture_single_request(response, || client.get_explorer_account_qr(&account_id));
    let qr = qr.expect("explorer QR request succeeds");
    assert_eq!(qr.canonical_id, account_id);
    assert_eq!(qr.literal, i105_literal);
    assert_eq!(qr.network_prefix, 73);
    assert_eq!(qr.modules, 192);
    assert_eq!(qr.qr_version, 5);
    assert_eq!(qr.error_correction, "M");
    let expected_url = join_torii_url(
        &client.torii_url,
        &format!("v1/explorer/accounts/{account_id}/qr"),
    );
    assert_eq!(snapshot.url.path(), expected_url.path());
    assert_eq!(snapshot.url.query(), None);
    assert!(
        snapshot.headers.iter().any(|(name, value)| {
            name.eq_ignore_ascii_case("accept") && value == APPLICATION_JSON
        }),
        "request should set Accept: application/json"
    );
}

#[test]
fn txs_same_except_for_nonce_have_different_hashes() {
    let client = Client::new(Config {
        transaction_add_nonce: true,
        ..config_factory()
    });

    let build_transaction = || empty_signed_transaction(&client);
    let tx1 = build_transaction();
    let tx2 = build_transaction();
    assert_ne!(tx1.hash(), tx2.hash());

    let tx2 = {
        let mut tx = TransactionBuilder::new(
            client.chain.clone(),
            client.account.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_executable(tx1.instructions().clone())
        .with_metadata(tx1.metadata().clone());

        tx.set_creation_time(tx1.creation_time());
        if let Some(nonce) = tx1.nonce() {
            tx.set_nonce(nonce);
        }
        if let Some(transaction_ttl) = client.transaction_ttl {
            tx.set_ttl(transaction_ttl);
        }

        client.sign_transaction(tx)
    };
    assert_eq!(tx1.hash(), tx2.hash());
}

#[test]
fn try_sign_transaction_attaches_verifiable_signature() {
    let client = client_with_base_url(base_url());
    let builder = TransactionBuilder::new(
        client.chain.clone(),
        client.account.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "client checked signing".into())])
    .with_metadata(Metadata::default());

    let tx = client
        .try_sign_transaction(builder)
        .expect("client transaction signing should succeed");

    tx.verify_signature()
        .expect("client transaction signature must verify");
    assert_eq!(tx.authority(), &client.account);
}

#[derive(Clone, Copy, Debug)]
enum TransactionSubmissionCase {
    Signed,
    Prepared,
    SharedCompatibilityCache,
}

fn run_transaction_submission_case(case: TransactionSubmissionCase) {
    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let capabilities_body = compatible_capabilities_body();
    let responder = {
        let store = Arc::clone(&store);
        move |snapshot: RequestSnapshot| {
            let path = snapshot.url.path().to_string();
            store.lock().expect("snapshot lock").push(snapshot);
            let response = if path == "/v1/node/capabilities" {
                json_response(StatusCode::OK, &capabilities_body)
            } else {
                HttpResponse::builder()
                    .status(StatusCode::OK)
                    .body(Vec::new())
                    .expect("response build")
            };
            Ok(response)
        }
    };

    let expected_hash = with_mock_http(responder, || match case {
        TransactionSubmissionCase::Signed => {
            let mut client = client_with_base_url(base_url());
            client
                .headers
                .insert("Content-Type".to_string(), "text/plain".to_string());
            client
                .submit_transaction(&empty_signed_transaction(&client))
                .expect("transaction submission succeeds");
            None
        }
        TransactionSubmissionCase::Prepared => {
            let mut client = client_with_base_url(base_url());
            client
                .headers
                .insert("Content-Type".to_string(), "text/plain".to_string());
            let prepared = client.prepare_transaction_payload(&empty_signed_transaction(&client));
            let hash = client
                .submit_prepared_transaction_payload(&prepared)
                .expect("prepared transaction submission succeeds");
            assert_eq!(hash, prepared.hash());
            Some(hash)
        }
        TransactionSubmissionCase::SharedCompatibilityCache => {
            let config = Config {
                torii_api_url: base_url(),
                ..config_factory()
            };
            let client_a = Client::new(config.clone());
            let client_b = Client::new(config);
            client_a
                .submit_transaction(&empty_signed_transaction(&client_a))
                .expect("first transaction submission succeeds");
            client_b
                .submit_transaction(&empty_signed_transaction(&client_b))
                .expect("second transaction submission succeeds");
            None
        }
    });

    let store_guard = store.lock().expect("snapshot lock");
    match case {
        TransactionSubmissionCase::Signed => {
            assert_eq!(
                store_guard.len(),
                2,
                "expected node capabilities + transaction requests"
            );
            let capabilities = store_guard
                .iter()
                .find(|snapshot| snapshot.url.path() == "/v1/node/capabilities")
                .expect("capabilities snapshot captured");
            assert_single_accept_header(capabilities, APPLICATION_JSON);
            let snapshot = store_guard
                .iter()
                .find(|snapshot| snapshot.url.path() == torii_uri::TRANSACTION)
                .expect("transaction snapshot captured");
            let content_types: Vec<_> = snapshot
                .headers
                .iter()
                .filter(|(name, _)| name.eq_ignore_ascii_case("content-type"))
                .collect();
            assert_eq!(
                content_types.len(),
                1,
                "expected a single Content-Type header: {:?}",
                snapshot.headers
            );
            assert_eq!(
                content_types[0].1.as_str(),
                APPLICATION_NORITO,
                "transaction requests must advertise Norito payloads"
            );
            SignedTransaction::decode_all_versioned(&snapshot.body)
                .expect("transaction request body must be a versioned SignedTransaction");
            assert!(
                TransactionEntrypoint::decode_all_versioned(&snapshot.body).is_err(),
                "public /transaction requests must not use internal TransactionEntrypoint envelopes"
            );
        }
        TransactionSubmissionCase::Prepared => {
            let snapshot = store_guard
                .iter()
                .find(|snapshot| snapshot.url.path() == torii_uri::TRANSACTION)
                .expect("transaction snapshot captured");
            let submitted = SignedTransaction::decode_all_versioned(&snapshot.body)
                .expect("transaction request body must be a versioned SignedTransaction");
            assert_eq!(submitted.hash(), expected_hash.expect("prepared hash"));
        }
        TransactionSubmissionCase::SharedCompatibilityCache => {
            let count = |path| {
                store_guard
                    .iter()
                    .filter(|snapshot| snapshot.url.path() == path)
                    .count()
            };
            assert_eq!(
                count("/v1/node/capabilities"),
                1,
                "capabilities probe should be shared"
            );
            assert_eq!(
                count(torii_uri::TRANSACTION),
                2,
                "both transaction submissions should be sent"
            );
        }
    }
}

#[test]
fn transaction_submission_paths_preserve_payloads_and_compatibility_cache() {
    for case in [
        TransactionSubmissionCase::Signed,
        TransactionSubmissionCase::Prepared,
        TransactionSubmissionCase::SharedCompatibilityCache,
    ] {
        eprintln!("case: {case:?}");
        run_transaction_submission_case(case);
    }
}

#[test]
fn get_node_capabilities_json_requests_json_accept() {
    let response = json_response(StatusCode::OK, &compatible_capabilities_body());

    let (capabilities, snapshot) = capture_single_request(response, || {
        let client = client_with_base_url(base_url());
        client.get_node_capabilities_json()
    });
    let capabilities = capabilities.expect("node capabilities should decode");
    assert_eq!(
        parse_required_u64(
            capabilities.get("data_model_version"),
            "node capabilities data_model_version"
        )
        .expect("data model version field"),
        u64::from(DATA_MODEL_VERSION)
    );
    assert_eq!(snapshot.url.path(), "/v1/node/capabilities");
    assert_single_accept_header(&snapshot, APPLICATION_JSON);
}

#[test]
fn prepared_transaction_payload_preserves_hash_and_versioned_bytes() {
    let client = client_with_base_url(base_url());
    let tx = empty_signed_transaction(&client);
    let prepared = client.prepare_transaction_payload(&tx);

    assert_eq!(prepared.hash(), tx.hash());
    SignedTransaction::decode_all_versioned(prepared.as_bytes())
        .expect("prepared payload must be a versioned SignedTransaction");
    assert!(
        TransactionEntrypoint::decode_all_versioned(prepared.as_bytes()).is_err(),
        "prepared payload must not use internal TransactionEntrypoint envelopes"
    );
}

#[test]
fn prepared_transaction_payload_allows_foreign_chain_for_server_rejection_tests() {
    let client = client_with_base_url(base_url());
    let (authority, keypair) = gen_account_in("foreign-chain-authority");
    let tx = TransactionBuilder::new(
        ChainId::from("foreign-chain"),
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(Vec::<InstructionBox>::new())
    .try_sign(keypair.private_key())
    .expect("foreign-chain fixture transaction should sign");
    let prepared = client.prepare_transaction_payload(&tx);

    assert_eq!(prepared.hash(), tx.hash());
    let decoded = SignedTransaction::decode_all_versioned(prepared.as_bytes())
        .expect("prepared payload must decode as the original signed transaction");
    assert_eq!(decoded.chain(), tx.chain());
}

#[test]
fn submit_transaction_rejects_mismatched_data_model_version() {
    let mismatched = DATA_MODEL_VERSION + 1;
    let (error, _) = submit_transaction_rejected_by_capabilities(&capabilities_body_with(
        Some(mismatched),
        Some(&signed_transaction_schema_hash_hex()),
    ));
    let error = error
        .downcast_ref::<DataModelCompatibilityError>()
        .expect("compatibility error");
    assert!(
        matches!(
            error,
            DataModelCompatibilityError::Mismatch {
                expected: DATA_MODEL_VERSION,
                actual,
            } if *actual == mismatched
        ),
        "unexpected error: {error:?}"
    );
}

#[test]
fn submit_transaction_rejects_missing_data_model_version() {
    let (error, _) = submit_transaction_rejected_by_capabilities("{}");
    let error = error
        .downcast_ref::<DataModelCompatibilityError>()
        .expect("compatibility error");
    assert!(
        matches!(
            error,
            DataModelCompatibilityError::Missing {
                expected: DATA_MODEL_VERSION
            }
        ),
        "unexpected error: {error:?}"
    );
}

#[test]
fn submit_transaction_rejects_missing_signed_transaction_schema_hash() {
    let (error, _) = submit_transaction_rejected_by_capabilities(&capabilities_body_with(
        Some(DATA_MODEL_VERSION),
        None,
    ));
    let error = error
        .downcast_ref::<TransactionSchemaCompatibilityError>()
        .expect("schema compatibility error");
    assert!(
        matches!(
            error,
            TransactionSchemaCompatibilityError::Missing { expected }
            if *expected == signed_transaction_schema_hash_hex()
        ),
        "unexpected error: {error:?}"
    );
}

#[test]
fn submit_transaction_rejects_invalid_signed_transaction_schema_hash() {
    let (error, _) = submit_transaction_rejected_by_capabilities(&capabilities_body_with(
        Some(DATA_MODEL_VERSION),
        Some("ABC123"),
    ));
    let error = error
        .downcast_ref::<TransactionSchemaCompatibilityError>()
        .expect("schema compatibility error");
    assert!(
        matches!(
            error,
            TransactionSchemaCompatibilityError::Invalid {
                expected,
                actual,
                details,
            } if *expected == signed_transaction_schema_hash_hex()
                && actual.as_deref() == Some("ABC123")
                && details.contains("32 lowercase hex chars")
        ),
        "unexpected error: {error:?}"
    );
}

#[test]
fn submit_transaction_rejects_mismatched_signed_transaction_schema_hash() {
    let (error, _) = submit_transaction_rejected_by_capabilities(&capabilities_body_with(
        Some(DATA_MODEL_VERSION),
        Some("00000000000000000000000000000000"),
    ));
    let error = error
        .downcast_ref::<TransactionSchemaCompatibilityError>()
        .expect("schema compatibility error");
    assert!(
        matches!(
            error,
            TransactionSchemaCompatibilityError::Mismatch { expected, actual }
            if *expected == signed_transaction_schema_hash_hex()
                && actual == "00000000000000000000000000000000"
        ),
        "unexpected error: {error:?}"
    );
}

#[test]
fn submit_transaction_tolerates_transient_capabilities_probe_failures() {
    for (status, body, context) in [
        (
            StatusCode::TOO_MANY_REQUESTS,
            b"rate limited".as_slice(),
            "transaction submission should proceed despite transient capability throttling",
        ),
        (
            StatusCode::NOT_FOUND,
            b"not found".as_slice(),
            "transaction submission should proceed when the capability advert is unavailable",
        ),
        (
            StatusCode::BAD_GATEWAY,
            b"bad gateway".as_slice(),
            "transaction submission should proceed despite transient capability server errors",
        ),
    ] {
        eprintln!("case: status={status}");
        assert_transient_capabilities_probe_is_tolerated(status, body, context);
    }
}

#[test]
fn submit_transaction_blocking_returns_submit_rejection_without_waiting_for_timeout() {
    use iroha_data_model::query::{
        QueryOutput, QueryOutputBatchBox, QueryOutputBatchBoxTuple, QueryResponse,
    };

    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let capabilities_body = compatible_capabilities_body();
    let responder = {
        let store = Arc::clone(&store);
        move |snapshot: RequestSnapshot| {
            let path = snapshot.url.path().to_string();
            store.lock().expect("snapshot lock").push(snapshot);
            let response = match path.as_str() {
                "/v1/node/capabilities" => json_response(StatusCode::OK, &capabilities_body),
                p if p == torii_uri::TRANSACTION => json_response(
                    StatusCode::BAD_REQUEST,
                    r#"{"code":"transaction_rejected","message":"failed to accept transaction: missing gas limit in fee payment intent"}"#,
                ),
                p if p == torii_uri::QUERY => {
                    let response = QueryResponse::Iterable(QueryOutput {
                        batch: QueryOutputBatchBoxTuple::from_batch(
                            QueryOutputBatchBox::CommittedTransaction(Vec::new()),
                        ),
                        remaining_items: Some(0),
                        has_more: false,
                        continue_cursor: None,
                    });
                    HttpResponse::builder()
                        .status(StatusCode::OK)
                        .header("content-type", APPLICATION_NORITO)
                        .body(
                            norito::to_bytes(&response)
                                .expect("encode norito committed query response"),
                        )
                        .expect("response build")
                }
                "/v1/pipeline/transactions/status" => HttpResponse::builder()
                    .status(StatusCode::NO_CONTENT)
                    .body(Vec::new())
                    .expect("response build"),
                other => panic!("unexpected request path: {other}"),
            };
            Ok(response)
        }
    };

    with_mock_http(responder, || {
        let mut client =
            client_with_base_url(Url::parse("http://127.0.0.1:1/").expect("valid URL"));
        client.transaction_status_timeout = Duration::from_secs(2);
        let tx = empty_signed_transaction(&client);
        let started = Instant::now();
        let err = client
            .submit_transaction_blocking(&tx)
            .expect_err("transaction submission should fail immediately");
        let elapsed = started.elapsed();

        assert!(
            elapsed < Duration::from_secs(1),
            "submit rejection should not wait for the 2s status timeout; elapsed={elapsed:?}"
        );
        assert!(
            err.to_string()
                .contains("missing gas limit in fee payment intent")
        );
    });
}

#[test]
fn authorization_header() {
    let config = Config {
        basic_auth: Some(BasicAuth {
            web_login: LOGIN.parse().expect("Failed to create valid `WebLogin`"),
            password: SecretString::new(PASSWORD.to_owned()),
        }),
        ..config_factory()
    };
    let client = Client::with_headers(config, HashMap::new());

    let value = client
        .headers
        .get("Authorization")
        .expect("Expected `Authorization` header");
    let expected_value = format!("Basic {ENCRYPTED_CREDENTIALS}");
    assert_eq!(value, &expected_value);
}

type SumeragiJsonEndpoint = fn(&Client) -> Result<JsonValue>;

const SUMERAGI_JSON_ENDPOINTS: [(&str, SumeragiJsonEndpoint); 3] = [
    ("/v1/sumeragi/leader", Client::get_sumeragi_leader_json),
    ("/v1/sumeragi/params", Client::get_sumeragi_params_json),
    (
        "/v1/sumeragi/telemetry",
        Client::get_sumeragi_telemetry_json,
    ),
];
const SUMERAGI_OPERATOR_JSON_ENDPOINTS: [(&str, SumeragiJsonEndpoint); 2] = [
    (
        "/v1/sumeragi/pacemaker",
        Client::get_sumeragi_pacemaker_json,
    ),
    ("/v1/sumeragi/phases", Client::get_sumeragi_phases_json),
];

fn call_sumeragi_json_endpoint(
    response: HttpResponse<Vec<u8>>,
    request: SumeragiJsonEndpoint,
    operator_auth: bool,
) -> (Result<JsonValue>, RequestSnapshot) {
    let mut client = client_with_base_url(base_url());
    if operator_auth {
        client.set_operator_key_pair(checked_random_keypair());
    }
    capture_single_request(response, || request(&client))
}

fn assert_sumeragi_json_get(snapshot: &RequestSnapshot, path: &str) {
    assert_route(snapshot, HttpMethod::GET, path);
    assert_single_accept_header(snapshot, APPLICATION_JSON);
}

fn assert_operator_signature_headers(snapshot: &RequestSnapshot) {
    for header in [
        HEADER_OPERATOR_PUBLIC_KEY,
        HEADER_OPERATOR_TIMESTAMP_MS,
        HEADER_OPERATOR_NONCE,
        HEADER_OPERATOR_SIGNATURE,
    ] {
        assert!(
            snapshot
                .headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case(header)),
            "missing operator header {header}",
        );
    }
}

fn assert_sumeragi_endpoint_error(
    error: &eyre::Report,
    path: &str,
    context: &str,
    status: StatusCode,
    body: &str,
) {
    let message = error.to_string();
    for expected in [context, status.as_str(), body] {
        assert!(
            message.contains(expected),
            "{path} error missing {expected:?}: {message}",
        );
    }
}
