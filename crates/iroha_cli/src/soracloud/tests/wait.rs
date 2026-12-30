//! Exercise the public wait command against the same authenticated mock Torii as release.
use super::*;
use crate::soracloud::Command as SoracloudCommand;
use clap::Parser as _;

#[derive(clap::Parser)]
struct SoracloudParser {
    #[command(subcommand)]
    command: SoracloudCommand,
}

fn parse_wait(path: &Path, url: &str, timeout: &str) -> Result<wait::WaitArgs> {
    let parser = SoracloudParser::try_parse_from([
        "soracloud",
        "wait",
        "--receipt",
        path.to_str().unwrap(),
        "--torii-url",
        url,
        "--timeout-secs",
        timeout,
    ])?;
    assert!(!parser.command.allows_fallback_config());
    let SoracloudCommand::Wait(args) = parser.command else {
        panic!("expected wait")
    };
    Ok(args)
}

pub(super) fn receipt_path(root: &Path) -> PathBuf {
    let parent = fs::canonicalize(root).unwrap().join("release-receipts");
    let owner = iroha_fs::PrivateDirectory::open_or_create(parent).unwrap();
    owner.path().join("release.json")
}

pub(super) fn observe_release(server: &MockHttpServer, path: &Path, ready: bool) -> Value {
    let before = server.requests().len();
    let receipt = fs::read(path).unwrap();
    let wait = parse_wait(path, &server.base_url, if ready { "5" } else { "1" }).unwrap();
    let output = json::to_value(&wait.execute().unwrap()).unwrap();
    assert_eq!(output.get("ready").and_then(Value::as_bool), Some(ready));
    assert_eq!(
        output.get("timed_out").and_then(Value::as_bool),
        Some(!ready)
    );
    assert_eq!(fs::read(path).unwrap(), receipt);
    let requests = server.requests();
    let reads = &requests[before..];
    assert!(!reads.is_empty());
    assert!(reads.iter().all(|request| {
        request.method == "GET"
            && matches!(
                request.path.as_str(),
                "/v1/soracloud/status" | "/v1/soracloud/apps/status"
            )
            || request
                .path
                .starts_with("/v1/pipeline/transactions/status?")
    }));
    output
}

#[test]
fn wait_has_a_finite_deadline_and_checks_receipt_before_get() {
    let (dir, _) = service_fixture("wait_signature", InitTemplate::HttpService);
    let path = receipt_path(&dir);
    let server = MockHttpServer::start(BTreeMap::new());
    for secs in ["0", "3601"] {
        assert!(parse_wait(&path, &server.base_url, secs).is_err());
    }
    assert!(wait::ReceiptOutput::prepare(Some(&path), false).is_err());
    assert!(wait::ReceiptOutput::prepare(Some(Path::new("relative.json")), true).is_err());
    let key = soracloud_fixture_key_pair(0x41);
    let authority = AccountId::new(key.public_key().clone());
    install_mock_submission_config(&authority, &key);
    let target = readiness::ExpectedInrouRevision::new(
        &canonical_taira_inrou_bundle_fixture(),
        &SoraServiceMutationPreconditionV1::ServiceAbsent,
    )
    .unwrap();
    wait::ReceiptOutput::prepare(Some(&path), true)
        .unwrap()
        .unwrap()
        .save(
            &mock_soracloud_submission_receipt(&authority, &key),
            None,
            vec![target],
        )
        .unwrap();
    assert!(wait::ReceiptOutput::prepare(Some(&path), true).is_err());
    let run = || {
        parse_wait(&path, &server.base_url, "1")
            .unwrap()
            .execute()
            .unwrap_err()
    };
    install_mock_protected_read_signer();
    assert!(run().to_string().contains("publisher"));
    install_mock_submission_config(&authority, &key);
    let original = fs::read_to_string(&path).unwrap();
    let altered = original.replacen("taira_inrou_canary", "another_service", 1);
    assert_ne!(original, altered);
    fs::write(&path, altered).unwrap();
    assert!(run().to_string().contains("receipt signature"));
    assert!(server.requests().is_empty());
}

/// Save a receipt for one Inrou revision and return the status page that satisfies it.
fn saved_release(root: &Path, key: &KeyPair) -> (PathBuf, MockHttpResponse) {
    let path = receipt_path(root);
    let authority = AccountId::new(key.public_key().clone());
    install_mock_submission_config(&authority, key);
    let service: SoraServiceManifestV1 = load_json(&root.join("service_manifest.json")).unwrap();
    let payload =
        mock_prior_service_status(root, &mock_control_plane_status_payload(&["echo_console"]));
    let mut source = canonical_taira_inrou_source_fixture();
    source.service.service_name = service.service_name;
    source.service.replicas = service.replicas;
    source.service.rollout.max_unavailable_replicas = service.replicas.get();
    let bundle = admit_taira_inrou_source(source);
    let revision = readiness::ExpectedInrouRevision::new(
        &bundle,
        &SoraServiceMutationPreconditionV1::ServiceAbsent,
    )
    .unwrap();
    wait::ReceiptOutput::prepare(Some(&path), true)
        .unwrap()
        .unwrap()
        .save(
            &mock_soracloud_submission_receipt(&authority, key),
            None,
            vec![revision],
        )
        .unwrap();
    let mut payload = payload;
    let entry = payload.pointer_mut("/control_plane/services/0").unwrap();
    let version = json::to_value(&bundle.service.service_version).unwrap();
    *entry.pointer_mut("/current_version").unwrap() = version.clone();
    *entry
        .pointer_mut("/inrou_placement/service_version")
        .unwrap() = version.clone();
    for path in ["/latest_revision", "/inrou_readiness"] {
        let revision = entry.pointer_mut(path).unwrap().as_object_mut().unwrap();
        for (field, value) in [
            ("service_version", version.clone()),
            (
                "service_manifest_hash",
                json::to_value(&bundle.service_manifest_hash()).unwrap(),
            ),
            (
                "container_manifest_hash",
                json::to_value(&bundle.container_manifest_hash()).unwrap(),
            ),
        ] {
            revision.insert(field.to_owned(), value);
        }
    }
    (
        path,
        MockHttpResponse::json(json::to_vec(&payload).unwrap()),
    )
}

fn refusal(status: &'static str, body: &str) -> BTreeMap<String, MockHttpResponse> {
    BTreeMap::from([(
        "/v1/soracloud/status".to_owned(),
        MockHttpResponse {
            status,
            content_type: "text/plain",
            body: body.as_bytes().to_vec(),
        },
    )])
}

#[test]
fn wait_reads_again_after_an_overloaded_or_failing_node() {
    for status in [
        "429 Too Many Requests",
        "500 Internal Server Error",
        "502 Bad Gateway",
        "503 Service Unavailable",
    ] {
        let (dir, _) = service_fixture("wait_transient", InitTemplate::HttpService);
        let (path, ready) = saved_release(&dir, &soracloud_fixture_key_pair(0x45));
        let server = MockHttpServer::start_with_mutation_transition(
            BTreeMap::from([("/v1/soracloud/status".to_owned(), ready)]),
            refusal(status, "try later"),
            None,
        );
        let observed = observe_release(&server, &path, true);
        assert_eq!(server.requests().len(), 2, "{status}");
        assert_eq!(observed["last_read_error"], Value::Null);
    }
}

#[test]
fn wait_reports_the_last_transient_failure_and_never_the_token() {
    use iroha_fs::{PrivateDirectory, PublishMode};
    let (dir, _) = service_fixture("wait_transient_deadline", InitTemplate::HttpService);
    let (path, _) = saved_release(&dir, &soracloud_fixture_key_pair(0x46));
    let secrets =
        PrivateDirectory::open_or_create(fs::canonicalize(&dir).unwrap().join("token")).unwrap();
    secrets
        .write_atomic("api", b"synthetic+token/9=\n", PublishMode::CreateNew)
        .unwrap();
    let server = MockHttpServer::start(refusal(
        "503 Service Unavailable",
        "catching up for synthetic+token/9=",
    ));
    let wait = |url: &str| {
        let parser = SoracloudParser::try_parse_from([
            "soracloud",
            "wait",
            "--receipt",
            path.to_str().unwrap(),
            "--torii-url",
            url,
            "--timeout-secs",
            "1",
            "--api-token-file",
            secrets.path().join("api").to_str().unwrap(),
        ])
        .unwrap();
        let SoracloudCommand::Wait(args) = parser.command else {
            panic!("expected wait")
        };
        args.execute()
    };
    let output = json::to_value(&wait(&server.base_url).unwrap()).unwrap();
    assert_eq!(output["timed_out"], Value::from(true));
    let reason = output["last_read_error"].as_str().unwrap();
    assert!(reason.contains("503"), "{reason}");
    assert!(reason.contains("[redacted x-api-token]"), "{reason}");
    assert!(!reason.contains("synthetic+token"), "{reason}");
    let requests = server.requests();
    assert!(requests.len() >= 2);
    assert!(
        requests
            .iter()
            .all(|request| request.api_token.as_deref() == Some("synthetic+token/9="))
    );

    // No listener: a restarting node refuses connections until it is back.
    let closed = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    };
    let output = json::to_value(&wait(&closed).unwrap()).unwrap();
    assert_eq!(output["timed_out"], Value::from(true));
    assert!(
        output["last_read_error"]
            .as_str()
            .unwrap()
            .contains("failed to fetch")
    );
}

#[test]
fn wait_reports_each_slot_the_lease_and_a_ledger_error_at_the_deadline() {
    use iroha_torii_shared::soracloud_status::InrouSlotState;
    let (dir, _) = service_fixture("wait_slots", InitTemplate::HttpService);
    let (path, page) = saved_release(&dir, &soracloud_fixture_key_pair(0x48));
    let mut payload: Value = json::from_slice(&page.body).unwrap();
    let readiness = payload
        .pointer_mut("/control_plane/services/0/inrou_readiness")
        .unwrap();
    let mut slots = mock_ready_slots(1);
    slots[0].state = InrouSlotState::Degraded;
    slots[0].reason = Some("health check answered 500".to_owned());
    slots[0].remaining_egress_bytes = Some(4096);
    *readiness.pointer_mut("/slots").unwrap() = json::to_value(&slots).unwrap();
    *readiness.pointer_mut("/healthy_replicas").unwrap() = Value::from(0_u64);
    *readiness.pointer_mut("/ready").unwrap() = Value::from(false);
    let serve = |payload: &Value| {
        MockHttpServer::start(BTreeMap::from([(
            "/v1/soracloud/status".to_owned(),
            MockHttpResponse::json(json::to_vec(payload).unwrap()),
        )]))
    };
    let observed = observe_release(&serve(&payload), &path, false);
    let service = observed.pointer("/services/0").unwrap();
    assert_eq!(service["revision_confirmed"], Value::from(true));
    assert_eq!(service["missing_replicas"], Value::from(1_u64));
    assert_eq!(service["slots"], json::to_value(&slots).unwrap());
    assert_eq!(
        service["lease_status"],
        json::to_value(&SoraServiceLeaseStatusV1::Active).unwrap()
    );
    assert_ne!(service["remaining_runtime_balance"], Value::Null);
    assert_eq!(service["status_error"], Value::Null);

    let control_plane = payload.pointer_mut("/control_plane").unwrap();
    *control_plane.pointer_mut("/services").unwrap() = Value::Array(Vec::new());
    *control_plane.pointer_mut("/service_count").unwrap() = Value::from(0_u64);
    *control_plane.pointer_mut("/service_errors").unwrap() =
        norito::json!([{"service_name": "echo_console", "error": "placement is missing"}]);
    let observed = observe_release(&serve(&payload), &path, false);
    let service = observed.pointer("/services/0").unwrap();
    assert_eq!(service["status_error"], Value::from("placement is missing"));
    assert_eq!(service["slots"], Value::Array(Vec::new()));
}

#[test]
fn wait_stops_at_once_when_torii_refuses_the_reader() {
    let (dir, _) = service_fixture("wait_refused", InitTemplate::HttpService);
    let (path, _) = saved_release(&dir, &soracloud_fixture_key_pair(0x47));
    for status in ["401 Unauthorized", "403 Forbidden", "404 Not Found"] {
        let server = MockHttpServer::start(refusal(status, "refused"));
        let error = parse_wait(&path, &server.base_url, "60")
            .unwrap()
            .execute()
            .unwrap_err();
        assert!(format!("{error:#}").contains(&status[..3]), "{error:#}");
        assert_eq!(server.requests().len(), 1);
    }
}

#[test]
fn wait_ignores_previous_healthy_revision_until_the_submitted_revision_is_ready() {
    let (dir, _) = service_fixture("wait_readiness", InitTemplate::HttpService);
    let path = receipt_path(&dir);
    let key = soracloud_fixture_key_pair(0x44);
    let authority = AccountId::new(key.public_key().clone());
    install_mock_submission_config(&authority, &key);
    let mut source = canonical_taira_inrou_source_fixture();
    source.service.service_name = "echo_console".parse().unwrap();
    source.service.replicas = NonZeroU16::new(1).unwrap();
    source.service.rollout.max_unavailable_replicas = 1;
    let bundle = admit_taira_inrou_source(source);
    let revision = readiness::ExpectedInrouRevision::new(
        &bundle,
        &SoraServiceMutationPreconditionV1::ServiceAbsent,
    )
    .unwrap();
    wait::ReceiptOutput::prepare(Some(&path), true)
        .unwrap()
        .unwrap()
        .save(
            &mock_soracloud_submission_receipt(&authority, &key),
            None,
            vec![revision.clone()],
        )
        .unwrap();

    let previous =
        mock_prior_service_status(&dir, &mock_control_plane_status_payload(&["echo_console"]));
    let mut current = previous.clone();
    let entry = current.pointer_mut("/control_plane/services/0").unwrap();
    *entry.pointer_mut("/current_version").unwrap() =
        json::to_value(&bundle.service.service_version).unwrap();
    *entry
        .pointer_mut("/inrou_placement/service_version")
        .unwrap() = json::to_value(&bundle.service.service_version).unwrap();
    for path in ["/latest_revision", "/inrou_readiness"] {
        let revision = entry.pointer_mut(path).unwrap();
        *revision.pointer_mut("/service_version").unwrap() =
            json::to_value(&bundle.service.service_version).unwrap();
        *revision.pointer_mut("/service_manifest_hash").unwrap() =
            json::to_value(&bundle.service_manifest_hash()).unwrap();
        *revision.pointer_mut("/container_manifest_hash").unwrap() =
            json::to_value(&bundle.container_manifest_hash()).unwrap();
    }
    let routes = |payload: &Value| {
        BTreeMap::from([(
            "/v1/soracloud/status".to_owned(),
            MockHttpResponse::json(json::to_vec(payload).unwrap()),
        )])
    };
    let server =
        MockHttpServer::start_with_mutation_transition(routes(&current), routes(&previous), None);
    let observed = observe_release(&server, &path, true);
    // The previous revision, the state of the transaction, and then the release.
    assert_eq!(server.requests().len(), 3);
    assert_eq!(
        observed
            .pointer("/services/0/healthy_replicas")
            .and_then(Value::as_u64),
        Some(1)
    );

    // A healthy service and the right app version cannot confirm a different manifest.
    let mut apps = app_infra_status_fixture();
    let app_route = "/v1/soracloud/apps/status".to_owned();
    let previous_app = MockHttpResponse::json(json::to_vec(&apps).unwrap());
    let app = &mut apps.apps[0];
    app.manifest.services = vec![build_app_infra_service_ref(&bundle)];
    app.current_manifest_hash = app.manifest.manifest_hash();
    apps.recent_audit_events[0].app_manifest_hash = app.current_manifest_hash;
    let app_path = path.with_file_name("app.json");
    wait::ReceiptOutput::prepare(Some(&app_path), true)
        .unwrap()
        .unwrap()
        .save(
            &mock_soracloud_submission_receipt(&authority, &key),
            Some(&app.manifest),
            vec![revision],
        )
        .unwrap();
    let mut committed = routes(&current);
    committed.insert(
        app_route.clone(),
        MockHttpResponse::json(json::to_vec(&apps).unwrap()),
    );
    let server = MockHttpServer::start_with_mutation_transition(
        committed,
        BTreeMap::from([(app_route, previous_app)]),
        None,
    );
    let observed = observe_release(&server, &app_path, true);
    assert_eq!(observed["app_revision_confirmed"], Value::from(true));
    assert_eq!(server.requests().len(), 5);
}

#[test]
fn wait_ends_when_the_network_refused_the_transaction() {
    let (dir, _) = service_fixture("wait_transaction", InitTemplate::HttpService);
    let (path, ready) = saved_release(&dir, &soracloud_fixture_key_pair(0x49));
    let mut payload: Value = json::from_slice(&ready.body).unwrap();
    let control_plane = payload.pointer_mut("/control_plane").unwrap();
    *control_plane.pointer_mut("/services").unwrap() = Value::Array(Vec::new());
    *control_plane.pointer_mut("/service_count").unwrap() = Value::from(0_u64);
    let receipt: Value = json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let hash: Hash = json::from_value(
        receipt
            .pointer("/release/submission/submitted_tx_hash")
            .unwrap()
            .clone(),
    )
    .unwrap();
    let hash = HashOf::<SignedTransaction>::from_untyped_unchecked(hash).to_string();
    for (kind, resolved_from, ends) in [
        ("Rejected", "state", true),
        ("Expired", "state", true),
        // A queue verdict of one node is not final: another node may still commit it.
        ("Rejected", "queue", false),
        ("Queued", "queue", false),
    ] {
        let status = PipelineTransactionStatusResponse::new(
            hash.clone(),
            iroha_torii_shared::PipelineTransactionStatus {
                kind: kind.to_owned(),
                block_height: (resolved_from == "state").then_some(7),
            },
            "global".to_owned(),
            resolved_from.to_owned(),
        );
        let server = MockHttpServer::start(BTreeMap::from([
            (
                "/v1/soracloud/status".to_owned(),
                MockHttpResponse::json(json::to_vec(&payload).unwrap()),
            ),
            (
                format!("/v1/pipeline/transactions/status?hash={hash}&scope=global"),
                MockHttpResponse::json(json::to_vec(&status).unwrap()),
            ),
        ]));
        let output = parse_wait(&path, &server.base_url, if ends { "60" } else { "1" })
            .unwrap()
            .execute()
            .unwrap();
        let output = json::to_value(&output).unwrap();
        assert_eq!(output["ready"], Value::from(false), "{kind}");
        assert_eq!(output["timed_out"], Value::from(!ends), "{kind}");
        let shown = (ends || kind == "Queued").then_some(kind);
        assert_eq!(
            output["transaction_state"],
            shown.map_or(Value::Null, Value::from)
        );
        if ends {
            assert_eq!(server.requests().len(), 2, "{kind} ends the wait at once");
        }
    }
}

#[test]
fn wait_ends_when_a_later_change_replaced_the_committed_release() {
    let (dir, _) = service_fixture("wait_replaced", InitTemplate::HttpService);
    let (path, ready) = saved_release(&dir, &soracloud_fixture_key_pair(0x4A));
    let mut payload: Value = json::from_slice(&ready.body).unwrap();
    for report in ["latest_revision", "inrou_readiness"] {
        *payload
            .pointer_mut(&format!(
                "/control_plane/services/0/{report}/process_generation"
            ))
            .unwrap() = Value::from(2_u64);
    }
    let receipt: Value = json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let hash: Hash = json::from_value(
        receipt
            .pointer("/release/submission/submitted_tx_hash")
            .unwrap()
            .clone(),
    )
    .unwrap();
    let hash = HashOf::<SignedTransaction>::from_untyped_unchecked(hash).to_string();
    // Without the committed state, the later revision may be what made the transaction fail.
    for (resolved_from, ends) in [("state", true), ("queue", false)] {
        let status = PipelineTransactionStatusResponse::new(
            hash.clone(),
            iroha_torii_shared::PipelineTransactionStatus {
                kind: "Applied".to_owned(),
                block_height: ends.then_some(7),
            },
            "global".to_owned(),
            resolved_from.to_owned(),
        );
        let server = MockHttpServer::start(BTreeMap::from([
            (
                "/v1/soracloud/status".to_owned(),
                MockHttpResponse::json(json::to_vec(&payload).unwrap()),
            ),
            (
                format!("/v1/pipeline/transactions/status?hash={hash}&scope=global"),
                MockHttpResponse::json(json::to_vec(&status).unwrap()),
            ),
        ]));
        let output = parse_wait(&path, &server.base_url, if ends { "60" } else { "1" })
            .unwrap()
            .execute()
            .unwrap();
        let output = json::to_value(&output).unwrap();
        assert_eq!(output["ready"], Value::from(false));
        assert_eq!(output["replaced"], Value::from(ends));
        assert_eq!(output["timed_out"], Value::from(!ends));
        assert_eq!(
            output.pointer("/services/0/replaced_by_generation"),
            Some(&Value::from(2_u64))
        );
        if ends {
            assert_eq!(
                server.requests().len(),
                2,
                "a replaced release ends the wait at once"
            );
        }
    }
}
