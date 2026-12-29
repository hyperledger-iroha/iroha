#[test]
fn moderation_operator_service_routes_operator_panel_with_query_limit() {
    let quarantine_id = [0xAB_u8; 16];
    let quarantine_id_hex = encode(quarantine_id);
    let service = fixture_moderation_operator_service(
        quarantine_id,
        Some(7),
        norito::json!({
            "schema": "sorafs.moderation.quarantine.operator_panel.v1",
            "status": "ready",
            "record": {
                "quarantine_id_hex": (quarantine_id_hex.clone()),
                "state": "reviewed"
            },
            "object_status": "stored",
            "next_actions": []
        }),
    );
    let response = handle_moderation_operator_raw_request(
        &service,
        format!(
            "GET /v1/sorafs/moderation/quarantine/{quarantine_id_hex}/operator-panel?limit=7 HTTP/1.1\r\nHost: local\r\n\r\n"
        ),
    );

    assert_eq!(response.status, StatusCode::OK);
    let value: Value = norito::json::from_slice(&response.body).expect("operator panel JSON");
    assert_eq!(
        value.get("schema").and_then(Value::as_str),
        Some("sorafs.moderation.quarantine.operator_panel.v1")
    );
    assert!(!String::from_utf8_lossy(&response.body).contains("payload_b64"));
}

#[test]
fn moderation_operator_service_builds_bridge_plan_without_payload() {
    let quarantine_id = [0xAC_u8; 16];
    let quarantine_id_hex = encode(quarantine_id);
    let service = fixture_moderation_operator_service(
        quarantine_id,
        Some(5),
        norito::json!({
            "schema": "sorafs.moderation.quarantine.operator_panel.v1",
            "status": "ready",
            "record": {
                "quarantine_id_hex": (quarantine_id_hex.clone()),
                "state": "reviewed"
            },
            "object_status": "stored",
            "case_count": 0_u64,
            "returned_case_count": 0_u64,
            "cases": [],
            "next_actions": [{
                "action": "review",
                "route": "/v1/sorafs/moderation/quarantine/review",
                "required": true
            }]
        }),
    );
    let response = handle_moderation_operator_raw_request(
        &service,
        format!(
            "GET /v1/sorafs/moderation/quarantine/{quarantine_id_hex}/bridge-plan HTTP/1.1\r\nHost: local\r\n\r\n"
        ),
    );

    assert_eq!(response.status, StatusCode::OK);
    let value: Value = norito::json::from_slice(&response.body).expect("bridge plan JSON");
    assert_eq!(
        value.get("schema").and_then(Value::as_str),
        Some("sorafs.moderation.quarantine.bridge_plan.v1")
    );
    assert_eq!(
        value.get("payload_bytes_included").and_then(Value::as_bool),
        Some(false)
    );
    let actions = value
        .get("actions")
        .and_then(Value::as_array)
        .expect("planned actions");
    assert_eq!(
        actions[0].get("automation_status").and_then(Value::as_str),
        Some("operator_review_required")
    );
}

#[test]
fn moderation_operator_service_builds_juror_plan_without_payload() {
    let quarantine_id = [0xA4_u8; 16];
    let quarantine_id_hex = encode(quarantine_id);
    let service = fixture_moderation_operator_service(
        quarantine_id,
        Some(2),
        norito::json!({
            "schema": "sorafs.moderation.quarantine.operator_panel.v1",
            "status": "ready",
            "record": {
                "quarantine_id_hex": (quarantine_id_hex.clone()),
                "state": "reviewed"
            },
            "object_status": "stored",
            "case_count": 1_u64,
            "returned_case_count": 1_u64,
            "truncated_cases": false,
            "cases": [(
                fixture_finalized_moderation_case(
                    &["juror-a@moderation", "juror-b@moderation"],
                    &["juror-a@moderation"],
                    &[],
                )
            )],
            "next_actions": []
        }),
    );
    let response = handle_moderation_operator_raw_request(
        &service,
        format!(
            "GET /v1/sorafs/moderation/quarantine/{quarantine_id_hex}/juror-plan HTTP/1.1\r\nHost: local\r\n\r\n"
        ),
    );

    assert_eq!(response.status, StatusCode::OK);
    let body = String::from_utf8(response.body.clone()).expect("juror plan body UTF-8");
    assert!(!body.contains("payload_b64"));
    let value: Value = norito::json::from_slice(&response.body).expect("juror plan JSON");
    assert_eq!(
        value.get("schema").and_then(Value::as_str),
        Some("sorafs.moderation.quarantine.juror_plan.v1")
    );
    assert_eq!(
        value.get("payload_bytes_included").and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        value.get("notification_count").and_then(Value::as_u64),
        Some(2)
    );
    assert_eq!(
        value.get("pending_commit_count").and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        value.get("pending_reveal_count").and_then(Value::as_u64),
        Some(1)
    );
    let ballots = value
        .get("ballots")
        .and_then(Value::as_array)
        .expect("planned ballots");
    let jurors = ballots[0]
        .get("jurors")
        .and_then(Value::as_array)
        .expect("planned jurors");
    assert_eq!(
        jurors[0].get("notification_status").and_then(Value::as_str),
        Some("reveal_required")
    );
    assert_eq!(
        jurors[0].get("signed_by").and_then(Value::as_str),
        Some("juror-a@moderation")
    );
    assert_eq!(
        jurors[1].get("notification_status").and_then(Value::as_str),
        Some("commit_required")
    );
    assert_eq!(
        jurors[1]
            .get("routes")
            .and_then(Value::as_object)
            .and_then(|routes| routes.get("commit"))
            .and_then(Value::as_str),
        Some("/v1/sorafs/moderation/ballots/commits")
    );
}

#[test]
fn moderation_operator_service_builds_juror_notifications_without_payload() {
    let quarantine_id = [0xA6_u8; 16];
    let quarantine_id_hex = encode(quarantine_id);
    let service = fixture_moderation_operator_service(
        quarantine_id,
        Some(3),
        norito::json!({
            "schema": "sorafs.moderation.quarantine.operator_panel.v1",
            "status": "ready",
            "record": {
                "quarantine_id_hex": (quarantine_id_hex.clone()),
                "state": "reviewed"
            },
            "object_status": "stored",
            "case_count": 1_u64,
            "returned_case_count": 1_u64,
            "truncated_cases": false,
            "cases": [(
                fixture_finalized_moderation_case(
                    &[
                        "juror-a@moderation",
                        "juror-b@moderation",
                        "juror-c@moderation",
                    ],
                    &["juror-a@moderation", "juror-c@moderation"],
                    &["juror-c@moderation"],
                )
            )],
            "next_actions": []
        }),
    );
    let response = handle_moderation_operator_raw_request(
        &service,
        format!(
            "GET /v1/sorafs/moderation/quarantine/{quarantine_id_hex}/juror-notifications HTTP/1.1\r\nHost: local\r\n\r\n"
        ),
    );

    assert_eq!(response.status, StatusCode::OK);
    let body = String::from_utf8(response.body.clone()).expect("notification body UTF-8");
    assert!(!body.contains("payload_b64"));
    let value: Value = norito::json::from_slice(&response.body).expect("juror notifications JSON");
    assert_eq!(
        value.get("schema").and_then(Value::as_str),
        Some("sorafs.moderation.quarantine.juror_notifications.v1")
    );
    assert_eq!(
        value.get("payload_bytes_included").and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        value
            .get("private_payloads_included")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        value.get("planned_juror_count").and_then(Value::as_u64),
        Some(3)
    );
    assert_eq!(
        value.get("notification_count").and_then(Value::as_u64),
        Some(2)
    );
    assert_eq!(
        value.get("skipped_complete_count").and_then(Value::as_u64),
        Some(1)
    );
    let notifications = value
        .get("notifications")
        .and_then(Value::as_array)
        .expect("notifications");
    assert_eq!(notifications.len(), 2);
    assert_eq!(
        notifications[0].get("action").and_then(Value::as_str),
        Some("submit_reveal")
    );
    assert_eq!(
        notifications[0].get("route").and_then(Value::as_str),
        Some("/v1/sorafs/moderation/ballots/reveals")
    );
    assert_eq!(
        notifications[1].get("action").and_then(Value::as_str),
        Some("submit_commit")
    );
    assert_eq!(
        notifications[1].get("route").and_then(Value::as_str),
        Some("/v1/sorafs/moderation/ballots/commits")
    );
    assert_eq!(
        notifications[1]
            .get("private_payload_included")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        notifications[1]
            .get("delivery_id")
            .and_then(Value::as_str)
            .map(str::len),
        Some(64)
    );
    assert!(
        notifications[1]
            .get("body")
            .and_then(Value::as_str)
            .expect("notification body")
            .contains("carries no payload bytes")
    );
}

#[test]
fn moderation_operator_service_builds_commit_reveal_status_without_payload() {
    let quarantine_id = [0xA8_u8; 16];
    let quarantine_id_hex = encode(quarantine_id);
    let service = fixture_moderation_operator_service(
        quarantine_id,
        Some(3),
        norito::json!({
            "schema": "sorafs.moderation.quarantine.operator_panel.v1",
            "status": "ready",
            "record": {
                "quarantine_id_hex": (quarantine_id_hex.clone()),
                "state": "reviewed"
            },
            "object_status": "stored",
            "case_count": 1_u64,
            "returned_case_count": 1_u64,
            "truncated_cases": false,
            "cases": [(
                fixture_finalized_moderation_case(
                    &[
                        "juror-a@moderation",
                        "juror-b@moderation",
                        "juror-c@moderation",
                    ],
                    &["juror-a@moderation", "juror-c@moderation"],
                    &["juror-a@moderation", "juror-c@moderation"],
                )
            )],
            "next_actions": []
        }),
    );
    let response = handle_moderation_operator_raw_request(
        &service,
        format!(
            "GET /v1/sorafs/moderation/quarantine/{quarantine_id_hex}/commit-reveal-status HTTP/1.1\r\nHost: local\r\n\r\n"
        ),
    );

    assert_eq!(response.status, StatusCode::OK);
    let body = String::from_utf8(response.body.clone()).expect("status body UTF-8");
    assert!(!body.contains("payload_b64"));
    let value: Value = norito::json::from_slice(&response.body).expect("commit/reveal status JSON");
    assert_eq!(
        value.get("schema").and_then(Value::as_str),
        Some("sorafs.moderation.quarantine.commit_reveal_status.v1")
    );
    assert_eq!(
        value.get("payload_bytes_included").and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        value
            .get("private_payloads_included")
            .and_then(Value::as_bool),
        Some(false)
    );
    assert_eq!(
        value.get("tally_ready_count").and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        value.get("pending_commit_count").and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        value.get("pending_reveal_count").and_then(Value::as_u64),
        Some(0)
    );
    let ballots = value
        .get("ballots")
        .and_then(Value::as_array)
        .expect("ballot statuses");
    assert_eq!(
        ballots[0].get("next_action").and_then(Value::as_str),
        Some("submit_tally")
    );
    assert_eq!(
        ballots[0].get("ready_to_tally").and_then(Value::as_bool),
        Some(true)
    );
    let missing_commit = ballots[0]
        .get("missing_commit_jurors")
        .and_then(Value::as_array)
        .expect("missing commit jurors");
    assert_eq!(missing_commit[0].as_str(), Some("juror-b@moderation"));
    assert_eq!(
        ballots[0]
            .get("tally_request")
            .and_then(Value::as_object)
            .and_then(|request| request.get("route"))
            .and_then(Value::as_str),
        Some("/v1/sorafs/moderation/ballots/tally")
    );
    assert_eq!(
        ballots[0]
            .get("tally_request")
            .and_then(Value::as_object)
            .and_then(|request| request.get("submission"))
            .and_then(Value::as_str),
        Some("caller-signed-native-transaction")
    );
    assert!(
        ballots[0]
            .get("tally_request")
            .and_then(Value::as_object)
            .is_some_and(|request| !request.contains_key("body"))
    );
}

#[test]
fn moderation_operator_service_rejects_juror_plan_payload_bytes() {
    let quarantine_id = [0xA5_u8; 16];
    let quarantine_id_hex = encode(quarantine_id);
    let service = fixture_moderation_operator_service(
        quarantine_id,
        None,
        norito::json!({
            "schema": "sorafs.moderation.quarantine.operator_panel.v1",
            "status": "ready",
            "record": {
                "quarantine_id_hex": (quarantine_id_hex.clone()),
                "state": "reviewed"
            },
            "object_status": "stored",
            "case_count": 1_u64,
            "returned_case_count": 1_u64,
            "cases": [(fixture_payload_bearing_finalized_moderation_case())],
            "next_actions": []
        }),
    );
    let response = handle_moderation_operator_raw_request(
        &service,
        format!(
            "GET /v1/sorafs/moderation/quarantine/{quarantine_id_hex}/juror-plan HTTP/1.1\r\nHost: local\r\n\r\n"
        ),
    );

    assert_eq!(response.status, StatusCode::BAD_GATEWAY);
    let body = String::from_utf8(response.body).expect("error JSON is UTF-8");
    assert!(body.contains("payload bytes"));
}

#[test]
fn moderation_operator_service_rejects_juror_notifications_payload_bytes() {
    let quarantine_id = [0xA7_u8; 16];
    let quarantine_id_hex = encode(quarantine_id);
    let service = fixture_moderation_operator_service(
        quarantine_id,
        None,
        norito::json!({
            "schema": "sorafs.moderation.quarantine.operator_panel.v1",
            "status": "ready",
            "record": {
                "quarantine_id_hex": (quarantine_id_hex.clone()),
                "state": "reviewed"
            },
            "object_status": "stored",
            "case_count": 1_u64,
            "returned_case_count": 1_u64,
            "cases": [(fixture_payload_bearing_finalized_moderation_case())],
            "next_actions": []
        }),
    );
    let response = handle_moderation_operator_raw_request(
        &service,
        format!(
            "GET /v1/sorafs/moderation/quarantine/{quarantine_id_hex}/juror-notifications HTTP/1.1\r\nHost: local\r\n\r\n"
        ),
    );

    assert_eq!(response.status, StatusCode::BAD_GATEWAY);
    let body = String::from_utf8(response.body).expect("error JSON is UTF-8");
    assert!(body.contains("payload bytes"));
}

#[test]
fn moderation_operator_service_rejects_commit_reveal_status_payload_bytes() {
    let quarantine_id = [0xA9_u8; 16];
    let quarantine_id_hex = encode(quarantine_id);
    let service = fixture_moderation_operator_service(
        quarantine_id,
        None,
        norito::json!({
            "schema": "sorafs.moderation.quarantine.operator_panel.v1",
            "status": "ready",
            "record": {
                "quarantine_id_hex": (quarantine_id_hex.clone()),
                "state": "reviewed"
            },
            "object_status": "stored",
            "case_count": 1_u64,
            "returned_case_count": 1_u64,
            "cases": [(fixture_payload_bearing_finalized_moderation_case())],
            "next_actions": []
        }),
    );
    let response = handle_moderation_operator_raw_request(
        &service,
        format!(
            "GET /v1/sorafs/moderation/quarantine/{quarantine_id_hex}/commit-reveal-status HTTP/1.1\r\nHost: local\r\n\r\n"
        ),
    );

    assert_eq!(response.status, StatusCode::BAD_GATEWAY);
    let body = String::from_utf8(response.body).expect("error JSON is UTF-8");
    assert!(body.contains("payload bytes"));
}

#[test]
fn moderation_operator_service_rejects_payload_b64_from_upstream() {
    let quarantine_id = [0xAD_u8; 16];
    let quarantine_id_hex = encode(quarantine_id);
    let service = fixture_moderation_operator_service(
        quarantine_id,
        None,
        norito::json!({
            "schema": "sorafs.moderation.quarantine.operator_panel.v1",
            "status": "ready",
            "record": {
                "quarantine_id_hex": (quarantine_id_hex.clone()),
                "state": "reviewed"
            },
            "object_status": "stored",
            "payload_b64": "c2hvdWxkLW5vdC1sZWFr",
            "next_actions": []
        }),
    );
    let response = handle_moderation_operator_raw_request(
        &service,
        format!(
            "GET /v1/sorafs/moderation/quarantine/{quarantine_id_hex}/operator-panel HTTP/1.1\r\nHost: local\r\n\r\n"
        ),
    );

    assert_eq!(response.status, StatusCode::BAD_GATEWAY);
    let body = String::from_utf8(response.body).expect("error JSON is UTF-8");
    assert!(body.contains("payload bytes"));
}

#[test]
fn moderation_operator_service_rejects_request_body() {
    let request = b"GET /healthz HTTP/1.1\r\nHost: local\r\nContent-Length: 2\r\n\r\n{}";
    let parsed = moderation_operator_parse_http_request(request, 1024).expect("parse request body");
    let args = ModerationQuarantineOperatorServeArgs {
        listen: "127.0.0.1:0".to_string(),
        limit: None,
        max_body_bytes: 1024,
    };
    let service = args
        .service(
            Arc::new(FixtureModerationOperatorPanelSource {
                expected_quarantine_id_hex: encode([0_u8; 16]),
                expected_limit: None,
                status: StatusCode::OK,
                body: Vec::new(),
            }),
            "http://torii.test/".to_string(),
            "operator@moderation".to_string(),
        )
        .expect("operator service");

    let response = service.handle_request(&parsed);

    assert_eq!(response.status, StatusCode::BAD_REQUEST);
}

#[test]
fn moderation_operator_parse_rejects_post_without_content_length() {
    let quarantine_id_hex = encode([0x42_u8; 16]);
    let request = format!(
        "POST /v1/sorafs/moderation/quarantine/{quarantine_id_hex}/review HTTP/1.1\r\nHost: local\r\n\r\n{{}}"
    );

    let error = moderation_operator_parse_http_request(request.as_bytes(), 1024)
        .expect_err("POST bodies must declare Content-Length");

    assert_eq!(error.status, StatusCode::BAD_REQUEST);
    assert!(error.message.contains("requires Content-Length"));
}

#[test]
fn moderation_operator_parse_rejects_body_without_content_length() {
    let request = b"GET /healthz HTTP/1.1\r\nHost: local\r\n\r\n{}";

    let error = moderation_operator_parse_http_request(request, 1024)
        .expect_err("undeclared body bytes must be rejected");

    assert_eq!(error.status, StatusCode::BAD_REQUEST);
    assert!(error.message.contains("requires Content-Length"));
}

#[test]
fn moderation_operator_parse_rejects_trailing_bytes_after_declared_body() {
    let request =
        b"GET /healthz HTTP/1.1\r\nHost: local\r\nContent-Length: 0\r\n\r\nGET / HTTP/1.1\r\n\r\n";

    let error = moderation_operator_parse_http_request(request, 1024)
        .expect_err("trailing bytes after declared body must be rejected");

    assert_eq!(error.status, StatusCode::BAD_REQUEST);
    assert!(error.message.contains("trailing bytes"));
}

#[test]
fn moderation_operator_read_rejects_trailing_bytes_after_declared_body() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind test listener");
    let addr = listener.local_addr().expect("listener address");
    let client = thread::spawn(move || {
        let mut stream = TcpStream::connect(addr).expect("connect test client");
        stream
            .write_all(
                b"GET /healthz HTTP/1.1\r\nHost: local\r\nContent-Length: 0\r\n\r\nGET / HTTP/1.1\r\n\r\n",
            )
            .expect("write trailing request bytes");
    });
    let (mut stream, _) = listener.accept().expect("accept test client");

    let error = moderation_operator_read_http_request(&mut stream, 1024)
        .expect_err("socket reader must reject trailing request bytes");

    assert_eq!(error.status, StatusCode::BAD_REQUEST);
    assert!(error.message.contains("trailing bytes"));
    client.join().expect("client thread finished");
}

#[test]
fn moderation_operator_service_serves_browser_ui() {
    let quarantine_id = [0xA1_u8; 16];
    let service = fixture_moderation_operator_service(quarantine_id, None, norito::json!({}));

    let response = handle_moderation_operator_raw_request(
        &service,
        "GET / HTTP/1.1\r\nHost: local\r\n\r\n".to_string(),
    );

    assert_eq!(response.status, StatusCode::OK);
    assert_eq!(
        response.content_type,
        ModerationOperatorService::HTML_CONTENT_TYPE
    );
    let body = String::from_utf8(response.body.clone()).expect("UI body UTF-8");
    assert!(body.contains("SoraFS Moderation Operator"));
    assert!(body.contains("juror-plan"));
    assert!(body.contains("juror-notifications"));
    assert!(body.contains("commit-reveal-status"));
    assert!(!body.contains(&["ballot", "tally"].join("-")));
    assert!(body.contains(MODERATION_OPERATOR_CSRF_HEADER));
    assert!(body.contains(&service.csrf_token));
    let http = String::from_utf8(response.to_http_bytes()).expect("HTTP response UTF-8");
    assert!(http.contains("Content-Type: text/html; charset=utf-8"));
    assert!(http.contains("X-Content-Type-Options: nosniff"));
}

#[test]
fn moderation_operator_service_status_lists_browser_ui_route() {
    let quarantine_id = [0xA2_u8; 16];
    let service = fixture_moderation_operator_service(quarantine_id, None, norito::json!({}));

    let response = handle_moderation_operator_raw_request(
        &service,
        "GET /v1/sorafs/moderation/operator-panel/status HTTP/1.1\r\nHost: local\r\n\r\n"
            .to_string(),
    );

    assert_eq!(response.status, StatusCode::OK);
    let value: Value = norito::json::from_slice(&response.body).expect("status JSON");
    let routes = value
        .get("routes")
        .and_then(Value::as_array)
        .expect("status routes");
    assert_eq!(
        value.get("csrf_header").and_then(Value::as_str),
        Some(MODERATION_OPERATOR_CSRF_HEADER)
    );
    assert_eq!(
        value.get("csrf_token").and_then(Value::as_str),
        Some(service.csrf_token.as_str())
    );
    assert!(
        routes
            .iter()
            .any(|route| { route.as_str() == Some("/v1/sorafs/moderation/operator-panel/ui") })
    );
    assert!(routes.iter().any(|route| {
        route.as_str() == Some("/v1/sorafs/moderation/quarantine/{quarantine_id_hex}/juror-plan")
    }));
    assert!(routes.iter().any(|route| {
        route.as_str()
            == Some("/v1/sorafs/moderation/quarantine/{quarantine_id_hex}/juror-notifications")
    }));
    assert!(routes.iter().any(|route| {
        route.as_str()
            == Some("/v1/sorafs/moderation/quarantine/{quarantine_id_hex}/commit-reveal-status")
    }));
}

#[test]
fn moderation_operator_service_rejects_browser_ui_request_body() {
    let quarantine_id = [0xA3_u8; 16];
    let service = fixture_moderation_operator_service(quarantine_id, None, norito::json!({}));

    let response = handle_moderation_operator_raw_request(
        &service,
        "GET /v1/sorafs/moderation/operator-panel/ui HTTP/1.1\r\nHost: local\r\nContent-Length: 2\r\n\r\n{}"
            .to_string(),
    );

    assert_eq!(response.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        response.content_type,
        ModerationOperatorService::JSON_CONTENT_TYPE
    );
}

#[test]
fn moderation_operator_service_rejects_mutation_without_csrf_token() {
    let quarantine_id = [0xA9_u8; 16];
    let quarantine_id_hex = encode(quarantine_id);
    let service = fixture_moderation_operator_mutation_service(
        quarantine_id,
        "review",
        StatusCode::ACCEPTED,
        norito::json!({ "status": "must_not_be_called" }),
    );
    let body = r#"{"notes":"missing token"}"#;
    let response = handle_moderation_operator_raw_request_without_csrf(
        &service,
        format!(
            "POST /v1/sorafs/moderation/quarantine/{quarantine_id_hex}/review HTTP/1.1\r\nHost: local\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    );

    assert_eq!(response.status, StatusCode::FORBIDDEN);
    let body = String::from_utf8(response.body).expect("error body UTF-8");
    assert!(body.contains(MODERATION_OPERATOR_CSRF_HEADER));
}

#[test]
fn moderation_operator_service_rejects_mutation_with_wrong_csrf_token() {
    let quarantine_id = [0xAA_u8; 16];
    let quarantine_id_hex = encode(quarantine_id);
    let service = fixture_moderation_operator_mutation_service(
        quarantine_id,
        "review",
        StatusCode::ACCEPTED,
        norito::json!({ "status": "must_not_be_called" }),
    );
    let body = r#"{"notes":"wrong token"}"#;
    let response = handle_moderation_operator_raw_request_without_csrf(
        &service,
        format!(
            "POST /v1/sorafs/moderation/quarantine/{quarantine_id_hex}/review HTTP/1.1\r\nHost: local\r\n{MODERATION_OPERATOR_CSRF_HEADER}: wrong\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    );

    assert_eq!(response.status, StatusCode::FORBIDDEN);
    let body = String::from_utf8(response.body).expect("error body UTF-8");
    assert!(body.contains("CSRF"));
}

#[test]
fn moderation_operator_service_forwards_review_with_default_actor() {
    let quarantine_id = [0xAE_u8; 16];
    let quarantine_id_hex = encode(quarantine_id);
    let service = fixture_moderation_operator_mutation_service(
        quarantine_id,
        "review",
        StatusCode::ACCEPTED,
        norito::json!({
            "schema": "sorafs.moderation.quarantine.review.v1",
            "status": "reviewed"
        }),
    );
    let body = r#"{"reviewed_at_unix":1800000310,"notes":"reviewed through service"}"#;
    let response = handle_moderation_operator_raw_request(
        &service,
        format!(
            "POST /v1/sorafs/moderation/quarantine/{quarantine_id_hex}/review HTTP/1.1\r\nHost: local\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    );

    assert_eq!(response.status, StatusCode::ACCEPTED);
    let value: Value = norito::json::from_slice(&response.body).expect("review response JSON");
    assert_eq!(
        value.get("status").and_then(Value::as_str),
        Some("reviewed")
    );
}

#[test]
fn moderation_operator_service_forwards_release_with_explicit_authority() {
    let quarantine_id = [0xAF_u8; 16];
    let quarantine_id_hex = encode(quarantine_id);
    let service = fixture_moderation_operator_mutation_service(
        quarantine_id,
        "release",
        StatusCode::ACCEPTED,
        norito::json!({
            "schema": "sorafs.moderation.quarantine.release.v1",
            "status": "released"
        }),
    );
    let body = r#"{"release_authority":"release@moderation","released_at_unix":1800000320,"notes":"released through service"}"#;
    let response = handle_moderation_operator_raw_request(
        &service,
        format!(
            "POST /v1/sorafs/moderation/quarantine/{quarantine_id_hex}/release HTTP/1.1\r\nHost: local\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    );

    assert_eq!(response.status, StatusCode::ACCEPTED);
    let value: Value = norito::json::from_slice(&response.body).expect("release response JSON");
    assert_eq!(
        value.get("status").and_then(Value::as_str),
        Some("released")
    );
}

#[test]
fn moderation_operator_service_forwards_appeal_handoff_payload() {
    let quarantine_id = [0xB0_u8; 16];
    let quarantine_id_hex = encode(quarantine_id);
    let service = fixture_moderation_operator_mutation_service(
        quarantine_id,
        "appeal-handoff",
        StatusCode::OK,
        norito::json!({
            "schema": "sorafs.moderation.quarantine.appeal_handoff.v1",
            "status": "handoff_ready"
        }),
    );
    let body = r#"{"class":"content","backlog":3,"evidence_size_mb":8}"#;
    let response = handle_moderation_operator_raw_request(
        &service,
        format!(
            "POST /v1/sorafs/moderation/quarantine/{quarantine_id_hex}/appeal-handoff HTTP/1.1\r\nHost: local\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    );

    assert_eq!(response.status, StatusCode::OK);
    let value: Value = norito::json::from_slice(&response.body).expect("handoff response JSON");
    assert_eq!(
        value.get("status").and_then(Value::as_str),
        Some("handoff_ready")
    );
}

#[test]
fn moderation_operator_service_rejects_mutation_payload_bytes() {
    let quarantine_id = [0xB2_u8; 16];
    let quarantine_id_hex = encode(quarantine_id);
    let service = fixture_moderation_operator_mutation_service(
        quarantine_id,
        "appeal-handoff",
        StatusCode::OK,
        norito::json!({ "status": "must_not_be_called" }),
    );
    let body = r#"{"class":"content","payload_b64":"c2hvdWxkLW5vdC1sZWFr"}"#;
    let response = handle_moderation_operator_raw_request(
        &service,
        format!(
            "POST /v1/sorafs/moderation/quarantine/{quarantine_id_hex}/appeal-handoff HTTP/1.1\r\nHost: local\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    );

    assert_eq!(response.status, StatusCode::BAD_REQUEST);
    let body = String::from_utf8(response.body).expect("error body UTF-8");
    assert!(body.contains("payload bytes"));
}

#[test]
fn moderation_quarantine_review_rejects_blank_notes() {
    let args = ModerationQuarantineReviewArgs {
        quarantine_id: encode([0xEF_u8; 16]),
        reviewed_by: Some("operator@moderation".to_string()),
        reviewed_at: Some("@1800000210".to_string()),
        notes: Some("   ".to_string()),
    };
    let mut ctx = TestContext::new();

    let err = args
        .run_with(&mut ctx, |_client, _, _| {
            unreachable!("submit must not run")
        })
        .expect_err("blank notes must be rejected");
    assert!(err.to_string().contains("--notes"));
    assert!(ctx.printed.is_empty());
}

#[test]
fn repair_ticket_id_rejects_lowercase() {
    let result = parse_repair_ticket_id("rep-1", "--ticket-id");
    assert!(result.is_err(), "lowercase ticket id should fail");
}

fn single_repair_action(transaction: &SignedTransaction) -> &ApplySorafsRepairTaskAction {
    let iroha_data_model::transaction::Executable::Instructions(instructions) =
        transaction.instructions()
    else {
        panic!("repair transaction must contain native instructions");
    };
    assert_eq!(instructions.len(), 1);
    instructions[0]
        .as_any()
        .downcast_ref::<ApplySorafsRepairTaskAction>()
        .expect("repair transaction contains ApplySorafsRepairTaskAction")
}

#[test]
fn repair_list_uses_finalized_task_cursor() {
    let args = RepairListArgs {
        ticket_id: None,
        limit: Some(25),
        expected_finalized_height: Some(7),
        expected_finalized_block_hash: Some(format!("0x{}", "AB".repeat(32))),
        after_task_id: Some("CD".repeat(32)),
    };
    let mut ctx = TestContext::new();

    args.run_with(
        &mut ctx,
        |_client, filter| {
            assert_eq!(filter.limit, Some(25));
            assert_eq!(filter.finalized.expected_finalized_height, Some(7));
            assert_eq!(
                filter.finalized.expected_finalized_block_hash_hex,
                Some("ab".repeat(32).as_str())
            );
            assert_eq!(filter.after_task_id_hex, Some("cd".repeat(32).as_str()));
            json_response(
                StatusCode::OK,
                &norito::json!({
                    "tasks": [ { "ticket_id": "REP-1" } ]
                }),
            )
        },
        |_client, _, _| unreachable!("single-task lookup should not be called"),
    )
    .expect("run should succeed");

    ctx.assert_single_output_contains("\"tasks\"");
}

#[test]
fn repair_claim_builds_native_signed_transaction() {
    let args = RepairClaimArgs {
        ticket_id: "REP-501".to_string(),
        expected_revision: 2,
        lease_duration_ms: 60_000,
        idempotency_key: Some("claim-501".to_string()),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, transaction| {
        let apply = single_repair_action(transaction);
        assert_eq!(apply.ticket_id, "REP-501");
        assert_eq!(apply.expected_revision, 2);
        let SorafsRepairTaskActionV1::Claim(action) = &apply.action else {
            panic!("expected claim action");
        };
        assert_eq!(action.lease_duration_ms, 60_000);
        assert_eq!(action.idempotency_key, "claim-501");
        Ok(transaction.hash())
    })
    .expect("run should succeed");

    ctx.assert_single_output_contains("transaction_hash_hex");
}

#[test]
fn repair_renew_builds_native_signed_transaction() {
    let args = RepairRenewArgs {
        ticket_id: "REP-502".to_string(),
        expected_revision: 3,
        lease_generation: 2,
        lease_duration_ms: 90_000,
        idempotency_key: Some("renew-502".to_string()),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, transaction| {
        let apply = single_repair_action(transaction);
        assert_eq!(apply.ticket_id, "REP-502");
        assert_eq!(apply.expected_revision, 3);
        let SorafsRepairTaskActionV1::Renew(action) = &apply.action else {
            panic!("expected renew action");
        };
        assert_eq!(action.lease_generation, 2);
        assert_eq!(action.lease_duration_ms, 90_000);
        assert_eq!(action.idempotency_key, "renew-502");
        Ok(transaction.hash())
    })
    .expect("run should succeed");

    assert_eq!(ctx.printed.len(), 1);
}

#[test]
fn repair_complete_builds_native_signed_transaction() {
    let evidence_digest = [0x33_u8; 32];
    let args = RepairCompleteArgs {
        ticket_id: "REP-503".to_string(),
        expected_revision: 4,
        lease_generation: 2,
        evidence_digest: encode(evidence_digest),
        idempotency_key: Some("complete-503".to_string()),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, transaction| {
        let apply = single_repair_action(transaction);
        assert_eq!(apply.ticket_id, "REP-503");
        assert_eq!(apply.expected_revision, 4);
        let SorafsRepairTaskActionV1::Complete(action) = &apply.action else {
            panic!("expected complete action");
        };
        assert_eq!(action.lease_generation, 2);
        assert_eq!(action.evidence_digest, evidence_digest);
        assert_eq!(action.idempotency_key, "complete-503");
        Ok(transaction.hash())
    })
    .expect("run should succeed");

    assert_eq!(ctx.printed.len(), 1);
}

#[test]
fn repair_fail_builds_native_signed_transaction() {
    let failure_digest = [0x55_u8; 32];
    let args = RepairFailArgs {
        ticket_id: "REP-504".to_string(),
        expected_revision: 5,
        lease_generation: 3,
        failure_digest: encode(failure_digest),
        idempotency_key: Some("fail-504".to_string()),
    };
    let mut ctx = TestContext::new();

    args.run_with(&mut ctx, |_client, transaction| {
        let apply = single_repair_action(transaction);
        assert_eq!(apply.ticket_id, "REP-504");
        assert_eq!(apply.expected_revision, 5);
        let SorafsRepairTaskActionV1::Fail(action) = &apply.action else {
            panic!("expected fail action");
        };
        assert_eq!(action.lease_generation, 3);
        assert_eq!(action.failure_digest, failure_digest);
        assert_eq!(action.idempotency_key, "fail-504");
        Ok(transaction.hash())
    })
    .expect("run should succeed");

    assert_eq!(ctx.printed.len(), 1);
}

#[test]
fn repair_escalate_builds_native_atomic_slash_transaction() {
    let manifest_digest = [0x77_u8; 32];
    let provider_id = [0x88_u8; 32];
    let args = RepairEscalateArgs {
        ticket_id: "REP-505".to_string(),
        expected_revision: 6,
        lease_generation: 4,
        manifest_digest: encode(manifest_digest),
        provider_id: encode(provider_id),
        penalty: "0.0000009".to_owned(),
        rationale: "sla_missed".to_string(),
        auditor: None,
        submitted_at: Some("@1700000504".to_string()),
        idempotency_key: Some("escalate-505".to_string()),
    };
    let mut ctx = TestContext::new();
    let expected_auditor = ctx.config().account.to_string();

    args.run_with(&mut ctx, |_client, transaction| {
        let apply = single_repair_action(transaction);
        assert_eq!(apply.ticket_id, "REP-505");
        assert_eq!(apply.expected_revision, 6);
        let SorafsRepairTaskActionV1::Escalate(action) = &apply.action else {
            panic!("expected escalate action");
        };
        assert_eq!(action.lease_generation, 4);
        assert_eq!(action.idempotency_key, "escalate-505");
        let proposal: RepairSlashProposalV1 =
            norito::decode_from_bytes(&action.slash_proposal_payload)
                .expect("decode canonical slash proposal");
        assert_eq!(proposal.ticket_id.0, "REP-505");
        assert_eq!(proposal.provider_id, provider_id);
        assert_eq!(proposal.manifest_digest, manifest_digest);
        assert_eq!(proposal.auditor_account, expected_auditor);
        assert_eq!(
            proposal.proposed_penalty,
            "0.0000009".parse::<XorQuantity>().expect("valid quantity")
        );
        assert_eq!(proposal.submitted_at_unix, 1_700_000_504);
        assert!(proposal.approval.is_none());
        Ok(transaction.hash())
    })
    .expect("run should succeed");

    assert_eq!(ctx.printed.len(), 1);
}

#[test]
fn repair_action_rejects_zero_compare_and_set_revision() {
    let args = RepairClaimArgs {
        ticket_id: "REP-506".to_string(),
        expected_revision: 0,
        lease_duration_ms: 60_000,
        idempotency_key: Some("claim-506".to_string()),
    };
    let mut ctx = TestContext::new();
    let error = args
        .run_with(&mut ctx, |_client, _| {
            unreachable!("zero revision must fail before submission")
        })
        .expect_err("zero compare-and-set revision must fail");
    assert!(error.to_string().contains("--expected-revision"));
    assert!(ctx.printed.is_empty());
}

#[test]
fn gc_inspect_reports_expiry_state() {
    let dir = TempDir::new().expect("temp dir");
    write_gc_manifest(
        dir.path(),
        "alpha",
        1_000,
        ManifestStorageClass::Hot,
        100,
        10,
    );
    write_gc_manifest(
        dir.path(),
        "beta",
        2_000,
        ManifestStorageClass::Warm,
        200,
        20,
    );
    write_gc_manifest(dir.path(), "gamma", 0, ManifestStorageClass::Cold, 300, 30);

    let report = build_gc_report("inspect", Some(dir.path()), Some("@1500"), Some(100), false)
        .expect("report");

    assert_eq!(report.mode, "inspect");
    assert_eq!(report.total_manifests, 3);
    assert_eq!(report.total_payload_bytes, 600);
    assert_eq!(report.total_car_bytes, 60);
    assert_eq!(report.expired_count, 1);
    assert_eq!(report.expired_payload_bytes, 100);
    assert_eq!(report.expired_car_bytes, 10);
    assert_eq!(report.entries.len(), 3);
    assert_eq!(report.now_unix, 1_500);
    assert_eq!(report.grace_secs, 100);

    let first = &report.entries[0];
    assert_eq!(first.manifest_id, "alpha");
    assert_eq!(first.storage_class, "hot");
    assert_eq!(first.expires_at_unix, Some(1_100));
    assert!(first.expired);
    assert_eq!(first.payload_bytes, 100);
    assert_eq!(first.car_bytes, 10);
    assert_eq!(first.manifest_digest_hex.len(), 64);

    let last = &report.entries[2];
    assert_eq!(last.manifest_id, "gamma");
    assert_eq!(last.storage_class, "cold");
    assert_eq!(last.expires_at_unix, None);
    assert!(!last.expired);
}

#[test]
fn gc_dry_run_filters_expired() {
    let dir = TempDir::new().expect("temp dir");
    write_gc_manifest(
        dir.path(),
        "alpha",
        1_000,
        ManifestStorageClass::Hot,
        100,
        10,
    );
    write_gc_manifest(
        dir.path(),
        "beta",
        2_000,
        ManifestStorageClass::Warm,
        200,
        20,
    );

    let report = build_gc_report("dry_run", Some(dir.path()), Some("@1500"), Some(100), true)
        .expect("report");

    assert_eq!(report.mode, "dry_run");
    assert_eq!(report.total_manifests, 2);
    assert_eq!(report.expired_count, 1);
    assert_eq!(report.entries.len(), 1);
    assert_eq!(report.entries[0].manifest_id, "alpha");
    assert!(report.entries[0].expired);
}

#[test]
fn gc_inspect_command_prints_json_report() {
    let dir = TempDir::new().expect("temp dir");
    write_gc_manifest(dir.path(), "alpha", 0, ManifestStorageClass::Hot, 50, 5);
    let args = GcInspectArgs {
        data_dir: Some(dir.path().to_path_buf()),
        now: Some("@1500".to_string()),
        grace_secs: Some(100),
    };
    let mut ctx = TestContext::new();

    GcCommand::Inspect(args).run(&mut ctx).expect("inspect run");

    let output = ctx.outputs().last().expect("output");
    let json: Value = norito::json::from_str(output).expect("json");
    assert_eq!(json["mode"], Value::from("inspect"));
    assert_eq!(json["total_manifests"], Value::from(1u64));
    assert_eq!(json["entries"].as_array().map(Vec::len), Some(1));
}

#[test]
fn gc_dry_run_command_filters_json_entries() {
    let dir = TempDir::new().expect("temp dir");
    write_gc_manifest(
        dir.path(),
        "alpha",
        1_000,
        ManifestStorageClass::Warm,
        10,
        1,
    );
    write_gc_manifest(dir.path(), "beta", 2_000, ManifestStorageClass::Cold, 20, 2);
    let args = GcDryRunArgs {
        data_dir: Some(dir.path().to_path_buf()),
        now: Some("@1500".to_string()),
        grace_secs: Some(100),
    };
    let mut ctx = TestContext::new();

    GcCommand::DryRun(args).run(&mut ctx).expect("dry run");

    let output = ctx.outputs().last().expect("output");
    let json: Value = norito::json::from_str(output).expect("json");
    assert_eq!(json["mode"], Value::from("dry_run"));
    assert_eq!(json["total_manifests"], Value::from(2u64));
    assert_eq!(json["entries"].as_array().map(Vec::len), Some(1));
}

#[test]
fn gc_manifest_entries_require_manifest_dir() {
    let dir = TempDir::new().expect("temp dir");
    let err = load_gc_manifest_entries(dir.path()).expect_err("missing manifests");
    assert!(
        err.to_string().contains("SoraFS manifests directory"),
        "unexpected error: {err}"
    );
}

#[test]
fn gc_retention_deadline_respects_zero_epoch() {
    assert_eq!(retention_deadline(0, 5), None);
    assert_eq!(retention_deadline(10, 5), Some(15));
}

#[test]
fn gc_storage_class_labels_match_expected_values() {
    assert_eq!(
        manifest_storage_class_label(ManifestStorageClass::Hot),
        "hot"
    );
    assert_eq!(
        manifest_storage_class_label(ManifestStorageClass::Warm),
        "warm"
    );
    assert_eq!(
        manifest_storage_class_label(ManifestStorageClass::Cold),
        "cold"
    );
}

#[test]
fn storage_token_issue_passes_arguments_and_prints_nonce() {
    use std::cell::RefCell;

    let args = StorageTokenIssueArgs {
        manifest_id: "aa".repeat(32),
        provider_id: "bb".repeat(32),
        client_id: "gateway-alpha".into(),
        nonce: None,
        ttl_secs: Some(600),
        max_streams: Some(5),
        rate_limit_bytes: Some(256_000),
        requests_per_minute: Some(90),
    };
    let mut ctx = TestContext::new();
    let captured = RefCell::new(None);

    args.run_with(
        &mut ctx,
        |_, manifest, provider, client_id, nonce, overrides| {
            *captured.borrow_mut() = Some((
                manifest.to_owned(),
                provider.to_owned(),
                client_id.to_owned(),
                nonce.to_owned(),
                *overrides,
            ));
            let body = norito::json::to_vec(&norito::json!({ "token": { "body": {} } }))?;
            Ok(Response::builder()
                .status(StatusCode::OK)
                .header("Content-Type", "application/json")
                .body(body)
                .unwrap())
        },
    )
    .expect("token issue succeeds");

    let (manifest, provider, client_id, nonce, overrides) =
        captured.borrow().clone().expect("captured arguments");
    assert_eq!(manifest, "aa".repeat(32));
    assert_eq!(provider, "bb".repeat(32));
    assert_eq!(client_id, "gateway-alpha");
    assert_eq!(overrides.ttl_secs, Some(600));
    assert_eq!(overrides.max_streams, Some(5));
    assert_eq!(overrides.rate_limit_bytes, Some(256_000));
    assert_eq!(overrides.requests_per_minute, Some(90));
    assert_eq!(ctx.printed.len(), 2);
    assert!(
        ctx.printed[0].starts_with("nonce: "),
        "expected nonce println, got {}",
        ctx.printed[0]
    );
    assert_eq!(
        ctx.printed[1], "{\"token\":{\"body\":{}}}",
        "expected JSON payload output"
    );
    assert_eq!(
        nonce.len(),
        24,
        "nonce should be 12 random bytes hex encoded"
    );
}

#[test]
fn direct_mode_plan_generates_summary() {
    let manifest = ManifestBuilder::new()
        .root_cid(vec![0x01, 0x02, 0x03])
        .dag_codec(DagCodecId(0x71))
        .chunking_profile(ChunkingProfileV1 {
            profile_id: ProfileId(7),
            namespace: "sorafs".into(),
            name: "sf1".into(),
            semver: "1.0.0".into(),
            min_size: 4096,
            target_size: 262_144,
            max_size: 524_288,
            break_mask: 0,
            multihash_code: BLAKE3_256_MULTIHASH_CODE,
            aliases: vec!["sf1".into()],
        })
        .chunk_digest_sha3_256([0xCD; 32])
        .por_root([0xCE; 32])
        .content_length(1_048_576)
        .car_digest([0xAB; 32])
        .car_size(1_111_111)
        .pin_policy(PinPolicy {
            min_replicas: 3,
            storage_class: ManifestStorageClass::Hot,
            retention_epoch: 0,
        })
        .add_metadata("manifest.requires_envelope", "true")
        .add_metadata("capability.direct_car", "true")
        .build()
        .expect("build manifest");
    let bytes = to_bytes(&manifest).expect("encode manifest");
    let mut temp_manifest = NamedTempFile::new().expect("temp manifest");
    temp_manifest
        .write_all(&bytes)
        .expect("write manifest bytes");

    let provider = [0xAA; 32];
    let args = GatewayDirectModePlanArgs {
        manifest: temp_manifest.path().to_path_buf(),
        admission_envelope: None,
        provider_id: Some(hex::encode(provider)),
        chain_id: Some("nexus".to_owned()),
        scheme: "https".to_owned(),
    };

    let mut ctx = TestContext::new();
    args.run(&mut ctx).expect("plan command runs");
    assert_eq!(ctx.outputs().len(), 1);
    let plan: DirectModePlanOutput = norito::json::from_str(&ctx.outputs()[0]).expect("parse plan");
    assert_eq!(plan.provider_id_hex, hex::encode(provider));
    assert_eq!(plan.chain_id, "nexus");
    assert!(
        plan.direct_car.canonical_url.contains("/direct/v1/car/"),
        "direct car locator should reference the manifest digest"
    );
    assert!(plan.capabilities.direct_car_supported);
}

#[test]
fn toolkit_pack_emits_manifest_and_report() {
    let temp = TempDir::new().expect("temp dir");
    let payload_path = temp.path().join("payload.bin");
    fs::write(&payload_path, b"payload-bytes").expect("write payload");
    let manifest_path = temp.path().join("manifest.to");
    let car_path = temp.path().join("payload.car");
    let json_path = temp.path().join("report.json");

    let args = ToolkitPackArgs {
        input: payload_path,
        manifest_out: Some(manifest_path.clone()),
        car_out: Some(car_path.clone()),
        json_out: Some(json_path.clone()),
        hybrid_envelope_out: None,
        hybrid_envelope_json_out: None,
        hybrid_recipient_x25519: None,
        hybrid_recipient_kyber: None,
    };
    let mut ctx = TestContext::new();
    args.run(&mut ctx).expect("pack");

    let manifest_bytes = fs::read(&manifest_path).expect("read manifest");
    let manifest: ManifestV1 = decode_from_bytes(&manifest_bytes).expect("decode manifest");
    assert_eq!(manifest.content_length, 13);
    let car_bytes = fs::read(&car_path).expect("read CAR archive");
    assert_eq!(manifest.car_size, car_bytes.len() as u64);
    let archive_digest = *blake3::hash(&car_bytes).as_bytes();
    let archive_digest_hex = hex::encode(archive_digest);
    assert_eq!(
        manifest.car_digest, archive_digest,
        "manifest must bind every byte of the canonical CARv2 archive"
    );

    let report_bytes = fs::read(&json_path).expect("read report");
    let report: Value = norito::json::from_slice(&report_bytes).expect("decode report");
    assert_eq!(
        report.get("car_archive_digest_hex").and_then(Value::as_str),
        Some(archive_digest_hex.as_str())
    );
    assert_eq!(
        report
            .get("manifest")
            .and_then(|manifest| manifest.get("car_digest_hex"))
            .and_then(Value::as_str),
        Some(archive_digest_hex.as_str())
    );
    assert_ne!(
        report.get("car_payload_digest_hex").and_then(Value::as_str),
        Some(archive_digest_hex.as_str()),
        "CARv1 payload-section digest must remain diagnostic-only"
    );
    let digest_hex = hex::encode(manifest.digest().expect("manifest digest").as_bytes());
    assert_eq!(
        report.get("manifest_digest_hex").and_then(Value::as_str),
        Some(digest_hex.as_str())
    );
    let por_root_hex = hex::encode(manifest.por_root);
    assert_eq!(
        report.get("por_root_hex").and_then(Value::as_str),
        Some(por_root_hex.as_str())
    );
    assert_eq!(
        report
            .get("manifest")
            .and_then(|manifest| manifest.get("por_root_hex"))
            .and_then(Value::as_str),
        Some(por_root_hex.as_str())
    );
}

#[test]
fn hybrid_manifest_aad_appends_filename() {
    let digest = blake3::hash(b"manifest");
    let chunk_digest = [0x11; 32];
    let aad = build_hybrid_manifest_aad(&digest, chunk_digest, Some("manifest.to"));
    let name_len_offset = HYBRID_MANIFEST_AAD_DOMAIN.len() + 32 + 32;
    let length_bytes: [u8; 4] = aad[name_len_offset..name_len_offset + 4]
        .try_into()
        .expect("length bytes");
    let length = u32::from_be_bytes(length_bytes);
    assert_eq!(length as usize, "manifest.to".len());
    assert_eq!(&aad[name_len_offset + 4..], b"manifest.to");
}

#[test]
fn chunk_digest_sha3_matches_manual_hash() {
    let payload = b"hello-world".to_vec();
    let plan =
        CarBuildPlan::single_file_with_profile(&payload, ChunkProfile::DEFAULT).expect("plan");
    let computed = compute_chunk_digest_sha3(&plan.chunks);

    let mut hasher = Sha3::v256();
    for chunk in &plan.chunks {
        hasher.update(&chunk.offset.to_le_bytes());
        hasher.update(&u64::from(chunk.length).to_le_bytes());
        hasher.update(&chunk.digest);
    }
    let mut expected = [0u8; 32];
    hasher.finalize(&mut expected);
    assert_eq!(computed, expected);
}

#[test]
fn ensure_metadata_entry_dedupes_case_insensitive() {
    let mut metadata = vec![("manifest.requires_envelope".to_string(), "true".to_string())];
    ensure_metadata_entry(&mut metadata, "Manifest.Requires_Envelope", "false");
    assert_eq!(metadata.len(), 1);
    ensure_metadata_entry(&mut metadata, "manifest.hybrid_suite", "suite");
    assert_eq!(metadata.len(), 2);
}

fn direct_mode_enable_capabilities() -> ManifestCapabilitySummary {
    ManifestCapabilitySummary {
        direct_car_supported: true,
        ..ManifestCapabilitySummary::default()
    }
}

fn direct_mode_enable_test_plan(capabilities: ManifestCapabilitySummary) -> DirectModePlanOutput {
    let chain_id = "nexus";
    let provider = [0x33; 32];
    let manifest_digest_hex = "fe".repeat(32);
    let host_input = HostMappingInput {
        chain_id,
        provider_id: &provider,
    };
    let hosts = host_input.to_summary();
    let direct_car = host_input
        .direct_car_locator("https", &manifest_digest_hex)
        .expect("direct CAR locator");
    DirectModePlanOutput::from_components(
        chain_id,
        provider,
        manifest_digest_hex,
        hosts,
        direct_car,
        capabilities,
    )
}

fn write_direct_mode_plan(plan: &DirectModePlanOutput) -> NamedTempFile {
    let mut plan_file = NamedTempFile::new().expect("temp plan");
    plan_file
        .write_all(&norito::json::to_vec(plan).expect("serialize plan"))
        .expect("write plan");
    plan_file
}

pub(super) fn assert_sorafs_config_snippet_is_schema_valid(snippet: &str) {
    let mut root: toml::Table =
        toml::from_str(snippet).expect("generated snippet must parse as TOML");
    let sorafs = root
        .remove("sorafs")
        .expect("generated snippet must use the top-level `sorafs` table");
    assert!(
        root.is_empty(),
        "generated snippet contains unexpected top-level keys: {root:?}"
    );
    let sorafs = sorafs
        .as_table()
        .expect("top-level `sorafs` value must be a table")
        .clone();

    ConfigReader::new()
        .with_toml_source(TomlSource::inline(sorafs))
        .read_and_complete::<UserSorafsConfig>()
        .expect("generated snippet must satisfy the iroha_config SoraFS schema");
}

#[test]
fn direct_mode_enable_renders_snippet() {
    let plan = direct_mode_enable_test_plan(direct_mode_enable_capabilities());
    let plan_file = write_direct_mode_plan(&plan);

    let args = GatewayDirectModeEnableArgs {
        plan: plan_file.path().to_path_buf(),
    };
    let mut ctx = TestContext::new();
    args.run(&mut ctx).expect("enable command runs");
    assert_eq!(ctx.outputs().len(), 1);
    let snippet = &ctx.outputs()[0];
    assert!(snippet.contains("require_manifest_envelope = true"));
    assert!(snippet.contains("enforce_admission = true"));
    assert!(snippet.contains("enforce_capabilities = true"));
    assert!(!snippet.contains(" = false"));
    assert!(snippet.contains("direct_car_canonical"));
    assert!(snippet.contains(&plan.provider_id_hex));
    assert!(snippet.contains("[sorafs.gateway.direct_mode]"));
    assert!(!snippet.contains("[torii.sorafs_gateway]"));
    assert_sorafs_config_snippet_is_schema_valid(snippet);
}

#[test]
fn direct_mode_enable_rejects_missing_direct_car_capability() {
    let plan = direct_mode_enable_test_plan(ManifestCapabilitySummary::default());
    let plan_file = write_direct_mode_plan(&plan);
    let args = GatewayDirectModeEnableArgs {
        plan: plan_file.path().to_path_buf(),
    };
    let mut ctx = TestContext::new();
    let err = args
        .run(&mut ctx)
        .expect_err("missing direct-CAR capability must fail");
    assert!(format!("{err:#}").contains("capabilities.direct_car_supported=true"));
    assert!(ctx.outputs().is_empty());
}

#[test]
fn direct_mode_enable_rejects_manifest_envelope_disabled() {
    let capabilities = ManifestCapabilitySummary {
        requires_manifest_envelope: false,
        direct_car_supported: true,
        ..ManifestCapabilitySummary::default()
    };
    let plan = direct_mode_enable_test_plan(capabilities);
    let plan_file = write_direct_mode_plan(&plan);
    let args = GatewayDirectModeEnableArgs {
        plan: plan_file.path().to_path_buf(),
    };
    let mut ctx = TestContext::new();
    let err = args
        .run(&mut ctx)
        .expect_err("disabled envelope enforcement must fail");
    assert!(format!("{err:#}").contains("requires_manifest_envelope=true"));
    assert!(ctx.outputs().is_empty());
}

#[test]
fn direct_mode_enable_rejects_tampered_direct_car_locator() {
    let mut plan = direct_mode_enable_test_plan(direct_mode_enable_capabilities());
    plan.direct_car.canonical_url = format!(
        "https://evil.example/direct/v1/car/{}",
        plan.manifest_digest_hex
    );
    let plan_file = write_direct_mode_plan(&plan);
    let args = GatewayDirectModeEnableArgs {
        plan: plan_file.path().to_path_buf(),
    };
    let mut ctx = TestContext::new();
    let err = args
        .run(&mut ctx)
        .expect_err("tampered direct-CAR locator must fail");
    assert!(format!("{err:#}").contains("direct_car.canonical_url mismatch"));
    assert!(ctx.outputs().is_empty());
}

#[test]
fn direct_mode_toml_string_escape_blocks_config_injection() {
    assert_eq!(
        escape_toml_basic_string("nexus\"\nenforce_admission = false\\"),
        "nexus\\\"\\nenforce_admission = false\\\\"
    );
}

#[test]
fn direct_mode_rollback_snippet_matches_defaults() {
    let args = GatewayDirectModeRollbackArgs;
    let mut ctx = TestContext::new();
    args.run(&mut ctx).expect("rollback command runs");
    assert_eq!(
        ctx.outputs(),
        &[render_direct_mode_rollback_snippet().to_owned()]
    );
    let snippet = &ctx.outputs()[0];
    assert!(snippet.contains("[sorafs.gateway]"));
    assert!(!snippet.contains("[torii.sorafs_gateway]"));
    assert_sorafs_config_snippet_is_schema_valid(snippet);
}

#[test]
fn gateway_route_plan_writes_plan_and_headers() {
    use base64::engine::general_purpose::STANDARD as BASE64;
    use tempfile::TempDir;

    let tmp = TempDir::new().expect("temp dir");
    let manifest_path = tmp.path().join("manifest.json");
    fs::write(&manifest_path, r#"{"root_cid":[1,2,3]}"#).expect("write manifest");
    let output_path = tmp.path().join("route_plan.json");
    let headers_path = tmp.path().join("gateway.route.headers.txt");

    let args = GatewayRoutePlanArgs {
        manifest_json: manifest_path.clone(),
        hostname: "docs.sora.link".to_owned(),
        alias: Some("sora:docs".to_owned()),
        route_label: Some("docs@2026-03-21".to_owned()),
        proof_status: None,
        release_tag: Some("v2026.03.21".to_owned()),
        cutover_window: Some("2026-03-21T15:00Z/2026-03-21T15:30Z".to_owned()),
        output_path: output_path.clone(),
        headers_out: Some(headers_path.clone()),
        rollback_manifest_json: None,
        rollback_headers_out: None,
        rollback_route_label: None,
        rollback_release_tag: None,
        no_csp: false,
        no_permissions_policy: false,
        no_hsts: false,
        now_override: Some("2026-03-21T10:00:00Z".to_owned()),
    };
    let mut ctx = TestContext::new();

    args.run(&mut ctx)
        .expect("route plan command should succeed");

    let plan_bytes = fs::read(&output_path).expect("route plan json");
    let plan: Value = norito::json::from_slice(&plan_bytes).expect("route plan JSON should parse");
    assert_eq!(
        plan["manifest_json"].as_str().expect("manifest string"),
        manifest_path.display().to_string()
    );
    assert_eq!(
        plan["hostname"].as_str().expect("hostname string"),
        "docs.sora.link"
    );
    let headers = plan["headers"].as_object().expect("headers object missing");
    assert_eq!(
        headers["Sora-Name"].as_str().expect("Sora-Name must exist"),
        "sora:docs"
    );
    let proof_json = BASE64
        .decode(headers["Sora-Proof"].as_str().expect("Sora-Proof base64"))
        .expect("decode proof payload");
    let proof_value: Value =
        norito::json::from_slice(&proof_json).expect("decode proof payload JSON");
    assert_eq!(
        proof_value["alias"].as_str().expect("alias string"),
        "sora:docs"
    );
    assert!(
        plan["headers_template"]
            .as_str()
            .expect("headers template string")
            .contains("Sora-Route-Binding"),
        "expected rendered header template"
    );
    let header_file = fs::read_to_string(&headers_path).expect("header template");
    assert!(header_file.contains("Sora-Content-CID"));
    assert!(
        ctx.outputs()
            .iter()
            .any(|line| line.contains(output_path.to_string_lossy().as_ref()))
    );
}

#[test]
fn gateway_route_plan_supports_rollback_and_toggles() {
    use tempfile::TempDir;

    let tmp = TempDir::new().expect("temp dir");
    let manifest_path = tmp.path().join("manifest.json");
    let rollback_path = tmp.path().join("rollback.json");
    fs::write(&manifest_path, r#"{"root_cid_hex":"0102"}"#).expect("write manifest");
    fs::write(&rollback_path, r#"{"root_cid":[240,5]}"#).expect("write rollback manifest");
    let output_path = tmp.path().join("route_plan.json");
    let headers_path = tmp.path().join("gateway.route.headers.txt");
    let rollback_headers_path = tmp.path().join("gateway.route.rollback.headers.txt");

    let args = GatewayRoutePlanArgs {
        manifest_json: manifest_path.clone(),
        hostname: "nexus.sora.link".to_owned(),
        alias: None,
        route_label: None,
        proof_status: None,
        release_tag: None,
        cutover_window: None,
        output_path: output_path.clone(),
        headers_out: Some(headers_path.clone()),
        rollback_manifest_json: Some(rollback_path.clone()),
        rollback_headers_out: Some(rollback_headers_path.clone()),
        rollback_route_label: Some("docs@previous".to_owned()),
        rollback_release_tag: Some("previous".to_owned()),
        no_csp: true,
        no_permissions_policy: true,
        no_hsts: true,
        now_override: Some("2026-03-21T10:00:00Z".to_owned()),
    };
    let mut ctx = TestContext::new();

    args.run(&mut ctx)
        .expect("route plan command should succeed");

    let plan_bytes = fs::read(&output_path).expect("route plan json");
    let plan: Value = norito::json::from_slice(&plan_bytes).expect("route plan JSON should parse");
    assert!(plan["headers"].get("Content-Security-Policy").is_none());
    assert!(plan["headers"].get("Permissions-Policy").is_none());
    assert!(plan["headers"].get("Strict-Transport-Security").is_none());
    let rollback = plan["rollback"]
        .as_object()
        .expect("rollback object missing");
    assert_eq!(
        rollback["manifest_json"]
            .as_str()
            .expect("rollback manifest"),
        rollback_path.display().to_string()
    );
    assert_eq!(
        rollback["release_tag"].as_str().expect("release tag"),
        "previous"
    );
    assert!(
        rollback
            .get("headers_path")
            .and_then(Value::as_str)
            .is_some_and(|value| value.contains("gateway.route.rollback.headers.txt"))
    );
    let header_file = fs::read_to_string(&headers_path).expect("header template");
    assert!(
        !header_file.contains("Content-Security-Policy"),
        "CSP header should be omitted when --no-csp is set"
    );
    let rollback_headers =
        fs::read_to_string(&rollback_headers_path).expect("rollback header template");
    assert!(
        rollback_headers.contains("Sora-Route-Binding"),
        "rollback template should include Sora-Route-Binding"
    );
    assert!(
        ctx.outputs()
            .iter()
            .any(|line| line.contains("rollback headers written")),
        "expected rollback output message"
    );
}

#[test]
fn gateway_cache_invalidate_prints_payload_and_curl() {
    let args = GatewayCacheInvalidateArgs {
        endpoint: "https://cache.example.com/purge".to_owned(),
        aliases: vec!["docs:portal".to_owned()],
        manifest_digest_hex: "AA".repeat(32),
        car_digest_hex: None,
        release_tag: Some("portal-2026.04.01".to_owned()),
        auth_env: "CACHE_TOKEN".to_owned(),
        output: None,
    };
    let mut ctx = TestContext::new();
    args.run(&mut ctx).expect("cache invalidate command runs");
    assert_eq!(ctx.outputs().len(), 2);
    let payload: Value = norito::json::from_str(&ctx.outputs()[0]).expect("json payload");
    assert_eq!(
        payload["aliases"],
        Value::Array(vec![Value::from("docs:portal")])
    );
    assert_eq!(payload["manifest_digest_hex"], Value::from("aa".repeat(32)));
    assert_eq!(payload["release_tag"], Value::from("portal-2026.04.01"));
    assert_eq!(payload["car_digest_hex"], Value::Null);
    let curl = &ctx.outputs()[1];
    assert!(
        curl.contains("https://cache.example.com/purge"),
        "curl snippet should reference endpoint"
    );
    assert!(
        curl.contains("Authorization: Bearer $CACHE_TOKEN"),
        "curl snippet should reference the auth env var"
    );
}

#[test]
fn gateway_cache_invalidate_writes_payload_file() {
    let temp_payload = NamedTempFile::new().expect("temp payload file");
    let path = temp_payload.into_temp_path();
    let args = GatewayCacheInvalidateArgs {
        endpoint: "https://cache.example.com/purge".to_owned(),
        aliases: vec!["docs:portal".to_owned(), "sns:preview".to_owned()],
        manifest_digest_hex: "bb".repeat(32),
        car_digest_hex: Some("cc".repeat(32)),
        release_tag: None,
        auth_env: String::new(),
        output: Some(path.to_path_buf()),
    };
    let mut ctx = TestContext::new();
    args.run(&mut ctx).expect("cache invalidate command runs");
    assert_eq!(ctx.outputs().len(), 2);
    assert_eq!(
        ctx.outputs()[0],
        format!("wrote cache invalidation payload to {}", path.display())
    );
    let payload_str = std::fs::read_to_string(&path).expect("read payload");
    let payload: Value = norito::json::from_str(&payload_str).expect("json payload");
    assert_eq!(payload["release_tag"], Value::Null);
    assert_eq!(payload["car_digest_hex"], Value::from("cc".repeat(32)));
    let curl = &ctx.outputs()[1];
    assert!(
        curl.contains("--data '{"),
        "curl snippet should embed the JSON payload"
    );
}

#[test]
fn gateway_cache_invalidate_rejects_invalid_alias() {
    let args = GatewayCacheInvalidateArgs {
        endpoint: "https://cache.example.com/purge".to_owned(),
        aliases: vec!["invalid-alias".to_owned()],
        manifest_digest_hex: "aa".repeat(32),
        car_digest_hex: None,
        release_tag: None,
        auth_env: "CACHE_TOKEN".to_owned(),
        output: None,
    };
    let mut ctx = TestContext::new();
    let result = args.run(&mut ctx);
    assert!(result.is_err(), "invalid alias should fail");
}

#[test]
fn incentives_compute_generates_instruction() {
    let mut config_file = NamedTempFile::new().expect("config file");
    config_file
        .write_all(&norito::json::to_vec(&sample_reward_config_json()).expect("serialize config"))
        .expect("write config");
    let metrics = sample_metrics();
    let mut metrics_file = NamedTempFile::new().expect("metrics file");
    metrics_file
        .write_all(&to_bytes(&metrics).expect("encode metrics"))
        .expect("write metrics");

    let bond = sample_bond_entry(2_000);
    let mut bond_file = NamedTempFile::new().expect("bond file");
    bond_file
        .write_all(&to_bytes(&bond).expect("encode bond"))
        .expect("write bond");

    let instruction_file = NamedTempFile::new().expect("instruction file");
    let instruction_path = instruction_file.path().to_path_buf();
    let args = IncentivesComputeArgs {
        config: config_file.path().to_path_buf(),
        metrics: metrics_file.path().to_path_buf(),
        bond: bond_file.path().to_path_buf(),
        beneficiary: sample_account_literal("beneficiary"),
        norito_out: Some(instruction_path.clone()),
        pretty: true,
    };

    let mut ctx = TestContext::new();
    args.run(&mut ctx).expect("compute command runs");
    assert_eq!(ctx.outputs().len(), 1, "expected JSON output");

    let value: norito::json::Value =
        norito::json::from_str(&ctx.outputs()[0]).expect("parse instruction JSON");
    assert!(
        value.get("relay_id").is_some(),
        "relay id missing in output"
    );

    let bytes = std::fs::read(&instruction_path).expect("read instruction");
    let decoded: RelayRewardInstructionV1 = decode_from_bytes(&bytes).expect("decode instruction");
    assert_eq!(decoded.beneficiary, sample_account_id("beneficiary"));
    assert!(decoded.payout_amount > Quantity::zero());
}

#[test]
fn incentives_open_dispute_produces_payload() {
    let instruction = sample_reward_instruction();
    let mut instruction_file = NamedTempFile::new().expect("instruction file");
    let instruction_bytes = to_bytes(&instruction).expect("encode instruction");
    instruction_file
        .write_all(&instruction_bytes)
        .expect("write instruction");

    let dispute_file = NamedTempFile::new().expect("dispute file");
    let dispute_path = dispute_file.path().to_path_buf();
    let args = IncentivesOpenDisputeArgs {
        instruction: instruction_file.path().to_path_buf(),
        treasury_account: sample_account_literal("treasury"),
        submitted_by: sample_account_literal("operator"),
        requested_amount: "25".into(),
        reason: "calibration".into(),
        submitted_at: Some(1_234),
        norito_out: Some(dispute_path.clone()),
        pretty: false,
    };

    let mut ctx = TestContext::new();
    args.run(&mut ctx).expect("open dispute runs");
    assert_eq!(ctx.outputs().len(), 1, "expected JSON output");

    let value: norito::json::Value =
        norito::json::from_str(&ctx.outputs()[0]).expect("parse dispute JSON");
    assert_eq!(value["reason"].as_str(), Some("calibration"));

    let bytes = std::fs::read(&dispute_path).expect("read dispute");
    let dispute: RelayRewardDisputeV1 = decode_from_bytes(&bytes).expect("decode dispute");
    assert_eq!(dispute.submitted_at_unix, 1_234);
    assert_eq!(dispute.submitted_by, sample_account_id("operator"));
}

#[test]
fn incentives_dashboard_summarises_rewards() {
    let mut inst1 = sample_reward_instruction();
    inst1.payout_amount = Quantity::from(40_u32);
    let mut inst1_file = NamedTempFile::new().expect("inst1");
    let inst1_bytes = to_bytes(&inst1).expect("encode inst1");
    inst1_file.write_all(&inst1_bytes).expect("write inst1");

    let mut inst2 = sample_reward_instruction();
    inst2.epoch = inst1.epoch + 1;
    inst2.payout_amount = Quantity::from(10_u32);
    let mut inst2_file = NamedTempFile::new().expect("inst2");
    let inst2_bytes = to_bytes(&inst2).expect("encode inst2");
    inst2_file.write_all(&inst2_bytes).expect("write inst2");

    let args = IncentivesDashboardArgs {
        instructions: vec![
            inst1_file.path().to_path_buf(),
            inst2_file.path().to_path_buf(),
        ],
    };

    let mut ctx = TestContext::new();
    args.run(&mut ctx).expect("dashboard runs");
    assert_eq!(ctx.outputs().len(), 1, "expected JSON output");

    let summary: norito::json::Value =
        norito::json::from_str(&ctx.outputs()[0]).expect("parse summary");
    assert_eq!(summary["total_relays"].as_u64(), Some(1));
    assert_eq!(summary["total_payout"].as_str(), Some("50"));
    let rows = summary["rows"].as_array().expect("rows present");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["payout_count"].as_u64(), Some(2));
    assert_eq!(rows[0]["payout_amount"].as_str(), Some("50"));
}

#[test]
#[allow(clippy::too_many_lines)]
fn incentives_service_shadow_run_generates_summary() {
    fn metrics_for(
        relay_id: RelayId,
        epoch: u32,
        uptime: u32,
        scheduled: u32,
        bandwidth: u128,
        compliance: RelayComplianceStatusV1,
    ) -> RelayEpochMetricsV1 {
        RelayEpochMetricsV1 {
            relay_id,
            epoch,
            uptime_seconds: u64::from(uptime),
            scheduled_uptime_seconds: u64::from(scheduled),
            verified_bandwidth_bytes: bandwidth,
            compliance,
            reward_score: 0,
            confidence_floor_per_mille: 1_000,
            measurement_ids: Vec::new(),
            metadata: Metadata::default(),
        }
    }

    let config_file = write_sample_reward_config_file();
    let tmp_dir = tempfile::tempdir().expect("temp dir");
    let state_path = tmp_dir.path().join("payout_state.json");

    let init_args = IncentivesServiceInitArgs {
        state: state_path.clone(),
        config: config_file.path().to_path_buf(),
        treasury_account: sample_account_literal("treasury"),
        force: false,
    };
    let mut init_ctx = TestContext::new();
    init_args.run(&mut init_ctx).expect("init command runs");

    let metrics_dir = tmp_dir.path().join("metrics");
    fs::create_dir_all(&metrics_dir).expect("create metrics dir");

    let relay_a = [0x21_u8; 32];
    let relay_b = [0x43_u8; 32];
    let relay_primary_bond = RelayBondLedgerEntryV1 {
        relay_id: relay_a,
        bonded_amount: Quantity::from(5_000_u32),
        bond_asset_id: xor_asset_id(),
        bonded_since_unix: 1,
        exit_capable: true,
    };
    let relay_secondary_bond = RelayBondLedgerEntryV1 {
        relay_id: relay_b,
        bonded_amount: Quantity::from(7_500_u32),
        bond_asset_id: xor_asset_id(),
        bonded_since_unix: 1,
        exit_capable: true,
    };
    let relay_primary_bond_file = write_bond_file(&relay_primary_bond);
    let relay_secondary_bond_file = write_bond_file(&relay_secondary_bond);

    let write_metrics_file = |relay: RelayId, epoch: u32, metrics: RelayEpochMetricsV1| {
        let relay_hex = relay_id_to_hex(relay);
        let file_path = metrics_dir.join(format!("relay-{relay_hex}-epoch-{epoch}.to"));
        fs::write(
            &file_path,
            to_bytes(&metrics).expect("encode metrics snapshot"),
        )
        .expect("write metrics snapshot");
    };

    write_metrics_file(
        relay_a,
        1,
        metrics_for(
            relay_a,
            1,
            3_600,
            3_600,
            1_000_000,
            RelayComplianceStatusV1::Clean,
        ),
    );
    write_metrics_file(
        relay_a,
        2,
        metrics_for(
            relay_a,
            2,
            3_500,
            3_600,
            950_000,
            RelayComplianceStatusV1::Warning,
        ),
    );
    write_metrics_file(
        relay_b,
        1,
        metrics_for(
            relay_b,
            1,
            3_400,
            3_600,
            1_200_000,
            RelayComplianceStatusV1::Clean,
        ),
    );

    let mut relay_entries = Vec::new();
    let mut primary_relay_entry = Map::new();
    primary_relay_entry.insert(
        "relay_id".to_string(),
        Value::String(relay_id_to_hex(relay_a)),
    );
    primary_relay_entry.insert(
        "beneficiary".to_string(),
        Value::String(sample_account_literal("relay-a")),
    );
    primary_relay_entry.insert(
        "bond_path".to_string(),
        Value::String(relay_primary_bond_file.path().display().to_string()),
    );
    relay_entries.push(Value::Object(primary_relay_entry));

    let mut secondary_relay_entry = Map::new();
    secondary_relay_entry.insert(
        "relay_id".to_string(),
        Value::String(relay_id_to_hex(relay_b)),
    );
    secondary_relay_entry.insert(
        "beneficiary".to_string(),
        Value::String(sample_account_literal("relay-b")),
    );
    secondary_relay_entry.insert(
        "bond_path".to_string(),
        Value::String(relay_secondary_bond_file.path().display().to_string()),
    );
    relay_entries.push(Value::Object(secondary_relay_entry));

    let mut root = Map::new();
    root.insert("relays".to_string(), Value::Array(relay_entries));
    let config_json = Value::Object(root);
    let config_path = tmp_dir.path().join("shadow_config.json");
    fs::write(
        &config_path,
        norito::json::to_vec_pretty(&config_json).expect("encode config"),
    )
    .expect("write config");

    let args = IncentivesServiceShadowRunArgs {
        state: state_path.clone(),
        config: config_path,
        metrics_dir: metrics_dir.clone(),
        report_out: None,
        pretty: true,
    };

    let mut ctx = TestContext::new();
    args.run(&mut ctx).expect("shadow run executes");
    assert_eq!(ctx.outputs().len(), 1, "expected JSON summary output");

    let summary: norito::json::Value =
        norito::json::from_str(&ctx.outputs()[0]).expect("parse summary json");
    assert_eq!(summary["processed_payouts"].as_u64(), Some(3));
    assert_eq!(summary["total_relays"].as_u64(), Some(2));
    let expected_budget_hex = sample_budget_id_hex();
    assert_eq!(
        summary["expected_budget_approval"].as_str(),
        Some(expected_budget_hex.as_str())
    );
    assert_eq!(summary["missing_budget_approval"].as_u64(), Some(0));
    assert_eq!(summary["mismatched_budget_approval"].as_u64(), Some(0));
    let relays = summary["relays"]
        .as_array()
        .expect("relay summaries present");
    assert_eq!(relays.len(), 2);
    assert!(
        relays
            .iter()
            .any(|relay| relay["warning_epochs"].as_u64() == Some(1))
    );
}

#[test]
fn incentives_service_shadow_run_rejects_state_without_budget_id() {
    let tmp_dir = tempfile::tempdir().expect("temp dir");
    let state_path = tmp_dir.path().join("payout_state.json");
    write_state_without_budget(&state_path);

    let metrics_dir = tmp_dir.path().join("metrics");
    fs::create_dir_all(&metrics_dir).expect("create metrics dir");
    let config_path = tmp_dir.path().join("shadow_config.json");
    fs::write(&config_path, r#"{"relays": []}"#).expect("write config");

    let args = IncentivesServiceShadowRunArgs {
        state: state_path,
        config: config_path,
        metrics_dir,
        report_out: None,
        pretty: true,
    };

    let mut ctx = TestContext::new();
    let err = args
        .run(&mut ctx)
        .expect_err("shadow run must require budget approval id");
    assert!(
        err.to_string().contains("budget_approval_id"),
        "unexpected error: {err}"
    );
    assert!(ctx.outputs().is_empty());
}

#[test]
fn incentives_shadow_run_summary_reports_unconvertible_payout_amount() {
    let relay_id_hex = relay_id_to_hex([0x5A; 32]);
    let summary = DaemonIterationSummary {
        processed: vec![DaemonProcessedPayoutSummary {
            relay_id_hex: relay_id_hex.clone(),
            epoch: 7,
            payout_amount: "340282366920938463463374607431768211456"
                .parse::<Quantity>()
                .expect("2^128 quantity"),
            budget_approval_id: Some(sample_budget_id_hex()),
            metrics: PayoutMetricsSnapshot {
                availability_per_mille: 1_000,
                bandwidth_per_mille: 1_000,
                compliance_per_mille: 1_000,
                compliance_status: "clean".to_string(),
                score_per_mille: 900,
                exit_bonus_applied: false,
            },
            instruction_path: None,
            transfer_path: None,
            metrics_archived_to: None,
        }],
        ..DaemonIterationSummary::default()
    };

    let shadow = build_shadow_run_summary(&summary);

    assert_eq!(shadow.processed_payouts, 1);
    assert_eq!(shadow.total_payout_nanos, 0);
    assert_eq!(shadow.payout_amount_conversion_errors.len(), 1);
    let error = &shadow.payout_amount_conversion_errors[0];
    assert_eq!(error.relay_id_hex, relay_id_hex);
    assert_eq!(error.epoch, 7);
    assert_eq!(error.amount, "340282366920938463463374607431768211456");
    assert_eq!(error.reason, "too_wide_mantissa");
    assert_eq!(shadow.relays.len(), 1);
    assert_eq!(shadow.relays[0].amount_conversion_errors, 1);
    assert_eq!(shadow.relays[0].payout_nanos, 0);
}

#[test]
fn incentives_state_roundtrip_serializes() {
    let policy = RelayBondPolicyV1 {
        minimum_exit_bond: Quantity::from(1_000_u32),
        bond_asset_id: xor_asset_id(),
        uptime_floor_per_mille: 900,
        slash_penalty_basis_points: 250,
        activation_grace_epochs: 0,
    };
    let reward_config = RewardConfig {
        policy: policy.clone(),
        base_reward: Quantity::from(75_u32),
        uptime_weight_per_mille: 600,
        bandwidth_weight_per_mille: 400,
        compliance_penalty_basis_points: 0,
        bandwidth_target_bytes: 10_000,
        budget_approval_id: Some(sample_budget_id()),
        metrics_log_path: None,
    };
    let treasury_account = sample_account_id("treasury");
    let mut state = IncentivesState::new(&reward_config, treasury_account.clone());
    state.payouts.push(sample_reward_instruction());

    let bytes = to_bytes(&state).expect("encode incentives state");
    let decoded: IncentivesState = decode_from_bytes(&bytes).expect("decode incentives state");
    decoded.ensure_current().expect("state version matches");
    assert_eq!(decoded.treasury_account, treasury_account);
    assert_eq!(decoded.payouts.len(), state.payouts.len());
    assert_eq!(
        decoded.reward_config.base_reward,
        state.reward_config.base_reward
    );
}

#[test]
fn incentives_service_init_rejects_missing_budget_id() {
    let config_file = write_reward_config_with_budget(None);
    let tmp_dir = tempfile::tempdir().expect("temp dir");
    let state_path = tmp_dir.path().join("payout_state.json");

    let args = IncentivesServiceInitArgs {
        state: state_path.clone(),
        config: config_file.path().to_path_buf(),
        treasury_account: sample_account_literal("treasury"),
        force: false,
    };
    let mut ctx = TestContext::new();
    let err = args
        .run(&mut ctx)
        .expect_err("init must require budget approval id");
    assert!(
        err.to_string().contains("budget_approval_id"),
        "unexpected error: {err}"
    );
    assert!(
        !state_path.exists(),
        "init must not write state without budget approval"
    );
}

#[test]
fn incentives_service_process_rejects_state_without_budget_id() {
    let tmp_dir = tempfile::tempdir().expect("temp dir");
    let state_path = tmp_dir.path().join("payout_state.json");
    write_state_without_budget(&state_path);

    let metrics_file = write_metrics_file(&sample_metrics());
    let bond_file = write_bond_file(&sample_bond_entry(2_000));

    let args = IncentivesServiceProcessArgs {
        state: state_path,
        metrics: vec![metrics_file.path().to_path_buf()],
        bond: vec![bond_file.path().to_path_buf()],
        beneficiary: vec![sample_account_literal("beneficiary")],
        instruction_out: None,
        transfer_out: None,
        submit_transfer: false,
        pretty: false,
    };

    let mut ctx = TestContext::new();
    let err = args
        .run(&mut ctx)
        .expect_err("budget id should be required");
    assert!(
        err.to_string().contains("budget_approval_id"),
        "unexpected error: {err}"
    );
}

#[test]
fn incentives_service_audit_flags_underbonded_relay() {
    let config_file = write_sample_reward_config_file();
    let tmp_dir = tempfile::tempdir().expect("temp dir");
    let state_path = tmp_dir.path().join("payout_state.json");

    let init_args = IncentivesServiceInitArgs {
        state: state_path.clone(),
        config: config_file.path().to_path_buf(),
        treasury_account: sample_account_literal("treasury"),
        force: false,
    };
    let mut init_ctx = TestContext::new();
    init_args.run(&mut init_ctx).expect("init command runs");

    let underbonded = sample_bond_entry(500);
    let bond_file = write_bond_file(&underbonded);

    let mut relay_entry = Map::new();
    relay_entry.insert(
        "relay_id".to_string(),
        Value::String(relay_id_to_hex(underbonded.relay_id)),
    );
    relay_entry.insert(
        "beneficiary".to_string(),
        Value::String(sample_account_literal("relay-audited")),
    );
    relay_entry.insert(
        "bond_path".to_string(),
        Value::String(bond_file.path().display().to_string()),
    );

    let mut root = Map::new();
    root.insert(
        "relays".to_string(),
        Value::Array(vec![Value::Object(relay_entry)]),
    );
    let daemon_config = tmp_dir.path().join("daemon_config.json");
    fs::write(
        &daemon_config,
        norito::json::to_vec_pretty(&root).expect("encode daemon config"),
    )
    .expect("write daemon config");

    let args = IncentivesServiceAuditArgs {
        state: state_path,
        config: daemon_config,
        scopes: vec![IncentiveAuditScope::Bond],
        pretty: true,
    };

    let mut ctx = TestContext::new();
    let err = args
        .run(&mut ctx)
        .expect_err("audit should fail when bond minimum is not met");
    assert!(err.to_string().contains("issue"), "unexpected error: {err}");
    assert_eq!(ctx.outputs().len(), 1, "expected JSON summary output");
    let summary: Value = norito::json::from_str(&ctx.outputs()[0]).expect("parse summary");
    assert_eq!(
        summary["bond"]["insufficient_bond"].as_u64(),
        Some(1),
        "underbonded relay should be reported"
    );
}

#[test]
fn incentives_service_audit_flags_budget_mismatch_and_missing() {
    let config_file = write_sample_reward_config_file();
    let reward_config = read_reward_config(config_file.path()).expect("reward config");
    let tmp_dir = tempfile::tempdir().expect("temp dir");
    let state_path = tmp_dir.path().join("payout_state.json");

    let mut state =
        IncentivesState::new(&reward_config, sample_account_id("treasury-budget-audit"));
    let mut mismatched = sample_reward_instruction();
    mismatched.relay_id = [0xEE; 32];
    mismatched.budget_approval_id = Some([0xFF; 32]);
    let mut missing = sample_reward_instruction();
    missing.relay_id = [0xDD; 32];
    missing.budget_approval_id = None;
    state.payouts = vec![mismatched, missing];
    save_incentives_state(&state_path, &state).expect("write incentives state");

    let daemon_config = tmp_dir.path().join("daemon_config.json");
    fs::write(&daemon_config, r#"{"relays": []}"#).expect("write daemon config");

    let args = IncentivesServiceAuditArgs {
        state: state_path,
        config: daemon_config,
        scopes: vec![IncentiveAuditScope::Budget],
        pretty: true,
    };

    let mut ctx = TestContext::new();
    let err = args.run(&mut ctx).expect_err("budget audit should fail");
    assert!(err.to_string().contains("issue"), "unexpected error: {err}");
    assert_eq!(ctx.outputs().len(), 1, "expected JSON summary output");
    let summary: Value = norito::json::from_str(&ctx.outputs()[0]).expect("parse summary");
    let budget = summary["budget"]
        .as_object()
        .expect("budget summary present");
    let expected_budget = sample_budget_id_hex();
    assert_eq!(
        budget
            .get("configured_budget_approval_id")
            .and_then(Value::as_str),
        Some(expected_budget.as_str())
    );
    assert_eq!(
        budget
            .get("mismatched_budget_approval")
            .and_then(Value::as_u64),
        Some(1)
    );
    assert_eq!(
        budget.get("payouts_without_budget").and_then(Value::as_u64),
        Some(1)
    );
}

#[test]
fn incentives_service_init_writes_state() {
    let config_file = write_sample_reward_config_file();
    let tmp_dir = tempfile::tempdir().expect("temp dir");
    let state_path = tmp_dir.path().join("payout_state.json");

    let args = IncentivesServiceInitArgs {
        state: state_path.clone(),
        config: config_file.path().to_path_buf(),
        treasury_account: sample_account_literal("treasury"),
        force: false,
    };

    let mut ctx = TestContext::new();
    args.run(&mut ctx).expect("init command runs");
    assert!(state_path.exists());

    let state = read_state(&state_path);
    assert_eq!(state.version, IncentivesState::VERSION);
    assert_eq!(state.treasury_account, sample_account_id("treasury"));
    assert!(state.payouts.is_empty());
    assert!(state.disputes.is_empty());
    assert_eq!(
        state.reward_config.policy.bond_asset_id,
        xor_asset_id().to_string()
    );
}

#[test]
fn incentives_service_process_records_reward() {
    let config_file = write_sample_reward_config_file();
    let tmp_dir = tempfile::tempdir().expect("temp dir");
    let state_path = tmp_dir.path().join("payout_state.json");

    let init_args = IncentivesServiceInitArgs {
        state: state_path.clone(),
        config: config_file.path().to_path_buf(),
        treasury_account: sample_account_literal("treasury"),
        force: false,
    };
    let mut init_ctx = TestContext::new();
    init_args.run(&mut init_ctx).expect("init command runs");

    let metrics = sample_metrics();
    let metrics_file = write_metrics_file(&metrics);
    let bond_file = write_bond_file(&sample_bond_entry(2_000));
    let instruction_out = NamedTempFile::new().expect("instruction file");

    let args = IncentivesServiceProcessArgs {
        state: state_path.clone(),
        metrics: vec![metrics_file.path().to_path_buf()],
        bond: vec![bond_file.path().to_path_buf()],
        beneficiary: vec![sample_account_literal("beneficiary")],
        instruction_out: Some(instruction_out.path().to_path_buf()),
        transfer_out: None,
        submit_transfer: false,
        pretty: true,
    };

    let mut process_ctx = TestContext::new();
    args.run(&mut process_ctx).expect("process command runs");
    assert_eq!(process_ctx.outputs().len(), 1);

    let summary: norito::json::Value =
        norito::json::from_str(&process_ctx.outputs()[0]).expect("parse summary");
    assert_eq!(summary["epoch"].as_u64(), Some(u64::from(metrics.epoch)));
    assert_eq!(summary["ledger"]["total_paid"].as_str(), Some("100"));

    let state = read_state(&state_path);
    assert_eq!(state.payouts.len(), 1);
    assert_eq!(state.payouts[0].epoch, metrics.epoch);
    assert_eq!(
        state.payouts[0].beneficiary,
        sample_account_id("beneficiary")
    );

    let instruction_bytes = fs::read(instruction_out.path()).expect("read instruction");
    let instruction: RelayRewardInstructionV1 =
        decode_from_bytes(&instruction_bytes).expect("decode instruction");
    assert_eq!(instruction.epoch, metrics.epoch);
}

#[test]
fn incentives_daemon_rejects_state_without_budget_id() {
    let tmp_dir = tempfile::tempdir().expect("temp dir");
    let state_path = tmp_dir.path().join("payout_state.json");
    write_state_without_budget(&state_path);

    let metrics_dir = tmp_dir.path().join("metrics");
    fs::create_dir_all(&metrics_dir).expect("create metrics dir");

    let bond_entry = sample_bond_entry(2_000);
    let relay_hex = relay_id_to_hex(bond_entry.relay_id);
    let bond_file = write_bond_file(&bond_entry);

    let mut relay_entry = Map::new();
    relay_entry.insert("relay_id".to_string(), Value::String(relay_hex));
    relay_entry.insert(
        "beneficiary".to_string(),
        Value::String(sample_account_literal("relay-a")),
    );
    relay_entry.insert(
        "bond_path".to_string(),
        Value::String(bond_file.path().display().to_string()),
    );

    let mut root = Map::new();
    root.insert(
        "relays".to_string(),
        Value::Array(vec![Value::Object(relay_entry)]),
    );
    let config_path = tmp_dir.path().join("daemon_config.json");
    fs::write(
        &config_path,
        norito::json::to_vec_pretty(&root).expect("encode config"),
    )
    .expect("write config");

    let daemon_args = IncentivesServiceDaemonArgs {
        state: state_path,
        config: config_path,
        metrics_dir,
        instruction_out_dir: None,
        transfer_out_dir: None,
        archive_dir: None,
        poll_interval: 1,
        once: true,
        pretty: true,
    };

    let mut ctx = TestContext::new();
    let result = daemon_args.run(&mut ctx);
    assert!(result.is_err());
    let err = result.unwrap_err().to_string();
    assert!(
        err.contains("budget_approval_id"),
        "unexpected error: {err}"
    );
}

#[test]
fn incentives_daemon_reports_budget_hash() {
    let config_file = write_sample_reward_config_file();
    let tmp_dir = tempfile::tempdir().expect("temp dir");
    let state_path = tmp_dir.path().join("payout_state.json");

    let init_args = IncentivesServiceInitArgs {
        state: state_path.clone(),
        config: config_file.path().to_path_buf(),
        treasury_account: sample_account_literal("treasury"),
        force: false,
    };
    let mut init_ctx = TestContext::new();
    init_args.run(&mut init_ctx).expect("init command runs");

    let metrics_dir = tmp_dir.path().join("metrics");
    fs::create_dir_all(&metrics_dir).expect("create metrics dir");

    let metrics = sample_metrics();
    let relay_hex = relay_id_to_hex(metrics.relay_id);
    let metrics_path = metrics_dir.join(format!("relay-{relay_hex}-epoch-{}.to", metrics.epoch));
    fs::write(
        &metrics_path,
        to_bytes(&metrics).expect("encode metrics snapshot"),
    )
    .expect("write metrics");

    let bond_entry = sample_bond_entry(2_000);
    let bond_file = write_bond_file(&bond_entry);

    let mut relay_entry = Map::new();
    relay_entry.insert("relay_id".to_string(), Value::String(relay_hex));
    relay_entry.insert(
        "beneficiary".to_string(),
        Value::String(sample_account_literal("relay-a")),
    );
    relay_entry.insert(
        "bond_path".to_string(),
        Value::String(bond_file.path().display().to_string()),
    );

    let mut root = Map::new();
    root.insert(
        "relays".to_string(),
        Value::Array(vec![Value::Object(relay_entry)]),
    );
    let config_path = tmp_dir.path().join("daemon_config.json");
    fs::write(
        &config_path,
        norito::json::to_vec_pretty(&root).expect("encode config"),
    )
    .expect("write config");

    let daemon_args = IncentivesServiceDaemonArgs {
        state: state_path,
        config: config_path,
        metrics_dir,
        instruction_out_dir: None,
        transfer_out_dir: None,
        archive_dir: None,
        poll_interval: 1,
        once: true,
        pretty: true,
    };

    let mut ctx = TestContext::new();
    daemon_args.run(&mut ctx).expect("daemon run succeeds");
    assert_eq!(ctx.outputs().len(), 1);

    let summary: norito::json::Value =
        norito::json::from_str(&ctx.outputs()[0]).expect("parse daemon summary");
    assert_eq!(summary["processed"].as_array().map(Vec::len), Some(1));
    assert_eq!(summary["missing_budget_approval"].as_u64(), Some(0));
    assert_eq!(summary["mismatched_budget_approval"].as_u64(), Some(0));
    let expected_budget_hex = sample_budget_id_hex();
    assert_eq!(
        summary["expected_budget_approval"].as_str(),
        Some(expected_budget_hex.as_str())
    );
}
