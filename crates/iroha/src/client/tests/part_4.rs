fn manifest_bundle_from_payload(payload: &[u8]) -> DaManifestBundle {
    let mut store = ChunkStore::new();
    store
        .ingest_bytes(payload)
        .expect("sample payload must be accepted by the chunk store");
    let profile = ErasureProfile::default();
    let data_shards = usize::from(profile.data_shards);
    let chunk_commitments = store
        .chunks()
        .iter()
        .enumerate()
        .map(|(idx, chunk)| {
            let idx = u32::try_from(idx).expect("chunk index fits in u32");
            let stripe_id = u32::try_from(idx as usize / data_shards).unwrap_or(u32::MAX);
            ChunkCommitment::new_with_role(
                idx,
                chunk.offset,
                chunk.length,
                ChunkDigest::new(chunk.blake3),
                ChunkRole::Data,
                stripe_id,
            )
        })
        .collect::<Vec<_>>();
    let blob_hash = BlobDigest::new(*store.payload_digest().as_bytes());
    let chunk_root = BlobDigest::new(*store.por_tree().root());
    let chunk_size = chunk_commitments
        .first()
        .map_or(0, |commitment| commitment.length);
    let total_stripes = u32::try_from(
        chunk_commitments
            .len()
            .div_ceil(usize::from(profile.data_shards)),
    )
    .expect("stripe count fits in u32");
    let shards_per_stripe = u32::from(profile.data_shards.saturating_add(profile.parity_shards));
    let ticket_bytes = *blake3::hash(payload).as_bytes();
    let manifest = DaManifestV1 {
        version: DaManifestV1::VERSION,
        client_blob_id: blob_hash,
        lane_id: LaneId::new(0),
        epoch: 0,
        blob_class: BlobClass::NexusLaneSidecar,
        codec: BlobCodec::new("application/octet-stream"),
        blob_hash,
        chunk_root,
        storage_ticket: StorageTicketId::new(ticket_bytes),
        total_size: payload.len() as u64,
        chunk_size,
        total_stripes,
        shards_per_stripe,
        erasure_profile: profile,
        retention_policy: RetentionPolicy::default(),
        rent_quote: DaRentQuote::default(),
        chunks: chunk_commitments,
        ipa_commitment: chunk_root,
        metadata: ExtraMetadata::default(),
        issued_at_unix: 0,
    };
    let manifest_bytes = norito::to_bytes(&manifest).expect("serialize manifest");
    let chunk_plan = try_chunk_fetch_plan_to_json(
        &crate::da::build_car_plan_from_manifest(&manifest).expect("build manifest CAR plan"),
    )
    .expect("render canonical chunk fetch plan");
    DaManifestBundle {
        storage_ticket_hex: hex::encode(manifest.storage_ticket.as_ref()),
        client_blob_id_hex: hex::encode(manifest.client_blob_id.as_ref()),
        blob_hash_hex: hex::encode(manifest.blob_hash.as_ref()),
        chunk_root_hex: hex::encode(manifest.chunk_root.as_ref()),
        manifest_hash_hex: hex::encode(blake3::hash(&manifest_bytes).as_bytes()),
        lane_id: u64::from(manifest.lane_id.as_u32()),
        epoch: manifest.epoch,
        manifest_len: manifest_bytes.len() as u64,
        manifest_bytes,
        manifest_json: JsonValue::Null,
        chunk_plan,
    }
}

fn sample_da_proof_policy_bundle() -> DaProofPolicyBundle {
    DaProofPolicyBundle::new(Vec::new())
}

fn sample_da_commitment_record() -> DaCommitmentRecord {
    DaCommitmentRecord {
        lane_id: LaneId::new(7),
        epoch: 2,
        sequence: 5,
        client_blob_id: BlobDigest::new([0x61; 32]),
        manifest_hash: ManifestDigest::new([0x62; 32]),
        proof_scheme: DaProofScheme::MerkleSha256,
        chunk_root: Hash::prehashed([0x63; Hash::LENGTH]),
        proof_digest: None,
        retention_class: RetentionPolicy::default(),
        storage_ticket: StorageTicketId::new([0x64; 32]),
        acknowledgement_sig: iroha_crypto::Signature::try_from_bytes(&[0x65; 64])
            .expect("checked iroha client DA commitment acknowledgement signature fixture"),
    }
}

fn sample_da_commitment_with_location() -> DaCommitmentWithLocation {
    DaCommitmentWithLocation {
        commitment: sample_da_commitment_record(),
        location: DaCommitmentLocation {
            block_height: 9,
            index_in_bundle: 1,
        },
    }
}

fn sample_da_commitment_proof() -> DaCommitmentProof {
    DaCommitmentProof {
        commitment: sample_da_commitment_record(),
        location: DaCommitmentLocation {
            block_height: 9,
            index_in_bundle: 1,
        },
        bundle_hash: HashOf::<DaCommitmentBundle>::from_untyped_unchecked(Hash::prehashed(
            [0x66; Hash::LENGTH],
        )),
        bundle_len: 1,
        root: Hash::prehashed([0x67; Hash::LENGTH]),
        path: Vec::new(),
    }
}

fn sample_da_pin_intent_with_location() -> DaPinIntentWithLocation {
    DaPinIntentWithLocation {
        intent: DaPinIntent::new(
            LaneId::new(4),
            6,
            8,
            StorageTicketId::new([0x70; 32]),
            ManifestDigest::new([0x71; 32]),
        ),
        location: DaCommitmentLocation {
            block_height: 10,
            index_in_bundle: 0,
        },
    }
}

fn sample_da_pin_intent_proof() -> DaPinIntentProof {
    let located = sample_da_pin_intent_with_location();
    DaPinIntentProof {
        intent: located.intent,
        location: located.location,
        bundle_hash: HashOf::<DaPinIntentBundle>::from_untyped_unchecked(Hash::prehashed(
            [0x72; Hash::LENGTH],
        )),
        bundle_len: 1,
        root: Hash::prehashed([0x73; Hash::LENGTH]),
        path: Vec::new(),
    }
}

fn sample_da_manifest_bundle() -> (DaManifestBundle, Vec<u8>) {
    let payload = vec![0xAB; 32];
    let bundle = manifest_bundle_from_payload(&payload);
    (bundle, payload)
}

fn sccp_client_with_base_url(url: Url) -> Client {
    let mut client = client_with_base_url(url);
    client.chain = ChainId::from(iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1);
    client
}

#[allow(clippy::too_many_lines)]
fn sample_sccp_capabilities() -> SccpCapabilities {
    SccpCapabilities {
        version: 1,
        registry_revision: format!("0x{}", "12".repeat(32)),
        registry_path: "/v1/sccp/registry".to_owned(),
        message_bundle_path: "/v1/sccp/proofs/message/{message_id}".to_owned(),
        proof_request_path: "/v1/sccp/proof-requests/{message_id}".to_owned(),
        recent_messages_path: "/v1/sccp/messages/recent".to_owned(),
        registry_limits: SccpRegistryLimits {
            max_governed_lanes: 16,
            max_live_governed_routes: 64,
            max_live_routes_per_lane: 8,
            max_retained_routes_per_lane: 64,
            max_retained_native_trust_anchors_per_lane: 4_096,
        },
        resource_limits: SccpResourceLimits {
            max_outbound_messages_per_block: 512,
            max_outbound_message_payload_bytes: 4_096,
            max_pending_outbound_messages: 65_536,
            max_pending_outbound_payload_bytes: 256 * 1024 * 1024,
            max_proofs_per_transaction: 1,
            max_proofs_per_block: 4,
            max_proof_bytes_per_proof: 8 * 1024 * 1024,
            max_proof_bytes_per_transaction: 8 * 1024 * 1024,
            max_proof_bytes_per_block: 32 * 1024 * 1024,
            max_native_headers_per_transaction: 1_004,
            max_native_headers_per_block: 4_016,
            max_ethereum_light_client_updates_per_transaction: 128,
            max_ethereum_light_client_updates_per_block: 512,
            max_native_header_bytes_per_transaction: 8 * 1024 * 1024,
            max_native_header_bytes_per_block: 32 * 1024 * 1024,
            max_secp256k1_recoveries_per_transaction: 1_005,
            max_secp256k1_recoveries_per_block: 4_020,
            max_bls_aggregate_checks_per_transaction: 1_004,
            max_bls_aggregate_checks_per_block: 4_016,
            max_bls_signer_contributions_per_transaction: 131_713,
            max_bls_signer_contributions_per_block: 526_852,
            max_bn254_pairing_checks_per_transaction: 1,
            max_bn254_pairing_checks_per_block: 4,
        },
        proof_submit_path: Some("/v1/bridge/proofs/submit".to_owned()),
        native_message_submit_path: Some("/v1/bridge/messages".to_owned()),
    }
}

fn sccp_resource_limits(capabilities: &mut SccpCapabilities) -> &mut SccpResourceLimits {
    &mut capabilities.resource_limits
}

fn sample_privacy_capabilities() -> PrivacyCapabilitySnapshotV1 {
    let snapshot = PrivacyCapabilitySnapshotV1 {
        version: PRIVACY_CAPABILITY_SNAPSHOT_VERSION_V1,
        committed_height: 42,
        consensus_policy: PrivacyConsensusPolicyV1::taira_default(),
        protocols: PrivacyProtocolIdV1::ALL
            .into_iter()
            .map(|protocol_id| PrivacyCapabilityRowV1 {
                protocol_id,
                compiled_profile: PrivacyCompiledProfileResultV1::Unavailable(
                    PrivacyCompiledProfileUnavailableReasonV1::EngineUnavailable,
                ),
                activation: None,
            })
            .collect(),
    };
    snapshot
        .validate()
        .expect("canonical privacy capability fixture");
    snapshot
}

fn fetch_privacy_capabilities_json_response(response: HttpResponse<Vec<u8>>) -> Result<JsonValue> {
    with_mock_http(
        respond_with(&Arc::new(Mutex::new(Vec::new())), response),
        || client_with_base_url(base_url()).get_privacy_capabilities_json(),
    )
}

fn sample_sccp_recent_messages() -> SccpRecentMessages {
    SccpRecentMessages {
        items: vec![SccpRecentMessage {
            height: 42,
            commitment_index: 0,
            message_id_hex: "67".repeat(32),
            kind: "transfer".to_owned(),
            source_profile: "sora-taira".to_owned(),
            target_profile: "tron-nile".to_owned(),
            destination_binding_hash: format!("0x{}", "56".repeat(32)),
            route_configuration_hash: format!("0x{}", "57".repeat(32)),
            target_domain: iroha_sccp::SCCP_DOMAIN_TRON,
            asset_id: Some("xor".to_owned()),
            route_id: Some(iroha_sccp::SCCP_TAIRA_TRON_XOR_ROUTE_ID_V1.to_owned()),
            recipient: None,
            amount: "0.000000077".parse().expect("valid quantity"),
            payload_projection: iroha_sccp::SccpPayloadProjectionV1::Transfer(
                iroha_sccp::SccpTransferProjectionV1 {
                    version: 1,
                    source_domain: iroha_sccp::SCCP_DOMAIN_SORA,
                    dest_domain: iroha_sccp::SCCP_DOMAIN_TRON,
                    nonce: 7,
                    route_revision: 1,
                    asset_home_domain: iroha_sccp::SCCP_DOMAIN_SORA,
                    asset_id: iroha_sccp::SccpNormalizedCodecValueV1::CanonicalText {
                        value: "xor".to_owned(),
                    },
                    amount: 77,
                    sender: iroha_sccp::SccpNormalizedCodecValueV1::CanonicalText {
                        value: "alice".to_owned(),
                    },
                    recipient: iroha_sccp::SccpNormalizedCodecValueV1::TronAddress21 {
                        bytes: {
                            let mut bytes = [0x91; 21];
                            bytes[0] = 0x41;
                            bytes
                        },
                    },
                    route_id: iroha_sccp::SccpNormalizedCodecValueV1::CanonicalText {
                        value: iroha_sccp::SCCP_TAIRA_TRON_XOR_ROUTE_ID_V1.to_owned(),
                    },
                },
            ),
            links: SccpRecentMessageLinks {
                bundle_path: format!("/v1/sccp/proofs/message/{}", "67".repeat(32)),
                proof_request_path: format!("/v1/sccp/proof-requests/{}", "67".repeat(32)),
            },
        }],
        next: None,
    }
}

fn first_sccp_recent_item(value: &mut JsonValue) -> &mut JsonMap {
    value
        .as_object_mut()
        .and_then(|root| root.get_mut("items"))
        .and_then(JsonValue::as_array_mut)
        .and_then(|items| items.first_mut())
        .and_then(JsonValue::as_object_mut)
        .expect("first recent response item")
}

#[derive(Clone, Copy)]
enum SccpJsonRead {
    Capabilities,
    Registry,
    RecentMessages,
}

impl SccpJsonRead {
    fn call(self, client: &Client) -> Result<JsonValue> {
        match self {
            Self::Capabilities => client.get_sccp_capabilities_json(),
            Self::Registry => client.get_sccp_registry_json(),
            Self::RecentMessages => client.get_sccp_recent_messages_json(),
        }
    }

    fn response_limit(self) -> usize {
        match self {
            Self::Capabilities => SCCP_CAPABILITIES_RESPONSE_MAX_BYTES,
            Self::Registry => SCCP_JSON_RESPONSE_MAX_BYTES,
            Self::RecentMessages => SCCP_RECENT_RESPONSE_MAX_BYTES,
        }
    }

    fn path(self) -> &'static str {
        match self {
            Self::Capabilities => "/v1/sccp/capabilities",
            Self::Registry => "/v1/sccp/registry",
            Self::RecentMessages => "/v1/sccp/messages/recent",
        }
    }
}

fn capture_sccp_json_read(
    endpoint: SccpJsonRead,
    response: HttpResponse<Vec<u8>>,
) -> (Result<JsonValue>, RequestSnapshot) {
    let client = client_with_base_url(base_url());
    capture_single_request(response, || endpoint.call(&client))
}

fn sample_sccp_governance_draft_request() -> SccpRouteGovernanceDraftRequest {
    SccpRouteGovernanceDraftRequest {
        action: iroha_data_model::isi::bridge::SccpRouteGovernanceActionV1::Remove(
            iroha_data_model::bridge::SccpRouteKeyV1 {
                lane_id: iroha_data_model::bridge::SccpLaneIdV1 {
                    source: iroha_data_model::bridge::SccpNetworkV1::EthereumMainnet,
                    target: iroha_data_model::bridge::SccpNetworkV1::SoraTaira,
                },
                route_id: iroha_sccp::SCCP_TAIRA_ETH_XOR_ROUTE_ID_V1.to_owned(),
                asset_key: iroha_sccp::SCCP_TAIRA_XOR_ASSET_KEY_V1.to_owned(),
                revision: 1,
            },
        ),
        window: Some(iroha_data_model::isi::governance::AtWindow {
            lower: 10,
            upper: 20,
        }),
        mode: Some(iroha_data_model::isi::governance::VotingMode::Zk),
    }
}

fn sccp_governance_draft_response(
    request: &SccpRouteGovernanceDraftRequest,
) -> SccpRouteGovernanceDraftResponse {
    use iroha_data_model::isi::Instruction;

    let instruction = iroha_data_model::isi::governance::ProposeSccpRouteGovernance {
        action: request.action.clone(),
        window: request.window,
        mode: request.mode,
    };
    let boxed: iroha_data_model::isi::InstructionBox = instruction.into();
    let wire_id = Instruction::id(&*boxed).to_string();
    let payload = Instruction::dyn_encode(&*boxed);
    let framed = iroha_data_model::isi::frame_instruction_payload(&wire_id, &payload)
        .expect("frame SCCP governance instruction");
    SccpRouteGovernanceDraftResponse {
        ok: true,
        proposal_id: hex::encode(
            sccp_route_governance_proposal_id(&request.action).expect("proposal id"),
        ),
        tx_instructions: vec![SccpRouteGovernanceInstructionDraft {
            wire_id,
            payload_hex: hex::encode(framed),
        }],
    }
}

#[test]
fn get_privacy_capabilities_decodes_one_canonical_typed_snapshot() {
    let payload = sample_privacy_capabilities();
    let response = ok_content_response(
        APPLICATION_NORITO,
        norito::to_bytes(&payload).expect("encode privacy capabilities"),
    );

    let (decoded, snapshot) = capture_single_request(response, || {
        client_with_base_url(base_url()).get_privacy_capabilities()
    });
    let decoded = decoded.expect("typed privacy capabilities");

    assert_eq!(decoded, payload);
    assert_eq!(snapshot.url.path(), "/v1/privacy/capabilities");
    assert_response_bound(&snapshot, PRIVACY_CAPABILITIES_RESPONSE_MAX_BYTES);
    assert_single_accept_header(&snapshot, APPLICATION_NORITO);
}

#[test]
fn get_privacy_capabilities_json_validates_before_returning() {
    let payload = sample_privacy_capabilities();
    let response = json_response(
        StatusCode::OK,
        &norito::json::to_json(&payload).expect("encode privacy capabilities JSON"),
    );

    let (decoded, snapshot) = capture_single_request(response, || {
        client_with_base_url(base_url()).get_privacy_capabilities_json()
    });
    let decoded = decoded.expect("validated privacy capabilities JSON");

    assert_eq!(
        decoded,
        norito::json::to_value(&payload).expect("canonical privacy capability JSON value")
    );
    assert_eq!(snapshot.url.path(), "/v1/privacy/capabilities");
    assert_response_bound(&snapshot, PRIVACY_CAPABILITIES_RESPONSE_MAX_BYTES);
    assert_single_accept_header(&snapshot, APPLICATION_JSON);
}

#[test]
fn privacy_capability_clients_reject_structural_and_transport_adversaries() {
    let valid = sample_privacy_capabilities();
    let invoke_json = |payload: &PrivacyCapabilitySnapshotV1| {
        fetch_privacy_capabilities_json_response(json_response(
            StatusCode::OK,
            &norito::json::to_json(payload).expect("encode hostile privacy capabilities"),
        ))
    };

    let mut wrong_version = valid.clone();
    wrong_version.version += 1;
    let error = invoke_json(&wrong_version).expect_err("unknown snapshot version must reject");
    assert_error_contains(&error, "invalid privacy capabilities");

    let mut reordered = valid.clone();
    reordered.protocols.swap(0, 1);
    let error = invoke_json(&reordered).expect_err("reordered protocol rows must reject");
    assert_error_contains(&error, "invalid privacy capabilities");

    let mut omitted = valid.clone();
    omitted.protocols.pop();
    let error = invoke_json(&omitted).expect_err("omitted protocol row must reject");
    assert_error_contains(&error, "invalid privacy capabilities");

    let mut unknown_field = norito::json::to_value(&valid).expect("privacy capability JSON value");
    unknown_field
        .as_object_mut()
        .expect("privacy capability object")
        .insert("legacy_protocols".into(), JsonValue::from(true));
    let error = fetch_privacy_capabilities_json_response(json_response(
        StatusCode::OK,
        &norito::json::to_json(&unknown_field).expect("hostile privacy capability JSON"),
    ))
    .expect_err("unknown top-level field must reject");
    assert!(
        error
            .to_string()
            .contains("decode typed privacy capabilities"),
        "{error}"
    );

    let error = fetch_privacy_capabilities_json_response(ok_content_response(
        "application/problem+json",
        norito::json::to_vec(&valid).expect("privacy capability JSON"),
    ))
    .expect_err("JSON suffix media type must not weaken the exact endpoint contract");
    assert_error_contains(&error, "invalid content type");

    let mut trailing = norito::to_bytes(&valid).expect("privacy capability Norito");
    trailing.push(0xA5);
    let response = ok_content_response(APPLICATION_NORITO, trailing);
    let error = capture_single_request(response, || {
        client_with_base_url(base_url()).get_privacy_capabilities()
    })
    .0
    .expect_err("trailing Norito bytes must reject");
    assert!(
        error.to_string().contains("decode privacy capabilities")
            || error
                .to_string()
                .contains("not one canonical Norito payload"),
        "{error}"
    );
}

#[test]
fn get_sccp_capabilities_decodes_the_closed_surface() {
    let payload = sample_sccp_capabilities();
    let response = ok_content_response(
        APPLICATION_NORITO,
        norito::to_bytes(&payload).expect("encode capabilities"),
    );

    let (decoded, snapshot) = capture_single_request(response, || {
        client_with_base_url(base_url()).get_sccp_capabilities()
    });
    let decoded = decoded.expect("SCCP capabilities");

    assert_eq!(decoded, payload);
    assert_eq!(snapshot.url.path(), "/v1/sccp/capabilities");
    assert_response_bound(&snapshot, SCCP_CAPABILITIES_RESPONSE_MAX_BYTES);
    assert_single_accept_header(&snapshot, APPLICATION_NORITO);
    let encoded = norito::json::to_json(&decoded).expect("capabilities JSON");
    for retired in ["manifests", "artifacts", "jobs", "solana", "ton_"] {
        assert!(
            !encoded.contains(retired),
            "retired surface leaked: {retired}"
        );
    }
}

#[test]
fn sccp_json_media_type_is_exact_and_parameter_tolerant() {
    assert!(Client::is_sccp_json_content_type("application/json"));
    assert!(Client::is_sccp_json_content_type(
        "Application/JSON; charset=utf-8"
    ));
    for hostile in [
        "",
        "text/json",
        "application/problem+json",
        "application/x-norito",
    ] {
        assert!(
            !Client::is_sccp_json_content_type(hostile),
            "noncanonical SCCP JSON media type must reject: {hostile}"
        );
    }
}

#[test]
fn sccp_json_discovery_applies_endpoint_specific_response_limits() {
    for (endpoint, body, context) in [
        (
            SccpJsonRead::Capabilities,
            norito::json::to_vec(&sample_sccp_capabilities())
                .expect("encode SCCP capabilities JSON"),
            "SCCP capabilities JSON",
        ),
        (
            SccpJsonRead::Registry,
            norito::json::to_vec(&iroha_data_model::bridge::SccpRegistryV1::default())
                .expect("encode SCCP registry JSON"),
            "SCCP registry JSON",
        ),
        (
            SccpJsonRead::RecentMessages,
            norito::json::to_vec(&sample_sccp_recent_messages())
                .expect("encode recent SCCP messages JSON"),
            "recent SCCP messages JSON",
        ),
    ] {
        let (result, snapshot) =
            capture_sccp_json_read(endpoint, ok_content_response(APPLICATION_JSON, body));
        result.expect(context);
        let path = snapshot.url.path();
        assert_eq!(
            path,
            endpoint.path(),
            "unexpected SCCP JSON discovery path: {path}"
        );
        assert_response_bound(&snapshot, endpoint.response_limit());
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the test keeps the complete fixed and zero-valued SCCP capability-limit rejection matrix together"
)]
fn sccp_capability_resource_limits_fail_closed() {
    let valid = sample_sccp_capabilities();
    validate_sccp_capabilities(&valid).expect("valid SCCP capability limits");

    let registry_mutations: [fn(&mut SccpCapabilities); 5] = [
        |value: &mut SccpCapabilities| value.registry_limits.max_governed_lanes = 15,
        |value: &mut SccpCapabilities| {
            value.registry_limits.max_live_governed_routes = 63;
        },
        |value: &mut SccpCapabilities| {
            value.registry_limits.max_live_routes_per_lane = 7;
        },
        |value: &mut SccpCapabilities| {
            value.registry_limits.max_retained_routes_per_lane = 63;
        },
        |value: &mut SccpCapabilities| {
            value
                .registry_limits
                .max_retained_native_trust_anchors_per_lane = 4_095;
        },
    ];
    for mutate in registry_mutations {
        let mut hostile = valid.clone();
        mutate(&mut hostile);
        let _ = validate_sccp_capabilities(&hostile)
            .expect_err("drifted fixed SCCP registry limit must reject");
    }

    let zero_resource_limit_mutations: &[fn(&mut SccpCapabilities)] = &[
        |value| sccp_resource_limits(value).max_outbound_messages_per_block = 0,
        |value| sccp_resource_limits(value).max_outbound_message_payload_bytes = 0,
        |value| sccp_resource_limits(value).max_pending_outbound_messages = 0,
        |value| sccp_resource_limits(value).max_pending_outbound_payload_bytes = 0,
        |value| sccp_resource_limits(value).max_proofs_per_transaction = 0,
        |value| sccp_resource_limits(value).max_proofs_per_block = 0,
        |value| sccp_resource_limits(value).max_proof_bytes_per_proof = 0,
        |value| sccp_resource_limits(value).max_proof_bytes_per_transaction = 0,
        |value| sccp_resource_limits(value).max_proof_bytes_per_block = 0,
        |value| sccp_resource_limits(value).max_native_headers_per_transaction = 0,
        |value| sccp_resource_limits(value).max_native_headers_per_block = 0,
        |value| sccp_resource_limits(value).max_ethereum_light_client_updates_per_transaction = 0,
        |value| sccp_resource_limits(value).max_ethereum_light_client_updates_per_block = 0,
        |value| sccp_resource_limits(value).max_native_header_bytes_per_transaction = 0,
        |value| sccp_resource_limits(value).max_native_header_bytes_per_block = 0,
        |value| sccp_resource_limits(value).max_secp256k1_recoveries_per_transaction = 0,
        |value| sccp_resource_limits(value).max_secp256k1_recoveries_per_block = 0,
        |value| sccp_resource_limits(value).max_bls_aggregate_checks_per_transaction = 0,
        |value| sccp_resource_limits(value).max_bls_aggregate_checks_per_block = 0,
        |value| sccp_resource_limits(value).max_bls_signer_contributions_per_transaction = 0,
        |value| sccp_resource_limits(value).max_bls_signer_contributions_per_block = 0,
        |value| sccp_resource_limits(value).max_bn254_pairing_checks_per_transaction = 0,
        |value| sccp_resource_limits(value).max_bn254_pairing_checks_per_block = 0,
    ];
    for mutate in zero_resource_limit_mutations {
        let mut hostile = valid.clone();
        mutate(&mut hostile);
        let _ = validate_sccp_capabilities(&hostile)
            .expect_err("zero SCCP resource limit must reject: ");
    }

    const UNSAFE_JSON_INTEGER: u64 = iroha_data_model::bridge::SCCP_V1_JSON_SAFE_INTEGER_MAX + 1;
    let unsafe_json_resource_limit_mutations: &[fn(&mut SccpCapabilities)] = &[
        |value| {
            sccp_resource_limits(value).max_outbound_message_payload_bytes = UNSAFE_JSON_INTEGER
        },
        |value| sccp_resource_limits(value).max_pending_outbound_messages = UNSAFE_JSON_INTEGER,
        |value| {
            sccp_resource_limits(value).max_pending_outbound_payload_bytes = UNSAFE_JSON_INTEGER
        },
        |value| sccp_resource_limits(value).max_proof_bytes_per_proof = UNSAFE_JSON_INTEGER,
        |value| sccp_resource_limits(value).max_proof_bytes_per_transaction = UNSAFE_JSON_INTEGER,
        |value| sccp_resource_limits(value).max_proof_bytes_per_block = UNSAFE_JSON_INTEGER,
        |value| {
            sccp_resource_limits(value).max_native_header_bytes_per_transaction =
                UNSAFE_JSON_INTEGER
        },
        |value| sccp_resource_limits(value).max_native_header_bytes_per_block = UNSAFE_JSON_INTEGER,
    ];
    for mutate in unsafe_json_resource_limit_mutations {
        let mut hostile = valid.clone();
        mutate(&mut hostile);
        let error = validate_sccp_capabilities(&hostile)
            .expect_err("non-portable SCCP JSON resource limit must reject: ");
        assert_error_contains(&error, "JSON-safe integer maximum");
    }

    let mut drifted_outbox = valid.clone();
    drifted_outbox
        .resource_limits
        .max_outbound_messages_per_block = 511;
    let _ = validate_sccp_capabilities(&drifted_outbox)
        .expect_err("drifted fixed SCCP outbound message cap must reject");
    let mut drifted_payload = valid.clone();
    drifted_payload
        .resource_limits
        .max_outbound_message_payload_bytes = 4_095;
    let _ = validate_sccp_capabilities(&drifted_payload)
        .expect_err("drifted fixed SCCP outbound payload cap must reject");

    let mut per_proof_over_transaction = valid.clone();
    per_proof_over_transaction
        .resource_limits
        .max_proof_bytes_per_proof = per_proof_over_transaction
        .resource_limits
        .max_proof_bytes_per_transaction
        + 1;
    let _ = validate_sccp_capabilities(&per_proof_over_transaction)
        .expect_err("per-proof bytes above transaction bytes must reject");

    let transaction_over_block_mutations: &[fn(&mut SccpCapabilities)] = &[
        |value| {
            let limits = sccp_resource_limits(value);
            limits.max_proofs_per_transaction = limits.max_proofs_per_block + 1;
        },
        |value| {
            let limits = sccp_resource_limits(value);
            limits.max_proof_bytes_per_transaction = limits.max_proof_bytes_per_block + 1;
        },
        |value| {
            let limits = sccp_resource_limits(value);
            limits.max_native_headers_per_transaction = limits.max_native_headers_per_block + 1;
        },
        |value| {
            let limits = sccp_resource_limits(value);
            limits.max_ethereum_light_client_updates_per_transaction =
                limits.max_ethereum_light_client_updates_per_block + 1;
        },
        |value| {
            let limits = sccp_resource_limits(value);
            limits.max_native_header_bytes_per_transaction =
                limits.max_native_header_bytes_per_block + 1;
        },
        |value| {
            let limits = sccp_resource_limits(value);
            limits.max_secp256k1_recoveries_per_transaction =
                limits.max_secp256k1_recoveries_per_block + 1;
        },
        |value| {
            let limits = sccp_resource_limits(value);
            limits.max_bls_aggregate_checks_per_transaction =
                limits.max_bls_aggregate_checks_per_block + 1;
        },
        |value| {
            let limits = sccp_resource_limits(value);
            limits.max_bls_signer_contributions_per_transaction =
                limits.max_bls_signer_contributions_per_block + 1;
        },
        |value| {
            let limits = sccp_resource_limits(value);
            limits.max_bn254_pairing_checks_per_transaction =
                limits.max_bn254_pairing_checks_per_block + 1;
        },
    ];
    for mutate in transaction_over_block_mutations {
        let mut hostile = valid.clone();
        mutate(&mut hostile);
        let _ = validate_sccp_capabilities(&hostile)
            .expect_err("transaction SCCP resource limit above block limit must reject: ");
    }
}

#[test]
fn get_sccp_capabilities_json_requires_typed_semantics_and_content_type() {
    let payload = sample_sccp_capabilities();
    let payload_json = norito::json::to_json(&payload).expect("encode capabilities JSON");
    let response = json_response(StatusCode::OK, &payload_json);
    let (decoded, snapshot) = capture_sccp_json_read(SccpJsonRead::Capabilities, response);
    let decoded = decoded.expect("typed SCCP capabilities JSON");
    assert_eq!(
        decoded,
        norito::json::to_value(&payload).expect("canonical capability JSON value")
    );
    assert_single_accept_header(&snapshot, APPLICATION_JSON);

    let mut invalid = payload.clone();
    invalid.version = 2;
    let response = json_response(
        StatusCode::OK,
        &norito::json::to_json(&invalid).expect("encode invalid capabilities"),
    );
    let error = capture_sccp_json_read(SccpJsonRead::Capabilities, response)
        .0
        .expect_err("unsupported capability version must reject");
    assert_error_contains(&error, "invalid SCCP capabilities");

    let response = ok_content_response("application/octet-stream", payload_json.into_bytes());
    let error = capture_sccp_json_read(SccpJsonRead::Capabilities, response)
        .0
        .expect_err("wrong capabilities content type must reject");
    assert_error_contains(&error, "invalid content type");
}

#[test]
fn sccp_json_responses_reject_unknown_top_level_and_nested_fields() {
    let mut capability =
        norito::json::to_value(&sample_sccp_capabilities()).expect("capability JSON value");
    capability
        .as_object_mut()
        .expect("capability object")
        .insert("future_surface".into(), JsonValue::from(true));
    let response = json_response(
        StatusCode::OK,
        &norito::json::to_json(&capability).expect("hostile capability JSON"),
    );
    let _ = capture_sccp_json_read(SccpJsonRead::Capabilities, response)
        .0
        .expect_err("unknown capability fields must reject");

    let mut recent =
        norito::json::to_value(&sample_sccp_recent_messages()).expect("recent JSON value");
    first_sccp_recent_item(&mut recent)
        .get_mut("links")
        .and_then(JsonValue::as_object_mut)
        .expect("nested SCCP recent links")
        .insert("artifact_path".into(), JsonValue::from("/retired"));
    let response = json_response(
        StatusCode::OK,
        &norito::json::to_json(&recent).expect("hostile recent JSON"),
    );
    let _ = capture_sccp_json_read(SccpJsonRead::RecentMessages, response)
        .0
        .expect_err("unknown nested recent-message fields must reject");

    let request = sample_sccp_governance_draft_request();
    let mut governance = norito::json::to_value(&sccp_governance_draft_response(&request))
        .expect("governance response JSON value");
    governance
        .as_object_mut()
        .and_then(|root| root.get_mut("tx_instructions"))
        .and_then(JsonValue::as_array_mut)
        .and_then(|instructions| instructions.first_mut())
        .and_then(JsonValue::as_object_mut)
        .expect("nested governance instruction")
        .insert("signer".into(), JsonValue::from("hostile"));
    let response = json_response(
        StatusCode::OK,
        &norito::json::to_json(&governance).expect("hostile governance JSON"),
    );
    let _ = capture_single_request(response, || {
        client_with_base_url(base_url()).post_sccp_route_governance_draft(&request)
    })
    .0
    .expect_err("unknown nested governance response fields must reject");
}

#[test]
fn sccp_governance_draft_is_typed_locally_signed_and_response_bound() {
    let request = sample_sccp_governance_draft_request();
    let response_payload = sccp_governance_draft_response(&request);
    let response_json =
        norito::json::to_json(&response_payload).expect("encode SCCP governance response");
    let response = json_response(StatusCode::OK, &response_json);

    let (decoded, snapshot) = capture_single_request(response, || {
        client_with_base_url(base_url()).post_sccp_route_governance_draft(&request)
    });
    let decoded = decoded.expect("valid SCCP governance draft");
    assert_eq!(decoded, response_payload);
    assert_route(
        &snapshot,
        HttpMethod::POST,
        iroha_torii_shared::uri::GOV_PROPOSE_SCCP_ROUTE_GOVERNANCE,
    );
    let body: JsonValue =
        norito::json::from_slice(&snapshot.body).expect("typed draft request JSON");
    let fields = body.as_object().expect("draft request object");
    assert_eq!(
        fields
            .keys()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>(),
        std::collections::BTreeSet::from(["action", "window", "mode"])
    );
    assert_json_str(&body, "mode", "Zk");
    for forbidden in ["authority", "private_key", "signer", "manifest"] {
        assert!(!fields.contains_key(forbidden));
    }
}

#[test]
fn sccp_governance_draft_rejects_local_and_server_malleability() {
    let mut invalid_window = sample_sccp_governance_draft_request();
    invalid_window.window = Some(iroha_data_model::isi::governance::AtWindow {
        lower: 21,
        upper: 20,
    });
    let _ = with_mock_http(
        |_| panic!("invalid governance window must fail before HTTP"),
        || client_with_base_url(base_url()).post_sccp_route_governance_draft(&invalid_window),
    )
    .expect_err("reversed governance window must reject");

    let request = sample_sccp_governance_draft_request();
    let mut wrong = request.clone();
    wrong.mode = Some(iroha_data_model::isi::governance::VotingMode::Plain);
    let mut hostile = sccp_governance_draft_response(&wrong);
    hostile.proposal_id = hex::encode(
        sccp_route_governance_proposal_id(&request.action).expect("same action proposal id"),
    );
    let response = json_response(
        StatusCode::OK,
        &norito::json::to_json(&hostile).expect("hostile draft response"),
    );
    let error = capture_single_request(response, || {
        client_with_base_url(base_url()).post_sccp_route_governance_draft(&request)
    })
    .0
    .expect_err("cross-mode instruction response must reject");
    assert_error_contains(&error, "does not match");

    let mut wrong_id = sccp_governance_draft_response(&request);
    wrong_id.proposal_id = "11".repeat(32);
    let response = json_response(
        StatusCode::OK,
        &norito::json::to_json(&wrong_id).expect("wrong-id response"),
    );
    let _ = capture_single_request(response, || {
        client_with_base_url(base_url()).post_sccp_route_governance_draft(&request)
    })
    .0
    .expect_err("wrong proposal id must reject");
}

#[test]
fn get_sccp_registry_decodes_and_validates_the_typed_registry() {
    let registry = iroha_data_model::bridge::SccpRegistryV1::default();
    let response = ok_content_response(
        APPLICATION_NORITO,
        norito::to_bytes(&registry).expect("encode registry"),
    );

    let (decoded, snapshot) = capture_single_request(response, || {
        client_with_base_url(base_url()).get_sccp_registry()
    });
    let decoded = decoded.expect("SCCP registry");

    assert_eq!(decoded, registry);
    assert_eq!(snapshot.url.path(), "/v1/sccp/registry");
    assert_response_bound(&snapshot, SCCP_NATIVE_NORITO_RESPONSE_MAX_BYTES);
    assert_single_accept_header(&snapshot, APPLICATION_NORITO);
}

#[test]
fn get_sccp_registry_rejects_semantically_invalid_norito() {
    let invalid = iroha_data_model::bridge::SccpRegistryV1 {
        version: 2,
        lanes: Vec::new(),
    };
    let response = ok_content_response(
        APPLICATION_NORITO,
        norito::to_bytes(&invalid).expect("encode invalid registry"),
    );

    let error = capture_single_request(response, || {
        client_with_base_url(base_url()).get_sccp_registry()
    })
    .0
    .expect_err("invalid registry must fail");
    assert_error_contains(&error, "invalid SCCP registry");
}

#[test]
fn get_sccp_recent_messages_uses_only_canonical_window_fields() {
    let payload = sample_sccp_recent_messages();
    let response = ok_content_response(
        APPLICATION_NORITO,
        norito::to_bytes(&payload).expect("encode recent messages"),
    );

    let (decoded, snapshot) = capture_single_request(response, || {
        client_with_base_url(base_url()).get_sccp_recent_messages_with_query(
            SccpRecentMessagesQuery {
                from: Some(42),
                after_index: Some(12),
                limit: Some(7),
            },
        )
    });
    let decoded = decoded.expect("recent SCCP messages");

    assert_eq!(decoded, payload);
    assert_eq!(snapshot.url.path(), "/v1/sccp/messages/recent");
    assert_eq!(snapshot.url.query(), Some("from=42&after_index=12&limit=7"));
    assert_response_bound(&snapshot, SCCP_RECENT_RESPONSE_MAX_BYTES);
    assert_single_accept_header(&snapshot, APPLICATION_NORITO);

    for query in [
        SccpRecentMessagesQuery {
            from: Some(0),
            after_index: None,
            limit: Some(1),
        },
        SccpRecentMessagesQuery {
            from: Some(1),
            after_index: None,
            limit: Some(0),
        },
        SccpRecentMessagesQuery {
            from: Some(1),
            after_index: None,
            limit: Some(51),
        },
        SccpRecentMessagesQuery {
            from: Some(1),
            after_index: None,
            limit: Some(u64::MAX),
        },
        SccpRecentMessagesQuery {
            from: None,
            after_index: Some(0),
            limit: Some(1),
        },
        SccpRecentMessagesQuery {
            from: Some(1),
            after_index: Some(512),
            limit: Some(1),
        },
    ] {
        assert!(query.validate().is_err());
        let error = with_mock_http(
            |_| panic!("invalid SCCP history window must fail before HTTP"),
            || client_with_base_url(base_url()).get_sccp_recent_messages_with_query(query),
        )
        .expect_err("invalid SCCP history window must reject");
        assert_error_contains(&error, "SCCP recent query");
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the test keeps the canonical SCCP recent-message bounds, alias, cursor, and payload mutation matrix together"
)]
fn sccp_recent_messages_reject_bounds_duplicates_aliases_and_malformed_items() {
    let valid = sample_sccp_recent_messages();
    validate_sccp_recent_messages(&valid).expect("valid recent response");

    let mut solana = valid.clone();
    solana.items[0].target_profile = iroha_data_model::bridge::SccpNetworkV1::SolanaTestnet
        .profile_key()
        .to_owned();
    solana.items[0].target_domain = iroha_sccp::SCCP_DOMAIN_SOLANA;
    solana.items[0].route_id = Some(iroha_sccp::SCCP_TAIRA_SOL_XOR_ROUTE_ID_V1.to_owned());
    let iroha_sccp::SccpPayloadProjectionV1::Transfer(transfer) =
        &mut solana.items[0].payload_projection;
    transfer.dest_domain = iroha_sccp::SCCP_DOMAIN_SOLANA;
    transfer.recipient =
        iroha_sccp::SccpNormalizedCodecValueV1::SolanaPubkey32 { bytes: [0x93; 32] };
    transfer.route_id = iroha_sccp::SccpNormalizedCodecValueV1::CanonicalText {
        value: iroha_sccp::SCCP_TAIRA_SOL_XOR_ROUTE_ID_V1.to_owned(),
    };
    validate_sccp_recent_messages(&solana).expect("valid Solana recent response");

    let mut zero_solana_recipient = solana.clone();
    let iroha_sccp::SccpPayloadProjectionV1::Transfer(transfer) =
        &mut zero_solana_recipient.items[0].payload_projection;
    transfer.recipient = iroha_sccp::SccpNormalizedCodecValueV1::SolanaPubkey32 { bytes: [0; 32] };
    assert!(validate_sccp_recent_messages(&zero_solana_recipient).is_err());

    let invalid_mutations: [fn(&mut SccpRecentMessages); 14] = [
        |value| value.items.push(value.items[0].clone()),
        |value| value.items[0].commitment_index = 512,
        |value| {
            value.next = Some(SccpRecentCursor {
                from: 42,
                after_index: 1,
            });
        },
        |value| {
            value.items[0].route_configuration_hash =
                format!("0x{}", value.items[0].message_id_hex);
        },
        |value| value.items[0].amount = u128::MAX.into(),
        |value| value.items[0].target_profile = "solana-mainnet-beta".to_owned(),
        |value| value.items[0].links.proof_request_path = "/v1/sccp/jobs/retired".to_owned(),
        |value| {
            let iroha_sccp::SccpPayloadProjectionV1::Transfer(transfer) =
                &mut value.items[0].payload_projection;
            transfer.amount += 1;
        },
        |value| value.items[0].asset_id = Some("other-asset".to_owned()),
        |value| value.items[0].route_id = Some("other-route".to_owned()),
        |value| value.items[0].recipient = Some("text-recipient".to_owned()),
        |value| {
            let iroha_sccp::SccpPayloadProjectionV1::Transfer(transfer) =
                &mut value.items[0].payload_projection;
            transfer.recipient = iroha_sccp::SccpNormalizedCodecValueV1::CanonicalText {
                value: "text-recipient".to_owned(),
            };
            value.items[0].recipient = Some("text-recipient".to_owned());
        },
        |value| {
            let iroha_sccp::SccpPayloadProjectionV1::Transfer(transfer) =
                &mut value.items[0].payload_projection;
            transfer.dest_domain = iroha_sccp::SCCP_DOMAIN_ETH;
        },
        |value| {
            let iroha_sccp::SccpPayloadProjectionV1::Transfer(transfer) =
                &mut value.items[0].payload_projection;
            transfer.asset_id = iroha_sccp::SccpNormalizedCodecValueV1::CanonicalText {
                value: String::new(),
            };
            value.items[0].asset_id = Some(String::new());
        },
    ];
    for mutate in invalid_mutations {
        let mut hostile = valid.clone();
        mutate(&mut hostile);
        assert!(validate_sccp_recent_messages(&hostile).is_err());
    }

    let mut exact_cursor = valid.clone();
    exact_cursor.next = Some(SccpRecentCursor {
        from: 42,
        after_index: 0,
    });
    validate_sccp_recent_messages(&exact_cursor).expect("exact compound cursor validates");

    let mut noncanonical_tron_recipient = valid.clone();
    let iroha_sccp::SccpPayloadProjectionV1::Transfer(transfer) =
        &mut noncanonical_tron_recipient.items[0].payload_projection;
    transfer.recipient =
        iroha_sccp::SccpNormalizedCodecValueV1::TronAddress21 { bytes: [0x91; 21] };
    assert!(validate_sccp_recent_messages(&noncanonical_tron_recipient).is_err());

    let mut missing_projection =
        norito::json::to_value(&valid).expect("recent response JSON value");
    let first_item = first_sccp_recent_item(&mut missing_projection);
    assert!(first_item.remove("payload_projection").is_some());
    assert!(
        norito::json::from_value::<SccpRecentMessages>(missing_projection).is_err(),
        "required payload projection must not default during JSON decoding"
    );
    let mut missing_index = norito::json::to_value(&valid).expect("recent response JSON value");
    let first_item = first_sccp_recent_item(&mut missing_index);
    assert!(first_item.remove("commitment_index").is_some());
    assert!(
        norito::json::from_value::<SccpRecentMessages>(missing_index).is_err(),
        "required commitment index must not default during JSON decoding"
    );

    let template = valid.items[0].clone();
    let mut oversized = SccpRecentMessages {
        items: Vec::new(),
        next: None,
    };
    for index in 0_u8..51 {
        let mut item = template.clone();
        item.height = u64::from(51 - index);
        item.message_id_hex = format!("{:02x}", index + 1).repeat(32);
        item.links.bundle_path = format!("/v1/sccp/proofs/message/{}", item.message_id_hex);
        item.links.proof_request_path = format!("/v1/sccp/proof-requests/{}", item.message_id_hex);
        oversized.items.push(item);
    }
    assert!(validate_sccp_recent_messages(&oversized).is_err());
}

#[test]
fn sccp_bundle_and_proof_request_json_reads_are_query_free() {
    let fixture = iroha_sccp::sccp_exact_outbound_test_fixture_v1();
    let message_id = hex::encode(fixture.bundle.commitment.message_id);
    for (is_bundle, expected_path, body) in [
        (
            true,
            format!("/v1/sccp/proofs/message/{message_id}"),
            norito::json::to_json(&fixture.bundle).expect("bundle JSON"),
        ),
        (
            false,
            format!("/v1/sccp/proof-requests/{message_id}"),
            norito::json::to_json(&fixture.request).expect("request JSON"),
        ),
    ] {
        let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
        let response = json_response(StatusCode::OK, &body);
        let value = with_mock_http(respond_with(&store, response), || {
            let client = client_with_base_url(base_url());
            if is_bundle {
                client.get_sccp_message_bundle_json(&format!("0x{}", message_id.to_uppercase()))
            } else {
                client.get_sccp_groth16_proof_request_json(&message_id)
            }
        })
        .expect("SCCP JSON read");
        assert_json_u64(&value, "version", 1);
        let snapshot = store.lock().expect("snapshot lock")[0].clone();
        assert_eq!(snapshot.url.path(), expected_path);
        assert_eq!(snapshot.url.query(), None);
        assert_response_bound(&snapshot, SCCP_JSON_RESPONSE_MAX_BYTES);
        assert_single_accept_header(&snapshot, APPLICATION_JSON);
    }
}

#[test]
fn sccp_typed_readbacks_accept_the_shared_exact_fixture() {
    let fixture = iroha_sccp::sccp_exact_outbound_test_fixture_v1();
    let message_id = hex::encode(fixture.bundle.commitment.message_id);
    let bundle_bytes = norito::to_bytes(&fixture.bundle).expect("encode shared SCCP bundle");
    let request_bytes =
        iroha_sccp::encode_canonical_sccp_groth16_bn254_proof_request_v1(&fixture.request)
            .expect("canonical shared SCCP proof request");
    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let responder = {
        let store = Arc::clone(&store);
        let bundle_path = format!("/v1/sccp/proofs/message/{message_id}");
        let request_path = format!("/v1/sccp/proof-requests/{message_id}");
        move |snapshot: RequestSnapshot| {
            let body = match snapshot.url.path() {
                path if path == bundle_path => bundle_bytes.clone(),
                path if path == request_path => request_bytes.clone(),
                path => panic!("unexpected SCCP readback path: {path}"),
            };
            store.lock().expect("snapshot lock").push(snapshot);
            Ok(HttpResponse::builder()
                .status(StatusCode::OK)
                .header("content-type", APPLICATION_NORITO)
                .body(body)
                .expect("response build"))
        }
    };

    let (bundle, request) = with_mock_http(responder, || {
        let client = client_with_base_url(base_url());
        (
            client.get_sccp_message_bundle(&message_id),
            client.get_sccp_groth16_proof_request(&format!("0X{}", message_id.to_uppercase())),
        )
    });

    assert_eq!(bundle.expect("typed SCCP bundle"), fixture.bundle);
    assert_eq!(request.expect("typed SCCP proof request"), fixture.request);
    let snapshots = store.lock().expect("snapshot lock");
    assert_eq!(snapshots.len(), 2);
    for snapshot in snapshots.iter() {
        assert_eq!(snapshot.url.query(), None);
        assert_single_accept_header(snapshot, APPLICATION_NORITO);
        let expected_limit = if snapshot.url.path().contains("proof-requests") {
            SCCP_DESTINATION_NORITO_RESPONSE_MAX_BYTES
        } else {
            SCCP_NATIVE_NORITO_RESPONSE_MAX_BYTES
        };
        assert_response_bound(snapshot, expected_limit);
    }
}

#[test]
fn sccp_typed_readbacks_reject_cross_message_and_trailing_data() {
    let fixture = iroha_sccp::sccp_exact_outbound_test_fixture_v1();
    let different_message_id = "ab".repeat(32);
    assert_ne!(
        different_message_id,
        hex::encode(fixture.bundle.commitment.message_id)
    );

    let bundle_bytes = norito::to_bytes(&fixture.bundle).expect("encode shared SCCP bundle");
    let response = ok_content_response(APPLICATION_NORITO, bundle_bytes);
    let error = capture_single_request(response, || {
        client_with_base_url(base_url()).get_sccp_message_bundle(&different_message_id)
    })
    .0
    .expect_err("cross-message bundle must fail");
    assert_error_contains(&error, "different message id");

    let mut request_bytes =
        iroha_sccp::encode_canonical_sccp_groth16_bn254_proof_request_v1(&fixture.request)
            .expect("canonical shared SCCP proof request");
    request_bytes.push(0);
    let response = ok_content_response(APPLICATION_NORITO, request_bytes);
    let error = capture_single_request(response, || {
        client_with_base_url(base_url())
            .get_sccp_groth16_proof_request(&hex::encode(fixture.request.public_inputs.message_id))
    })
    .0
    .expect_err("trailing proof-request bytes must fail");
    assert_error_contains(&error, "noncanonical");
}

#[test]
fn sccp_bundle_readback_rejects_adversarial_structure_mutations() {
    let fixture = iroha_sccp::sccp_exact_outbound_test_fixture_v1();
    let message_id = hex::encode(fixture.bundle.commitment.message_id);
    let mut candidates = Vec::new();

    let mut aliased_context = fixture.bundle.clone();
    aliased_context.commitment.context.route_configuration_hash =
        aliased_context.commitment.context.destination_binding_hash;
    candidates.push(aliased_context);

    let mut invalid_lane = fixture.bundle.clone();
    invalid_lane.commitment.context.lane.target =
        iroha_data_model::bridge::SccpNetworkV1::SoraTaira;
    candidates.push(invalid_lane);

    let mut zero_amount = fixture.bundle.clone();
    let iroha_sccp::SccpPayloadV1::Transfer(transfer) = &mut zero_amount.payload;
    transfer.amount = 0;
    candidates.push(zero_amount);

    let mut wrong_codec = fixture.bundle.clone();
    let iroha_sccp::SccpPayloadV1::Transfer(transfer) = &mut wrong_codec.payload;
    transfer.recipient_codec = iroha_sccp::SCCP_CODEC_TRON_ADDRESS21;
    candidates.push(wrong_codec);

    let mut oversized_merkle = fixture.bundle.clone();
    oversized_merkle.merkle_proof.steps = vec![
        iroha_sccp::SccpMerkleStepV1 {
            sibling_hash: [0x71; 32],
            sibling_is_left: false,
        };
        iroha_sccp::SCCP_TAIRA_MAX_MERKLE_PROOF_STEPS_V1 + 1
    ];
    candidates.push(oversized_merkle);

    for candidate in candidates {
        let response = ok_content_response(
            APPLICATION_NORITO,
            norito::to_bytes(&candidate).expect("encode adversarial SCCP bundle"),
        );
        let _ = capture_single_request(response, || {
            client_with_base_url(base_url()).get_sccp_message_bundle(&message_id)
        })
        .0
        .expect_err("adversarial SCCP bundle must fail closed");
    }

    let mut trailing = norito::to_bytes(&fixture.bundle).expect("encode shared SCCP bundle");
    trailing.push(0);
    let response = ok_content_response(APPLICATION_NORITO, trailing);
    let _ = capture_single_request(response, || {
        client_with_base_url(base_url()).get_sccp_message_bundle(&message_id)
    })
    .0
    .expect_err("trailing SCCP bundle bytes must fail closed");
}

#[test]
fn sccp_message_id_normalization_rejects_ambiguous_and_zero_forms() {
    for hostile in [
        "",
        "ab",
        &"00".repeat(32),
        &format!(" {}", "ab".repeat(32)),
        &format!("{} ", "ab".repeat(32)),
        &format!("0x0X{}", "ab".repeat(32)),
        &format!("0x{}", "gg".repeat(32)),
    ] {
        assert!(
            normalize_message_id_hex(hostile).is_err(),
            "hostile message id accepted: {hostile:?}"
        );
    }
    assert_eq!(
        normalize_message_id_hex(&format!("0X{}", "AB".repeat(32))).expect("normalized id"),
        "ab".repeat(32)
    );
}

#[test]
fn exact_submit_request_json_exposes_no_route_override_fields() {
    let request = SccpDestinationProofSubmitRequest {
        authority: ALICE_ID.clone(),
        fee_payment: FeePaymentIntent::authority(Vec::new(), None),
        signature_b64: None,
        transaction_payload_b64: None,
        destination_proof_b64: "AQ==".to_owned(),
        creation_time_ms: Some(1),
    };
    let value: JsonValue = norito::json::from_slice(
        &norito::json::to_vec(&request).expect("encode destination request"),
    )
    .expect("decode destination request");
    let fields = value.as_object().expect("request object");
    assert_eq!(
        fields
            .keys()
            .map(String::as_str)
            .collect::<std::collections::BTreeSet<_>>(),
        std::collections::BTreeSet::from([
            "authority",
            "fee_payment",
            "signature_b64",
            "transaction_payload_b64",
            "destination_proof_b64",
            "creation_time_ms",
        ])
    );
    for retired in [
        "message_bundle_b64",
        "proof_bytes_hex",
        "network_id_hex",
        "verifier_address_hex",
        "bridge_address_hex",
        "tron_verifier_address",
        "private_key",
    ] {
        assert!(!fields.contains_key(retired));
    }
}

fn destination_direct_submit_fixture() -> (
    Client,
    KeyPair,
    SccpDestinationProofSubmitRequest,
    TransactionBuilder,
    [u8; 32],
) {
    let fixture = iroha_sccp::sccp_exact_outbound_test_fixture_v1();
    let artifact_bytes =
        iroha_sccp::encode_canonical_sccp_groth16_bn254_proof_artifact_v1(&fixture.artifact)
            .expect("canonical shared SCCP destination artifact");
    let key_pair = KeyPair::try_from_seed(
        b"iroha:client:sccp:detached-submit".to_vec(),
        Algorithm::Secp256k1,
    )
    .expect("derive generic SCCP detached-sign fixture");
    let authority = iroha_data_model::account::AccountId::new(key_pair.public_key().clone());
    let creation_time_ms = 1_700_000_099_001_u64;
    let bridge_proof = BridgeProof {
        range: BridgeProofRange {
            start_height: fixture.request.public_inputs.finality_height,
            end_height: fixture.request.public_inputs.finality_height,
        },
        payload: BridgeProofPayload::SccpDestination(fixture.bridge_proof.clone()),
    };
    let client = sccp_client_with_base_url(base_url());
    let mut builder = TransactionBuilder::new(
        client.chain.clone(),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(creation_time_ms));
    let builder = builder.with_instructions([SubmitBridgeProof::new(bridge_proof)]);
    let signature = Signature::try_new(key_pair.private_key(), &builder.payload_hash_bytes())
        .expect("sign exact SCCP transaction payload with generic authority algorithm");
    let transaction = builder.clone().build_with_signature(signature.clone());
    transaction
        .verify_signature()
        .expect("generic SCCP detached signature verifies");
    let mut tx_hash = [0_u8; 32];
    tx_hash.copy_from_slice(transaction.hash().as_ref());
    let request = SccpDestinationProofSubmitRequest {
        authority,
        fee_payment: FeePaymentIntent::authority(Vec::new(), None),
        signature_b64: Some(base64::engine::general_purpose::STANDARD.encode(signature.payload())),
        transaction_payload_b64: Some(
            base64::engine::general_purpose::STANDARD.encode(builder.encode_payload()),
        ),
        destination_proof_b64: base64::engine::general_purpose::STANDARD.encode(artifact_bytes),
        creation_time_ms: Some(creation_time_ms),
    };
    (client, key_pair, request, builder, tx_hash)
}

fn resign_destination_request(
    request: &mut SccpDestinationProofSubmitRequest,
    builder: &TransactionBuilder,
    key_pair: &KeyPair,
) {
    let signature = Signature::try_new(key_pair.private_key(), &builder.payload_hash_bytes())
        .expect("re-sign adversarial SCCP payload");
    request.signature_b64 =
        Some(base64::engine::general_purpose::STANDARD.encode(signature.payload()));
    request.transaction_payload_b64 =
        Some(base64::engine::general_purpose::STANDARD.encode(builder.encode_payload()));
}

#[test]
fn destination_direct_submit_reuses_exact_payload_and_binds_response_hash() {
    let (client, _key_pair, request, builder, tx_hash) = destination_direct_submit_fixture();
    let fixture = iroha_sccp::sccp_exact_outbound_test_fixture_v1();
    let response_payload = SccpBridgeSubmitResponse {
        submitted: true,
        payload_kind: "transfer".to_owned(),
        message_id_hex: hex::encode(fixture.bundle.commitment.message_id),
        backend: fixture.request.backend.backend_label().to_owned(),
        counterparty_domain: fixture.request.target_network.domain_id(),
        counterparty_chain: fixture.request.target_network.profile_key().to_owned(),
        route_configuration_hash_hex: hex::encode(fixture.request.route_configuration_hash),
        range_start_height: fixture.request.public_inputs.finality_height,
        range_end_height: fixture.request.public_inputs.finality_height,
        creation_time_ms: request.creation_time_ms.expect("explicit creation time"),
        tx_hash_hex: Some(hex::encode(tx_hash)),
        transaction_payload_b64: None,
        signing_message_b64: None,
    };
    let response = json_response(
        StatusCode::OK,
        &norito::json::to_json(&response_payload).expect("encode submit response"),
    );
    let (decoded, snapshot) =
        capture_single_request(response, || client.post_sccp_destination_proof(&request));
    let decoded = decoded.expect("exact signed SCCP payload submits");
    assert_eq!(decoded, response_payload);
    let body: JsonValue =
        norito::json::from_slice(&snapshot.body).expect("decode direct submit request");
    let expected_payload_b64 =
        base64::engine::general_purpose::STANDARD.encode(builder.encode_payload());
    assert_json_str(&body, "transaction_payload_b64", &expected_payload_b64);

    let mut wrong_hash = response_payload;
    wrong_hash.tx_hash_hex = Some(hex::encode([0xA5; 32]));
    let response = json_response(
        StatusCode::OK,
        &norito::json::to_json(&wrong_hash).expect("encode hostile hash response"),
    );
    let _ = capture_single_request(response, || client.post_sccp_destination_proof(&request))
        .0
        .expect_err("server cannot substitute a transaction hash");
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the test keeps every signed destination-payload mutation in one pre-HTTP fail-closed matrix"
)]
fn destination_direct_submit_rejects_payload_mutations_before_http() {
    let (client, key_pair, request, builder, _tx_hash) = destination_direct_submit_fixture();
    let (canonical_payload, _) = decode_sccp_bridge_transaction_payload(
        request
            .transaction_payload_b64
            .as_deref()
            .expect("fixture transaction payload"),
    )
    .expect("decode fixture transaction payload");
    let reject_without_http = |candidate: &SccpDestinationProofSubmitRequest, label: &str| {
        let panic_message = format!("{label} must reject before HTTP");
        let _ = with_mock_http(
            move |_| panic!("{panic_message}"),
            || client.post_sccp_destination_proof(candidate),
        )
        .expect_err(label);
    };
    let rebuild = |chain, authority, creation_time_ms| {
        let mut rebuilt = TransactionBuilder::new(
            chain,
            authority,
            FeePaymentIntent::authority(Vec::new(), None),
        );
        rebuilt.set_creation_time(Duration::from_millis(creation_time_ms));
        rebuilt.with_executable(canonical_payload.instructions.clone())
    };
    let reject_builder = |builder: &TransactionBuilder, signer: &KeyPair, label| {
        let mut candidate = request.clone();
        resign_destination_request(&mut candidate, builder, signer);
        reject_without_http(&candidate, label);
    };

    let wrong_chain = rebuild(
        ChainId::from("00000000-0000-0000-0000-000000000000"),
        canonical_payload.authority.clone(),
        canonical_payload.creation_time_ms,
    );
    reject_builder(&wrong_chain, &key_pair, "wrong payload chain");

    let attacker = KeyPair::try_from_seed(
        b"iroha:client:sccp:wrong-authority".to_vec(),
        Algorithm::Secp256k1,
    )
    .expect("derive attacker key");
    let wrong_authority = rebuild(
        client.chain.clone(),
        iroha_data_model::account::AccountId::new(attacker.public_key().clone()),
        canonical_payload.creation_time_ms,
    );
    reject_builder(&wrong_authority, &attacker, "wrong payload authority");

    let wrong_time = rebuild(
        client.chain.clone(),
        canonical_payload.authority.clone(),
        canonical_payload.creation_time_ms + 1,
    );
    reject_builder(&wrong_time, &key_pair, "mismatched payload creation time");

    let mut ttl = builder.clone();
    ttl.set_ttl(Duration::from_secs(1));
    reject_builder(&ttl, &key_pair, "payload TTL");

    let mut nonce = builder.clone();
    nonce.set_nonce(NonZeroU32::new(1).expect("nonzero nonce"));
    reject_builder(&nonce, &key_pair, "payload nonce");

    let mut metadata = Metadata::default();
    metadata.insert(
        "gas_asset_id".parse().expect("metadata key"),
        iroha_primitives::json::Json::new("xor#taira".to_owned()),
    );
    let hostile_metadata = builder.clone().with_metadata(metadata);
    reject_builder(&hostile_metadata, &key_pair, "retired gas asset metadata");

    let fixture = iroha_sccp::sccp_exact_outbound_test_fixture_v1();
    let mut wrong_hash = fixture.request.route_configuration_hash;
    wrong_hash[0] ^= 1;
    let mut wrong_destination = fixture.bridge_proof.clone();
    wrong_destination.route_configuration_hash = wrong_hash;
    let wrong_proof = BridgeProof {
        range: BridgeProofRange {
            start_height: fixture.request.public_inputs.finality_height,
            end_height: fixture.request.public_inputs.finality_height,
        },
        payload: BridgeProofPayload::SccpDestination(wrong_destination),
    };
    let mut wrong_proof_builder = TransactionBuilder::new(
        client.chain.clone(),
        canonical_payload.authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    wrong_proof_builder
        .set_creation_time(Duration::from_millis(canonical_payload.creation_time_ms));
    let wrong_proof_builder =
        wrong_proof_builder.with_instructions([SubmitBridgeProof::new(wrong_proof)]);
    reject_builder(&wrong_proof_builder, &key_pair, "different bridge proof");

    let attacker_signature =
        Signature::try_new(attacker.private_key(), &builder.payload_hash_bytes())
            .expect("attacker signs exact payload hash");
    let mut candidate = request.clone();
    candidate.signature_b64 =
        Some(base64::engine::general_purpose::STANDARD.encode(attacker_signature.payload()));
    reject_without_http(&candidate, "signature from another authority");

    let mut payload_bytes = base64::engine::general_purpose::STANDARD
        .decode(
            request
                .transaction_payload_b64
                .as_deref()
                .expect("fixture transaction payload"),
        )
        .expect("decode canonical payload base64");
    payload_bytes.push(0);
    candidate = request.clone();
    candidate.transaction_payload_b64 =
        Some(base64::engine::general_purpose::STANDARD.encode(payload_bytes));
    reject_without_http(&candidate, "trailing transaction payload bytes");
}

#[test]
fn destination_submit_rejects_wrong_client_chain_and_mixed_state_before_http() {
    let (mut client, _key_pair, mut request, _builder, _tx_hash) =
        destination_direct_submit_fixture();
    client.chain = ChainId::from("00000000-0000-0000-0000-000000000000");
    let _ = with_mock_http(
        |_| panic!("wrong configured chain must reject before HTTP"),
        || client.post_sccp_destination_proof(&request),
    )
    .expect_err("non-Taira client chain must reject");

    let client = sccp_client_with_base_url(base_url());
    request.transaction_payload_b64 = None;
    let _ = with_mock_http(
        |_| panic!("mixed signing state must reject before HTTP"),
        || client.post_sccp_destination_proof(&request),
    )
    .expect_err("signature without payload must reject");
}

#[test]
fn destination_submit_preflight_rejects_malformed_artifacts_before_http() {
    let mut request = SccpDestinationProofSubmitRequest {
        authority: ALICE_ID.clone(),
        fee_payment: FeePaymentIntent::authority(Vec::new(), None),
        signature_b64: None,
        transaction_payload_b64: None,
        destination_proof_b64: String::new(),
        creation_time_ms: Some(1),
    };
    for hostile in [
        String::new(),
        "AQ".to_owned(),
        base64::engine::general_purpose::STANDARD.encode([0_u8]),
        base64::engine::general_purpose::STANDARD.encode([1_u8, 2, 3]),
    ] {
        request.destination_proof_b64 = hostile;
        let error = sccp_client_with_base_url(base_url())
            .post_sccp_destination_proof(&request)
            .expect_err("malformed artifact must fail before HTTP");
        assert!(
            error.to_string().contains("destination_proof_b64")
                || error.to_string().contains("invalid destination")
        );
    }

    request.destination_proof_b64 = "AQ==".to_owned();
    request.creation_time_ms = Some(0);
    let error = sccp_client_with_base_url(base_url())
        .post_sccp_destination_proof(&request)
        .expect_err("zero time");
    assert_error_contains(&error, "positive");
    request.creation_time_ms = Some(1);
    request.signature_b64 = Some("AQ==".to_owned());
    let error = sccp_client_with_base_url(base_url())
        .post_sccp_destination_proof(&request)
        .expect_err("signature without its prepared payload");
    assert_error_contains(&error, "signing state");
    request.signature_b64 = None;
    request.transaction_payload_b64 = Some("AQ==".to_owned());
    let error = sccp_client_with_base_url(base_url())
        .post_sccp_destination_proof(&request)
        .expect_err("prepared payload without its signature");
    assert_error_contains(&error, "signing state");
    request.signature_b64 = Some(base64::engine::general_purpose::STANDARD.encode([0_u8; 64]));
    let error = sccp_client_with_base_url(base_url())
        .post_sccp_destination_proof(&request)
        .expect_err("all-zero generic signature");
    assert_error_contains(&error, "admitted signature");
}

#[test]
fn destination_submit_uses_the_shared_artifact_and_binds_the_prepared_transaction() {
    let fixture = iroha_sccp::sccp_exact_outbound_test_fixture_v1();
    let artifact_bytes =
        iroha_sccp::encode_canonical_sccp_groth16_bn254_proof_artifact_v1(&fixture.artifact)
            .expect("canonical shared SCCP destination artifact");
    let creation_time_ms = 1_700_000_000_123_u64;
    let request = SccpDestinationProofSubmitRequest {
        authority: ALICE_ID.clone(),
        fee_payment: FeePaymentIntent::authority(Vec::new(), None),
        signature_b64: None,
        transaction_payload_b64: None,
        destination_proof_b64: base64::engine::general_purpose::STANDARD.encode(&artifact_bytes),
        creation_time_ms: Some(creation_time_ms),
    };
    let client = sccp_client_with_base_url(base_url());
    let height = fixture.request.public_inputs.finality_height;
    let bridge_proof = BridgeProof {
        range: BridgeProofRange {
            start_height: height,
            end_height: height,
        },
        payload: BridgeProofPayload::SccpDestination(fixture.bridge_proof.clone()),
    };
    let mut builder = TransactionBuilder::new(
        client.chain.clone(),
        ALICE_ID.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(creation_time_ms));
    let builder = builder.with_instructions([SubmitBridgeProof::new(bridge_proof)]);
    let response_payload = SccpBridgeSubmitResponse {
        submitted: false,
        payload_kind: "transfer".to_owned(),
        message_id_hex: hex::encode(fixture.bundle.commitment.message_id),
        backend: fixture.request.backend.backend_label().to_owned(),
        counterparty_domain: fixture.request.target_network.domain_id(),
        counterparty_chain: fixture.request.target_network.profile_key().to_owned(),
        route_configuration_hash_hex: hex::encode(fixture.request.route_configuration_hash),
        range_start_height: height,
        range_end_height: height,
        creation_time_ms,
        tx_hash_hex: None,
        transaction_payload_b64: Some(
            base64::engine::general_purpose::STANDARD.encode(builder.encode_payload()),
        ),
        signing_message_b64: Some(
            base64::engine::general_purpose::STANDARD.encode(builder.payload_hash_bytes()),
        ),
    };
    let response_json = norito::json::to_json(&response_payload).expect("encode prepared response");
    let response = json_response(StatusCode::OK, &response_json);
    let (decoded, snapshot) =
        capture_single_request(response, || client.post_sccp_destination_proof(&request));
    let decoded = decoded.expect("exact destination proof preparation");

    assert_eq!(decoded, response_payload);
    assert_route_with_query(
        &snapshot,
        HttpMethod::POST,
        "/v1/bridge/proofs/submit",
        None,
    );
    assert_response_bound(&snapshot, SCCP_JSON_RESPONSE_MAX_BYTES);
    assert_single_accept_header(&snapshot, APPLICATION_JSON);
    let body: JsonValue =
        norito::json::from_slice(&snapshot.body).expect("decode exact destination request");
    let fields = body.as_object().expect("destination request object");
    assert_eq!(fields.len(), 6);
    assert_json_str(
        &body,
        "destination_proof_b64",
        &request.destination_proof_b64,
    );
    let submitted_artifact = base64::engine::general_purpose::STANDARD
        .decode(request.destination_proof_b64.as_bytes())
        .expect("decode captured artifact");
    assert_eq!(submitted_artifact, artifact_bytes);
    assert_eq!(
        iroha_sccp::decode_canonical_sccp_groth16_bn254_proof_artifact_v1(&submitted_artifact)
            .expect("decode captured exact artifact"),
        fixture.artifact
    );
}

#[test]
fn native_submit_preflight_rejects_malformed_envelopes_before_http() {
    let mut request = SccpNativeMessageSubmitRequest {
        authority: ALICE_ID.clone(),
        fee_payment: FeePaymentIntent::authority(Vec::new(), None),
        signature_b64: None,
        transaction_payload_b64: None,
        native_proof_b64: "AQ==".to_owned(),
        creation_time_ms: Some(1),
    };
    let error = sccp_client_with_base_url(base_url())
        .post_sccp_native_message(&request)
        .expect_err("malformed native proof must fail");
    assert_error_contains(&error, "native SCCP proof");

    request.native_proof_b64 = "AQ".to_owned();
    let error = sccp_client_with_base_url(base_url())
        .post_sccp_native_message(&request)
        .expect_err("noncanonical base64");
    assert_error_contains(&error, "canonical padded base64");
    request.native_proof_b64 = "AQ==".to_owned();
    request.creation_time_ms = Some(0);
    let error = sccp_client_with_base_url(base_url())
        .post_sccp_native_message(&request)
        .expect_err("zero creation time");
    assert_error_contains(&error, "positive");
}

fn native_submit_fixture(
    activation: iroha_data_model::bridge::SccpRouteActivationV1,
) -> (
    SccpNativeMessageSubmitRequest,
    iroha_data_model::bridge::SccpRegistryV1,
    iroha_sccp::SccpNativeInboundMessageProofV1,
    Vec<u8>,
    [u8; 32],
) {
    let (proof, source_identity, trust_anchor) =
        iroha_sccp::sccp_native_ethereum_transfer_inbound_test_fixture_v1();
    let route = iroha_sccp::sccp_exact_evm_governed_route_test_fixture_v1(
        iroha_data_model::bridge::SccpNetworkV1::EthereumMainnet,
        activation,
    );
    assert_eq!(route.source_identity, source_identity);
    let route_configuration_hash = route
        .route_configuration_hash()
        .expect("fixture route configuration");
    let lane_id = route.lane_id;
    let registry = iroha_data_model::bridge::SccpRegistryV1 {
        version: 1,
        lanes: vec![iroha_data_model::bridge::SccpGovernedLaneV1 {
            lane_id,
            native_trust_anchors: vec![trust_anchor],
            current_native_trust_anchor_hash: Some(trust_anchor.anchor_hash),
            routes: vec![route],
        }],
    };
    registry.validate().expect("valid native registry fixture");
    let proof_bytes = iroha_sccp::encode_sccp_native_inbound_message_proof_v1(&proof)
        .expect("canonical native proof fixture");
    let request = SccpNativeMessageSubmitRequest {
        authority: ALICE_ID.clone(),
        fee_payment: FeePaymentIntent::authority(Vec::new(), None),
        signature_b64: None,
        transaction_payload_b64: None,
        native_proof_b64: base64::engine::general_purpose::STANDARD.encode(&proof_bytes),
        creation_time_ms: Some(1_700_000_000_321),
    };
    (
        request,
        registry,
        proof,
        proof_bytes,
        route_configuration_hash,
    )
}

#[test]
fn native_submit_binds_governed_route_before_building_the_post() {
    let (request, registry, proof, proof_bytes, route_configuration_hash) =
        native_submit_fixture(iroha_data_model::bridge::SccpRouteActivationV1::Bidirectional);
    let client = sccp_client_with_base_url(base_url());
    let source_height = proof.source.source_finality.height;
    let bridge_proof = BridgeProof {
        range: BridgeProofRange {
            start_height: source_height,
            end_height: source_height,
        },
        payload: BridgeProofPayload::NativeProtocol(
            iroha_data_model::bridge::BridgeNativeProtocolProofV1 {
                backend: proof.source.proof.backend(),
                route_configuration_hash,
                encoded_envelope: proof_bytes,
            },
        ),
    };
    let mut builder = TransactionBuilder::new(
        client.chain.clone(),
        ALICE_ID.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(
        request.creation_time_ms.expect("fixed creation time"),
    ));
    let builder = builder.with_instructions([SubmitBridgeProof::new(bridge_proof)]);
    let response_payload = SccpBridgeSubmitResponse {
        submitted: false,
        payload_kind: "transfer".to_owned(),
        message_id_hex: hex::encode(proof.source.message_id),
        backend: proof.source.proof.backend().backend_label().to_owned(),
        counterparty_domain: proof.source.lane.source.domain_id(),
        counterparty_chain: proof.source.lane.source.profile_key().to_owned(),
        route_configuration_hash_hex: hex::encode(route_configuration_hash),
        range_start_height: source_height,
        range_end_height: source_height,
        creation_time_ms: request.creation_time_ms.expect("fixed creation time"),
        tx_hash_hex: None,
        transaction_payload_b64: Some(
            base64::engine::general_purpose::STANDARD.encode(builder.encode_payload()),
        ),
        signing_message_b64: Some(
            base64::engine::general_purpose::STANDARD.encode(builder.payload_hash_bytes()),
        ),
    };
    let registry_bytes = norito::to_bytes(&registry).expect("encode registry response");
    let response_json = norito::json::to_vec(&response_payload).expect("encode native response");
    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let responder = {
        let store = Arc::clone(&store);
        move |snapshot: RequestSnapshot| {
            let response = match snapshot.url.path() {
                "/v1/sccp/registry" => HttpResponse::builder()
                    .status(StatusCode::OK)
                    .header("content-type", APPLICATION_NORITO)
                    .body(registry_bytes.clone())
                    .expect("registry response"),
                "/v1/bridge/messages" => HttpResponse::builder()
                    .status(StatusCode::OK)
                    .header("content-type", APPLICATION_JSON)
                    .body(response_json.clone())
                    .expect("native response"),
                path => panic!("unexpected native SCCP request path: {path}"),
            };
            store.lock().expect("snapshot lock").push(snapshot);
            Ok(response)
        }
    };

    let decoded = with_mock_http(responder, || client.post_sccp_native_message(&request))
        .expect("exact governed native preparation");
    assert_eq!(decoded, response_payload);
    let snapshots = store.lock().expect("snapshot lock");
    assert_eq!(snapshots.len(), 2);
    assert_route(&snapshots[0], HttpMethod::GET, "/v1/sccp/registry");
    assert_response_bound(&snapshots[0], SCCP_NATIVE_NORITO_RESPONSE_MAX_BYTES);
    assert_route(&snapshots[1], HttpMethod::POST, "/v1/bridge/messages");
    assert_response_bound(&snapshots[1], SCCP_JSON_RESPONSE_MAX_BYTES);
}

#[test]
fn native_submit_rejects_inactive_or_stale_governance_before_post() {
    let (request, mut registry, _proof, _proof_bytes, _route_configuration_hash) =
        native_submit_fixture(iroha_data_model::bridge::SccpRouteActivationV1::Staged);
    let registry_bytes = norito::to_bytes(&registry).expect("encode inactive registry");
    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let responder = {
        let store = Arc::clone(&store);
        move |snapshot: RequestSnapshot| {
            assert_eq!(snapshot.url.path(), "/v1/sccp/registry");
            store.lock().expect("snapshot lock").push(snapshot);
            Ok(HttpResponse::builder()
                .status(StatusCode::OK)
                .header("content-type", APPLICATION_NORITO)
                .body(registry_bytes.clone())
                .expect("inactive registry response"))
        }
    };
    let error = with_mock_http(responder, || {
        sccp_client_with_base_url(base_url()).post_sccp_native_message(&request)
    })
    .expect_err("inactive governed route must reject before POST");
    assert!(
        error
            .to_string()
            .contains("no inbound-active governed route")
    );
    let snapshots = store.lock().expect("snapshot lock");
    assert_eq!(snapshots.len(), 1);
    assert_eq!(snapshots[0].method, HttpMethod::GET);

    let (mut request, exact_registry, mut proof, _proof_bytes, _route_configuration_hash) =
        native_submit_fixture(iroha_data_model::bridge::SccpRouteActivationV1::Bidirectional);
    registry = exact_registry;
    registry.lanes[0]
        .native_trust_anchors
        .last_mut()
        .expect("fixture trust anchor")
        .anchor_hash[0] ^= 1;
    registry.lanes[0].current_native_trust_anchor_hash = Some(
        registry.lanes[0]
            .native_trust_anchors
            .last()
            .expect("fixture trust anchor")
            .anchor_hash,
    );
    registry
        .validate()
        .expect("stale but structurally valid registry");
    let stale_anchor = *registry.lanes[0]
        .native_trust_anchors
        .last()
        .expect("fixture trust anchor");
    proof.source.trust_anchor = stale_anchor;
    let iroha_sccp::SccpNativeSourceProofV1::EthereumBeacon(native) = &mut proof.source.proof
    else {
        unreachable!("Ethereum fixture uses the beacon backend")
    };
    native.trusted_anchor_hash = stale_anchor.anchor_hash;
    request.native_proof_b64 = base64::engine::general_purpose::STANDARD.encode(
        iroha_sccp::encode_sccp_native_inbound_message_proof_v1(&proof)
            .expect("encode structurally valid stale native proof"),
    );
    let expectation = preflight_sccp_native_submit(&request).expect("local native preflight");
    let error = resolve_sccp_expected_route_configuration_hash(&expectation, Some(&registry))
        .expect_err("stale governed anchor must reject");
    assert_error_contains(&error, "failed governed verification");
}

#[test]
fn bridge_submit_response_rejects_unknown_missing_and_aliased_roles() {
    let expectation = SccpBridgeSubmitExpectation {
        authority: ALICE_ID.clone(),
        fee_payment: FeePaymentIntent::authority(Vec::new(), None),
        creation_time_ms: Some(9),
        payload_kind: "transfer".to_owned(),
        message_id: [1; 32],
        counterparty: iroha_data_model::bridge::SccpNetworkV1::TronNile,
        backend: "bridge/sccp/native/tron-dpos-v1".to_owned(),
        route_binding: SccpBridgeExpectedRouteBinding::Exact([2; 32]),
        range_start_height: 7,
        range_end_height: 7,
        proof_payload: SccpBridgeExpectedProofPayload::Native {
            encoded_envelope: vec![1],
            backend: iroha_data_model::bridge::BridgeNativeProofBackendV1::TronDpos,
        },
    };
    let valid = norito::json::to_value(&SccpBridgeSubmitResponse {
        submitted: true,
        payload_kind: "transfer".to_owned(),
        message_id_hex: hex::encode([1; 32]),
        backend: "bridge/sccp/native/tron-dpos-v1".to_owned(),
        counterparty_domain: 5,
        counterparty_chain: "tron-nile".to_owned(),
        route_configuration_hash_hex: hex::encode([2; 32]),
        range_start_height: 7,
        range_end_height: 7,
        creation_time_ms: 9,
        tx_hash_hex: Some(hex::encode([3; 32])),
        transaction_payload_b64: None,
        signing_message_b64: None,
    })
    .expect("canonical bridge submit response JSON");
    let decode = |payload| {
        decode_sccp_bridge_submit_response(
            payload,
            &expectation,
            [2; 32],
            &ChainId::from("00000000-0000-0000-0000-000000000000"),
            Some([3; 32]),
        )
    };
    assert!(decode(valid.clone()).is_ok());

    let mut unknown = valid.clone();
    unknown
        .as_object_mut()
        .expect("object")
        .insert("route_override".into(), JsonValue::from("hostile"));
    let error = decode(unknown).expect_err("unknown response field");
    assert_error_contains(&error, "unknown field");

    let mut missing = valid.clone();
    missing
        .as_object_mut()
        .expect("object")
        .remove("route_configuration_hash_hex");
    let error = decode(missing).expect_err("missing response field");
    assert_error_contains(&error, "missing required field");

    let mut alias = valid;
    alias.as_object_mut().expect("object").insert(
        "route_configuration_hash_hex".into(),
        JsonValue::from(hex::encode([1; 32])),
    );
    assert!(decode(alias).is_err());
}
fn manifest_bundle_response(bundle: &mut DaManifestBundle) -> HttpResponse<Vec<u8>> {
    let manifest: DaManifestV1 =
        norito::decode_from_bytes(&bundle.manifest_bytes).expect("decode manifest");
    if bundle.manifest_json.is_null() {
        bundle.manifest_json =
            norito::json::value::to_value(&manifest).expect("render manifest json");
    }
    if bundle.chunk_plan.is_null() {
        bundle.chunk_plan = try_chunk_fetch_plan_to_json(
            &crate::da::build_car_plan_from_manifest(&manifest).expect("build manifest CAR plan"),
        )
        .expect("render canonical chunk fetch plan");
    }
    let manifest_b64 = base64::engine::general_purpose::STANDARD.encode(&bundle.manifest_bytes);
    let response_map = JsonMap::from_iter([
        (
            "storage_ticket".into(),
            JsonValue::String(bundle.storage_ticket_hex.clone()),
        ),
        (
            "client_blob_id".into(),
            JsonValue::String(bundle.client_blob_id_hex.clone()),
        ),
        (
            "blob_hash".into(),
            JsonValue::String(bundle.blob_hash_hex.clone()),
        ),
        (
            "chunk_root".into(),
            JsonValue::String(bundle.chunk_root_hex.clone()),
        ),
        (
            "manifest_hash".into(),
            JsonValue::String(bundle.manifest_hash_hex.clone()),
        ),
        ("lane_id".into(), JsonValue::from(bundle.lane_id)),
        ("epoch".into(), JsonValue::from(bundle.epoch)),
        ("manifest_len".into(), JsonValue::from(bundle.manifest_len)),
        ("manifest_norito".into(), JsonValue::String(manifest_b64)),
        ("manifest".into(), bundle.manifest_json.clone()),
        ("chunk_plan".into(), bundle.chunk_plan.clone()),
    ]);
    let response_value = JsonValue::Object(response_map);
    HttpResponse::builder()
        .status(StatusCode::OK)
        .header("content-type", APPLICATION_JSON)
        .body(norito::json::to_vec(&response_value).expect("encode manifest response"))
        .expect("response build")
}

fn sample_fetch_session(payload: &[u8]) -> SorafsFetchOutcome {
    let provider = Arc::new(FetchProvider::new("provider-1"));
    let outcome = FetchOutcome {
        chunks: vec![payload.to_owned()],
        chunk_receipts: vec![ChunkReceipt {
            chunk_index: 0,
            provider: provider.id().clone(),
            attempts: 1,
            latency_ms: 0.0,
            bytes: u32::try_from(payload.len()).expect("payload length fits u32"),
        }],
        provider_reports: vec![ProviderReport {
            provider: provider.clone(),
            successes: 1,
            failures: 0,
            disabled: false,
        }],
    };
    SorafsFetchOutcome {
        outcome,
        policy_report: PolicyReport {
            policy: AnonymityPolicy::GuardPq,
            effective_policy: AnonymityPolicy::GuardPq,
            total_candidates: 1,
            pq_candidates: 1,
            selected_soranet_total: 1,
            selected_pq: 1,
            status: PolicyStatus::Met,
            fallback_reason: None,
        },
        local_proxy_manifest: None,
        car_verification: None,
        taikai_cache_stats: None,
        taikai_cache_queue: None,
    }
}

#[cfg(test)]
mod join_torii_url {
    use url::Url;

    use super::*;

    fn do_test(url: &str, path: &str, expected: &str) {
        let url = Url::parse(url).unwrap();
        let actual = join_torii_url(&url, path);
        assert_eq!(actual.as_str(), expected);
    }

    #[test]
    fn path_with_slash() {
        do_test("https://iroha.jp/", "/query", "https://iroha.jp/query");
        do_test(
            "https://iroha.jp/peer-1/",
            "/query",
            "https://iroha.jp/peer-1/query",
        );
    }

    #[test]
    fn path_without_slash() {
        do_test("https://iroha.jp/", "query", "https://iroha.jp/query");
        do_test(
            "https://iroha.jp/peer-1/",
            "query",
            "https://iroha.jp/peer-1/query",
        );
    }

    #[test]
    #[should_panic(expected = "Torii url must end with trailing slash")]
    fn panic_if_url_without_trailing_slash() {
        do_test("https://iroha.jp/peer-1", "query", "should panic");
    }
}

#[test]
fn tx_rejection_preserves_find_error() {
    use crate::data_model::{
        prelude::*,
        query::error::{FindError, QueryExecutionFail},
        transaction::error::TransactionRejectionReason,
    };

    let asset_def: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "xor".parse().unwrap(),
    );
    let reason = TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
        crate::data_model::isi::error::InstructionExecutionError::Query(QueryExecutionFail::Find(
            FindError::AssetDefinition(asset_def),
        )),
    ));

    let err = tx_rejection_to_report(&reason);

    let needle = "Failed to find asset definition:";
    let mut found = err.to_string().contains(needle);
    let mut e: &(dyn std::error::Error + 'static) = err.as_ref();
    while !found {
        match e.source() {
            Some(src) => {
                if src.to_string().contains(needle) {
                    found = true;
                    break;
                }
                e = src;
            }
            None => break,
        }
    }
    assert!(found, "error chain should contain find message: {err:?}");
}
