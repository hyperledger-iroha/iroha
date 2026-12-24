//! A release that admission would refuse stops before its first pin. An allowed one keeps the
//! deployed guest platform. Rollback and unconfirmed submissions leave a receipt for `wait`.
use super::publisher_tests::{PublisherContext, parse, sponsor};
use super::*;

const SERVICE: &str = "echo_console";
const STATUS: &str = "/v1/soracloud/status";
/// Epoch of a release that follows the one at `test_sorafs_retention_epoch()`.
#[cfg(unix)]
const LATER_EPOCH: &str = "2100000000";

fn page(value: &Value) -> MockHttpResponse {
    MockHttpResponse::json(json::to_vec(value).unwrap())
}

/// Status of the workspace's own service, deployed as `0.9.0` by `key`.
fn deployed_status(dir: &Path, key: &KeyPair) -> Value {
    let mut status = mock_prior_service_status(dir, &mock_control_plane_status_payload(&[SERVICE]));
    availability_tests::advertise_fixture(dir, key, &mut status);
    status
}

fn status_server(status: &Value) -> MockHttpServer {
    MockHttpServer::start(BTreeMap::from([(STATUS.to_owned(), page(status))]))
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// Run one Soracloud command line as `key`, and return its single result.
fn run(key: &KeyPair, args: &[&str]) -> Result<Value> {
    install_mock_submission_config(&AccountId::new(key.public_key().clone()), key);
    let mut context = PublisherContext::new(key, Some(sponsor()));
    parse(args).run(&mut context)?;
    let [output] = context.printed.as_slice() else {
        panic!("one result expected, got {}", context.printed.len())
    };
    Ok(output.clone())
}

struct Workspace {
    dir: PathBuf,
    container: PathBuf,
    service: PathBuf,
    bundle: PathBuf,
}

impl Workspace {
    fn http(name: &str) -> Self {
        let (dir, _) = service_fixture(name, InitTemplate::HttpService);
        let bundle = prepare_http_service_bundle(&dir, "guest");
        Self::new(dir, bundle)
    }

    fn new(dir: PathBuf, bundle: PathBuf) -> Self {
        Self {
            container: dir.join("container_manifest.json"),
            service: dir.join("service_manifest.json"),
            dir,
            bundle,
        }
    }

    fn release(
        &self,
        command: &str,
        key: &KeyPair,
        epoch: &str,
        torii: &str,
        extra: &[&str],
    ) -> Result<Value> {
        let mut args = vec![
            "service",
            command,
            "--container",
            text(&self.container),
            "--service",
            text(&self.service),
            "--bundle-file",
            text(&self.bundle),
            "--sorafs-retention-epoch",
            epoch,
            "--torii-url",
            torii,
            "--timeout-secs",
            "5",
        ];
        args.extend(extra);
        run(key, &args)
    }

    #[cfg(unix)]
    fn preseed(
        &self,
        label: &str,
        key: &KeyPair,
        epoch: &str,
        torii: Option<&str>,
    ) -> Result<(PathBuf, Value)> {
        let receipt = test_inrou_preseed_receipt_output(&self.dir, label);
        let (helper, digest) = test_inrou_preseed_helper(&self.dir);
        let targets = test_inrou_preseed_targets(&self.dir)
            .iter()
            .map(|target| {
                format!(
                    "{},{},{}",
                    target.validator_account_id,
                    target.peer_id,
                    target.data_dir.display()
                )
            })
            .collect::<Vec<_>>();
        let capacity = test_inrou_preseed_capacity().unwrap().to_string();
        let mut args = vec![
            "service",
            "preseed",
            "--container",
            text(&self.container),
            "--service",
            text(&self.service),
            "--bundle-file",
            text(&self.bundle),
            "--sorafs-retention-epoch",
            epoch,
            "--inrou-preseed-max-capacity-bytes",
            &capacity,
            "--inrou-preseed-helper",
            text(helper.as_deref().unwrap()),
            "--inrou-preseed-helper-sha256",
            digest.as_deref().unwrap(),
            "--receipt-out",
            text(&receipt),
        ];
        for target in &targets {
            args.extend(["--inrou-preseed-target", target]);
        }
        if let Some(url) = torii {
            args.extend(["--torii-url", url]);
        }
        let output = run(key, &args)?;
        Ok((receipt, output))
    }

    fn edit_service(&self, edit: impl FnOnce(&mut SoraServiceManifestV1)) {
        let mut service: SoraServiceManifestV1 = load_json(&self.service).unwrap();
        edit(&mut service);
        write_json(&self.service, &service).unwrap();
    }

    fn edit_container(&self, edit: impl FnOnce(&mut UnpublishedContainerManifestV1)) {
        let mut container: UnpublishedContainerManifestV1 = load_json(&self.container).unwrap();
        edit(&mut container);
        write_json(&self.container, &container).unwrap();
        SyncManifestsArgs {
            app_manifest: None,
            container: Some(self.container.clone()),
            service: Some(self.service.clone()),
            bundle_file: Some(self.bundle.clone()),
        }
        .run()
        .unwrap();
    }
}

fn assert_only_reads(server: &MockHttpServer) {
    let requests = server.requests();
    assert!(!requests.is_empty());
    for request in requests {
        assert!(
            request.method == "GET" || request.path.ends_with(MOCK_PERMISSIONS_ROUTE),
            "{} {}",
            request.method,
            request.path
        );
    }
}

#[cfg(unix)]
#[test]
fn upgrade_keeps_the_deployed_guest_for_a_later_epoch_and_another_publisher() {
    let workspace = Workspace::http("revision_guest_kept");
    let deployer = soracloud_fixture_key_pair(0x61);
    let publisher = soracloud_fixture_key_pair(0x62);
    let deployed = deployed_status(&workspace.dir, &deployer);
    let deployed_guests = deployed
        .pointer("/control_plane/services/0/inrou_requirements/guest_platform")
        .unwrap()
        .clone();
    let server = mock_bundle_mutation_server(
        &workspace.dir,
        Some(&deployer),
        "/v1/soracloud/upgrade",
        &mock_soracloud_draft_response(
            "/v1/soracloud/upgrade",
            &AccountId::new(publisher.public_key().clone()),
            &publisher,
        ),
        &mock_control_plane_status_payload(&[SERVICE]),
        "encode pin response",
        "encode draft response",
    );
    let (receipt, plan) = workspace
        .preseed("kept", &publisher, LATER_EPOCH, Some(&server.base_url))
        .unwrap();
    let guests = plan["guests"].as_array().unwrap();
    assert_eq!(guests.len(), 2);
    let platform: SoraInrouManifestV1 = json::from_value(deployed_guests).unwrap();
    for guest in guests {
        assert_eq!(guest["service_name"], Value::from(SERVICE));
        assert_eq!(guest["kept_from_deployed_revision"], Value::from(true));
        let image = platform
            .guest_images
            .iter()
            .find(|(isa, _)| guest["guest_isa"].as_str() == Some(isa.as_str()))
            .map(|(_, image)| &image.published_artifact)
            .unwrap();
        assert_eq!(guest["content_cid"], Value::from(&*image.content_cid));
        assert_eq!(
            guest["host_config"],
            Value::from(format!(
                "[soracloud_runtime.inrou]\ntrusted_guest_manifest_digest_hex = \"{}\"\ntrusted_guest_content_cid = \"{}\"\n",
                image.manifest_digest_hex, image.content_cid
            ))
        );
    }
    workspace
        .release(
            "upgrade",
            &publisher,
            LATER_EPOCH,
            &server.base_url,
            &["--inrou-preseed-receipt", text(&receipt)],
        )
        .unwrap();
    let requests = server.requests();
    let submitted = requests
        .iter()
        .find(|request| request.path == "/v1/soracloud/upgrade")
        .expect("the upgrade is submitted");
    let submitted: SignedBundleRequest = json::from_slice(&submitted.body).unwrap();
    assert_eq!(submitted.bundle.container.inrou.as_ref(), Some(&platform));
    let pinned = requests
        .iter()
        .filter_map(mock_sorafs_pin_registration)
        .map(|pin| pin.manifest_digest_hex)
        .collect::<BTreeSet<_>>();
    assert!(!pinned.is_empty(), "the new service bundle is pinned");
    for image in platform.guest_images.values() {
        assert!(!pinned.contains(&image.published_artifact.manifest_digest_hex));
    }
}

#[cfg(unix)]
#[test]
fn changed_guest_bytes_stop_before_preseed_and_before_the_first_pin() {
    let workspace = Workspace::http("revision_guest_changed");
    let key = soracloud_fixture_key_pair(0x63);
    let server = status_server(&deployed_status(&workspace.dir, &key));
    install_mock_submission_config(&AccountId::new(key.public_key().clone()), &key);
    let receipt = qualify_test_inrou_service(
        &workspace.dir,
        &workspace.bundle,
        &key,
        "changed",
        Some(&server.base_url),
    );
    write_test_inrou_guest_images(&workspace.dir.join("http-service/inrou"), "another guest");
    let refusals = [
        workspace
            .preseed("changed-again", &key, "2000000000", Some(&server.base_url))
            .unwrap_err(),
        workspace
            .release(
                "upgrade",
                &key,
                "2000000000",
                &server.base_url,
                &["--inrou-preseed-receipt", text(&receipt)],
            )
            .unwrap_err(),
    ];
    for error in refusals {
        let error = format!("{error:#}");
        assert!(error.contains("must keep its"), "{error}");
        assert!(error.contains("deploy the new image as a service with another name"));
    }
    assert!(
        !workspace
            .dir
            .join("changed-again-inrou-qualification/qualification.json")
            .exists()
    );
    assert_only_reads(&server);
}

#[test]
fn a_reused_version_is_refused_before_the_first_pin() {
    let workspace = Workspace::http("revision_reused_version");
    let key = soracloud_fixture_key_pair(0x64);
    let mut status = deployed_status(&workspace.dir, &key);
    // `1.0.0` ran before the service was rolled back to `0.9.0`.
    let revision = status
        .pointer("/control_plane/services/0/latest_revision")
        .unwrap()
        .clone();
    let field = |name: &str| revision.get(name).unwrap().clone();
    let event = norito::json!({
        "sequence": 2,
        "action": {"action": "Rollback", "value": null},
        "service_name": SERVICE,
        "from_version": "1.0.0",
        "to_version": "0.9.0",
        "service_manifest_hash": (field("service_manifest_hash")),
        "container_manifest_hash": (field("container_manifest_hash")),
        "process_generation": 3,
        "config_generation": 0,
        "secret_generation": 0,
        "config_snapshot_hash": (Hash::new(b"configs")),
        "secret_snapshot_hash": (Hash::new(b"secrets")),
        "binding_name": null,
        "state_key": null,
        "config_mutations": [],
        "secret_mutations": [],
        "governance_tx_hash": null,
        "rollout_state": null,
        "policy_name": null,
        "policy_snapshot_hash": null,
        "jurisdiction_tag": null,
        "consent_evidence_hash": null,
        "break_glass": null,
        "break_glass_reason": null,
        "lease_usage": null,
        "service_lease_commitment": null,
        "lease_reporting_epoch_rollover": null,
        "signed_by": (key.public_key().to_string())
    });
    *status
        .pointer_mut("/control_plane/recent_audit_events")
        .unwrap() = Value::Array(vec![event]);
    *status
        .pointer_mut("/control_plane/audit_event_count")
        .unwrap() = Value::from(1_u64);
    let server = status_server(&status);
    let (_, snapshot) = decode_network_control_plane_snapshot(&status).unwrap();
    let bundle = UnpublishedDeploymentBundleV1 {
        container: load_json(&workspace.container).unwrap(),
        service: load_json(&workspace.service).unwrap(),
    };
    let deployed = revision::Deployed::find(&snapshot, &SERVICE.parse().unwrap())
        .unwrap()
        .unwrap();
    let error = format!("{:#}", deployed.check(&bundle).unwrap_err());
    assert!(error.contains("already has a revision `1.0.0`"), "{error}");
    #[cfg(unix)]
    {
        let error = workspace
            .preseed("reused", &key, "2000000000", Some(&server.base_url))
            .unwrap_err();
        assert!(format!("{error:#}").contains("never deployed"), "{error:#}");
        assert_only_reads(&server);
    }
    drop(server);
}

/// An IVM workspace whose deployed revision is its own manifest pair as `0.9.0`.
fn ivm_workspace(name: &str) -> (Workspace, Value) {
    let (dir, _) = service_fixture(name, InitTemplate::Baseline);
    let bundle = dir.join("service.to");
    fs::write(&bundle, b"ivm service bundle").unwrap();
    let workspace = Workspace::new(dir, bundle);
    workspace.edit_container(|_| {});
    let status = mock_prior_service_status(
        &workspace.dir,
        &mock_control_plane_status_payload(&[SERVICE]),
    );
    (workspace, status)
}

#[test]
fn an_ivm_upgrade_with_other_state_bindings_is_refused_before_the_first_pin() {
    let (workspace, status) = ivm_workspace("revision_ivm_bindings");
    let key = soracloud_fixture_key_pair(0x65);
    let server = status_server(&status);
    workspace.edit_service(|service| {
        let mut binding = service
            .state_bindings
            .first()
            .cloned()
            .unwrap_or_else(|| fixture_service().state_bindings[0].clone());
        binding.binding_name = "another_binding".parse().unwrap();
        binding.key_prefix = "/another".to_owned();
        service.state_bindings.push(binding);
    });
    let error = workspace
        .release("upgrade", &key, "2000000000", &server.base_url, &[])
        .unwrap_err();
    let error = format!("{error:#}");
    assert!(
        error.contains("cannot upgrade service `echo_console`"),
        "{error}"
    );
    assert!(
        error.contains("cannot change durable state-binding contracts"),
        "{error}"
    );
    assert_only_reads(&server);
}

#[test]
fn a_service_with_inconsistent_ledger_state_is_not_treated_as_absent() {
    let (workspace, _) = ivm_workspace("revision_ledger_error");
    let key = soracloud_fixture_key_pair(0x66);
    let mut status = mock_control_plane_status_payload(&[]);
    *status.pointer_mut("/control_plane/service_errors").unwrap() = norito::json!([
        {"service_name": SERVICE, "error": "current revision is missing"},
        {"service_name": "another_service", "error": "unrelated"}
    ]);
    let server = status_server(&status);
    for command in ["deploy", "upgrade"] {
        let error = workspace
            .release(command, &key, "2000000000", &server.base_url, &[])
            .unwrap_err();
        let error = format!("{error:#}");
        assert!(error.contains("inconsistent ledger state"), "{error}");
        assert!(error.contains("current revision is missing"), "{error}");
    }
    assert_only_reads(&server);
    filter_soracloud_status_payload(&mut status, Some("another_service")).unwrap();
    let errors = status.pointer("/control_plane/service_errors").unwrap();
    assert_eq!(errors.as_array().unwrap().len(), 1);
}

#[test]
fn missing_required_material_is_refused_before_the_first_pin() {
    let (workspace, status) = ivm_workspace("revision_required_material");
    let key = soracloud_fixture_key_pair(0x67);
    workspace.edit_container(|container| {
        container.required_config_names =
            vec!["demo_config".to_owned(), "missing/config".to_owned()];
    });
    let stored = json::to_value(&service_config_status_fixture(SERVICE, "demo_config")).unwrap();
    let config_status = format!("/v1/soracloud/service/config/status?service_name={SERVICE}");
    let server = MockHttpServer::start(BTreeMap::from([
        (STATUS.to_owned(), page(&status)),
        (config_status, page(&stored)),
    ]));
    let error = workspace
        .release("upgrade", &key, "2000000000", &server.base_url, &[])
        .unwrap_err();
    let error = format!("{error:#}");
    assert!(error.contains("missing/config"), "{error}");
    assert!(
        !error.contains("demo_config"),
        "a stored value counts: {error}"
    );
    assert_only_reads(&server);

    let absent = status_server(&mock_control_plane_status_payload(&[]));
    let error = workspace
        .release("deploy", &key, "2000000000", &absent.base_url, &[])
        .unwrap_err();
    let error = format!("{error:#}");
    assert!(error.contains("demo_config, missing/config"), "{error}");
    assert_only_reads(&absent);
}

#[test]
fn material_names_need_one_file_layout() {
    let value = Json::from(norito::json!(true));
    let configs = BTreeMap::from([("app/mode".to_owned(), value)]);
    let secrets = BTreeMap::new();
    let materials = revision::Materials {
        configs: &configs,
        secrets: &secrets,
    };
    let mut container: UnpublishedContainerManifestV1 =
        canonical_taira_inrou_source_fixture().container;
    container.required_config_names = vec!["app".to_owned()];
    container.required_secret_names.clear();
    let stored = |names: &[&str]| {
        let names = names.iter().map(|name| (*name).to_owned()).collect();
        move || Ok(names)
    };
    let error = materials
        .check(&container, stored(&["app"]), stored(&[]))
        .unwrap_err();
    assert!(
        error.to_string().contains("parent of `app/mode`"),
        "{error}"
    );
    container.required_config_names = vec!["app/mode".to_owned()];
    materials
        .check(
            &container,
            || Err(eyre!("a complete release needs no stored names")),
            || Err(eyre!("no secret is required")),
        )
        .unwrap();
}

#[test]
fn a_publisher_without_permission_stops_before_the_first_pin() {
    let (workspace, status) = ivm_workspace("revision_permission");
    let key = soracloud_fixture_key_pair(0x68);
    let service: Name = SERVICE.parse().unwrap();
    let release = ServiceOperation::Release.token(&service);
    let config = ServiceOperation::Config.token(&service);
    let other = ServiceOperation::Release.token(&"other_service".parse().unwrap());
    let absent = mock_control_plane_status_payload(&[]);
    for (command, status, held) in [
        ("deploy", &absent, vec![]),
        // A release grant covers an existing service only.
        ("deploy", &absent, vec![release.clone(), config.clone()]),
        ("upgrade", &status, vec![]),
        ("upgrade", &status, vec![config.clone(), other]),
    ] {
        let server = MockHttpServer::start(BTreeMap::from([
            (STATUS.to_owned(), page(status)),
            (
                MOCK_PERMISSIONS_ROUTE.to_owned(),
                mock_permission_page(&held),
            ),
        ]));
        let error = workspace
            .release(command, &key, "2000000000", &server.base_url, &[])
            .unwrap_err();
        let error = format!("{error:#}");
        assert!(error.contains("may not release"), "{error}");
        assert!(error.contains("`CanManageSoracloud`"), "{error}");
        assert_eq!(
            error.contains("CanManageSoracloudService"),
            command == "upgrade",
            "{error}"
        );
        assert_only_reads(&server);
    }
}

#[test]
fn a_delegate_cannot_change_the_capacity_of_a_service_before_the_first_pin() {
    let (workspace, status) = ivm_workspace("revision_delegate_scope");
    let key = soracloud_fixture_key_pair(0x68);
    let (_, snapshot) = decode_network_control_plane_snapshot(&status).unwrap();
    let deployed = revision::Deployed::find(&snapshot, &SERVICE.parse().unwrap())
        .unwrap()
        .unwrap();
    let bundle = UnpublishedDeploymentBundleV1 {
        container: load_json(&workspace.container).unwrap(),
        service: load_json(&workspace.service).unwrap(),
    };
    let check = |authority, edit: &dyn Fn(&mut UnpublishedDeploymentBundleV1)| {
        let mut next = bundle.clone();
        edit(&mut next);
        deployed
            .check_scope(
                authority,
                &next.service,
                &next.container.capabilities,
                &next.container.resources,
            )
            .map_err(|error| error.to_string())
    };
    let (delegate, platform) = (
        revision::ReleaseAuthority::ServiceGrants,
        revision::ReleaseAuthority::Platform,
    );
    check(delegate, &|_| {}).expect("a delegate releases new code");
    let edits: [(&str, &dyn Fn(&mut UnpublishedDeploymentBundleV1)); 4] = [
        ("route", &|next| {
            next.service.route.as_mut().unwrap().path_prefix = "/api/next".to_owned();
        }),
        ("replicas", &|next| {
            next.service.replicas = next.service.replicas.checked_add(1).unwrap();
        }),
        ("resources", &|next| {
            let cpu = &mut next.container.resources.cpu_millis;
            *cpu = cpu.checked_add(1).unwrap();
        }),
        ("capabilities", &|next| {
            next.container.capabilities.allow_model_training ^= true;
        }),
    ];
    for (field, edit) in edits {
        let error = check(delegate, edit).unwrap_err();
        assert!(
            error.contains(&format!("changing its {field} needs")),
            "{error}"
        );
        check(platform, edit).expect("a manager may change it");
    }

    workspace.edit_container(|container| {
        let cpu = &mut container.resources.cpu_millis;
        *cpu = cpu.checked_add(1).unwrap();
    });
    let grant = ServiceOperation::Release.token(&SERVICE.parse().unwrap());
    let server = MockHttpServer::start(BTreeMap::from([
        (STATUS.to_owned(), page(&status)),
        (
            MOCK_PERMISSIONS_ROUTE.to_owned(),
            mock_permission_page(&[grant]),
        ),
    ]));
    let error = workspace
        .release("upgrade", &key, "2000000000", &server.base_url, &[])
        .unwrap_err();
    let error = format!("{error:#}");
    assert!(error.contains("changing its resources needs"), "{error}");
    assert_only_reads(&server);
}

#[test]
fn an_unanswered_pin_registration_names_its_transaction() {
    let (workspace, _) = ivm_workspace("revision_pin_without_answer");
    let key = soracloud_fixture_key_pair(0x73);
    let absent = mock_control_plane_status_payload(&[]);
    let pin = "/v1/sorafs/pin/register";
    let fail = |status: &'static str| {
        let server = MockHttpServer::start(BTreeMap::from([
            (STATUS.to_owned(), page(&absent)),
            (
                pin.to_owned(),
                MockHttpResponse {
                    status,
                    content_type: "text/plain",
                    body: b"the gateway has no answer".to_vec(),
                },
            ),
        ]));
        let error = workspace
            .release("deploy", &key, "2000000000", &server.base_url, &[])
            .unwrap_err();
        let sent = server
            .requests()
            .iter()
            .filter(|request| request.path == pin)
            .map(|request| {
                let transaction = SignedTransaction::decode_all_versioned(&request.body).unwrap();
                Hash::from(transaction.hash()).to_string()
            })
            .collect::<Vec<_>>();
        assert_eq!(sent.len(), 1, "a registration is never sent twice");
        (format!("{error:#}"), sent[0].clone())
    };
    let (error, sent) = fail("504 Gateway Timeout");
    assert!(error.contains(&sent), "{error}");
    assert!(error.contains("may still commit"), "{error}");
    let (error, _) = fail("400 Bad Request");
    assert!(!error.contains("may still commit"), "{error}");
}

#[test]
fn release_permission_refuses_a_repeated_cursor_even_after_a_manager_grant() {
    let key = soracloud_fixture_key_pair(0x68);
    install_mock_submission_config(&AccountId::new(key.public_key().clone()), &key);
    let mut page = iroha::collections::Page::last(vec![mock_platform_permission()]);
    page.next_cursor = Some("same_cursor".into());
    let server = MockHttpServer::start(BTreeMap::from([(
        MOCK_PERMISSIONS_ROUTE.to_owned(),
        MockHttpResponse::json(json::to_vec(&page).unwrap()),
    )]));

    let error = check_release_permission(SERVICE, &[], (&server.base_url, 5))
        .expect_err("a partial permission set cannot authorize a release");
    assert!(format!("{error:#}").contains("effective permission cursor did not advance"));
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests.iter().all(|request| {
        request.method == "POST" && request.path.ends_with(MOCK_PERMISSIONS_ROUTE)
    }));
}

#[test]
fn a_release_needs_the_platform_permission_or_every_grant_of_its_upgrade() {
    let key = soracloud_fixture_key_pair(0x68);
    let service: Name = SERVICE.parse().unwrap();
    let grant = |operation: ServiceOperation| operation.token(&service);
    install_mock_submission_config(&AccountId::new(key.public_key().clone()), &key);
    let check = |held: &[Permission], grants: &[Permission]| {
        let server = MockHttpServer::start(BTreeMap::from([(
            MOCK_PERMISSIONS_ROUTE.to_owned(),
            mock_permission_page(held),
        )]));
        check_release_permission(SERVICE, grants, (&server.base_url, 5))
    };
    let (release, config, secret) = (
        grant(ServiceOperation::Release),
        grant(ServiceOperation::Config),
        grant(ServiceOperation::Secret),
    );
    assert_eq!(
        check(&[mock_platform_permission(), release.clone()], &[]).unwrap(),
        revision::ReleaseAuthority::Platform,
        "a manager releases everything"
    );
    assert_eq!(
        check(&[release.clone()], &[release.clone()]).unwrap(),
        revision::ReleaseAuthority::ServiceGrants
    );
    let error = check(&[release.clone()], &[release.clone(), config.clone()]).unwrap_err();
    let error = error.to_string();
    assert!(error.contains("\"config\""), "{error}");
    assert!(!error.contains("\"release\""), "{error}");
    let _ = check(&[release.clone()], &[]).expect_err("no grant creates a service");

    // An upgrade needs one grant for each class of material that it writes.
    let (workspace, _) = ivm_workspace("revision_upgrade_grants");
    let bundle = |workspace: &Workspace| UnpublishedDeploymentBundleV1 {
        container: load_json(&workspace.container).unwrap(),
        service: load_json(&workspace.service).unwrap(),
    };
    let empty = (BTreeMap::new(), BTreeMap::new());
    let configs = BTreeMap::from([("mode".to_owned(), Json::from(norito::json!(true)))]);
    let envelope = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/soracloud/secret_envelope_v1.json"
    );
    let secrets = BTreeMap::from([("token".to_owned(), load_json(Path::new(envelope)).unwrap())]);
    let none = revision::Materials {
        configs: &empty.0,
        secrets: &empty.1,
    };
    let ivm = bundle(&workspace);
    assert_eq!(service_upgrade_grants(&ivm, &none), [release.clone()]);
    let both = revision::Materials {
        configs: &configs,
        secrets: &secrets,
    };
    assert_eq!(
        service_upgrade_grants(&ivm, &both),
        [release.clone(), config.clone(), secret]
    );
    let public_guest = bundle(&Workspace::http("revision_upgrade_grants_guest"));
    assert_eq!(
        service_upgrade_grants(&public_guest, &none),
        [release, config]
    );
}

#[cfg(unix)]
#[test]
fn preseed_checks_the_selected_hosts_of_the_running_network() {
    let workspace = Workspace::http("revision_host_fit");
    let key = soracloud_fixture_key_pair(0x69);
    let mut status = mock_control_plane_status_payload(&[]);
    // The hosts wait for this plan's guest digest, so another trusted guest is no obstacle.
    let server = status_server(&status);
    let (_, plan) = workspace
        .preseed("fits", &key, "2000000000", Some(&server.base_url))
        .unwrap();
    assert!(
        plan["guests"]
            .as_array()
            .unwrap()
            .iter()
            .all(|guest| guest["kept_from_deployed_revision"] == Value::from(false))
    );
    assert_eq!(plan["notes"].as_array().unwrap().len(), 1);
    drop(server);

    for host in status
        .pointer_mut("/control_plane/active_inrou_hosts")
        .unwrap()
        .as_array_mut()
        .unwrap()
    {
        // The smallest host the ledger admits. The workspace's guest needs more.
        *host.pointer_mut("/max_memory_bytes").unwrap() = Value::from(
            iroha::data_model::soracloud::SORA_INROU_MIN_MEMORY_BYTES_V1
                + iroha::data_model::soracloud::SORA_INROU_VMM_MEMORY_OVERHEAD_BYTES_V1,
        );
    }
    let server = status_server(&status);
    let error = workspace
        .preseed("too-small", &key, "2000000000", Some(&server.base_url))
        .unwrap_err();
    let error = format!("{error:#}");
    assert!(
        error.contains("the selected hosts cannot run this release"),
        "{error}"
    );
    assert!(error.contains("memory"), "{error}");
    assert!(
        !workspace
            .dir
            .join("too-small-inrou-qualification/qualification.json")
            .exists()
    );

    let (_, offline) = workspace
        .preseed("offline", &key, "2000000000", None)
        .unwrap();
    let notes = offline["notes"].as_array().unwrap();
    assert!(notes[1].as_str().unwrap().contains("--torii-url"));
}

#[test]
fn a_trust_mismatch_names_the_epoch_and_publisher_and_the_host_settings() {
    let workspace = Workspace::http("revision_trust_mismatch");
    let trusted = soracloud_fixture_key_pair(0x6A);
    let other = soracloud_fixture_key_pair(0x6B);
    let mut status = mock_control_plane_status_payload(&[]);
    availability_tests::advertise_fixture(&workspace.dir, &trusted, &mut status);
    let (_, snapshot) = decode_network_control_plane_snapshot(&status).unwrap();
    let mut ignored = mock_control_plane_status_payload(&[]);
    let candidate = availability_tests::advertise_fixture(&workspace.dir, &other, &mut ignored);
    let check = |bundle: &SoraDeploymentBundleV1| {
        availability::preflight(
            availability::Stage::Publish,
            &bundle.service.placement_targets,
            &snapshot,
            [(bundle, &SoraServiceMutationPreconditionV1::ServiceAbsent)],
        )
    };
    let error = format!("{:#}", check(&candidate).unwrap_err());
    assert!(
        error.contains("--sorafs-retention-epoch or another publisher key"),
        "{error}"
    );
    let image = &candidate.container.inrou.as_ref().unwrap().guest_images
        [&SoraInrouGuestIsaV1::X8664]
        .published_artifact;
    assert!(
        error.contains(&format!(
            "trusted_guest_manifest_digest_hex = \"{}\"",
            image.manifest_digest_hex
        )),
        "{error}"
    );
    write_test_inrou_guest_images(&workspace.dir.join("http-service/inrou"), "another guest");
    let changed = availability_tests::advertise_fixture(&workspace.dir, &trusted, &mut ignored);
    let error = format!("{:#}", check(&changed).unwrap_err());
    assert!(error.contains("The image bytes differ"), "{error}");
}

#[test]
fn a_staged_initrd_that_no_manifest_names_is_refused() {
    let workspace = Workspace::http("revision_initrd");
    let images = workspace.dir.join("http-service");
    let source = UnpublishedDeploymentBundleV1 {
        container: load_json(&workspace.container).unwrap(),
        service: load_json(&workspace.service).unwrap(),
    };
    validate_local_inrou_guest_image_sources(Some(&images), &source).unwrap();
    let initrd = images.join("inrou/x86_64/initrd.img");
    fs::write(&initrd, b"initrd").unwrap();
    let error = validate_local_inrou_guest_image_sources(Some(&images), &source).unwrap_err();
    let error = format!("{error:#}");
    assert!(error.contains(text(&initrd)), "{error}");
    assert!(error.contains("initrd_image_path"), "{error}");
    let mut named = source;
    for (isa, image) in &mut named.container.inrou.as_mut().unwrap().guest_images {
        fs::write(images.join(format!("inrou/{isa}/initrd.img")), b"initrd").unwrap();
        image.initrd_image_path = Some(format!("/inrou/{isa}/initrd.img"));
    }
    validate_local_inrou_guest_image_sources(Some(&images), &named).unwrap();
}

/// The status page after a rollback brought up `version` at the next process generation.
fn next_revision(status: &Value, version: &str) -> Value {
    let mut next = status.clone();
    let service = next.pointer_mut("/control_plane/services/0").unwrap();
    for path in [
        "/current_version",
        "/inrou_placement/service_version",
        "/latest_revision/service_version",
        "/inrou_readiness/service_version",
    ] {
        *service.pointer_mut(path).unwrap() = Value::from(version);
    }
    for path in ["/latest_revision", "/inrou_readiness"] {
        let revision = service.pointer_mut(path).unwrap();
        *revision.pointer_mut("/process_generation").unwrap() = Value::from(2_u64);
        *revision.pointer_mut("/service_manifest_hash").unwrap() =
            json::to_value(&Hash::new(b"restored service manifest")).unwrap();
    }
    next
}

fn rollback(
    key: &KeyPair,
    server: &MockHttpServer,
    version: &str,
    extra: &[&str],
) -> Result<Value> {
    let mut args = vec![
        "service",
        "rollback",
        "--service-name",
        SERVICE,
        "--target-version",
        version,
        "--torii-url",
        &server.base_url,
        "--timeout-secs",
        "5",
    ];
    args.extend(extra);
    run(key, &args)
}

#[test]
fn rollback_leaves_a_receipt_that_wait_accepts_for_the_next_generation() {
    let workspace = Workspace::http("revision_rollback");
    let key = soracloud_fixture_key_pair(0x6C);
    let route = "/v1/soracloud/rollback".to_owned();
    let current = deployed_status(&workspace.dir, &key);
    let restored = next_revision(&current, "0.8.0");
    let draft =
        mock_soracloud_draft_response(&route, &AccountId::new(key.public_key().clone()), &key);
    let server = MockHttpServer::start_with_mutation_transition(
        BTreeMap::from([
            (STATUS.to_owned(), page(&restored)),
            (route.clone(), page(&draft)),
        ]),
        BTreeMap::from([(STATUS.to_owned(), page(&current))]),
        Some(route.clone()),
    );
    let receipt = wait_tests::receipt_path(&workspace.dir);
    let error = rollback(&key, &server, "0.9.0", &[]).unwrap_err();
    assert!(
        error.to_string().contains("already runs version `0.9.0`"),
        "{error}"
    );
    assert_only_reads(&server);
    let output = rollback(&key, &server, "0.8.0", &["--receipt-out", text(&receipt)]).unwrap();
    assert_eq!(output["deployment_status"], Value::from("ready"));
    let posted = server
        .requests()
        .into_iter()
        .find(|request| request.path == route)
        .unwrap();
    let posted: SignedRollbackRequest = json::from_slice(&posted.body).unwrap();
    let SoraServiceMutationPreconditionV1::ExactCurrentRevision(precondition) =
        &posted.payload.precondition
    else {
        panic!("a rollback names the revision it replaces")
    };
    assert_eq!(precondition.service_version, "0.9.0");
    assert_eq!(precondition.process_generation, 1);
    let observed = wait_tests::observe_release(&server, &receipt, true);
    assert_eq!(
        observed.pointer("/release/services/0/process_generation"),
        Some(&Value::from(2_u64))
    );
    assert_eq!(
        observed.pointer("/release/services/0/manifests"),
        Some(&Value::Null)
    );
    // The revision that the rollback replaced never satisfies the receipt.
    let before = status_server(&current);
    let observed = wait_tests::observe_release(&before, &receipt, false);
    assert_eq!(
        observed.pointer("/services/0/revision_confirmed"),
        Some(&Value::from(false))
    );
}

#[test]
fn rollback_refuses_an_absent_service_and_an_ivm_receipt() {
    let (workspace, status) = ivm_workspace("revision_ivm_rollback");
    let key = soracloud_fixture_key_pair(0x6D);
    let absent = status_server(&mock_control_plane_status_payload(&[]));
    let error = rollback(&key, &absent, "0.8.0", &[]).unwrap_err();
    assert!(error.to_string().contains("it is not deployed"), "{error}");
    assert_only_reads(&absent);
    let server = status_server(&status);
    let receipt = wait_tests::receipt_path(&workspace.dir);
    let _ = rollback(&key, &server, "0.8.0", &["--receipt-out", text(&receipt)])
        .expect_err("readiness receipts exist for Inrou only");
    assert!(!receipt.exists());
    assert_only_reads(&server);
}

#[test]
fn an_unconfirmed_submission_still_leaves_its_receipt() {
    let workspace = Workspace::http("revision_unconfirmed");
    let key = soracloud_fixture_key_pair(0x6E);
    let route = "/v1/soracloud/rollback".to_owned();
    let current = deployed_status(&workspace.dir, &key);
    let draft =
        mock_soracloud_draft_response(&route, &AccountId::new(key.public_key().clone()), &key);
    let server = MockHttpServer::start_with_mutation_transition(
        BTreeMap::from([
            (STATUS.to_owned(), page(&next_revision(&current, "0.8.0"))),
            (route.clone(), page(&draft)),
        ]),
        BTreeMap::from([(STATUS.to_owned(), page(&current))]),
        Some(route),
    );
    let receipt = wait_tests::receipt_path(&workspace.dir);
    let transaction = Hash::new(b"dispatched without an answer");
    install_mock_submission_config(&AccountId::new(key.public_key().clone()), &key);
    SORACLOUD_TEST_SUBMISSION.with(|slot| *slot.borrow_mut() = Some(Err(transaction)));
    let mut context = PublisherContext::new(&key, Some(sponsor()));
    let error = parse(&[
        "service",
        "rollback",
        "--service-name",
        SERVICE,
        "--target-version",
        "0.8.0",
        "--receipt-out",
        text(&receipt),
        "--torii-url",
        &server.base_url,
    ])
    .run(&mut context)
    .unwrap_err();
    let error = format!("{error:#}");
    assert!(error.contains("The receipt was saved"), "{error}");
    assert!(error.contains(&transaction.to_string()), "{error}");
    assert!(context.printed.is_empty());
    install_mock_submission_config(&AccountId::new(key.public_key().clone()), &key);
    let observed = wait_tests::observe_release(&server, &receipt, true);
    assert_eq!(
        observed
            .pointer("/release/submission/submitted_tx_hash")
            .map(|hash| json::from_value::<Hash>(hash.clone()).unwrap()),
        Some(transaction)
    );
}

#[test]
fn config_set_hides_its_value_but_names_an_unknown_transaction() {
    use iroha_fs::{PrivateDirectory, PublishMode};

    let (_workspace, status) = ivm_workspace("revision_config_errors");
    let key = soracloud_fixture_key_pair(0x71);
    let authority = AccountId::new(key.public_key().clone());
    let root = tempfile::tempdir().unwrap();
    let private = PrivateDirectory::open_or_create(root.path().join("private")).unwrap();
    private
        .write_atomic("token", b"fixture-token\n", PublishMode::CreateNew)
        .unwrap();
    let token = private.path().join("token");
    let route = "/v1/soracloud/service/config/set";
    let failure = |response: MockHttpResponse, outcome| {
        let server = MockHttpServer::start(BTreeMap::from([
            (STATUS.to_owned(), page(&status)),
            (route.to_owned(), response),
        ]));
        install_mock_submission_config(&authority, &key);
        SORACLOUD_TEST_SUBMISSION.with(|slot| *slot.borrow_mut() = Some(outcome));
        let error = parse(&[
            "service",
            "config-set",
            "--service-name",
            SERVICE,
            "--config-name",
            "setting",
            "--value-json",
            r#""private-value""#,
            "--api-token-file",
            text(&token),
            "--torii-url",
            &server.base_url,
        ])
        .run(&mut PublisherContext::new(&key, Some(sponsor())))
        .unwrap_err();
        assert!(
            server
                .requests()
                .iter()
                .any(|request| request.path == route)
        );
        install_mock_submission_config(&authority, &key);
        format!("{error:#}\n{error:?}")
    };
    let sent = Hash::new(b"dispatched without an answer");
    let draft = mock_soracloud_draft_response(route, &authority, &key);
    let unknown = failure(page(&draft), Err(sent));
    assert!(unknown.contains(&sent.to_string()), "{unknown}");
    assert!(unknown.contains("may still commit"), "{unknown}");
    let refused = failure(
        MockHttpResponse {
            status: "400 Bad Request",
            content_type: "text/plain",
            body: b"cannot use private-value with fixture-token".to_vec(),
        },
        Ok(sent),
    );
    assert!(
        refused.contains("config-set submission failed"),
        "{refused}"
    );
    for error in [unknown, refused] {
        assert!(!error.contains("private-value"), "{error}");
        assert!(!error.contains("fixture-token"), "{error}");
    }
}

#[test]
fn a_refused_submission_leaves_no_receipt() {
    let workspace = Workspace::http("revision_refused");
    let key = soracloud_fixture_key_pair(0x6F);
    let current = deployed_status(&workspace.dir, &key);
    let server = MockHttpServer::start(BTreeMap::from([
        (STATUS.to_owned(), page(&current)),
        (
            "/v1/soracloud/rollback".to_owned(),
            MockHttpResponse {
                status: "409 Conflict",
                content_type: "text/plain",
                body: b"revision changed".to_vec(),
            },
        ),
    ]));
    let receipt = wait_tests::receipt_path(&workspace.dir);
    let error = rollback(&key, &server, "0.8.0", &["--receipt-out", text(&receipt)]).unwrap_err();
    assert!(
        format!("{error:#}").contains("revision changed"),
        "{error:#}"
    );
    assert!(!receipt.exists());
}

#[test]
fn a_failed_manifest_sync_changes_no_file() {
    let (dir, _) = split_app_fixture("revision_atomic_sync");
    let live = dir.join("services/live/container_manifest.json");
    let vault = dir.join("services/vault/service_manifest.json");
    let before = (fs::read(&live).unwrap(), fs::read(&vault).unwrap());
    // The second target cannot be staged, so the first one must keep its bytes.
    let blocked = dir.join("not-a-directory");
    fs::write(&blocked, b"file").unwrap();
    let error = write_json_files(&[
        (live.clone(), b"changed".to_vec()),
        (blocked.join("service_manifest.json"), b"changed".to_vec()),
    ])
    .unwrap_err();
    assert!(error.to_string().contains("failed to write"), "{error}");
    assert_eq!(
        before,
        (fs::read(&live).unwrap(), fs::read(&vault).unwrap())
    );
    let staged = |directory: &Path| {
        fs::read_dir(directory)
            .unwrap()
            .filter_map(|entry| entry.unwrap().file_name().into_string().ok())
            .filter(|name| name.starts_with(".soracloud-"))
            .count()
    };
    assert_eq!(staged(live.parent().unwrap()), 0);
    write_json_files(&[(live.clone(), b"changed".to_vec())]).unwrap();
    assert_eq!(fs::read(&live).unwrap(), b"changed");
    assert_eq!(staged(live.parent().unwrap()), 0);
}

#[cfg(unix)]
#[test]
fn replacing_a_manifest_keeps_its_link_and_permissions() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = temp_dir("revision_replace");
    let target = dir.join("target.json");
    let link = dir.join("link.json");
    fs::write(&target, b"old").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o640)).unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    write_json_files(&[(link.clone(), b"new".to_vec())]).unwrap();
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(fs::read(&target).unwrap(), b"new");
    assert_eq!(
        fs::metadata(&target).unwrap().permissions().mode() & 0o777,
        0o640
    );
}

#[cfg(unix)]
#[test]
fn a_failed_private_directory_leaves_nothing_and_can_be_repeated() {
    let root = test_inrou_preseed_receipt_output(&temp_dir("revision_private_dir"), "plan");
    let directory = root.with_file_name("plan");
    let entries = || fs::read_dir(directory.parent().unwrap()).unwrap().count();
    let error = publish_private_directory(&directory, "test plan", |stage| {
        fs::write(stage.join("half"), b"half").unwrap();
        Err(eyre!("disk full"))
    })
    .unwrap_err();
    assert!(error.to_string().contains("disk full"), "{error}");
    assert_eq!(entries(), 0);
    let write = |stage: &Path| fs::write(stage.join("whole"), b"whole").map_err(Into::into);
    publish_private_directory(&directory, "test plan", write).unwrap();
    assert_eq!(fs::read(directory.join("whole")).unwrap(), b"whole");
    let _ = publish_private_directory(&directory, "test plan", write)
        .expect_err("a published plan is never replaced");
    assert_eq!(entries(), 1);
}

#[cfg(unix)]
#[test]
fn preseed_checks_its_output_path_before_any_work() {
    let workspace = Workspace::http("revision_preseed_output");
    let occupied = test_inrou_preseed_receipt_output(&workspace.dir, "occupied");
    fs::write(&occupied, b"not a receipt").unwrap();
    for (path, message) in [
        (PathBuf::from("relative.json"), "absolute path"),
        (occupied.clone(), "is not a private receipt"),
        (
            workspace.dir.join("missing/qualification.json"),
            "output directory",
        ),
    ] {
        let error = inrou_preseed_qualification_output_directory(&path).unwrap_err();
        let error = format!("{error:#}");
        assert!(error.contains(message), "{}: {error}", path.display());
    }
    assert_eq!(fs::read(&occupied).unwrap(), b"not a receipt");
}
