#[test]
fn canonical_query_string_sorts_and_encodes() {
    let canonical = Client::canonical_query_string(Some("b=2&a=3&b=1&space=a+b"));
    assert_eq!(canonical, "a=3&b=1&b=2&space=a+b");
}

#[test]
fn get_config_includes_operator_signature_headers_when_key_configured() {
    let mut client = client_with_base_url(base_url());
    client.set_operator_key_pair(checked_random_keypair());

    let (_, snapshot) = capture_single_request(empty_response(StatusCode::UNAUTHORIZED), || {
        let _err = client
            .get_config()
            .expect_err("mocked unauthorized response should fail");
    });
    assert_route(&snapshot, HttpMethod::GET, torii_uri::CONFIGURATION);
    assert_operator_signature_headers(&snapshot);
}

#[test]
fn set_config_includes_operator_signature_headers_when_key_configured() {
    let mut client = client_with_base_url(base_url());
    client.set_operator_key_pair(checked_random_keypair());

    let update = ConfigUpdateDTO {
        logger: LoggerDTO {
            level: iroha_data_model::Level::INFO,
            filter: None,
        },
        network_acl: None,
        network: None,
        soranet_handshake: None,
        transport: None,
        compute_pricing: None,
    };

    let (_, snapshot) = capture_single_request(empty_response(StatusCode::BAD_REQUEST), || {
        let _err = client
            .set_config(&update)
            .expect_err("mocked bad request response should fail");
    });
    assert_route(&snapshot, HttpMethod::POST, torii_uri::CONFIGURATION);
    assert_operator_signature_headers(&snapshot);
}

#[test]
fn sumeragi_operator_endpoints_include_signature_headers_when_key_configured() {
    for (path, request) in SUMERAGI_OPERATOR_JSON_ENDPOINTS {
        let (result, snapshot) =
            call_sumeragi_json_endpoint(empty_response(StatusCode::UNAUTHORIZED), request, true);
        let _ = result.expect_err("mocked unauthorized response should fail");
        assert_sumeragi_json_get(&snapshot, path);
        assert_operator_signature_headers(&snapshot);
    }
}

#[test]
fn sumeragi_json_endpoints_request_json() {
    for (path, request) in SUMERAGI_JSON_ENDPOINTS {
        let (result, snapshot) =
            call_sumeragi_json_endpoint(json_response(StatusCode::OK, "{}"), request, false);
        result.expect("JSON endpoint request should decode mocked payload");
        assert_sumeragi_json_get(&snapshot, path);
    }
}

#[test]
fn sumeragi_json_endpoints_reject_malformed_ok_payloads() {
    for (path, request) in SUMERAGI_JSON_ENDPOINTS {
        let (result, snapshot) = call_sumeragi_json_endpoint(
            json_response(StatusCode::OK, r#"{"broken":"#),
            request,
            false,
        );
        let err = result.expect_err("malformed successful JSON payload should fail");
        assert_endpoint_error_contains(path, &err, "failed to decode JSON payload");
        assert_sumeragi_json_get(&snapshot, path);
    }
}

#[test]
fn sumeragi_json_endpoints_reject_non_ok_responses_with_context() {
    let cases: [(&str, &str, SumeragiJsonEndpoint); 3] = [
        (
            "/v1/sumeragi/leader",
            "Failed to get sumeragi leader",
            Client::get_sumeragi_leader_json,
        ),
        (
            "/v1/sumeragi/params",
            "Failed to get sumeragi params",
            Client::get_sumeragi_params_json,
        ),
        (
            "/v1/sumeragi/telemetry",
            "Failed to get sumeragi telemetry",
            Client::get_sumeragi_telemetry_json,
        ),
    ];

    for (path, context, request) in cases {
        let (result, snapshot) = call_sumeragi_json_endpoint(
            json_response(StatusCode::TOO_MANY_REQUESTS, "rate limited"),
            request,
            false,
        );
        let error = result.expect_err("non-OK JSON endpoint response should fail");
        assert_sumeragi_endpoint_error(
            &error,
            path,
            context,
            StatusCode::TOO_MANY_REQUESTS,
            "rate limited",
        );
        assert_sumeragi_json_get(&snapshot, path);
    }
}

#[test]
fn sumeragi_vrf_json_endpoints_request_json_and_reject_malformed_payloads() {
    fn penalties(client: &Client) -> Result<norito::json::Value> {
        client.get_sumeragi_vrf_penalties_json(7)
    }

    fn epoch(client: &Client) -> Result<norito::json::Value> {
        client.get_sumeragi_vrf_epoch_json(7)
    }

    let cases: [(&str, SumeragiJsonEndpoint); 2] = [
        ("/v1/sumeragi/vrf/penalties/7", penalties),
        ("/v1/sumeragi/vrf/epoch/7", epoch),
    ];

    for (path, request) in cases {
        let (result, snapshot) =
            call_sumeragi_json_endpoint(json_response(StatusCode::OK, "{}"), request, false);
        result.expect("VRF JSON endpoint should decode mocked payload");
        assert_sumeragi_json_get(&snapshot, path);

        let (result, _) = call_sumeragi_json_endpoint(
            json_response(StatusCode::OK, r#"{"broken":"#),
            request,
            false,
        );
        let err = result.expect_err("malformed successful VRF JSON payload should fail");
        assert_endpoint_error_contains(path, &err, "failed to decode JSON payload");
    }
}

#[test]
fn sumeragi_vrf_json_endpoints_reject_non_ok_responses_with_context() {
    fn penalties(client: &Client) -> Result<norito::json::Value> {
        client.get_sumeragi_vrf_penalties_json(9)
    }

    fn epoch(client: &Client) -> Result<norito::json::Value> {
        client.get_sumeragi_vrf_epoch_json(9)
    }

    let cases: [(&str, &str, SumeragiJsonEndpoint); 2] = [
        (
            "/v1/sumeragi/vrf/penalties/9",
            "Failed to get sumeragi vrf penalties",
            penalties,
        ),
        (
            "/v1/sumeragi/vrf/epoch/9",
            "Failed to get sumeragi vrf epoch",
            epoch,
        ),
    ];

    for (path, context, request) in cases {
        let (result, snapshot) = call_sumeragi_json_endpoint(
            json_response(
                StatusCode::BAD_GATEWAY,
                "upstream consensus snapshot failed",
            ),
            request,
            false,
        );
        let error = result.expect_err("non-OK VRF JSON endpoint response should fail");
        assert_sumeragi_endpoint_error(
            &error,
            path,
            context,
            StatusCode::BAD_GATEWAY,
            "upstream consensus snapshot failed",
        );
        assert_sumeragi_json_get(&snapshot, path);
    }
}

#[test]
fn sumeragi_operator_json_endpoints_reject_duplicate_key_payloads() {
    for (path, request) in SUMERAGI_OPERATOR_JSON_ENDPOINTS {
        let (result, snapshot) = call_sumeragi_json_endpoint(
            json_response(StatusCode::OK, r#"{"dup":1,"dup":2}"#),
            request,
            true,
        );
        let err = result.expect_err("duplicate-key successful JSON payload should fail");
        assert_endpoint_error_contains(path, &err, "failed to decode JSON payload");
        assert_sumeragi_json_get(&snapshot, path);
        assert_operator_signature_headers(&snapshot);
    }
}

#[test]
fn sumeragi_operator_json_endpoints_reject_non_ok_responses_with_context() {
    let cases: [(&str, &str, SumeragiJsonEndpoint); 2] = [
        (
            "/v1/sumeragi/pacemaker",
            "Failed to get sumeragi pacemaker",
            Client::get_sumeragi_pacemaker_json,
        ),
        (
            "/v1/sumeragi/phases",
            "Failed to get sumeragi phases",
            Client::get_sumeragi_phases_json,
        ),
    ];

    for (path, context, request) in cases {
        let (result, snapshot) = call_sumeragi_json_endpoint(
            json_response(StatusCode::FORBIDDEN, "operator key rejected"),
            request,
            true,
        );
        let error = result.expect_err("non-OK operator JSON endpoint response should fail");
        assert_sumeragi_endpoint_error(
            &error,
            path,
            context,
            StatusCode::FORBIDDEN,
            "operator key rejected",
        );
        assert_sumeragi_json_get(&snapshot, path);
        assert_operator_signature_headers(&snapshot);
    }
}

#[test]
fn transaction_response_handler_returns_err_on_bad_request() {
    let response = Response::builder()
        .status(StatusCode::BAD_REQUEST)
        .body(Vec::new())
        .unwrap();
    assert!(TransactionResponseHandler::handle(&response).is_err());
}

#[test]
fn transaction_response_handler_accepts_accepted() {
    let response = Response::builder()
        .status(StatusCode::ACCEPTED)
        .body(Vec::new())
        .unwrap();
    assert!(TransactionResponseHandler::handle(&response).is_ok());
}

#[test]
fn decode_status_response_returns_err_on_internal_server_error() {
    let response = Response::builder()
        .status(StatusCode::INTERNAL_SERVER_ERROR)
        .body(Vec::new())
        .expect("Failed to build response");
    assert!(Client::decode_status_for_test(&response).is_err());
}

#[test]
fn decode_parameters_response_returns_err_on_bad_status() {
    let response = Response::builder()
        .status(StatusCode::BAD_REQUEST)
        .body(Vec::new())
        .expect("Failed to build response");
    assert!(decode_parameters_for_test(&response).is_err());
}

#[test]
fn decode_parameters_response_parses_json_payload() {
    let params = iroha_data_model::parameter::Parameters::default();
    let body = norito::json::to_vec(&params).expect("serialize parameters");
    let response = ok_content_response("application/json", body);

    let decoded = decode_parameters_for_test(&response).expect("decode parameters");
    assert_eq!(decoded, params);
}

#[test]
fn decode_status_allows_json_fallback() {
    use iroha_telemetry::metrics::Status as S;

    let body = norito::json::to_vec(&S::default()).expect("serialize default status as JSON");

    let response = ok_content_response("application/json", body);

    let decoded = Client::decode_status_for_test(&response).expect("json fallback should work");
    assert_eq!(decoded.peers, 0);
}

#[test]
fn decode_status_prefers_framed_payload() {
    use iroha_telemetry::metrics::Status as S;

    let status = S {
        peers: 5,
        blocks: 9,
        ..S::default()
    };

    let body = norito::to_bytes(&status).expect("serialize status");
    let response = ok_content_response(APPLICATION_NORITO, body);

    let decoded = Client::decode_status_for_test(&response).expect("framed decode should work");
    assert_eq!(decoded.peers, status.peers);
    assert_eq!(decoded.blocks, status.blocks);
}

fn sample_sumeragi_status() -> SumeragiV2Status {
    sample_sumeragi_v2_status(12, 5, 2)
}

#[derive(Clone, Copy)]
enum SumeragiStatusEncoding {
    Norito,
    Json,
    JsonLabeledNorito,
}

fn fetch_sumeragi_status_fixture(
    status: &SumeragiV2Status,
    encoding: SumeragiStatusEncoding,
    json_projection: bool,
) -> (Result<JsonValue>, RequestSnapshot) {
    let (content_type, body) = match encoding {
        SumeragiStatusEncoding::Norito => (
            APPLICATION_NORITO,
            norito::to_bytes(status).expect("serialize status"),
        ),
        SumeragiStatusEncoding::Json => (
            APPLICATION_JSON,
            norito::json::to_vec(status).expect("serialize sumeragi status to JSON payload"),
        ),
        SumeragiStatusEncoding::JsonLabeledNorito => (
            APPLICATION_NORITO,
            norito::json::to_vec(status).expect("serialize status endpoint JSON payload"),
        ),
    };
    let client = client_with_base_url(base_url());
    capture_single_request(ok_content_response(content_type, body), || {
        if json_projection {
            client.get_sumeragi_status_json()
        } else {
            client.get_sumeragi_status().map(|status| {
                norito::json::to_value(&status).expect("re-encode typed Sumeragi status")
            })
        }
    })
}

#[derive(Clone, Copy)]
enum DiagnosticsFixtureEncoding {
    Norito,
    Json,
    JsonWithoutContentType,
}

fn diagnostics_fixture_response(
    status: &SumeragiDiagnosticsStatus,
    encoding: DiagnosticsFixtureEncoding,
) -> HttpResponse<Vec<u8>> {
    let (content_type, body) = match encoding {
        DiagnosticsFixtureEncoding::Norito => (
            Some(APPLICATION_NORITO),
            norito::to_bytes(status).expect("encode diagnostics fixture as Norito"),
        ),
        DiagnosticsFixtureEncoding::Json => (
            Some(APPLICATION_JSON),
            norito::json::to_vec(status).expect("encode diagnostics fixture as JSON"),
        ),
        DiagnosticsFixtureEncoding::JsonWithoutContentType => (
            None,
            norito::json::to_vec(status).expect("encode diagnostics fixture as JSON"),
        ),
    };
    let mut response = HttpResponse::builder().status(StatusCode::OK);
    if let Some(content_type) = content_type {
        response = response.header("content-type", content_type);
    }
    response.body(body).expect("diagnostics response build")
}

fn fetch_diagnostics_fixture(
    status: &SumeragiDiagnosticsStatus,
    encoding: DiagnosticsFixtureEncoding,
) -> Result<SumeragiDiagnosticsStatus> {
    fetch_diagnostics_response(diagnostics_fixture_response(status, encoding))
}

fn fetch_diagnostics_response(
    response: HttpResponse<Vec<u8>>,
) -> Result<SumeragiDiagnosticsStatus> {
    with_mock_http(
        respond_with(&Arc::new(Mutex::new(Vec::new())), response),
        || client_with_base_url(base_url()).get_sumeragi_diagnostics(),
    )
}

fn fetch_cross_lane_proof_fixture(
    status: &SumeragiDiagnosticsStatus,
    encoding: DiagnosticsFixtureEncoding,
) -> Result<Vec<CrossLaneTransferProof>> {
    let response = diagnostics_fixture_response(status, encoding);
    with_mock_http(
        respond_with(&Arc::new(Mutex::new(Vec::new())), response),
        || client_with_base_url(base_url()).get_cross_lane_transfer_proofs(),
    )
}

#[test]
fn get_sumeragi_status_prefers_norito_and_handles_json() {
    let status = sample_sumeragi_status();
    let expected = norito::json::to_value(&status).expect("status JSON value");
    let (decoded, snapshot) =
        fetch_sumeragi_status_fixture(&status, SumeragiStatusEncoding::Norito, false);
    assert_eq!(decoded.expect("call succeeds"), expected);
    assert_route(&snapshot, HttpMethod::GET, "/v1/sumeragi/status");
    assert_single_accept_header(&snapshot, APPLICATION_NORITO);

    let (decoded, _) = fetch_sumeragi_status_fixture(&status, SumeragiStatusEncoding::Json, false);
    assert_eq!(decoded.expect("json call succeeds"), expected);
}

#[test]
fn get_sumeragi_status_rejects_unknown_json_fields() {
    let client = client_with_base_url(base_url());
    let mut value =
        norito::json::to_value(&sample_sumeragi_status()).expect("serialize status fixture");
    value.as_object_mut().expect("status object").insert(
        "legacy_height".to_owned(),
        norito::json::Value::from(12_u64),
    );
    let response = ok_content_response(
        APPLICATION_JSON,
        norito::json::to_vec(&value).expect("encode adversarial status JSON"),
    );
    let snapshots: SnapshotStore = Arc::new(Mutex::new(Vec::new()));

    let result = with_mock_http(respond_with(&snapshots, response), || {
        client.get_sumeragi_status()
    });
    assert!(result.is_err(), "unknown status fields must be rejected");
}

#[test]
fn get_sumeragi_status_rejects_structurally_impossible_norito_and_json() {
    let mut wrong_protocol = sample_sumeragi_status();
    wrong_protocol.protocol_version += 1;
    let (result, _) =
        fetch_sumeragi_status_fixture(&wrong_protocol, SumeragiStatusEncoding::Norito, false);
    let error = result.expect_err("wrong protocol must be rejected after Norito decode");
    assert_error_contains(&error, "Invalid Sumeragi v2 status");

    let mut impossible_phase = sample_sumeragi_status();
    impossible_phase.phase = SumeragiV2StatusPhase::PendingApply;
    impossible_phase.body_state = SumeragiV2BodyState::Applied;
    let (result, _) =
        fetch_sumeragi_status_fixture(&impossible_phase, SumeragiStatusEncoding::Json, false);
    let error =
        result.expect_err("inconsistent commit frontier must be rejected after JSON decode");
    assert_error_contains(&error, "Invalid Sumeragi v2 status");

    let (result, _) =
        fetch_sumeragi_status_fixture(&wrong_protocol, SumeragiStatusEncoding::Json, true);
    let error = result.expect_err("JSON projection helper must validate the typed snapshot");
    assert_error_contains(&error, "Invalid Sumeragi v2 status");
}

#[test]
fn get_sumeragi_status_json_requests_json_and_falls_back_to_norito() {
    let mut status = sample_sumeragi_status();
    status.height = 43;
    status.view = 7;
    status.phase = SumeragiV2StatusPhase::Prepare;
    status.body_state = SumeragiV2BodyState::Validated;
    status.last_committed_height = 42;
    let expected = norito::json::to_value(&status).expect("serialize exact Sumeragi v2 status");

    let (decoded, snapshot) =
        fetch_sumeragi_status_fixture(&status, SumeragiStatusEncoding::Json, true);
    assert_eq!(decoded.expect("json call succeeds"), expected);
    assert_single_accept_header(&snapshot, APPLICATION_JSON);

    let (decoded, _) = fetch_sumeragi_status_fixture(&status, SumeragiStatusEncoding::Norito, true);
    assert_eq!(decoded.expect("norito fallback succeeds"), expected);
    let (decoded, _) =
        fetch_sumeragi_status_fixture(&status, SumeragiStatusEncoding::JsonLabeledNorito, true);
    assert_eq!(
        decoded.expect("json fallback succeeds for mislabeled status payload"),
        expected
    );
}

#[test]
fn get_sumeragi_diagnostics_verifies_lane_relay_envelopes() {
    let (status, relay_envelope) = sample_sumeragi_status_with_relay();
    assert_eq!(status.lane_relay_envelopes, vec![relay_envelope]);
    let decoded = fetch_diagnostics_fixture(&status, DiagnosticsFixtureEncoding::Norito)
        .expect("decode sumeragi status");
    assert_eq!(decoded.lane_settlement_commitments.len(), 1);
    assert_eq!(decoded.lane_relay_envelopes.len(), 1);
}

#[test]
fn get_sumeragi_diagnostics_rejects_invalid_lane_relay_hash() {
    let (mut status, relay_envelope) = sample_sumeragi_status_with_relay();
    let mut tampered = relay_envelope;
    tampered.settlement_hash =
        HashOf::from_untyped_unchecked(Hash::prehashed([0xFF; Hash::LENGTH]));
    status.lane_relay_envelopes = vec![tampered];
    let result = fetch_diagnostics_fixture(&status, DiagnosticsFixtureEncoding::Norito);
    assert!(result.is_err(), "tampered relay should be rejected");
}

fn autonomous_execution_fixture(proposal_view: Option<u64>) -> SumeragiAutonomousLaneExecution {
    SumeragiAutonomousLaneExecution {
        lane_id: LaneId::new(1),
        dataspace_id: DataSpaceId::new(7),
        lane_incarnation: Hash::new(b"client-autonomous-incarnation"),
        lane_block_height: 1,
        lane_block_view: 0,
        proposal_height: 1,
        proposal_view,
        reservation_owner_hash: Hash::new(b"client-autonomous-owner"),
        proposal_identity_hash: Hash::new(b"client-autonomous-provisional-slot"),
        reservation_group_hash: Hash::new(b"client-autonomous-reservation-group"),
        proposal_hash: None,
        descriptor_hash: None,
        executable_payload_hash: None,
        source_bundle_hash: None,
        merge_entry_hash: None,
        application_block_height: None,
        application_block_hash: None,
        reservation_count: 1,
        transaction_count: 1,
        highest_durable_stage: SumeragiAutonomousLaneExecutionStage::ReservationsDurable,
        stuck_reason: Some(SumeragiAutonomousLaneExecutionStuckReason::AwaitingExecutablePayload),
    }
}

#[test]
fn get_sumeragi_diagnostics_rejects_malformed_autonomous_execution() {
    let (mut status, _) = sample_sumeragi_status_with_relay();
    status.autonomous_lane_executions = vec![autonomous_execution_fixture(Some(0))];
    let error = fetch_diagnostics_fixture(&status, DiagnosticsFixtureEncoding::Norito)
        .expect_err("malformed autonomous execution must fail closed");
    assert!(
        error
            .to_string()
            .contains("Invalid autonomous lane diagnostics payload")
    );
}

#[test]
fn get_sumeragi_diagnostics_rejects_duplicate_autonomous_execution_identity() {
    let (mut status, _) = sample_sumeragi_status_with_relay();
    let row = autonomous_execution_fixture(None);
    row.validate()
        .expect("Queue-only client fixture must honestly omit proposal view and final hashes");
    status.autonomous_lane_executions = vec![row, row];
    let error = fetch_diagnostics_fixture(&status, DiagnosticsFixtureEncoding::Norito)
        .expect_err("duplicate autonomous execution identity must fail closed");
    assert!(
        error
            .to_string()
            .contains("Invalid autonomous lane diagnostics payload")
    );
}

#[test]
fn get_sumeragi_diagnostics_rejects_malformed_native_amx_receipts_in_every_container() {
    let malformed_receipt = |settlement: &LaneBlockCommitment| NativeAmxReceipt {
        version: 2,
        source_id: [0xA5; Hash::LENGTH],
        chain_id_hash: Hash::new(b"client-native-amx-chain"),
        plan_digest: Hash::new(b"client-native-amx-plan"),
        lane_id: settlement.lane_id,
        dataspace_id: settlement.dataspace_id,
        lane_incarnation: settlement.lane_incarnation,
        authority_context_height: 12,
        lane_block_height: settlement.block_height,
        lane_block_view: 1,
        coordinator_proposal_hash: Hash::new(b"client-native-amx-proposal"),
        legs: Vec::new(),
    };

    let (mut direct, _) = sample_sumeragi_status_with_relay();
    let receipt = malformed_receipt(&direct.lane_settlement_commitments[0]);
    direct.lane_settlement_commitments[0]
        .native_amx_receipts
        .push(receipt);
    let error = fetch_diagnostics_fixture(&direct, DiagnosticsFixtureEncoding::Norito)
        .expect_err("malformed direct Native AMX receipt must fail closed");
    assert!(
        error
            .to_string()
            .contains("Invalid Native AMX receipt diagnostics payload")
    );

    let (mut relayed, _) = sample_sumeragi_status_with_relay();
    let receipt = malformed_receipt(&relayed.lane_relay_envelopes[0].settlement_commitment);
    relayed.lane_relay_envelopes[0]
        .settlement_commitment
        .native_amx_receipts
        .push(receipt);
    let error = fetch_diagnostics_fixture(&relayed, DiagnosticsFixtureEncoding::Norito)
        .expect_err("malformed relayed Native AMX receipt must fail closed");
    assert!(
        error
            .to_string()
            .contains("Invalid Native AMX receipt diagnostics payload")
    );
}

#[test]
fn get_sumeragi_diagnostics_rejects_malformed_json_payload() {
    let result = fetch_diagnostics_response(ok_content_response(
        APPLICATION_JSON,
        br#"{"lane_relay_envelopes":["#.to_vec(),
    ));
    assert!(result.is_err(), "malformed json should be rejected");
}

#[test]
fn get_sumeragi_diagnostics_rejects_json_payload_missing_required_fields() {
    let result = fetch_diagnostics_response(ok_content_response(APPLICATION_JSON, br"{}".to_vec()));
    assert!(
        result.is_err(),
        "structurally invalid json payload should be rejected"
    );

    let (status, _) = sample_sumeragi_status_with_relay();
    let mut value = norito::json::to_value(&status).expect("serialize diagnostics fixture");
    value
        .as_object_mut()
        .expect("diagnostics object")
        .remove("autonomous_lane_executions");
    let result = fetch_diagnostics_response(ok_content_response(
        APPLICATION_JSON,
        norito::json::to_vec(&value).expect("encode incomplete diagnostics JSON"),
    ));
    assert!(
        result.is_err(),
        "the first-release autonomous diagnostics vector is required"
    );
}

#[test]
fn get_sumeragi_diagnostics_rejects_unknown_json_fields() {
    let (status, _) = sample_sumeragi_status_with_relay();
    let mut value = norito::json::to_value(&status).expect("serialize diagnostics fixture");
    value
        .as_object_mut()
        .expect("diagnostics object")
        .insert("canonical".to_owned(), norito::json::Value::Null);
    let result = fetch_diagnostics_response(ok_content_response(
        APPLICATION_JSON,
        norito::json::to_vec(&value).expect("encode adversarial diagnostics JSON"),
    ));
    assert!(
        result.is_err(),
        "unknown diagnostics fields must be rejected"
    );
}

#[test]
fn get_sumeragi_diagnostics_rejects_zero_npos_seed() {
    let (mut status, _) = sample_sumeragi_status_with_relay();
    status.npos = Some(
        iroha_data_model::block::consensus::SumeragiNposDiagnostics {
            epoch_length_blocks: NonZeroU64::new(100).unwrap(),
            vrf_commit_deadline_offset: NonZeroU64::new(20).unwrap(),
            vrf_reveal_deadline_offset: NonZeroU64::new(40).unwrap(),
            epoch_seed: [0; 32],
            prf_height: 12,
            prf_view: 5,
            vrf_penalty_epoch: 1,
            vrf_committed_no_reveal_total: 0,
            vrf_no_participation_total: 0,
            vrf_late_reveals_total: 0,
        },
    );
    let error = fetch_diagnostics_fixture(&status, DiagnosticsFixtureEncoding::Json)
        .expect_err("zero NPoS seed must be rejected");
    assert_error_contains(&error, "epoch seed must be non-zero");
}

#[test]
fn get_sumeragi_diagnostics_accepts_json_payload_without_content_type_header() {
    let (status, relay_envelope) = sample_sumeragi_status_with_relay();
    let decoded =
        fetch_diagnostics_fixture(&status, DiagnosticsFixtureEncoding::JsonWithoutContentType)
            .expect("decode sumeragi status without content type");
    assert_eq!(decoded.lane_relay_envelopes, vec![relay_envelope]);
}

#[test]
fn get_cross_lane_transfer_proofs_returns_verified_envelopes_in_all_encodings() {
    for encoding in [
        DiagnosticsFixtureEncoding::Norito,
        DiagnosticsFixtureEncoding::Json,
    ] {
        let (status, relay_envelope) = sample_sumeragi_status_with_relay();
        let proofs = fetch_cross_lane_proof_fixture(&status, encoding)
            .expect("decode lane relays from canonical status payload");
        assert_eq!(proofs.len(), 1);
        assert_eq!(proofs[0].envelope(), &relay_envelope);
    }
}

#[test]
fn get_cross_lane_transfer_proofs_returns_empty_for_empty_envelopes() {
    let (mut status, _) = sample_sumeragi_status_with_relay();
    status.lane_relay_envelopes = Vec::new();
    let proofs = fetch_cross_lane_proof_fixture(&status, DiagnosticsFixtureEncoding::Norito)
        .expect("empty relay list should decode");
    assert!(proofs.is_empty(), "expected no cross-lane proofs");
}

fn assert_duplicate_cross_lane_relays_rejected(
    encoding: DiagnosticsFixtureEncoding,
    context: &str,
) {
    let (mut status, relay_envelope) = sample_sumeragi_status_with_relay();
    status.lane_relay_envelopes = vec![relay_envelope.clone(), relay_envelope];
    let err = fetch_cross_lane_proof_fixture(&status, encoding).expect_err(context);
    assert!(
        err.to_string().contains("duplicate relay envelope"),
        "expected duplicate detection error, got {err:?}"
    );
}

#[test]
fn get_cross_lane_transfer_proofs_rejects_duplicate_keys_in_all_encodings() {
    for (encoding, context) in [
        (
            DiagnosticsFixtureEncoding::Norito,
            "duplicates should be rejected",
        ),
        (
            DiagnosticsFixtureEncoding::Json,
            "duplicate json relay tuples should be rejected",
        ),
    ] {
        assert_duplicate_cross_lane_relays_rejected(encoding, context);
    }
}

#[derive(Clone, Copy, Debug)]
enum DistinctRelayDimension {
    Dataspace,
    Lane,
    Height,
}

fn assert_distinct_cross_lane_relays(dimension: DistinctRelayDimension) {
    let (mut status, first) = sample_sumeragi_status_with_relay();
    let second = match dimension {
        DistinctRelayDimension::Dataspace => make_lane_relay_for_status(
            first.lane_id,
            DataSpaceId::new(first.dataspace_id.as_u64() + 1),
            first.block_height,
            1_700_000_100_000,
        ),
        DistinctRelayDimension::Lane => make_lane_relay_for_status(
            LaneId::new(first.lane_id.as_u32() + 1),
            first.dataspace_id,
            first.block_height,
            1_700_000_105_000,
        ),
        DistinctRelayDimension::Height => make_lane_relay_for_status(
            first.lane_id,
            first.dataspace_id,
            first.block_height + 1,
            1_700_000_110_000,
        ),
    };
    status.lane_relay_envelopes = vec![first.clone(), second.clone()];
    let proofs = fetch_cross_lane_proof_fixture(&status, DiagnosticsFixtureEncoding::Norito)
        .expect("decode lane relays");
    assert_eq!(proofs.len(), 2);
    assert!(proofs.iter().any(|proof| proof.envelope() == &first));
    assert!(proofs.iter().any(|proof| proof.envelope() == &second));
}

#[test]
fn get_cross_lane_transfer_proofs_accepts_distinct_relay_dimensions() {
    for dimension in [
        DistinctRelayDimension::Dataspace,
        DistinctRelayDimension::Lane,
        DistinctRelayDimension::Height,
    ] {
        eprintln!("case: {dimension:?}");
        assert_distinct_cross_lane_relays(dimension);
    }
}

#[test]
fn get_cross_lane_transfer_proofs_preserves_envelope_order() {
    let (mut status, first) = sample_sumeragi_status_with_relay();
    let second = make_lane_relay_for_status(
        LaneId::new(first.lane_id.as_u32() + 2),
        DataSpaceId::new(first.dataspace_id.as_u64() + 3),
        first.block_height + 4,
        1_700_000_115_000,
    );
    status.lane_relay_envelopes = vec![second.clone(), first.clone()];
    let proofs = fetch_cross_lane_proof_fixture(&status, DiagnosticsFixtureEncoding::Norito)
        .expect("decode ordered lane relays");
    assert_eq!(proofs.len(), 2);
    assert_eq!(proofs[0].envelope(), &second, "first proof order mismatch");
    assert_eq!(proofs[1].envelope(), &first, "second proof order mismatch");
}

fn assert_invalid_cross_lane_relay_precedes_duplicate(
    encoding: DiagnosticsFixtureEncoding,
    tamper_byte: u8,
    context: &str,
) {
    let (mut status, relay_envelope) = sample_sumeragi_status_with_relay();
    let mut tampered_duplicate = relay_envelope.clone();
    tampered_duplicate.settlement_hash =
        HashOf::from_untyped_unchecked(Hash::prehashed([tamper_byte; Hash::LENGTH]));
    status.lane_relay_envelopes = vec![relay_envelope, tampered_duplicate];
    let err = fetch_cross_lane_proof_fixture(&status, encoding).expect_err(context);
    let message = err.to_string();
    assert!(
        message.contains("Invalid lane relay envelope in status payload"),
        "unexpected error message: {message}"
    );
    assert!(
        !message.contains("duplicate relay envelope"),
        "duplicate detection should not run before relay verification: {message}"
    );
}

#[test]
fn get_cross_lane_transfer_proofs_reports_invalid_relay_before_duplicates_in_all_encodings() {
    for (encoding, tamper_byte, context) in [
        (
            DiagnosticsFixtureEncoding::Norito,
            0xAB,
            "invalid relay must be rejected",
        ),
        (
            DiagnosticsFixtureEncoding::Json,
            0xAC,
            "invalid json relay must be rejected",
        ),
    ] {
        assert_invalid_cross_lane_relay_precedes_duplicate(encoding, tamper_byte, context);
    }
}

#[test]
fn sorafs_pin_filter_sets_query_params() {
    let filter = SorafsPinListFilter {
        limit: Some(25),
        offset: Some(5),
        status: Some("approved"),
    };
    assert_filter_query(
        "v1/sorafs/pin",
        "limit=25&offset=5&status=approved",
        |request| filter.apply(request),
    );
}

#[test]
fn sorafs_alias_filter_sets_query_params() {
    let filter = SorafsAliasListFilter {
        limit: Some(10),
        offset: Some(3),
        namespace: Some("docs"),
        manifest_digest: Some("deadbeef"),
    };
    assert_filter_query(
        "v1/sorafs/aliases",
        "limit=10&offset=3&namespace=docs&manifest_digest=deadbeef",
        |request| filter.apply(request),
    );
}

#[test]
fn sorafs_replication_filter_sets_query_params() {
    let filter = SorafsReplicationListFilter {
        limit: Some(50),
        offset: Some(2),
        status: Some("completed"),
        manifest_digest: Some("abc123"),
    };
    assert_filter_query(
        "v1/sorafs/replication",
        "limit=50&offset=2&status=completed&manifest_digest=abc123",
        |request| filter.apply(request),
    );
}

#[test]
fn sorafs_repair_filters_set_finalized_cursor_params() {
    let filter = SorafsRepairTasksFilter {
        finalized: SorafsRepairFinalizedAnchor {
            expected_finalized_height: Some(7),
            expected_finalized_block_hash_hex: Some("11"),
        },
        limit: Some(25),
        after_task_id_hex: Some("22"),
    };
    assert_filter_query(
        "v1/sorafs/audit/repair/tasks",
        "expected_finalized_height=7&expected_finalized_block_hash_hex=11&limit=25&after_task_id_hex=22",
        |request| filter.apply(request),
    );
}

#[test]
fn sorafs_repair_status_targets_finalized_status_endpoint() {
    run_json_http_route(
        |client| {
            client.get_sorafs_repair_status(&SorafsRepairFinalizedAnchor {
                expected_finalized_height: Some(9),
                expected_finalized_block_hash_hex: Some("bb"),
            })
        },
        "/v1/sorafs/audit/repair/status",
        Some("expected_finalized_height=9&expected_finalized_block_hash_hex=bb"),
        "repair status request",
        false,
    );
}

#[test]
fn sorafs_repair_task_targets_ticket_endpoint() {
    run_json_http_route(
        |client| client.get_sorafs_repair_task("REP-9", &SorafsRepairFinalizedAnchor::default()),
        "/v1/sorafs/audit/repair/tasks/REP-9",
        None,
        "repair task request",
        false,
    );
}

#[test]
fn sorafs_repair_task_rejects_route_shaping_ticket_ids() {
    let client = client_with_base_url(base_url());
    let finalized = SorafsRepairFinalizedAnchor::default();
    for ticket_id in [
        "REP-9/../../status",
        "REP-9?limit=500",
        "REP-9#fragment",
        "REP-9\nX-Injected: true",
        "rep-9",
    ] {
        let error = client
            .get_sorafs_repair_task(ticket_id, &finalized)
            .expect_err("noncanonical ticket ID must fail before request construction");
        assert!(
            error
                .to_string()
                .contains("invalid SoraFS repair ticket identifier"),
            "unexpected error for {ticket_id:?}: {error}"
        );
    }
}

#[test]
fn sorafs_hedging_billing_methods_send_exact_signed_requests() {
    let client = client_with_base_url(base_url());
    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let response = json_response(StatusCode::OK, "{}");
    let checkpoint = "11".repeat(32);
    let statement_id = "22".repeat(32);
    let after_statement_id = "33".repeat(32);
    let projection_cursor = "44".repeat(32);
    let request_nonce = "55".repeat(32);
    let proof = SorafsBillingAcknowledgementProof::try_from_hex(&request_nonce, vec![0xA5; 48])
        .expect("canonical acknowledgement proof");

    with_mock_http(respond_with(&store, response), || {
        client
            .get_sorafs_billing_status()
            .expect("billing status request");
        client
            .get_sorafs_billing_statements(SorafsBillingStatementListFilter {
                expected_checkpoint_fingerprint_hex: &checkpoint,
                after_statement_id_hex: Some(&after_statement_id),
                limit: 25,
            })
            .expect("billing statements request");
        client
            .get_sorafs_billing_statement(&statement_id, &checkpoint)
            .expect("billing statement request");
        client
            .post_sorafs_billing_statement_acknowledgement(&statement_id, &checkpoint, &proof)
            .expect("billing acknowledgement request");
        client
            .get_sorafs_billing_reconciliation()
            .expect("billing reconciliation request");
        client
            .get_sorafs_hedging_exposure(SorafsHedgingProjectionFilter {
                expected_checkpoint_fingerprint_hex: &checkpoint,
                after_hex: Some(&projection_cursor),
                limit: 50,
            })
            .expect("hedging exposure request");
        client
            .get_sorafs_hedging_intents(SorafsHedgingProjectionFilter {
                expected_checkpoint_fingerprint_hex: &checkpoint,
                after_hex: None,
                limit: 100,
            })
            .expect("hedging intents request");
    });

    let snapshots = store.lock().expect("snapshot store");
    let routes = [
        (
            HttpMethod::GET,
            "/v1/sorafs/billing/status".to_owned(),
            None,
            APPLICATION_JSON,
        ),
        (
            HttpMethod::GET,
            "/v1/sorafs/billing/statements".to_owned(),
            Some(format!(
                "expected_checkpoint_fingerprint={checkpoint}&after_statement_id={after_statement_id}&limit=25"
            )),
            APPLICATION_JSON,
        ),
        (
            HttpMethod::GET,
            format!("/v1/sorafs/billing/statements/{statement_id}"),
            Some(format!("expected_checkpoint_fingerprint={checkpoint}")),
            APPLICATION_NORITO,
        ),
        (
            HttpMethod::POST,
            format!("/v1/sorafs/billing/statements/{statement_id}/acknowledgements"),
            Some(format!("expected_checkpoint_fingerprint={checkpoint}")),
            APPLICATION_JSON,
        ),
        (
            HttpMethod::GET,
            "/v1/sorafs/billing/reconciliation".to_owned(),
            None,
            APPLICATION_JSON,
        ),
        (
            HttpMethod::GET,
            "/v1/sorafs/hedging/exposure".to_owned(),
            Some(format!(
                "expected_checkpoint_fingerprint={checkpoint}&after={projection_cursor}&limit=50"
            )),
            APPLICATION_JSON,
        ),
        (
            HttpMethod::GET,
            "/v1/sorafs/hedging/intents".to_owned(),
            Some(format!(
                "expected_checkpoint_fingerprint={checkpoint}&limit=100"
            )),
            APPLICATION_JSON,
        ),
    ];
    assert_eq!(snapshots.len(), routes.len());
    for (index, (snapshot, (method, path, query, accept))) in
        snapshots.iter().zip(routes.iter()).enumerate()
    {
        assert_canonical_account_signed_request(&client, snapshot);
        assert_route_with_query(snapshot, method.clone(), path, query.as_deref());
        assert_single_accept_header(snapshot, accept);
        assert_eq!(
            snapshot.max_response_bytes,
            if index == 2 {
                SORAFS_BILLING_STATEMENT_RESPONSE_MAX_BYTES_V1
            } else {
                SORAFS_HEDGING_BILLING_JSON_RESPONSE_MAX_BYTES_V1
            },
            "route {index} must retain its endpoint-specific response bound",
        );
    }
    let acknowledgement_headers: HashMap<_, _> = snapshots[3].headers.iter().cloned().collect();
    assert_eq!(
        acknowledgement_headers.get("content-type"),
        Some(&APPLICATION_NORITO.to_owned())
    );
    assert_eq!(
        snapshots[3].body,
        norito::to_bytes(&proof).expect("encode expected acknowledgement proof")
    );
}

#[test]
fn sorafs_hedging_billing_inputs_are_strict_and_bounded() {
    let client = client_with_base_url(base_url());
    let checkpoint = "11".repeat(32);
    let statement_id = "22".repeat(32);

    for invalid in [
        "AA".repeat(32),
        format!("0x{}", "11".repeat(32)),
        format!(" {}", "11".repeat(32)),
        "00".repeat(32),
        "11".repeat(31),
    ] {
        let list_error = client
            .get_sorafs_billing_statements(SorafsBillingStatementListFilter {
                expected_checkpoint_fingerprint_hex: &invalid,
                after_statement_id_hex: None,
                limit: 1,
            })
            .expect_err("noncanonical checkpoint must fail before sending");
        assert!(
            list_error.to_string().contains("checkpoint fingerprint"),
            "unexpected checkpoint error for {invalid:?}: {list_error}"
        );

        let statement_error = client
            .get_sorafs_billing_statement(&invalid, &checkpoint)
            .expect_err("noncanonical statement identifier must fail before sending");
        assert!(
            statement_error.to_string().contains("statement identifier"),
            "unexpected statement error for {invalid:?}: {statement_error}"
        );
    }

    for limit in [0, 101] {
        let error = client
            .get_sorafs_hedging_exposure(SorafsHedgingProjectionFilter {
                expected_checkpoint_fingerprint_hex: &checkpoint,
                after_hex: None,
                limit,
            })
            .expect_err("out-of-range page limit must fail before sending");
        assert_error_contains(&error, "page limit");
    }

    let uppercase_cursor = "AA".repeat(32);
    let cursor_error = client
        .get_sorafs_hedging_intents(SorafsHedgingProjectionFilter {
            expected_checkpoint_fingerprint_hex: &checkpoint,
            after_hex: Some(&uppercase_cursor),
            limit: 1,
        })
        .expect_err("uppercase cursor must fail before sending");
    assert_error_contains(&cursor_error, "projection cursor");

    let empty_proof = SorafsBillingAcknowledgementProof::try_from_hex(&checkpoint, Vec::new())
        .expect_err("empty acknowledgement proof must fail");
    assert!(empty_proof.to_string().contains("authentication proof"));
    let zero_nonce = SorafsBillingAcknowledgementProof::try_from_hex(&"00".repeat(32), vec![1])
        .expect_err("zero acknowledgement nonce must fail");
    assert!(zero_nonce.to_string().contains("request nonce"));

    let proof =
        SorafsBillingAcknowledgementProof::try_from_hex(&checkpoint, vec![1]).expect("valid proof");
    let uppercase_checkpoint = "AA".repeat(32);
    let acknowledgement_error = client
        .post_sorafs_billing_statement_acknowledgement(&statement_id, &uppercase_checkpoint, &proof)
        .expect_err("uppercase acknowledgement anchor must fail before sending");
    assert!(
        acknowledgement_error
            .to_string()
            .contains("checkpoint fingerprint")
    );
}

#[test]
fn sorafs_moderation_quarantine_filter_sets_query_params() {
    let filter = SorafsModerationQuarantineFilter { limit: Some(25) };
    assert_filter_query("v1/sorafs/moderation/quarantine", "limit=25", |request| {
        filter.apply(request)
    });
}

#[test]
fn sorafs_moderation_quarantine_list_targets_endpoint() {
    run_json_http_route(
        |client| {
            client.get_sorafs_moderation_quarantine(SorafsModerationQuarantineFilter {
                limit: Some(7),
            })
        },
        "/v1/sorafs/moderation/quarantine",
        Some("limit=7"),
        "moderation quarantine list request",
        false,
    );
}

#[test]
fn sorafs_moderation_model_registry_filter_sets_query_params() {
    let filter = SorafsModerationModelRegistryFilter { limit: Some(25) };
    assert_filter_query(
        "v1/sorafs/moderation/model-registry",
        "limit=25",
        |request| filter.apply(request),
    );
}

#[test]
fn sorafs_moderation_model_registry_list_targets_endpoint() {
    run_json_http_route(
        |client| {
            client.get_sorafs_moderation_model_registry(SorafsModerationModelRegistryFilter {
                limit: Some(11),
            })
        },
        "/v1/sorafs/moderation/model-registry",
        Some("limit=11"),
        "moderation model registry list request",
        false,
    );
}

#[test]
fn sorafs_moderation_model_registry_repro_manifest_sends_signed_request() {
    let manifest_bytes = b"canonical repro manifest bytes";
    let body = capture_canonical_signed_json_post(
        json_response(StatusCode::ACCEPTED, r#"{"schema":"repro"}"#),
        "/v1/sorafs/moderation/model-registry/repro-manifests",
        "moderation model registry repro request",
        &mut |client| client.post_sorafs_moderation_model_registry_repro_manifest(manifest_bytes),
    );
    let expected_manifest_b64 = base64::engine::general_purpose::STANDARD.encode(manifest_bytes);
    assert_json_str(&body, "manifest_b64", expected_manifest_b64.as_str());
}

#[test]
fn sorafs_moderation_model_registry_corpus_sends_signed_request() {
    let manifest_bytes = b"canonical corpus manifest bytes";
    let body = capture_canonical_signed_json_post(
        json_response(StatusCode::ACCEPTED, r#"{"schema":"corpus"}"#),
        "/v1/sorafs/moderation/model-registry/corpora",
        "moderation model registry corpus request",
        &mut |client| client.post_sorafs_moderation_model_registry_corpus(manifest_bytes),
    );
    let expected_manifest_b64 = base64::engine::general_purpose::STANDARD.encode(manifest_bytes);
    assert_json_str(&body, "manifest_b64", expected_manifest_b64.as_str());
}

#[test]
fn sorafs_moderation_model_registry_rejects_empty_manifest() {
    let client = client_with_base_url(base_url());
    let err = client
        .post_sorafs_moderation_model_registry_repro_manifest(&[])
        .expect_err("empty manifest must be rejected");
    assert_error_contains(&err, "manifest_bytes");
}

fn moderation_ballot_context_fixture() -> SoraFsModerationBallotContextV1 {
    SoraFsModerationBallotContextV1 {
        version: SORAFS_MODERATION_BALLOT_CONTEXT_VERSION_V1,
        case_id: "case-401".to_string(),
        evidence_bundle_digest: [0xA1; 32],
        appeal_finance_config_version: "appeal-fee-v1".to_string(),
        panel_roster_hash: [0xB2; 32],
        policy_reference: "moderation-policy-v1".to_string(),
        evidence_uri: Some("dag://evidence/case-401".to_string()),
    }
}

fn moderation_ballot_reveal_fixture() -> SoraFsModerationBallotRevealV1 {
    SoraFsModerationBallotRevealV1 {
        version: SORAFS_MODERATION_BALLOT_REVEAL_VERSION_V1,
        context: moderation_ballot_context_fixture(),
        round_id: "round-7".to_string(),
        juror_id: "juror-1@moderation".to_string(),
        choice: SoraFsModerationVoteChoice::Uphold,
        nonce: vec![0xC3; 32],
        revealed_at_unix_ms: 0,
    }
}

fn moderation_ballot_commit_fixture() -> SoraFsModerationBallotCommitV1 {
    let reveal = moderation_ballot_reveal_fixture();
    SoraFsModerationBallotCommitV1 {
        version: SORAFS_MODERATION_BALLOT_COMMIT_VERSION_V1,
        context: reveal.context.clone(),
        round_id: reveal.round_id.clone(),
        juror_id: reveal.juror_id.clone(),
        commitment_blake2b_256: reveal.compute_commitment(),
        committed_at_unix_ms: 0,
    }
}

#[test]
fn sorafs_moderation_ballots_filter_sets_query_params() {
    let filter = SorafsModerationBallotsFilter { limit: Some(25) };
    assert_filter_query("v1/sorafs/moderation/ballots", "limit=25", |request| {
        filter.apply(request)
    });
}

#[test]
fn sorafs_moderation_ballot_events_filter_sets_query_params() {
    let filter = SorafsModerationBallotEventsFilter {
        since: Some(40),
        limit: Some(25),
    };
    assert_filter_query(
        "v1/sorafs/moderation/ballots/events",
        "since=40&limit=25",
        |request| filter.apply(request),
    );
}

#[test]
fn sorafs_moderation_ballots_list_targets_endpoint() {
    run_json_http_route(
        |client| {
            client.get_sorafs_moderation_ballots(SorafsModerationBallotsFilter { limit: Some(13) })
        },
        "/v1/sorafs/moderation/ballots",
        Some("limit=13"),
        "moderation ballots list request",
        false,
    );
}

#[test]
fn sorafs_moderation_ballot_get_targets_endpoint() {
    run_json_http_route(
        |client| {
            client.get_sorafs_moderation_ballot(
                "case/401",
                "round 7",
                SorafsModerationBallotsFilter { limit: Some(5) },
            )
        },
        "/v1/sorafs/moderation/ballots/case%2F401/round%207",
        Some("limit=5"),
        "moderation ballot get request",
        false,
    );
}

#[test]
fn sorafs_moderation_ballot_no_show_plan_targets_endpoint() {
    run_json_http_route(
        |client| client.get_sorafs_moderation_ballot_no_show_plan("case/401", "round 7"),
        "/v1/sorafs/moderation/ballots/case%2F401/round%207/no-show-plan",
        None,
        "moderation ballot no-show plan request",
        false,
    );
}

#[test]
fn sorafs_moderation_ballot_no_show_plan_rejects_blank_round_id() {
    let client = client_with_base_url(base_url());
    let err = client
        .get_sorafs_moderation_ballot_no_show_plan("case-401", "   ")
        .expect_err("blank round id must be rejected");
    assert_error_contains(&err, "round_id");
}

#[test]
fn sorafs_moderation_ballot_events_targets_endpoint() {
    run_json_http_route(
        |client| {
            client.get_sorafs_moderation_ballot_events(SorafsModerationBallotEventsFilter {
                since: Some(10),
                limit: Some(2),
            })
        },
        "/v1/sorafs/moderation/ballots/events",
        Some("since=10&limit=2"),
        "moderation ballot events request",
        false,
    );
}

#[derive(Clone, Copy, Debug)]
enum SorafsTransactionRouteCase {
    Moderation,
    Repair,
    Reserve,
}

fn run_sorafs_transaction_routes(case: SorafsTransactionRouteCase) {
    use iroha_data_model::isi::sorafs::{
        RequestSorafsReserveMovement, SubmitSorafsModerationCommit, SubmitSorafsRepairTask,
    };

    let store: SnapshotStore = Arc::new(Mutex::new(Vec::new()));
    let capabilities_body = compatible_capabilities_body();
    let responder = {
        let store = Arc::clone(&store);
        move |snapshot: RequestSnapshot| {
            let is_capabilities = snapshot.url.path() == "/v1/node/capabilities";
            store.lock().expect("snapshot lock").push(snapshot);
            Ok(if is_capabilities {
                json_response(StatusCode::OK, &capabilities_body)
            } else {
                empty_response(StatusCode::ACCEPTED)
            })
        }
    };
    let (transaction, paths, forbid_app_auth, decode_context) =
        with_mock_http(responder, || match case {
            SorafsTransactionRouteCase::Moderation => {
                let routes = [
                    (
                        SorafsModerationCommandRoute::SubmitAppeal,
                        "/v1/sorafs/moderation/ballots",
                    ),
                    (
                        SorafsModerationCommandRoute::RegisterEligibility,
                        "/v1/sorafs/moderation/ballots/eligibility",
                    ),
                    (
                        SorafsModerationCommandRoute::FinalizeSortition,
                        "/v1/sorafs/moderation/ballots/sortition",
                    ),
                    (
                        SorafsModerationCommandRoute::AcceptAssignment,
                        "/v1/sorafs/moderation/ballots/assignments/accept",
                    ),
                    (
                        SorafsModerationCommandRoute::ActivateCase,
                        "/v1/sorafs/moderation/ballots/activate",
                    ),
                    (
                        SorafsModerationCommandRoute::SubmitCommit,
                        "/v1/sorafs/moderation/ballots/commits",
                    ),
                    (
                        SorafsModerationCommandRoute::RaiseChallenge,
                        "/v1/sorafs/moderation/ballots/challenges",
                    ),
                    (
                        SorafsModerationCommandRoute::ResolveChallenge,
                        "/v1/sorafs/moderation/ballots/challenges/resolve",
                    ),
                    (
                        SorafsModerationCommandRoute::SubmitReveal,
                        "/v1/sorafs/moderation/ballots/reveals",
                    ),
                    (
                        SorafsModerationCommandRoute::FinalizeCase,
                        "/v1/sorafs/moderation/ballots/tally",
                    ),
                ];
                let mut client = client_with_base_url(base_url());
                client.add_transaction_nonce = true;
                client.transaction_ttl = Some(Duration::from_secs(1));
                let commit_payload =
                    to_bytes(&moderation_ballot_commit_fixture()).expect("encode canonical commit");
                let transaction = client
                    .try_build_sorafs_moderation_transaction(SubmitSorafsModerationCommit::new(
                        commit_payload.clone(),
                    ))
                    .expect("build exact moderation transaction");
                transaction
                    .verify_signature()
                    .expect("moderation transaction signature");
                assert_eq!(
                    transaction.time_to_live(),
                    Some(SORAFS_MODERATION_TRANSACTION_TTL)
                );
                assert!(transaction.nonce().is_none());
                assert!(transaction.metadata().is_empty());
                let Executable::Instructions(instructions) = transaction.instructions() else {
                    panic!("moderation transaction must contain instructions");
                };
                assert_eq!(instructions.len(), 1);
                assert_eq!(
                    instructions[0]
                        .as_any()
                        .downcast_ref::<SubmitSorafsModerationCommit>()
                        .expect("exact commit instruction")
                        .commit_payload(),
                    &commit_payload
                );
                for (route, _) in routes {
                    client
                        .post_sorafs_moderation_transaction(route, &transaction)
                        .expect("moderation transaction route submission");
                }
                (
                    transaction,
                    routes
                        .iter()
                        .map(|(_, path)| (*path).to_owned())
                        .collect::<Vec<_>>(),
                    true,
                    "moderation request body is a versioned SignedTransaction",
                )
            }
            SorafsTransactionRouteCase::Repair => {
                let routes = [
                    (
                        SorafsRepairCommandRoute::Report,
                        "/v1/sorafs/audit/repair/report",
                    ),
                    (
                        SorafsRepairCommandRoute::Slash,
                        "/v1/sorafs/audit/repair/slash",
                    ),
                    (
                        SorafsRepairCommandRoute::Claim,
                        "/v1/sorafs/audit/repair/claim",
                    ),
                    (
                        SorafsRepairCommandRoute::Heartbeat,
                        "/v1/sorafs/audit/repair/heartbeat",
                    ),
                    (
                        SorafsRepairCommandRoute::Complete,
                        "/v1/sorafs/audit/repair/complete",
                    ),
                    (
                        SorafsRepairCommandRoute::Fail,
                        "/v1/sorafs/audit/repair/fail",
                    ),
                    (
                        SorafsRepairCommandRoute::Appeal,
                        "/v1/sorafs/audit/repair/appeal",
                    ),
                ];
                let client = client_with_base_url(base_url());
                let transaction = client.build_transaction(
                    [SubmitSorafsRepairTask::new([0x51; 32], vec![0x01])],
                    FeePaymentIntent::authority(Vec::new(), None),
                    Metadata::default(),
                );
                for (route, _) in routes {
                    client
                        .post_sorafs_repair_transaction(route, &transaction)
                        .expect("repair transaction route submission");
                }
                (
                    transaction,
                    routes
                        .iter()
                        .map(|(_, path)| (*path).to_owned())
                        .collect::<Vec<_>>(),
                    false,
                    "repair request body is a versioned SignedTransaction",
                )
            }
            SorafsTransactionRouteCase::Reserve => {
                let movement_id = [0x62; 32];
                let appeal_id = [0x63; 32];
                let routes = [
                    (
                        SorafsReserveCommandRoute::TopUp,
                        "/v1/sorafs/reserve/top-up".to_owned(),
                    ),
                    (
                        SorafsReserveCommandRoute::Withdrawal,
                        "/v1/sorafs/reserve/withdraw".to_owned(),
                    ),
                    (
                        SorafsReserveCommandRoute::MovementDecision(movement_id),
                        format!(
                            "/v1/sorafs/reserve/movements/{}/decision",
                            hex::encode(movement_id)
                        ),
                    ),
                    (
                        SorafsReserveCommandRoute::CreditDraw,
                        "/v1/sorafs/reserve/credit/draw".to_owned(),
                    ),
                    (
                        SorafsReserveCommandRoute::CreditRepay,
                        "/v1/sorafs/reserve/credit/repay".to_owned(),
                    ),
                    (
                        SorafsReserveCommandRoute::Appeal,
                        "/v1/sorafs/reserve/appeals".to_owned(),
                    ),
                    (
                        SorafsReserveCommandRoute::AppealDecision(appeal_id),
                        format!(
                            "/v1/sorafs/reserve/appeals/{}/decision",
                            hex::encode(appeal_id)
                        ),
                    ),
                ];
                let client = client_with_base_url(base_url());
                let transaction = client.build_transaction(
                    [RequestSorafsReserveMovement::new(
                        movement_id,
                        iroha_data_model::sorafs::capacity::ProviderId::new([0x64; 32]),
                        iroha_data_model::sorafs::reserve::ReserveMovementKindV1::TopUp,
                        "1".parse().expect("reserve quantity"),
                        1,
                        [0x65; 32],
                    )],
                    FeePaymentIntent::authority(Vec::new(), None),
                    Metadata::default(),
                );
                for (route, _) in &routes {
                    client
                        .post_sorafs_reserve_transaction(*route, &transaction)
                        .expect("reserve transaction route submission");
                }
                (
                    transaction,
                    routes.into_iter().map(|(_, path)| path).collect::<Vec<_>>(),
                    false,
                    "reserve request body is a versioned SignedTransaction",
                )
            }
        });

    let snapshots = store.lock().expect("snapshot store");
    assert_eq!(snapshots.len(), paths.len() + 1);
    let route_kind = match case {
        SorafsTransactionRouteCase::Moderation => "moderation",
        SorafsTransactionRouteCase::Repair => "repair",
        SorafsTransactionRouteCase::Reserve => "reserve",
    };
    for path in paths {
        let snapshot = snapshots
            .iter()
            .find(|snapshot| snapshot.url.path() == path)
            .unwrap_or_else(|| panic!("missing {route_kind} route request {path}"));
        assert_eq!(snapshot.method, HttpMethod::POST);
        assert_eq!(
            snapshot
                .headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
                .map(|(_, value)| value.as_str()),
            Some(APPLICATION_NORITO)
        );
        if forbid_app_auth {
            assert!(
                !snapshot
                    .headers
                    .iter()
                    .any(|(name, _)| name.eq_ignore_ascii_case(HEADER_SIGNATURE)),
                "native transaction routes must not add competing app-auth signatures"
            );
        }
        let decoded =
            SignedTransaction::decode_all_versioned(&snapshot.body).expect(decode_context);
        assert_eq!(decoded.hash(), transaction.hash());
    }
}

#[test]
fn sorafs_signed_transaction_routes_use_exact_versioned_norito() {
    for case in [
        SorafsTransactionRouteCase::Moderation,
        SorafsTransactionRouteCase::Repair,
        SorafsTransactionRouteCase::Reserve,
    ] {
        eprintln!("case: {case:?}");
        run_sorafs_transaction_routes(case);
    }
}

#[test]
fn sorafs_transparency_readback_filter_sets_query_params() {
    let filter = SorafsTransparencyReadbackFilter { limit: Some(25) };
    assert_filter_query("v1/sorafs/transparency/cycles", "limit=25", |request| {
        filter.apply(request)
    });
}

#[test]
fn sorafs_transparency_cycles_list_targets_endpoint() {
    run_json_http_route(
        |client| {
            client.get_sorafs_transparency_cycles(SorafsTransparencyReadbackFilter {
                limit: Some(13),
            })
        },
        "/v1/sorafs/transparency/cycles",
        Some("limit=13"),
        "transparency cycles list request",
        false,
    );
}

#[test]
fn sorafs_transparency_cycle_get_normalizes_hex_id() {
    run_json_http_route(
        |client| {
            client.get_sorafs_transparency_cycle(
                &format!("0x{}", "AB".repeat(16)),
                SorafsTransparencyReadbackFilter { limit: Some(5) },
            )
        },
        "/v1/sorafs/transparency/cycles/abababababababababababababababab",
        Some("limit=5"),
        "transparency cycle get request",
        false,
    );
}

#[test]
fn sorafs_transparency_cycle_entry_get_normalizes_hex_ids() {
    run_json_http_route(
        |client| {
            client.get_sorafs_transparency_cycle_entry(
                &format!("0x{}", "AA".repeat(16)),
                &"BB".repeat(16),
            )
        },
        "/v1/sorafs/transparency/cycles/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/entries/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        None,
        "transparency cycle entry get request",
        false,
    );
}

#[test]
fn sorafs_transparency_explorer_targets_endpoint() {
    run_json_http_route(
        |client| {
            client.get_sorafs_transparency_explorer(SorafsTransparencyReadbackFilter {
                limit: Some(9),
            })
        },
        "/v1/sorafs/transparency/explorer",
        Some("limit=9"),
        "transparency explorer request",
        false,
    );
}

#[test]
fn sorafs_transparency_token_issuances_targets_endpoint() {
    run_json_http_route(
        |client| {
            client.get_sorafs_transparency_token_issuances(SorafsTransparencyReadbackFilter {
                limit: Some(7),
            })
        },
        "/v1/sorafs/transparency/tokens",
        Some("limit=7"),
        "transparency token issuance request",
        false,
    );
}

#[test]
fn sorafs_transparency_source_entry_sends_signed_json_request() {
    let payload = norito::json::to_vec(&norito::json!({
        "event_id": "legal-hold-1",
        "occurred_at_unix": 1_800_000_500_u64,
        "subject": "case-401",
        "payload_digest_hex": ("a1".repeat(32)),
    }))
    .expect("encode source entry payload");
    let body = capture_canonical_signed_json_post(
        json_response(StatusCode::ACCEPTED, r#"{"schema":"source"}"#),
        "/v1/sorafs/transparency/source-entries/legal%20hold",
        "transparency source entry request",
        &mut |client| client.post_sorafs_transparency_source_entry_json("legal hold", &payload),
    );
    assert_json_str(&body, "event_id", "legal-hold-1");
    assert_json_str(
        &body,
        "payload_digest_hex",
        "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1",
    );
}

#[test]
fn sorafs_transparency_source_entry_rejects_empty_json_payload() {
    let client = client_with_base_url(base_url());
    let err = client
        .post_sorafs_transparency_source_entry_json("legal-hold-notice", &[])
        .expect_err("empty payload must be rejected");
    assert_error_contains(&err, "payload");
}

#[test]
fn sorafs_transparency_token_issuance_sends_signed_json_request() {
    let payload = norito::json::to_vec(&norito::json!({
        "token_b64": "proof-token-frame",
        "signer_key_hex": ("a1".repeat(32)),
        "evidence_digest_hex": ("b2".repeat(32)),
        "policy_digest_hex": ("c3".repeat(32)),
        "metadata": [
            { "key": "producer", "value": "gateway-a" }
        ]
    }))
    .expect("encode proof-token issuance payload");
    let body = capture_canonical_signed_json_post(
        json_response(
            StatusCode::ACCEPTED,
            r#"{"schema":"sorafs.transparency.proof_token_issuance.ingest.v1"}"#,
        ),
        "/v1/sorafs/transparency/tokens/issuances",
        "proof-token issuance request",
        &mut |client| client.post_sorafs_transparency_token_issuance_json(&payload),
    );
    assert_json_str(&body, "token_b64", "proof-token-frame");
    assert_json_str(
        &body,
        "signer_key_hex",
        "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1",
    );
}

#[test]
fn sorafs_transparency_token_issuance_rejects_empty_json_payload() {
    let client = client_with_base_url(base_url());
    let err = client
        .post_sorafs_transparency_token_issuance_json(&[])
        .expect_err("empty payload must be rejected");
    assert_error_contains(&err, "payload");
}

#[test]
fn sorafs_transparency_privacy_aggregate_source_event_sends_signed_json_request() {
    let payload = norito::json::to_vec(&norito::json!({
        "event_id": "privacy-event-1",
        "occurred_at_unix": 1_800_000_500_u64,
        "population_label": "moderation.global",
        "subject_digest_hex": ("b2".repeat(32)),
        "metrics": [
            { "key": "quarantined", "value": 3_u64, "unit": "count" }
        ],
        "policy_digest_hex": ("a1".repeat(32)),
    }))
    .expect("encode privacy aggregate source-event payload");
    let body = capture_canonical_signed_json_post(
        json_response(StatusCode::ACCEPTED, r#"{"schema":"source-event"}"#),
        "/v1/sorafs/transparency/privacy-aggregates/source-events",
        "privacy aggregate source-event request",
        &mut |client| client.post_sorafs_transparency_privacy_aggregate_source_event_json(&payload),
    );
    assert_json_str(&body, "event_id", "privacy-event-1");
    assert_json_str(&body, "population_label", "moderation.global");
}

#[test]
fn sorafs_transparency_privacy_aggregate_publish_due_sends_signed_json_request() {
    let payload = norito::json::to_vec(&norito::json!({
        "now_unix": 1_800_000_800_u64,
        "previous_block_hash_hex": ("d4".repeat(32)),
    }))
    .expect("encode privacy aggregate publish-due payload");
    let body = capture_canonical_signed_json_post(
        json_response(StatusCode::OK, r#"{"schema":"publish-due"}"#),
        "/v1/sorafs/transparency/privacy-aggregates/publish-due",
        "privacy aggregate publish-due request",
        &mut |client| client.post_sorafs_transparency_privacy_aggregate_publish_due_json(&payload),
    );
    assert!(body.get("cycle_prf_output_hex").is_none());
    assert_json_str(
        &body,
        "previous_block_hash_hex",
        "d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4",
    );
}

#[test]
fn sorafs_transparency_privacy_aggregate_json_rejects_empty_payload() {
    let client = client_with_base_url(base_url());
    let err = client
        .post_sorafs_transparency_privacy_aggregate_source_event_json(&[])
        .expect_err("empty source-event payload must be rejected");
    assert_error_contains(&err, "privacy aggregate source event");
    let err = client
        .post_sorafs_transparency_privacy_aggregate_publish_due_json(&[])
        .expect_err("empty publish-due payload must be rejected");
    assert_error_contains(&err, "privacy aggregate publish-due");
}

#[test]
fn sorafs_moderation_screening_filter_sets_query_params() {
    let filter = SorafsModerationScreeningResultsFilter { limit: Some(25) };
    assert_filter_query(
        "v1/sorafs/moderation/screening-results",
        "limit=25",
        |request| filter.apply(request),
    );
}

#[test]
fn sorafs_moderation_screening_list_targets_endpoint() {
    run_json_http_route(
        |client| {
            client.get_sorafs_moderation_screening_results(SorafsModerationScreeningResultsFilter {
                limit: Some(9),
            })
        },
        "/v1/sorafs/moderation/screening-results",
        Some("limit=9"),
        "moderation screening list request",
        false,
    );
}

#[test]
fn sorafs_moderation_screening_submit_sends_signed_request() {
    let idempotency_key = "AA".repeat(32);
    let idempotency_key_lower = idempotency_key.to_ascii_lowercase();
    let authority_b64 =
        base64::engine::general_purpose::STANDARD.encode(b"canonical signed-result fixture");
    let request = SorafsModerationScreeningResultRequest {
        idempotency_key_hex: &idempotency_key,
        evidence_kind: "signed_result",
        authority_b64: &authority_b64,
        committee_member_results_b64: &[],
    };
    let body = capture_canonical_signed_json_post(
        json_response(StatusCode::ACCEPTED, r#"{"schema":"screening"}"#),
        "/v1/sorafs/moderation/screening-results",
        "moderation screening submit request",
        &mut |client| client.post_sorafs_moderation_screening_result(&request),
    );
    assert_json_str(&body, "idempotency_key_hex", idempotency_key_lower.as_str());
    assert_json_str(&body, "evidence_kind", "signed_result");
    assert_json_str(&body, "authority_b64", authority_b64.as_str());
    assert_eq!(
        body.get("committee_member_results_b64")
            .and_then(JsonValue::as_array)
            .map(Vec::len),
        Some(0)
    );
}

#[test]
fn sorafs_moderation_screening_submit_rejects_missing_runtime_authority() {
    let client = client_with_base_url(base_url());
    let idempotency_key = "11".repeat(32);
    let request = SorafsModerationScreeningResultRequest {
        idempotency_key_hex: &idempotency_key,
        evidence_kind: "signed_result",
        authority_b64: "",
        committee_member_results_b64: &[],
    };
    let err = client
        .post_sorafs_moderation_screening_result(&request)
        .expect_err("missing signed authority must be rejected");
    assert_error_contains(&err, "authority_b64");
}

#[test]
fn sorafs_moderation_quarantine_review_sends_signed_request() {
    let quarantine_id = "AB".repeat(16);
    let request = SorafsModerationQuarantineReviewRequest {
        reviewed_by: " operator@moderation ",
        reviewed_at_unix: Some(1_800_000_210),
        notes: Some(" verified evidence "),
    };
    let body = capture_canonical_signed_json_post(
        json_response(StatusCode::ACCEPTED, r#"{"schema":"review"}"#),
        &format!(
            "/v1/sorafs/moderation/quarantine/{}/review",
            quarantine_id.to_ascii_lowercase()
        ),
        "moderation quarantine review request",
        &mut |client| client.post_sorafs_moderation_quarantine_review(&quarantine_id, &request),
    );
    assert_json_str(&body, "reviewed_by", "operator@moderation");
    assert_json_u64(&body, "reviewed_at_unix", 1_800_000_210);
    assert_json_str(&body, "notes", "verified evidence");
}

#[test]
fn sorafs_moderation_quarantine_release_sends_signed_request() {
    let quarantine_id = "CD".repeat(16);
    let request = SorafsModerationQuarantineReleaseRequest {
        release_authority: "release-authority@moderation",
        released_at_unix: Some(1_800_000_220),
        notes: None,
    };
    let body = capture_canonical_signed_json_post(
        json_response(StatusCode::ACCEPTED, r#"{"schema":"release"}"#),
        &format!(
            "/v1/sorafs/moderation/quarantine/{}/release",
            quarantine_id.to_ascii_lowercase()
        ),
        "moderation quarantine release request",
        &mut |client| client.post_sorafs_moderation_quarantine_release(&quarantine_id, &request),
    );
    assert_json_str(&body, "release_authority", "release-authority@moderation");
    assert_json_u64(&body, "released_at_unix", 1_800_000_220);
    assert!(body.get("notes").is_some_and(JsonValue::is_null));
}

#[test]
fn sorafs_moderation_quarantine_appeal_handoff_sends_signed_json_request() {
    let quarantine_id = "9A".repeat(16);
    let payload = norito::json::to_vec(&norito::json!({
        "class": "content",
        "backlog": 3_u64,
        "evidence_size_mb": 9_u64,
        "payer_account": "payer",
        "destination_account": "treasury",
        "asset_definition_id": "xor#wonderland"
    }))
    .expect("encode appeal handoff payload");
    let body = capture_canonical_signed_json_post(
        json_response(StatusCode::OK, r#"{"schema":"appeal_handoff"}"#),
        &format!(
            "/v1/sorafs/moderation/quarantine/{}/appeal-handoff",
            quarantine_id.to_ascii_lowercase()
        ),
        "moderation quarantine appeal handoff request",
        &mut |client| {
            client.post_sorafs_moderation_quarantine_appeal_handoff_json(&quarantine_id, &payload)
        },
    );
    assert_json_str(&body, "class", "content");
}

#[test]
fn sorafs_moderation_quarantine_operator_panel_sends_signed_get_request() {
    run_json_http_route(
        |client| {
            client.get_sorafs_moderation_quarantine_operator_panel(
                &"B8".repeat(16),
                SorafsModerationQuarantineFilter { limit: Some(3) },
            )
        },
        "/v1/sorafs/moderation/quarantine/b8b8b8b8b8b8b8b8b8b8b8b8b8b8b8b8/operator-panel",
        Some("limit=3"),
        "moderation quarantine operator panel request",
        true,
    );
}

#[test]
fn sorafs_moderation_quarantine_object_store_sends_signed_request() {
    let quarantine_id = "EF".repeat(16);
    let request = SorafsModerationQuarantineObjectStoreRequest {
        payload: b"quarantine payload fixture",
        captured_at_unix: Some(1_800_000_310),
        content_type: Some(" application/octet-stream "),
        notes: Some(" sealed locally "),
    };
    let body = capture_canonical_signed_json_post(
        json_response(StatusCode::ACCEPTED, r#"{"schema":"object"}"#),
        &format!(
            "/v1/sorafs/moderation/quarantine/{}/object",
            quarantine_id.to_ascii_lowercase()
        ),
        "moderation quarantine object store request",
        &mut |client| client.post_sorafs_moderation_quarantine_object(&quarantine_id, &request),
    );
    let expected_payload_b64 = base64::engine::general_purpose::STANDARD.encode(request.payload);
    assert_json_str(&body, "payload_b64", expected_payload_b64.as_str());
    assert_json_u64(&body, "captured_at_unix", 1_800_000_310);
    assert_json_str(&body, "content_type", "application/octet-stream");
    assert_json_str(&body, "notes", "sealed locally");
}

#[test]
fn sorafs_moderation_quarantine_object_read_sends_signed_request() {
    run_json_http_route(
        |client| client.get_sorafs_moderation_quarantine_object(&"12".repeat(16)),
        "/v1/sorafs/moderation/quarantine/12121212121212121212121212121212/object",
        None,
        "moderation quarantine object read request",
        true,
    );
}

#[test]
fn sorafs_moderation_quarantine_transition_rejects_bad_id() {
    let client = client_with_base_url(base_url());
    let request = SorafsModerationQuarantineReviewRequest {
        reviewed_by: "operator@moderation",
        reviewed_at_unix: Some(1),
        notes: None,
    };
    let err = client
        .post_sorafs_moderation_quarantine_review("deadbeef", &request)
        .expect_err("short quarantine id must be rejected");
    assert_error_contains(&err, "quarantine_id_hex");
}

#[test]
fn sorafs_reserve_filters_carry_finalized_exclusive_cursors() {
    let mut movement_url = join_torii_url(&base_url(), "v1/sorafs/reserve/movements");
    SorafsReserveMovementReadbackFilter {
        finalized: SorafsReserveFinalizedAnchor {
            expected_finalized_height: Some(7),
            expected_finalized_block_hash_hex: Some("11"),
        },
        limit: Some(25),
        after_movement_id_hex: Some("22"),
    }
    .apply_to_url(&mut movement_url);
    assert_eq!(
        movement_url.query(),
        Some(
            "expected_finalized_height=7&expected_finalized_block_hash_hex=11&limit=25&after_movement_id_hex=22"
        )
    );

    let mut event_url = join_torii_url(&base_url(), "v1/sorafs/reserve/events");
    SorafsReserveEventsReadbackFilter {
        finalized: SorafsReserveFinalizedAnchor::default(),
        limit: Some(50),
        after_sequence: Some(12),
        after_block_height: Some(7),
        after_block_hash_hex: Some("aa"),
        after_event_index: Some(3),
    }
    .apply_to_url(&mut event_url);
    assert_eq!(
        event_url.query(),
        Some(
            "limit=50&after_sequence=12&after_block_height=7&after_block_hash_hex=aa&after_event_index=3"
        )
    );
}

#[test]
fn sorafs_repair_event_filter_carries_complete_exclusive_cursor() {
    let client = Client::new(config_factory());
    let url = join_torii_url(&client.torii_url, "v1/sorafs/audit/repair/events");
    let filter = SorafsRepairEventsFilter {
        finalized: SorafsRepairFinalizedAnchor::default(),
        limit: Some(50),
        after_sequence: Some(12),
        after_block_height: Some(7),
        after_block_hash_hex: Some("aa"),
        after_event_index: Some(3),
    };
    let request = filter
        .apply(client.default_request(HttpMethod::GET, url))
        .build()
        .expect("build request");
    assert_eq!(
        request.uri().query(),
        Some(
            "limit=50&after_sequence=12&after_block_height=7&after_block_hash_hex=aa&after_event_index=3"
        )
    );
}

include!("../uaid_literal_tests.rs");

#[test]
fn sumeragi_qc_snapshot_roundtrip_to_json_preserves_fields() {
    let qc = SumeragiQcSnapshot {
        highest_qc: SumeragiQcEntry {
            height: 14,
            view: 6,
            subject_block_hash: None,
        },
        locked_qc: SumeragiQcEntry {
            height: 13,
            view: 5,
            subject_block_hash: None,
        },
    };

    let json = sumeragi_qc_json_payload(qc);
    let highest = json
        .get("highest_qc")
        .and_then(norito::json::Value::as_object)
        .expect("highest qc object");
    assert_eq!(
        highest.get("height").and_then(norito::json::Value::as_u64),
        Some(14)
    );
    assert_eq!(
        highest.get("view").and_then(norito::json::Value::as_u64),
        Some(6)
    );
    let locked = json
        .get("locked_qc")
        .and_then(norito::json::Value::as_object)
        .expect("locked qc object");
    assert_eq!(
        locked.get("height").and_then(norito::json::Value::as_u64),
        Some(13)
    );
    assert_eq!(
        locked.get("view").and_then(norito::json::Value::as_u64),
        Some(5)
    );
}

#[test]
fn build_da_proof_artifact_matches_cli_schema() {
    let (bundle, payload) = sample_da_manifest_bundle();
    let metadata = DaProofArtifactMetadata::new(
        "artifacts/sample_manifest.norito",
        "artifacts/sample_payload.car",
    );
    let artifact =
        Client::build_da_proof_artifact(&bundle, &payload, &DaProofConfig::default(), &metadata)
            .expect("artifact");
    let map = artifact.as_object().expect("artifact object");
    assert_json_str(
        &artifact,
        "manifest_path",
        "artifacts/sample_manifest.norito",
    );
    assert_json_str(&artifact, "payload_path", "artifacts/sample_payload.car");
    assert!(
        map.get("proofs")
            .and_then(JsonValue::as_array)
            .is_some_and(|array| !array.is_empty()),
        "proof array missing"
    );
}

#[test]
fn write_da_proof_artifact_persists_json() {
    let (bundle, payload) = sample_da_manifest_bundle();
    let metadata = DaProofArtifactMetadata::new("manifests/latest.norito", "payloads/latest.car");
    let temp_dir = tempdir().expect("temp dir");
    let output_path = temp_dir.path().join("proofs/proof.json");
    Client::write_da_proof_artifact(
        &bundle,
        &payload,
        &DaProofConfig::default(),
        &metadata,
        &output_path,
        true,
    )
    .expect("write artifact");
    let contents = std::fs::read_to_string(&output_path).expect("read proof artefact");
    assert!(contents.contains("manifests/latest.norito"));
    assert!(contents.ends_with('\n'));
}
