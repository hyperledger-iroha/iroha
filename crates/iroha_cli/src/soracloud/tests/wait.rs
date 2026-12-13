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
    assert!(reads.iter().all(|request| request.method == "GET"
        && matches!(
            request.path.as_str(),
            "/v1/soracloud/status" | "/v1/soracloud/apps/status"
        )));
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
    assert_eq!(server.requests().len(), 2);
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
    assert_eq!(server.requests().len(), 4);
}
