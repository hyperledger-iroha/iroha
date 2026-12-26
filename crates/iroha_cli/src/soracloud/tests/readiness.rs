//! Distinguish exact current Inrou health from placement and prior-revision health.
use super::*;

/// Apply the signed app identity to the mock ledger while retaining independently
/// configured healthy counts. A mocked 2xx route alone must never complete release.
pub(super) fn mock_commit_app_status(routes: &mut BTreeMap<String, MockHttpResponse>, body: &[u8]) {
    let request: SignedAppInfraRequest = json::from_slice(body).unwrap();
    // Core assigns generation 1 to a new service and the next one to an upgrade.
    let generations = request
        .deploy_services
        .iter()
        .chain(&request.upgrade_services)
        .map(|service| {
            let generation = match &service.precondition {
                SoraServiceMutationPreconditionV1::ServiceAbsent => 1,
                SoraServiceMutationPreconditionV1::ExactCurrentRevision(current) => {
                    current.process_generation + 1
                }
            };
            (
                service.bundle.service.service_name.to_string(),
                Value::from(generation),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let manifest = request.manifest;
    let app_name = manifest.app_name.to_string();
    let Some(route) = routes.get_mut(&format!("/v1/soracloud/apps/{app_name}/status")) else {
        return;
    };
    let mut apps = app_infra_status_fixture_for_name(&app_name);
    let state = &mut apps.apps[0];
    state.current_manifest_hash = manifest.manifest_hash();
    state.current_app_version.clone_from(&manifest.app_version);
    let event = &mut apps.recent_audit_events[0];
    event.to_version.clone_from(&manifest.app_version);
    event.app_manifest_hash = state.current_manifest_hash;
    event.service_count = u32::try_from(manifest.services.len()).unwrap();
    state.manifest = manifest;
    apps.validate().unwrap();
    route.body = json::to_vec(&apps).unwrap();
    let aggregate = route.clone();
    routes.insert("/v1/soracloud/apps/status".to_owned(), aggregate);
    let status = routes.get_mut("/v1/soracloud/status").unwrap();
    // An unavailable service status must reach the client exactly as configured.
    if status.status != "200 OK" {
        return;
    }
    let mut payload: Value = json::from_slice(&status.body).unwrap();
    for entry in payload
        .pointer_mut("/control_plane/services")
        .unwrap()
        .as_array_mut()
        .unwrap()
    {
        let Some(reference) = apps.apps[0].manifest.services.iter().find(|reference| {
            entry.get("service_name").and_then(Value::as_str)
                == Some(reference.service_name.as_ref())
        }) else {
            continue;
        };
        *entry.pointer_mut("/current_version").unwrap() =
            json::to_value(&reference.service_version).unwrap();
        if let Some(version) = entry.pointer_mut("/inrou_placement/service_version") {
            *version = json::to_value(&reference.service_version).unwrap();
        }
        for path in ["/latest_revision", "/inrou_readiness"] {
            if let Some(object) = entry.pointer_mut(path).and_then(Value::as_object_mut) {
                object.insert(
                    "process_generation".into(),
                    generations[reference.service_name.as_ref()].clone(),
                );
                object.insert(
                    "service_version".into(),
                    json::to_value(&reference.service_version).unwrap(),
                );
                object.insert(
                    "service_manifest_hash".into(),
                    json::to_value(&reference.service_manifest_hash).unwrap(),
                );
                object.insert(
                    "container_manifest_hash".into(),
                    json::to_value(&reference.container_manifest_hash).unwrap(),
                );
            }
        }
    }
    status.body = json::to_vec(&payload).unwrap();
}

#[test]
fn inrou_readiness_requires_available_lease_slots_only_for_positive_health() {
    use iroha::data_model::soracloud::SoraInrouReplicaHostAvailabilityV1;

    let (dir, _) = service_fixture("inrou_readiness_slots", InitTemplate::HttpService);
    let payload =
        mock_prior_service_status(&dir, &mock_control_plane_status_payload(&["echo_console"]));
    let (_, mut snapshot) = decode_network_control_plane_snapshot(&payload).unwrap();
    let status = &mut snapshot.services[0];
    assert!(status.inrou_requirements.is_none());
    status.inrou_placement.as_mut().unwrap().placements[0].host_availability =
        SoraInrouReplicaHostAvailabilityV1::Unavailable;
    let error = status.validate_inrou_readiness().unwrap_err();
    assert!(error.to_string().contains("available slots"), "{error}");
    status.inrou_placement = None;
    assert!(status.validate_inrou_readiness().is_err());
    let report = status.inrou_readiness.as_mut().unwrap();
    report.ready = false;
    report.healthy_replicas = 0;
    status
        .validate_inrou_readiness()
        .expect("awaiting first placement");
    status.latest_revision.as_mut().unwrap().replicas = 2;
    assert!(status.validate_inrou_readiness().is_err());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn inrou_readiness_requires_exact_current_revision_generation_and_counts() {
    let (dir, _) = service_fixture("inrou_readiness", InitTemplate::HttpService);
    let payload =
        mock_prior_service_status(&dir, &mock_control_plane_status_payload(&["echo_console"]));
    decode_network_control_plane_snapshot(&payload).unwrap();
    for (field, replacement) in [
        ("service_version", Value::from("unexpected")),
        (
            "service_manifest_hash",
            json::to_value(&Hash::new(b"another service")).unwrap(),
        ),
        (
            "container_manifest_hash",
            json::to_value(&Hash::new(b"another container")).unwrap(),
        ),
        ("process_generation", Value::from(2_u64)),
        ("desired_replicas", Value::from(0_u64)),
        ("healthy_replicas", Value::from(2_u64)),
        ("healthy_replicas", Value::from(0_u64)),
        ("ready", Value::from(false)),
    ] {
        let mut invalid = payload.clone();
        *invalid
            .pointer_mut(&format!(
                "/control_plane/services/0/inrou_readiness/{field}"
            ))
            .unwrap() = replacement;
        assert!(
            decode_network_control_plane_snapshot(&invalid).is_err(),
            "{field}"
        );
    }
    let mut missing = payload.clone();
    missing
        .pointer_mut("/control_plane/services/0")
        .unwrap()
        .as_object_mut()
        .unwrap()
        .remove("inrou_readiness");
    assert!(decode_network_control_plane_snapshot(&missing).is_err());
    for (field, replacement) in [
        ("authoritative_state/replica_count", Value::from(2_u64)),
        (
            "effective_status",
            json::to_value(&SoraServiceLeaseStatusV1::Exhausted).unwrap(),
        ),
        (
            "remaining_runtime_balance",
            json::to_value(&"0".parse::<Quantity>().unwrap()).unwrap(),
        ),
    ] {
        let mut invalid = payload.clone();
        *invalid
            .pointer_mut(&format!("/control_plane/services/0/service_lease/{field}"))
            .unwrap() = replacement;
        assert!(
            decode_network_control_plane_snapshot(&invalid).is_err(),
            "healthy replicas require a matching active lease with remaining quota: {field}"
        );
    }
}

#[test]
fn app_status_does_not_skip_a_committed_inrou_service_missing_from_the_workspace() {
    let (dir, _) = split_app_fixture("split_app_stale_status");
    let mut apps = app_infra_status_fixture_for_name("travel_ops");
    let app = &mut apps.apps[0];
    app.manifest.app_version = "2.0.0".to_owned();
    app.manifest.services = vec![build_app_infra_service_ref(
        &canonical_taira_inrou_bundle_fixture(),
    )];
    app.current_app_version
        .clone_from(&app.manifest.app_version);
    app.current_manifest_hash = app.manifest.manifest_hash();
    let event = &mut apps.recent_audit_events[0];
    event.to_version.clone_from(&app.current_app_version);
    event.app_manifest_hash = app.current_manifest_hash;
    apps.validate().unwrap();
    let status = mock_control_plane_status_payload(&["travel-ops_live", "travel-ops_vault"]);
    let server = MockHttpServer::start(BTreeMap::from([
        (
            "/v1/soracloud/apps/travel_ops/status".to_owned(),
            MockHttpResponse::json(json::to_vec(&apps).unwrap()),
        ),
        (
            "/v1/soracloud/status".to_owned(),
            MockHttpResponse::json(json::to_vec(&status).unwrap()),
        ),
    ]));
    install_mock_protected_read_signer();
    let output = AppStatusArgs {
        manifest: dir.join("app_manifest.json"),
        torii_url: Some(server.base_url.clone()),
        api_token: None,
        api_token_file: None,
        timeout_secs: 5,
    }
    .run()
    .unwrap();
    assert!(!output.report.ok);
    let blockers = output.report.blockers.join(" ");
    assert!(blockers.contains("committed Inrou service `taira_inrou_canary`"));
    assert!(blockers.contains("requested app version"));
}

#[test]
fn inrou_readiness_distinguishes_committed_pending_from_ready_and_superseded() {
    let (dir, _) = service_fixture("inrou_readiness_reconciliation", InitTemplate::HttpService);
    let mut payload =
        mock_prior_service_status(&dir, &mock_control_plane_status_payload(&["echo_console"]));
    let mut source = canonical_taira_inrou_source_fixture();
    source.service.service_name = "echo_console".parse().unwrap();
    source.service.replicas = NonZeroU16::new(1).unwrap();
    source.service.rollout.max_unavailable_replicas = 1;
    let mut bundle = admit_taira_inrou_source(source);
    let status = payload.pointer_mut("/control_plane/services/0").unwrap();
    *status.pointer_mut("/current_version").unwrap() =
        json::to_value(&bundle.service.service_version).unwrap();
    *status
        .pointer_mut("/inrou_placement/service_version")
        .unwrap() = json::to_value(&bundle.service.service_version).unwrap();
    for path in ["/latest_revision", "/inrou_readiness"] {
        let object = status.pointer_mut(path).unwrap().as_object_mut().unwrap();
        object.insert(
            "service_version".into(),
            json::to_value(&bundle.service.service_version).unwrap(),
        );
        object.insert(
            "service_manifest_hash".into(),
            json::to_value(&bundle.service_manifest_hash()).unwrap(),
        );
        object.insert(
            "container_manifest_hash".into(),
            json::to_value(&bundle.container_manifest_hash()).unwrap(),
        );
    }
    readiness::validate_projection(status).unwrap();
    assert_eq!(
        readiness::ExpectedInrouRevision::new(
            &bundle,
            &SoraServiceMutationPreconditionV1::ServiceAbsent
        )
        .unwrap()
        .deployment_status(status)
        .unwrap(),
        "ready"
    );
    let upgraded = readiness::ExpectedInrouRevision::new(
        &bundle,
        &SoraServiceMutationPreconditionV1::ExactCurrentRevision(
            SoraServiceExactCurrentRevisionPreconditionV1 {
                service_version: "prior".to_owned(),
                service_manifest_hash: Hash::new(b"prior service"),
                container_manifest_hash: Hash::new(b"prior container"),
                process_generation: 1,
                config_generation: 0,
                secret_generation: 0,
            },
        ),
    )
    .unwrap();
    assert_eq!(
        upgraded.deployment_status(status).unwrap(),
        "revision_unconfirmed"
    );
    let mut next = status.clone();
    for path in [
        "/latest_revision/process_generation",
        "/inrou_readiness/process_generation",
    ] {
        *next.pointer_mut(path).unwrap() = Value::from(2_u64);
    }
    readiness::validate_projection(&next).unwrap();
    assert_eq!(upgraded.deployment_status(&next).unwrap(), "ready");
    let deployed = readiness::ExpectedInrouRevision::new(
        &bundle,
        &SoraServiceMutationPreconditionV1::ServiceAbsent,
    )
    .unwrap();
    let mut app = app_infra_status_fixture().apps.remove(0).manifest;
    app.services = vec![build_app_infra_service_ref(&bundle)];
    let restarted = json::from_value::<ServiceStatusOutput>(next).unwrap();
    assert!(readiness::app_blocker(&bundle.service, &app, &restarted, None).is_none());
    assert!(
        readiness::app_blocker(&bundle.service, &app, &restarted, Some(&[deployed]))
            .unwrap()
            .contains("process generation 2, expected 1")
    );
    assert!(
        readiness::app_blocker(&bundle.service, &app, &restarted, Some(&[upgraded])).is_none(),
        "an upgraded service is ready at the next process generation"
    );
    assert!(
        readiness::app_blocker(&bundle.service, &app, &restarted, Some(&[]))
            .unwrap()
            .contains("was not submitted")
    );
    let live = json::from_value::<ServiceStatusOutput>(status.clone()).unwrap();
    assert!(readiness::app_blocker(&bundle.service, &app, &live, None).is_none());
    *status
        .pointer_mut("/inrou_readiness/healthy_replicas")
        .unwrap() = Value::from(0_u64);
    *status.pointer_mut("/inrou_readiness/ready").unwrap() = Value::from(false);
    readiness::validate_projection(status).unwrap();
    assert_eq!(
        readiness::ExpectedInrouRevision::new(
            &bundle,
            &SoraServiceMutationPreconditionV1::ServiceAbsent
        )
        .unwrap()
        .deployment_status(status)
        .unwrap(),
        "committed_pending_readiness"
    );
    let live = json::from_value::<ServiceStatusOutput>(status.clone()).unwrap();
    assert!(
        readiness::app_blocker(&bundle.service, &app, &live, None)
            .unwrap()
            .contains("0/1")
    );
    // The mutation is submitted by now, so a status without a report must not end in an error.
    let absent = readiness::ExpectedInrouRevision::new(
        &bundle,
        &SoraServiceMutationPreconditionV1::ServiceAbsent,
    )
    .unwrap();
    let mut unreported = status.clone();
    *unreported.pointer_mut("/inrou_readiness").unwrap() = Value::Null;
    assert_eq!(
        absent.deployment_status(&unreported).unwrap(),
        "revision_unconfirmed"
    );
    *unreported.pointer_mut("/inrou_readiness").unwrap() = Value::from("ready");
    let _ = absent
        .deployment_status(&unreported)
        .expect_err("a malformed report is not an absent one");
    bundle.service.service_version.push_str("-new");
    assert_eq!(
        readiness::ExpectedInrouRevision::new(
            &bundle,
            &SoraServiceMutationPreconditionV1::ServiceAbsent
        )
        .unwrap()
        .deployment_status(status)
        .unwrap(),
        "revision_unconfirmed"
    );
    assert!(readiness::app_blocker(&bundle.service, &app, &live, None).is_some());
}
