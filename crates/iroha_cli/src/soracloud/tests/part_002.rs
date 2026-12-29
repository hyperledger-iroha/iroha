#[test]
fn status_output_can_represent_torii_control_plane_snapshot() {
    let payload = norito::json!({
        "schema_version": 1,
        "service_health": {
            "mode": "local_only",
            "status": "not_configured"
        }
    });
    let output = StatusOutput::from_network(
        "http://127.0.0.1:8080/v1/soracloud/status".to_owned(),
        payload.clone(),
        None,
    )
    .expect("status output should decode");
    assert_eq!(output.source, "torii_control_plane");
    assert!(output.torii_endpoint.is_some());
    assert_eq!(output.schema_version, Some(1));
    assert_eq!(output.service_count, Some(0));
    assert_eq!(output.audit_event_count, None);
    assert!(output.services.is_empty());
    let payload = output.network_status.expect("network payload");
    assert_eq!(
        payload
            .get("schema_version")
            .and_then(norito::json::Value::as_u64),
        Some(1)
    );
}

#[test]
fn status_output_projects_embedded_control_plane_services() {
    let service_value = json::to_value(&ServiceStatusOutput {
        service_name: "echo_console".to_owned(),
        current_version: "1.2.3".to_owned(),
        revision_count: 4,
        public_discovery_content_cid: Some("bafyteststatus".to_owned()),
        public_discovery_url: Some(
            "https://taira.sora.org/sorafs/cid/bafyteststatus/index.json".to_owned(),
        ),
        public_discovery_cid_host_url: Some(
            "https://bafyteststatus.sorafs.taira.sora.org/index.json".to_owned(),
        ),
        latest_revision: Some(ControlPlaneServiceRevision {
            sequence: 7,
            action: SoracloudAction::Deploy,
            service_version: "1.2.3".to_owned(),
            service_manifest_hash: Hash::new(b"status-output-service-manifest"),
            container_manifest_hash: Hash::new(b"status-output-container-manifest"),
            replicas: 1,
            route_host: Some("taira.sora.org".to_owned()),
            route_path_prefix: Some("/api/v1".to_owned()),
            base_url: Some("https://taira.sora.org/api/v1/".to_owned()),
            healthcheck_url: Some("https://taira.sora.org/api/v1/health".to_owned()),
            public_discovery_content_cid: Some("bafyteststatus".to_owned()),
            public_discovery_url: Some(
                "https://taira.sora.org/sorafs/cid/bafyteststatus/index.json".to_owned(),
            ),
            public_discovery_cid_host_url: Some(
                "https://bafyteststatus.sorafs.taira.sora.org/index.json".to_owned(),
            ),
            state_binding_count: 0,
        }),
        active_rollout: Some(RolloutRuntimeState {
            rollout_handle: "rollout-1".to_owned(),
            baseline_version: Some("1.2.2".to_owned()),
            candidate_version: "1.2.3".to_owned(),
            canary_percent: 10,
            traffic_percent: 10,
            stage: RolloutStage::Canary,
            health_failures: 0,
            max_health_failures: 3,
            health_window_secs: 30,
            created_sequence: 7,
            updated_sequence: 8,
        }),
        last_rollout: None,
    })
    .expect("encode service status");
    let payload = norito::json!({
        "schema_version": 1,
        "control_plane": {
            "service_count": 1,
            "services": [(service_value)],
            "recent_audit_events": [
                { "service_name": "echo_console", "action": "deploy" }
            ]
        }
    });

    let output = StatusOutput::from_network(
        "http://127.0.0.1:8080/v1/soracloud/status".to_owned(),
        payload,
        None,
    )
    .expect("status output should decode");

    assert_eq!(output.schema_version, Some(1));
    assert_eq!(output.service_count, Some(1));
    assert_eq!(output.audit_event_count, Some(1));
    assert_eq!(output.services.len(), 1);
    assert_eq!(output.services[0].service_name, "echo_console");
    assert_eq!(output.services[0].current_version, "1.2.3");
    assert_eq!(output.services[0].revision_count, 4);
    assert_eq!(
        output.services[0]
            .latest_revision
            .as_ref()
            .map(|revision| revision.sequence),
        Some(7)
    );
    assert_eq!(
        output.services[0]
            .active_rollout
            .as_ref()
            .map(|rollout| rollout.rollout_handle.as_str()),
        Some("rollout-1")
    );
}

#[test]
fn status_output_rejects_malformed_embedded_service_snapshot() {
    let payload = norito::json!({
        "schema_version": 1,
        "control_plane": {
            "service_count": 1,
            "services": [
                {
                    "service_name": "echo_console"
                }
            ],
            "recent_audit_events": []
        }
    });

    let error = StatusOutput::from_network(
        "http://127.0.0.1:8080/v1/soracloud/status".to_owned(),
        payload,
        None,
    )
    .expect_err("malformed embedded service snapshot must fail");
    assert!(
        error
            .to_string()
            .contains("failed to decode embedded Soracloud service status")
    );
}

#[test]
fn filter_soracloud_status_payload_filters_embedded_control_plane_snapshot() {
    let mut payload = norito::json!({
        "schema_version": 1,
        "control_plane": {
            "service_count": 2,
            "services": [
                {
                    "service_name": "alpha",
                    "current_version": "1.0.0"
                },
                {
                    "service_name": "beta",
                    "current_version": "2.0.0"
                }
            ],
            "recent_audit_events": [
                {
                    "service_name": "alpha",
                    "action": "deploy"
                },
                {
                    "service_name": "beta",
                    "action": "upgrade"
                }
            ]
        }
    });

    filter_soracloud_status_payload(&mut payload, Some("beta"));

    let control_plane = payload
        .get("control_plane")
        .and_then(norito::json::Value::as_object)
        .expect("control_plane object");
    assert_eq!(
        control_plane
            .get("service_count")
            .and_then(norito::json::Value::as_u64),
        Some(1)
    );

    let services = control_plane
        .get("services")
        .and_then(norito::json::Value::as_array)
        .expect("services array");
    assert_eq!(services.len(), 1);
    assert_json_string(&services[0], "service_name", "beta");

    let audit_events = control_plane
        .get("recent_audit_events")
        .and_then(norito::json::Value::as_array)
        .expect("recent_audit_events array");
    assert_eq!(audit_events.len(), 1);
    assert_json_string(&audit_events[0], "service_name", "beta");
}

#[test]
fn status_args_can_resolve_service_filter_from_manifest_pair() {
    let dir = init_http_service_fixture("status_service_filter_from_manifest_pair");

    let status_payload = mock_control_plane_status_payload(&["echo_console", "unrelated_service"]);
    let server = mock_json_route("/v1/soracloud/status", status_payload);

    let output = StatusArgs {
        context: manifest_service_context(&dir),
        control: mock_live_control(&server, None),
    }
    .run()
    .expect("status should succeed");

    assert_eq!(output.schema_version, Some(1));
    assert_eq!(output.service_count, Some(1));
    assert_eq!(output.audit_event_count, Some(0));
    assert_eq!(output.services.len(), 1);
    assert_eq!(output.services[0].service_name, "echo_console");
    assert_eq!(output.services[0].current_version, "1.0.0");
    let payload = output.network_status.expect("network payload");
    let services = payload
        .get("control_plane")
        .and_then(norito::json::Value::as_object)
        .and_then(|control_plane| control_plane.get("services"))
        .and_then(norito::json::Value::as_array)
        .expect("filtered services");
    assert_eq!(services.len(), 1);
    assert_json_string(&services[0], "service_name", "echo_console");
    let service_plan = output.service_plan.expect("manifest-backed service plan");
    assert_eq!(service_plan.service_name, "echo_console");
    assert_eq!(service_plan.execution_plane, "HttpService");
    assert_eq!(service_plan.runtime, "Inrou");
    assert_eq!(service_plan.route_path_prefix.as_deref(), Some("/api/v1"));
    assert!(optional_path_ends_with(
        &service_plan.workspace_scripts.local_dev,
        "dev.sh"
    ));
}

#[test]
fn status_args_reject_conflicting_service_name_against_manifest_pair() {
    let dir = init_http_service_fixture("status_service_name_manifest_mismatch");

    let server = MockHttpServer::start(BTreeMap::new());
    let error = StatusArgs {
        context: manifest_service_context_with_name(&dir, Some("wrong_name")),
        control: mock_live_control(&server, None),
    }
    .run()
    .expect_err("conflicting manifest filter should fail");

    assert!(error.to_string().contains("wrong_name"));
    assert!(error.to_string().contains("echo_console"));
    assert!(
        server.requests().is_empty(),
        "manifest mismatch should fail before any network request"
    );
}

#[test]
fn resolve_required_workspace_service_name_requires_explicit_or_manifest_identity() {
    let error = resolve_required_workspace_service_name(
        None,
        None,
        None,
        "iroha soracloud service config-status",
    )
    .expect_err("missing service identity should fail");

    assert!(error.to_string().contains("--service-name"));
    assert!(error.to_string().contains("--container"));
    assert!(error.to_string().contains("--service"));
}

#[test]
fn config_status_args_can_resolve_service_name_from_manifest_pair() {
    let dir = init_http_service_fixture("config_status_service_filter_from_manifest_pair");

    let response = norito::json!({
        "service_name": "echo_console",
        "configs": [
            {
                "config_name": "soracloud/app_static_site",
                "value": {"ok": true}
            }
        ]
    });
    let server = MockHttpServer::start(BTreeMap::from([(
        "/v1/soracloud/service/config/status?service_name=echo_console&config_name=demo_config"
            .to_owned(),
        mock_json_response(&response),
    )]));

    let output = ConfigStatusArgs {
        context: manifest_service_context(&dir),
        config_name: Some("demo_config".to_owned()),
        control: mock_live_control(&server, Some("token")),
    }
    .run()
    .expect("config-status should succeed");

    assert_manifest_pair_service_name(&output);
    assert_manifest_pair_service_plan(&output);
    assert_manifest_pair_workspace_script(&output, "build_and_sync", "build-and-sync.sh");
    assert_manifest_pair_get(
        &output,
        &server,
        "/v1/soracloud/service/config/status?service_name=echo_console&config_name=demo_config",
    );
}

#[test]
fn rollback_args_can_resolve_service_name_from_manifest_pair() {
    let dir = init_http_service_fixture("rollback_service_name_from_manifest_pair");

    let status_payload = mock_control_plane_status_payload(&["echo_console"]);
    let server = mock_json_routes([
        (
            "/v1/soracloud/rollback".to_owned(),
            norito::json!({ "tx_instructions": [] }),
        ),
        ("/v1/soracloud/status".to_owned(), status_payload),
    ]);

    let (authority, key_pair) = install_mock_submission_identity(0x14);
    let output = RollbackArgs {
        context: manifest_service_context(&dir),
        target_version: Some("0.9.0".to_owned()),
        control: mock_live_control(&server, None),
    }
    .run(&authority, &key_pair)
    .expect("rollback should succeed");

    let _ = manifest_pair_post_body(&output, &server, "/v1/soracloud/rollback");
}

#[test]
fn hf_deploy_args_can_resolve_service_name_from_manifest_pair() {
    let dir = init_http_service_fixture("hf_deploy_service_name_from_manifest_pair");

    let (authority, key_pair) = install_mock_submission_identity(0x16);
    let authority_id = authority.to_string();
    let server = mock_hf_manifest_server(
        Some(("/v1/soracloud/hf/deploy", "HfDeploy")),
        Some(&authority_id),
    );
    let output = HfDeployArgs {
        repo_id: "openai/gpt-oss".to_owned(),
        revision: None,
        model_name: None,
        context: manifest_service_context(&dir),
        apartment_name: None,
        storage_class: HfStorageClassArg::Warm,
        lease_term_ms: 604_800_000,
        lease_asset_definition: hf_shared_lease_asset_definition().to_string(),
        base_fee: "0.00001".parse().expect("canonical exact base fee"),
        control: mock_live_control(&server, None),
    }
    .run(&authority, &key_pair)
    .expect("hf deploy should succeed");
    let deploy_body = manifest_pair_post_body(&output, &server, "/v1/soracloud/hf/deploy");
    let deploy_payload = deploy_body
        .get("payload")
        .expect("HF deploy payload object");
    assert_json_string(deploy_payload, "base_fee", "0.00001");
    assert!(deploy_payload.get("base_fee_nanos").is_none());
}

#[test]
fn hf_status_args_can_attach_service_plan_from_manifest_pair() {
    let dir = init_http_service_fixture("hf_status_service_plan_from_manifest_pair");

    let server = mock_hf_manifest_server(None, None);

    let output = HfStatusArgs {
        repo_id: "openai/gpt-oss".to_owned(),
        revision: None,
        storage_class: HfStorageClassArg::Warm,
        lease_term_ms: 604_800_000,
        account_id: None,
        service_plan: manifest_service_plan(&dir),
        control: mock_live_control(&server, None),
    }
    .run()
    .expect("hf status should succeed");

    assert_manifest_pair_service_plan(&output);
    assert_eq!(
        output.get("repo_id").and_then(norito::json::Value::as_str),
        Some("openai/gpt-oss")
    );
    let request = server
        .requests()
        .into_iter()
        .find(|request| request.method == "GET")
        .expect("hf status request");
    assert_eq!(
        request.path,
        mock_hf_status_path(
            &server.base_url,
            "openai/gpt-oss",
            None,
            StorageClass::Warm,
            604_800_000,
            None,
        )
    );
}

#[test]
fn training_job_start_args_can_resolve_service_name_from_manifest_pair() {
    let dir = init_http_service_fixture("training_job_start_service_name_from_manifest_pair");

    let server = mock_empty_mutation_route("/v1/soracloud/training/job/start");

    let (authority, key_pair) = install_mock_submission_identity(0x18);
    let output = TrainingJobStartArgs {
        context: manifest_service_context(&dir),
        model_name: "fare-model".to_owned(),
        job_id: "job-1".to_owned(),
        worker_group_size: 1,
        target_steps: 100,
        checkpoint_interval_steps: 10,
        max_retries: 3,
        step_compute_units: 10,
        compute_budget_units: 1_000,
        storage_budget_bytes: 1_024,
        control: mock_live_control(&server, None),
    }
    .run(&authority, &key_pair)
    .expect("training-job-start should succeed");
    let _ = manifest_pair_post_body(&output, &server, "/v1/soracloud/training/job/start");
}

#[test]
fn model_weight_register_args_can_resolve_service_name_from_manifest_pair() {
    let dir = init_http_service_fixture("model_weight_register_service_name_from_manifest_pair");

    let server = mock_empty_mutation_route("/v1/soracloud/model/weight/register");

    let (authority, key_pair) = install_mock_submission_identity(0x1C);
    let output = ModelWeightRegisterArgs {
        context: manifest_service_context(&dir),
        model_name: "fare-model".to_owned(),
        weight_version: "v1".to_owned(),
        training_job_id: "job-1".to_owned(),
        parent_version: None,
        weight_artifact_hash: Hash::new(b"weights"),
        dataset_ref: "dataset:v1".to_owned(),
        training_config_hash: Hash::new(b"training-config"),
        reproducibility_hash: Hash::new(b"reproducibility"),
        provenance_attestation_hash: Hash::new(b"provenance"),
        control: mock_live_control(&server, None),
    }
    .run(&authority, &key_pair)
    .expect("model weight-register should succeed");
    let _ = manifest_pair_post_body(&output, &server, "/v1/soracloud/model/weight/register");
}

#[test]
fn model_upload_status_args_can_resolve_service_name_from_manifest_pair() {
    let dir = init_http_service_fixture("model_upload_status_service_name_from_manifest_pair");

    let response = norito::json!({
        "service_name": "echo_console",
        "weight_version": "v1",
        "model_name": "fare-model"
    });
    let server = MockHttpServer::start(BTreeMap::from([(
            "/v1/soracloud/model/upload/status?service_name=echo_console&weight_version=v1&model_name=fare-model"
                .to_owned(),
            mock_json_response(&response),
        )]));

    let output = ModelUploadStatusArgs {
        context: manifest_service_context(&dir),
        weight_version: "v1".to_owned(),
        model_id: None,
        model_name: Some("fare-model".to_owned()),
        bundle_root: None,
        control: mock_live_control(&server, None),
    }
    .run()
    .expect("model upload-status should succeed");

    assert_manifest_pair_get(
        &output,
        &server,
        "/v1/soracloud/model/upload/status?service_name=echo_console&weight_version=v1&model_name=fare-model",
    );
}

#[test]
fn model_upload_encryption_recipient_args_can_attach_service_plan_from_manifest_pair() {
    let dir = init_http_service_fixture(
        "model_upload_encryption_recipient_service_plan_from_manifest_pair",
    );

    let recipient_response = json::Value::Object(norito::json::Map::from_iter([(
        "recipient".to_owned(),
        json::to_value(&sample_uploaded_model_encryption_recipient())
            .expect("encode uploaded-model recipient"),
    )]));
    let server = MockHttpServer::start(BTreeMap::from([(
        "/v1/soracloud/model/upload/encryption-recipient".to_owned(),
        MockHttpResponse {
            content_type: "application/json",
            body: json::to_vec(&recipient_response)
                .expect("encode uploaded-model recipient response"),
        },
    )]));

    let output = ModelUploadEncryptionRecipientArgs {
        service_plan: manifest_service_plan(&dir),
        control: mock_live_control(&server, None),
    }
    .run()
    .expect("model upload-encryption-recipient should succeed");

    assert_manifest_pair_service_plan(&output);
    assert!(
        output
            .get("recipient")
            .and_then(norito::json::Value::as_object)
            .is_some()
    );
    let request = server
        .requests()
        .into_iter()
        .find(|request| request.method == "GET")
        .expect("model upload encryption recipient request");
    assert_eq!(
        request.path,
        "/v1/soracloud/model/upload/encryption-recipient"
    );
}

#[test]
fn torii_status_fetchers_reject_invalid_urls() {
    assert_invalid_torii_url(
        fetch_torii_soracloud_status("not-a-url", None, None, 5),
        "invalid --torii-url",
    );
    assert_invalid_torii_url(
        fetch_torii_soracloud_agent_autonomy_status("not-a-url", "ops_agent", None, 5),
        "invalid --torii-url",
    );
    assert_invalid_torii_url(
        fetch_torii_soracloud_agent_status("not-a-url", Some("ops_agent"), None, 5),
        "invalid --torii-url",
    );
    assert_invalid_torii_url(
        fetch_torii_soracloud_agent_mailbox_status("not-a-url", "ops_agent", None, 5),
        "invalid --torii-url",
    );
    assert_invalid_torii_url(
        fetch_torii_soracloud_training_job_status("not-a-url", "web_portal", "job-1", None, 5),
        "invalid --torii-url",
    );
    assert_invalid_torii_url(
        fetch_torii_soracloud_model_artifact_status("not-a-url", "web_portal", "job-1", None, 5),
        "invalid --torii-url",
    );
    assert_invalid_torii_url(
        fetch_torii_soracloud_model_weight_status("not-a-url", "web_portal", "model-v1", None, 5),
        "invalid --torii-url",
    );
    assert_invalid_torii_url(
        fetch_torii_soracloud_hf_status(
            "not-a-url",
            "openai/gpt-oss",
            None,
            StorageClass::Warm,
            604_800_000,
            None,
            None,
            5,
        ),
        "torii-url",
    );
}

#[test]
fn sign_soracloud_payload_returns_verifiable_signature() {
    let key_pair = soracloud_fixture_key_pair(0x21);
    let payload = b"soracloud cli checked signing";
    let signature =
        sign_soracloud_payload(&key_pair, payload).expect("checked signature construction");

    signature
        .verify(key_pair.public_key(), payload)
        .expect("checked signature should verify");
}

#[test]
fn signed_bundle_request_uses_verifiable_signature() {
    let bundle = fixture_bundle();
    let (authority, key_pair) = soracloud_fixture_identity(0x22);
    let request = signed_bundle_request(
        bundle,
        BTreeMap::new(),
        BTreeMap::new(),
        Some(&authority),
        &key_pair,
    )
    .expect("signed request");
    let payload = iroha_data_model::soracloud::encode_bundle_with_materials_provenance_payload(
        &request.bundle,
        &request.initial_service_configs,
        &request.initial_service_secrets,
    )
    .expect("encode payload");
    assert_provenance_signature(&request.provenance, &payload);
    assert_request_has_no_inline_signing_fields(&request);
}

#[test]
fn signed_inrou_bundle_request_uses_canonical_guest_images_signature() {
    let mut container = fixture_container();
    container.runtime = SoraContainerRuntimeV1::Inrou;
    container.inrou = Some(SoraInrouManifestV1 {
        schema_version: SORA_INROU_MANIFEST_VERSION_V1,
        guest_os: SoraInrouGuestOsV1::DebianSlim,
        guest_images: BTreeMap::from([
            (
                SoraInrouGuestIsaV1::X8664,
                SoraInrouGuestImageV1 {
                    kernel_image_path: "/inrou/x86_64/vmlinux".to_owned(),
                    rootfs_image_path: "/inrou/x86_64/rootfs.ext4".to_owned(),
                    initrd_image_path: None,
                    distribution: SoraArtifactDistributionPolicyV1::default(),
                    published_artifact: None,
                },
            ),
            (
                SoraInrouGuestIsaV1::Aarch64,
                SoraInrouGuestImageV1 {
                    kernel_image_path: "/inrou/aarch64/vmlinux".to_owned(),
                    rootfs_image_path: "/inrou/aarch64/rootfs.ext4".to_owned(),
                    initrd_image_path: None,
                    distribution: SoraArtifactDistributionPolicyV1::default(),
                    published_artifact: None,
                },
            ),
        ]),
        bootstrap_user_data_path: None,
        ssh_authorized_keys: vec!["ssh-ed25519 test soracloud".to_owned()],
    });
    let mut service = fixture_service();
    service.container.manifest_hash = Hash::new(Encode::encode(&container));
    let bundle = SoraDeploymentBundleV1 {
        schema_version: SORA_DEPLOYMENT_BUNDLE_VERSION_V1,
        container,
        service,
    };

    let (authority, key_pair) = soracloud_fixture_identity(0x23);
    let request = signed_bundle_request(
        bundle,
        BTreeMap::new(),
        BTreeMap::new(),
        Some(&authority),
        &key_pair,
    )
    .expect("signed request");
    let payload = encode_bundle_with_materials_provenance_payload(
        &request.bundle,
        &request.initial_service_configs,
        &request.initial_service_secrets,
    )
    .expect("encode canonical payload");
    request
        .provenance
        .signature
        .verify(&request.provenance.signer, &payload)
        .expect("canonical signature should verify");
}

#[test]
fn sorafs_cid_host_suffix_for_hostname_prefers_network_suffix() {
    assert_eq!(
        sorafs_cid_host_suffix_for_hostname("solswap-indexer.taira.sora.org"),
        "sorafs.taira.sora.org"
    );
    assert_eq!(
        sorafs_cid_host_suffix_for_hostname("market-api.sora.org"),
        "sorafs.sora.org"
    );
    assert_eq!(
        sorafs_cid_host_suffix_for_hostname("travel-ops.sora"),
        "sorafs.sora"
    );
}

#[test]
fn normalize_public_service_base_url_uses_route_prefix() {
    let mut bundle = fixture_bundle();
    bundle.service.route.as_mut().expect("fixture route").host =
        "solswap-indexer.taira.sora.org".to_owned();
    bundle
        .service
        .route
        .as_mut()
        .expect("fixture route")
        .path_prefix = "/".to_owned();

    let base_url = normalize_public_service_base_url(&bundle).expect("public base url");
    assert_eq!(base_url.as_str(), "https://solswap-indexer.taira.sora.org/");
}

#[test]
fn signed_rollback_request_uses_verifiable_signature() {
    let (authority, key_pair) = soracloud_fixture_identity(0x24);
    let request = signed_rollback_request("web_portal", None, Some(&authority), &key_pair)
        .expect("signed rollback request");
    SignedRequestCheck::new(&request.provenance, &request).verify(
        encode_rollback_provenance_payload(
            request.payload.service_name.as_str(),
            request.payload.target_version.as_deref(),
        )
        .map_err(Into::into),
    );
}

#[test]
fn signed_hf_deploy_request_uses_verifiable_signature() {
    let (authority, key_pair) = soracloud_fixture_identity(0x28);
    let base_fee = "0.00001".parse().expect("canonical exact base fee");
    let request = signed_hf_deploy_request(
        "openai/gpt-oss",
        None,
        None,
        "hf_lease_a",
        Some("ops_agent"),
        StorageClass::Warm,
        604_800_000,
        &hf_shared_lease_asset_definition().to_string(),
        &base_fee,
        &authority,
        &key_pair,
    )
    .expect("signed hf deploy request");
    SignedRequestCheck::new(&request.provenance, &request)
        .verify(encode_hf_deploy_signature_payload(&request.payload));
    assert_eq!(request.payload.model_name, "gpt-oss");
    request
        .generated_service_provenance
        .as_ref()
        .expect("generated service provenance")
        .signature
        .verify(
            &request
                .generated_service_provenance
                .as_ref()
                .expect("generated service provenance")
                .signer,
            &encode_bundle_with_materials_provenance_payload(
                &build_soracloud_hf_generated_service_bundle(
                    "hf_lease_a".parse().expect("service name"),
                    &hf_source_hash("openai/gpt-oss", "main")
                        .expect("source id")
                        .to_string(),
                    "openai/gpt-oss",
                    "main",
                    "gpt-oss",
                ),
                &BTreeMap::new(),
                &BTreeMap::new(),
            )
            .expect("generated bundle payload"),
        )
        .expect("generated service provenance should verify");
    assert!(request.generated_apartment_provenance.is_some());
}

#[test]
fn bundle_signature_payload_layout_is_canonical_layout() {
    let bundle = fixture_bundle();
    let encoded = iroha_data_model::soracloud::encode_bundle_provenance_payload(&bundle)
        .expect("encode signature payload");
    let expected = norito::to_bytes(&bundle).expect("encode canonical layout");
    assert_eq!(encoded, expected);
}

#[test]
fn canonicalize_agent_workflow_input_json_compacts_payload() {
    let canonical = canonicalize_agent_workflow_input_json(
        "{\n  \"inputs\": [\"alpha\", \"beta\"],\n  \"parameters\": {\"max_new_tokens\": 4}\n}",
    )
    .expect("canonicalize workflow input JSON");
    assert_eq!(
        canonical,
        "{\"inputs\":[\"alpha\",\"beta\"],\"parameters\":{\"max_new_tokens\":4}}"
    );
}

#[test]
fn default_hf_model_name_uses_repo_slug() {
    assert_eq!(
        default_hf_model_name("openai/gpt-oss").expect("derive model name"),
        "gpt-oss"
    );
}

#[test]
fn hf_deploy_signature_payload_layout_is_canonical_tuple() {
    let asset_definition = hf_shared_lease_asset_definition();
    let payload = HfDeployPayload {
        repo_id: "openai/gpt-oss".to_owned(),
        revision: None,
        model_name: "gpt-oss".to_owned(),
        service_name: "hf_lease_a".to_owned(),
        apartment_name: Some("ops_agent".to_owned()),
        storage_class: StorageClass::Warm,
        lease_term_ms: 604_800_000,
        lease_asset_definition_id: asset_definition.clone(),
        base_fee: "0.0000000001".parse().expect("sub-nano exact base fee"),
    };
    CanonicalSignatureCheck::new(encode_hf_deploy_signature_payload(&payload)).matches(
        norito::to_bytes(&(
            payload.repo_id.as_str(),
            HF_DEFAULT_RESOLVED_REVISION,
            payload.model_name.as_str(),
            payload.service_name.as_str(),
            payload.apartment_name.as_deref(),
            payload.storage_class,
            payload.lease_term_ms,
            asset_definition,
            payload.base_fee.clone(),
        )),
    );

    let value = json::to_value(&payload).expect("serialize HF deploy payload");
    let object = value.as_object().expect("HF deploy payload object");
    assert_eq!(
        object.get("base_fee").and_then(norito::json::Value::as_str),
        Some("0.0000000001")
    );
    assert!(!object.contains_key("base_fee_nanos"));
}

#[test]
fn hf_lease_leave_signature_payload_layout_is_canonical_tuple() {
    let payload = HfLeaseLeavePayload {
        repo_id: "openai/gpt-oss".to_owned(),
        revision: Some("rev-1".to_owned()),
        storage_class: StorageClass::Warm,
        lease_term_ms: 604_800_000,
        service_name: Some("hf_lease_a".to_owned()),
        apartment_name: Some("ops_agent".to_owned()),
    };
    CanonicalSignatureCheck::new(encode_hf_lease_leave_signature_payload(&payload)).matches(
        norito::to_bytes(&(
            payload.repo_id.as_str(),
            "rev-1",
            payload.storage_class,
            payload.lease_term_ms,
            payload.service_name.as_deref(),
            payload.apartment_name.as_deref(),
        )),
    );
}

#[test]
fn hf_lease_renew_signature_payload_layout_is_canonical_tuple() {
    let asset_definition = hf_shared_lease_asset_definition();
    let payload = HfLeaseRenewPayload {
        repo_id: "openai/gpt-oss".to_owned(),
        revision: None,
        model_name: "gpt-oss".to_owned(),
        service_name: "hf_lease_renew".to_owned(),
        apartment_name: Some("ops_agent".to_owned()),
        storage_class: StorageClass::Warm,
        lease_term_ms: 604_800_000,
        lease_asset_definition_id: asset_definition.clone(),
        base_fee: "340282366920938463463374607431768211456.0000000001"
            .parse()
            .expect("wide exact base fee"),
    };
    CanonicalSignatureCheck::new(encode_hf_lease_renew_signature_payload(&payload)).matches(
        norito::to_bytes(&(
            payload.repo_id.as_str(),
            HF_DEFAULT_RESOLVED_REVISION,
            payload.model_name.as_str(),
            payload.service_name.as_str(),
            payload.apartment_name.as_deref(),
            payload.storage_class,
            payload.lease_term_ms,
            asset_definition,
            payload.base_fee.clone(),
        )),
    );
}

#[test]
fn signed_uploaded_model_register_request_uses_verifiable_signatures() {
    let (authority, key_pair) = soracloud_fixture_identity(0x3B);
    let bundle = sample_uploaded_model_bundle();
    let finalize = sample_uploaded_model_finalize_payload();
    let request = signed_uploaded_model_register_request(bundle, finalize, &authority, &key_pair)
        .expect("signed uploaded-model register request");
    let bundle_payload =
        encode_uploaded_model_bundle_register_provenance_payload(request.payload.bundle.clone())
            .expect("encode bundle payload");
    request
        .bundle_provenance
        .signature
        .verify(&request.bundle_provenance.signer, &bundle_payload)
        .expect("bundle signature should verify");
    let finalize_payload = encode_uploaded_model_finalize_provenance_payload(
        request.payload.bundle.service_name.as_ref(),
        request.payload.model_name.as_str(),
        request.payload.bundle.model_id.as_str(),
        request.payload.artifact_id.as_str(),
        request.payload.bundle.weight_version.as_str(),
        request.payload.bundle.bundle_root,
        request.payload.weight_artifact_hash,
        request.payload.dataset_ref.as_str(),
        request.payload.training_config_hash,
        request.payload.reproducibility_hash,
        request.payload.provenance_attestation_hash,
    )
    .expect("encode finalize payload");
    request
        .finalize_provenance
        .signature
        .verify(&request.finalize_provenance.signer, &finalize_payload)
        .expect("finalize signature should verify");
    assert_request_has_no_inline_signing_fields(&request);
}

#[test]
fn uploaded_model_register_service_name_override_updates_bundle_and_finalize() {
    let (authority, key_pair) = soracloud_fixture_identity(0x3C);
    let mut bundle = sample_uploaded_model_bundle();
    let mut finalize = sample_uploaded_model_finalize_payload();
    bundle.service_name = "legacy_models".parse().expect("legacy service name");
    finalize.service_name = "legacy_models".to_owned();

    apply_uploaded_model_register_service_name_override(
        &mut bundle,
        &mut finalize,
        Some("resolved_models"),
    )
    .expect("apply service-name override");

    assert_eq!(bundle.service_name.as_ref(), "resolved_models");
    assert_eq!(finalize.service_name, "resolved_models");
    let request = signed_uploaded_model_register_request(bundle, finalize, &authority, &key_pair)
        .expect("override should keep register request signable");
    assert_eq!(
        request.payload.bundle.service_name.as_ref(),
        "resolved_models"
    );
}

#[test]
fn signed_uploaded_model_register_request_rejects_mismatched_finalize_fields() {
    let bundle = sample_uploaded_model_bundle();

    let mut finalize = sample_uploaded_model_finalize_payload();
    finalize.service_name = "other_models".to_owned();
    let error = uploaded_model_register_validation_error(bundle.clone(), finalize);
    assert!(error.contains("must match bundle service_name"));

    let mut finalize = sample_uploaded_model_finalize_payload();
    finalize.model_id = "other-upload".to_owned();
    let error = uploaded_model_register_validation_error(bundle.clone(), finalize);
    assert!(error.contains("must match bundle model_id"));

    let mut finalize = sample_uploaded_model_finalize_payload();
    finalize.weight_version = "2.0.0".to_owned();
    let error = uploaded_model_register_validation_error(bundle.clone(), finalize);
    assert!(error.contains("must match bundle weight_version"));

    let mut finalize = sample_uploaded_model_finalize_payload();
    finalize.bundle_root = Hash::new(b"tampered-bundle-root");
    let error = uploaded_model_register_validation_error(bundle, finalize);
    assert!(error.contains("bundle_root must match"));
}

#[test]
fn signed_uploaded_model_register_request_rejects_empty_finalize_fields() {
    let bundle = sample_uploaded_model_bundle();

    let mut finalize = sample_uploaded_model_finalize_payload();
    finalize.model_name = " \t ".to_owned();
    let error = uploaded_model_register_validation_error(bundle.clone(), finalize);
    assert!(error.contains("model_name must not be empty"));

    let mut finalize = sample_uploaded_model_finalize_payload();
    finalize.artifact_id.clear();
    let error = uploaded_model_register_validation_error(bundle.clone(), finalize);
    assert!(error.contains("artifact_id must not be empty"));

    let mut finalize = sample_uploaded_model_finalize_payload();
    finalize.dataset_ref = "\n".to_owned();
    let error = uploaded_model_register_validation_error(bundle, finalize);
    assert!(error.contains("dataset_ref must not be empty"));
}

#[test]
fn uploaded_model_requests_reject_invalid_urls() {
    assert_invalid_torii_url(
        fetch_torii_soracloud_uploaded_model_encryption_recipient("not-a-url", None, 5),
        "invalid --torii-url",
    );
    assert_invalid_torii_url(
        fetch_torii_soracloud_uploaded_model_status(
            "not-a-url",
            "v1/soracloud/model/upload/status",
            "private_models",
            "1.0.0",
            Some("upload-1"),
            None,
            None,
            None,
            5,
        ),
        "invalid --torii-url",
    );
    assert_invalid_torii_url(
        post_torii_soracloud_mutation(
            "not-a-url",
            "v1/soracloud/deploy",
            &norito::json!({ "noop": true }),
            None,
            5,
        ),
        "invalid --torii-url",
    );
}

#[test]
fn fetch_uploaded_model_status_requires_model_identifier_before_network() {
    let err = fetch_torii_soracloud_uploaded_model_status(
        "http://127.0.0.1:1",
        "v1/soracloud/model/upload/status",
        "private_models",
        "1.0.0",
        None,
        Some(" "),
        None,
        None,
        5,
    )
    .expect_err("missing uploaded-model identifier must fail locally");
    assert!(
        err.to_string()
            .contains("--model-id or --model-name is required")
    );
}

#[test]
fn build_soracloud_mutation_auth_headers_adds_single_sig_freshness_headers() {
    let config = crate::fallback_config();
    let endpoint =
        reqwest::Url::parse("http://127.0.0.1:8080/v1/soracloud/deploy").expect("endpoint");
    let headers = build_soracloud_mutation_auth_headers(&config, &endpoint, br#"{"noop":true}"#)
        .expect("single-sig headers");
    let header_map: BTreeMap<_, _> = headers.into_iter().collect();

    assert_eq!(
        header_map.get(HEADER_IROHA_ACCOUNT),
        Some(&config.account.to_string())
    );
    assert!(header_map.contains_key(HEADER_IROHA_SIGNATURE));
    assert!(header_map.contains_key(HEADER_IROHA_TIMESTAMP_MS));
    assert!(header_map.contains_key(HEADER_IROHA_NONCE));
    assert!(!header_map.contains_key(HEADER_IROHA_WITNESS));
}

#[test]
fn build_soracloud_mutation_auth_headers_reports_nonce_rng_failure() {
    let config = crate::fallback_config();
    let endpoint =
        reqwest::Url::parse("http://127.0.0.1:8080/v1/soracloud/deploy").expect("endpoint");
    let mut rng = FailingSoracloudSignatureNonceRng;

    let error = build_soracloud_mutation_auth_headers_with_rng(
        &config,
        &endpoint,
        br#"{"noop":true}"#,
        &mut rng,
    )
    .expect_err("signature nonce RNG failure");
    let message = format!("{error:?}");

    assert_contains_all!(message => "Soracloud mutation signature nonce OS RNG failed" "failing Soracloud signature nonce RNG");
}

#[test]
fn build_soracloud_mutation_auth_headers_uses_witness_file_when_configured() {
    let mut config = crate::fallback_config();
    let endpoint =
        reqwest::Url::parse("http://127.0.0.1:8080/v1/soracloud/deploy").expect("endpoint");
    let body = br#"{"noop":true}"#;
    let witness = CanonicalRequestWitnessV1 {
        schema_version: CANONICAL_REQUEST_WITNESS_VERSION_V1,
        subject_account: config.account.clone(),
        timestamp_ms: 42,
        nonce: "fixture-witness".to_owned(),
        canonical_request_hash: canonical_request_hash("POST", &endpoint, body),
        signatures: Vec::new(),
    };
    let dir = temp_dir("witness_headers");
    let witness_path = dir.join("witness.json");
    fs::write(
        &witness_path,
        json::to_vec(&witness).expect("encode witness json"),
    )
    .expect("write witness file");
    config.soracloud_http_witness_file = Some(witness_path);

    let headers = build_soracloud_mutation_auth_headers(&config, &endpoint, body).expect("headers");
    let header_map: BTreeMap<_, _> = headers.into_iter().collect();

    assert_eq!(
        header_map.get(HEADER_IROHA_ACCOUNT),
        Some(&config.account.to_string())
    );
    assert!(header_map.contains_key(HEADER_IROHA_WITNESS));
    assert!(!header_map.contains_key(HEADER_IROHA_SIGNATURE));
    assert!(!header_map.contains_key(HEADER_IROHA_TIMESTAMP_MS));
    assert!(!header_map.contains_key(HEADER_IROHA_NONCE));
}

#[test]
fn build_soracloud_mutation_auth_headers_rejects_witness_account_mismatch() {
    let mut config = crate::fallback_config();
    let endpoint =
        reqwest::Url::parse("http://127.0.0.1:8080/v1/soracloud/deploy").expect("endpoint");
    let body = br#"{"noop":true}"#;
    let other_account = AccountId::new(soracloud_fixture_key_pair(0x3D).public_key().clone());
    let witness = CanonicalRequestWitnessV1 {
        schema_version: CANONICAL_REQUEST_WITNESS_VERSION_V1,
        subject_account: other_account,
        timestamp_ms: 42,
        nonce: "fixture-witness".to_owned(),
        canonical_request_hash: canonical_request_hash("POST", &endpoint, body),
        signatures: Vec::new(),
    };
    let dir = temp_dir("witness_account_mismatch");
    let witness_path = dir.join("witness.json");
    fs::write(
        &witness_path,
        json::to_vec(&witness).expect("encode witness json"),
    )
    .expect("write witness file");
    config.soracloud_http_witness_file = Some(witness_path);

    let err = build_soracloud_mutation_auth_headers(&config, &endpoint, body)
        .expect_err("mismatched witness account must fail");
    assert!(err.to_string().contains("subject_account"));
}

#[test]
fn build_soracloud_mutation_auth_headers_rejects_witness_hash_mismatch() {
    let mut config = crate::fallback_config();
    let endpoint =
        reqwest::Url::parse("http://127.0.0.1:8080/v1/soracloud/deploy").expect("endpoint");
    let body = br#"{"noop":true}"#;
    let witness = CanonicalRequestWitnessV1 {
        schema_version: CANONICAL_REQUEST_WITNESS_VERSION_V1,
        subject_account: config.account.clone(),
        timestamp_ms: 42,
        nonce: "fixture-witness".to_owned(),
        canonical_request_hash: Hash::new(b"wrong-hash"),
        signatures: Vec::new(),
    };
    let dir = temp_dir("witness_hash_mismatch");
    let witness_path = dir.join("witness.json");
    fs::write(
        &witness_path,
        json::to_vec(&witness).expect("encode witness json"),
    )
    .expect("write witness file");
    config.soracloud_http_witness_file = Some(witness_path);

    let err = build_soracloud_mutation_auth_headers(&config, &endpoint, body)
        .expect_err("mismatched witness hash must fail");
    assert!(err.to_string().contains("canonical_request_hash"));
}

#[test]
fn deploy_requires_torii_url_after_local_simulator_removal() {
    let dir = temp_dir("deploy_requires_torii");
    let container_path = dir.join("container_manifest.json");
    let service_path = dir.join("service_manifest.json");
    let bundle = fixture_bundle();
    write_json(&container_path, &bundle.container).expect("write container manifest");
    write_json(&service_path, &bundle.service).expect("write service manifest");

    let (authority, key_pair) = soracloud_fixture_identity(0x3E);
    let err = DeployArgs {
        container: container_path,
        service: service_path,
        initial_configs: None,
        initial_secrets: None,
        control: LiveControlPlaneArgs {
            torii_url: None,
            api_token: None,
            timeout_secs: 10,
        },
    }
    .run(MutationMode::Deploy, &authority, &key_pair)
    .expect_err("deploy without torii should fail");
    assert!(err.to_string().contains("--torii-url is required"));
}

fn assert_manifest_backed_service_projection(mode: MutationMode) {
    let (fixture_name, seed, api_token) = match mode {
        MutationMode::Deploy => ("deploy_service_projection", 0x20, Some("token".to_owned())),
        MutationMode::Upgrade => ("upgrade_service_projection", 0x3F, None),
    };
    let dir = temp_dir(fixture_name);
    init_service_template(&dir, "echo_console", InitTemplate::HttpService);
    let server = mock_deployment_server(mode, &["echo_console"]);
    let (authority, key_pair) = install_mock_submission_identity(seed);
    let output = match mode {
        MutationMode::Deploy => DeployArgs {
            container: dir.join("container_manifest.json"),
            service: dir.join("service_manifest.json"),
            initial_configs: None,
            initial_secrets: None,
            control: mock_live_control(&server, api_token.as_deref()),
        }
        .run(mode, &authority, &key_pair),
        MutationMode::Upgrade => UpgradeArgs {
            container: dir.join("container_manifest.json"),
            service: dir.join("service_manifest.json"),
            initial_configs: None,
            initial_secrets: None,
            control: mock_live_control(&server, api_token.as_deref()),
        }
        .run(mode, &authority, &key_pair),
    }
    .unwrap_or_else(|error| panic!("{} should succeed: {error:?}", mode.label_lowercase()));

    assert_eq!(output.service_name, "echo_console");
    assert_eq!(
        output.mode,
        match mode {
            MutationMode::Deploy => "Deploy",
            MutationMode::Upgrade => "Upgrade",
        }
    );
    assert_eq!(output.execution_plane, "HttpService");
    assert_eq!(output.runtime, "Inrou");
    assert_eq!(output.route_path_prefix.as_deref(), Some("/api/v1"));
    assert_eq!(output.lease_volume_count, 2);
    assert_eq!(output.torii_url, server.base_url);
    assert_eq!(output.uses_api_token, mode == MutationMode::Deploy);
    assert!(output.workspace_dir.contains(fixture_name));
    let workspace_script = match mode {
        MutationMode::Deploy => &output.workspace_scripts.local_dev,
        MutationMode::Upgrade => &output.workspace_scripts.upgrade,
    };
    assert!(optional_path_ends_with(
        workspace_script,
        if mode == MutationMode::Deploy {
            "dev.sh"
        } else {
            "upgrade.sh"
        }
    ));
    assert!(service_plan_has_route(
        &output.routes,
        "hosted_http_prefix",
        "/api/v1"
    ));
    assert_json_string(&output.response, "service_name", "echo_console");
    assert_json_string(&output.response, "current_version", "1.0.0");
    assert!(text_items_contain(&output.notes, "live Torii status"));
}

#[test]
fn mutations_return_manifest_backed_service_projections() {
    assert_manifest_backed_service_projection(MutationMode::Deploy);
    assert_manifest_backed_service_projection(MutationMode::Upgrade);
}

#[test]
fn init_http_service_template_scaffolds_inrou_service() {
    let dir = temp_dir("http_service_template");
    let output = init_service_template(&dir, "live_search", InitTemplate::HttpService);

    assert_eq!(output.template, "http-service");
    assert_paths_exist!(dir => "http-service/app/server.mjs" "http-service/build.sh" "http-service/dev.sh" "dev.sh" "build-and-sync.sh" "doctor.sh" "release.sh" "deploy.sh" "upgrade.sh");
    #[cfg(unix)]
    assert_executable_paths(
        &dir,
        &[
            "http-service/build.sh",
            "http-service/dev.sh",
            "dev.sh",
            "build-and-sync.sh",
            "doctor.sh",
            "release.sh",
            "deploy.sh",
            "upgrade.sh",
        ],
    );

    let readme = read_fixture_file(&dir, "http-service/README.md");
    assert_contains_all!(readme => "runtime = Inrou" "SORACLOUD_LEASE_VOLUME_APP_DATA_DIR" "PersistentRootLeaseVolume" "starter routes `/health` and `/echo`");
    assert!(readme.contains(
            "iroha soracloud service plan --container ./container_manifest.json --service ./service_manifest.json"
        ));
    assert_contains_all!(readme => "./dev.sh" "./build-and-sync.sh" "IROHA_BIN" "IROHA_MANIFEST_PATH" "IROHA_CARGO_HOME" "IROHA_CARGO_TARGET_DIR");
    assert!(readme.contains(
            "iroha soracloud service dev --container ./container_manifest.json --service ./service_manifest.json"
        ));
    assert!(readme.contains("wrappers return the same route, handler-count, replica, and"));
    assert!(readme.contains(
            "iroha soracloud service build --container ./container_manifest.json --service ./service_manifest.json"
        ));
    assert!(readme.contains("TORII_URL=http://127.0.0.1:8080 ./deploy.sh"));
    assert!(readme.contains(
            "iroha soracloud service deploy --container ./container_manifest.json --service ./service_manifest.json --torii-url http://127.0.0.1:8080"
        ));
    assert!(
        readme.contains(
            "direct `iroha soracloud service deploy` and `upgrade` commands also keep the"
        )
    );
    assert!(readme.contains("TORII_URL=http://127.0.0.1:8080 ./upgrade.sh"));
    assert!(readme.contains(
            "iroha soracloud service upgrade --container ./container_manifest.json --service ./service_manifest.json --torii-url http://127.0.0.1:8080"
        ));
    assert!(readme.contains(
            "iroha soracloud service status --container ./container_manifest.json --service ./service_manifest.json --torii-url http://127.0.0.1:8080"
        ));
    assert_contains_all!(readme => "status` is driven from `--container` plus `--service`" "## Service control-plane commands" "`service_plan` projection that `plan` reports");
    assert!(readme.contains(
            "iroha soracloud service config-status --container ./container_manifest.json --service ./service_manifest.json --torii-url http://127.0.0.1:8080"
        ));
    assert!(readme.contains(
            "iroha soracloud service secret-status --container ./container_manifest.json --service ./service_manifest.json --torii-url http://127.0.0.1:8080"
        ));
    assert!(readme.contains(
            "iroha soracloud service rollback --container ./container_manifest.json --service ./service_manifest.json --torii-url http://127.0.0.1:8080"
        ));
    assert_contains_all!(readme => "hf deploy" "hf status" "training-job-*" "model artifact-*" "model weight-*" "model upload-encryption-recipient" "model upload-register" "model upload-status");
    let deploy_sh = read_fixture_file(&dir, "deploy.sh");
    assert_contains_all!(deploy_sh => "soracloud service deploy" "${BASH_SOURCE[0]}");
    assert!(!deploy_sh.contains("${{BASH_SOURCE[0]}}"));
    assert_contains_all!(deploy_sh => "IROHA_BIN" "IROHA_MANIFEST_PATH" "IROHA_CARGO_HOME" "IROHA_CARGO_TARGET_DIR" "exec \"${IROHA_CMD[@]}\"");
    let build_and_sync_sh = read_fixture_file(&dir, "build-and-sync.sh");
    assert_contains_all!(build_and_sync_sh => "IROHA_BIN" "IROHA_MANIFEST_PATH" "IROHA_CARGO_HOME" "IROHA_CARGO_TARGET_DIR" "\"${IROHA_CMD[@]}\"");
    let doctor_sh = read_fixture_file(&dir, "doctor.sh");
    assert_contains_all!(doctor_sh => "\"$SCRIPT_DIR/build-and-sync.sh\"" "soracloud service plan" "IROHA_BIN" "IROHA_MANIFEST_PATH" "exec \"${IROHA_CMD[@]}\"");
    let release_sh = read_fixture_file(&dir, "release.sh");
    assert_contains_all!(release_sh => "\"$SCRIPT_DIR/doctor.sh\"" "soracloud service deploy" "IROHA_BIN" "IROHA_MANIFEST_PATH" "exec \"${IROHA_CMD[@]}\"");
    let upgrade_sh = read_fixture_file(&dir, "upgrade.sh");
    assert_contains_all!(upgrade_sh => "soracloud service upgrade" "\"$SCRIPT_DIR/build-and-sync.sh\"" "IROHA_BIN" "IROHA_MANIFEST_PATH" "IROHA_CARGO_HOME" "IROHA_CARGO_TARGET_DIR" "exec \"${IROHA_CMD[@]}\"");
    if bash_available() {
        bash_syntax_checks!(dir => "dev.sh" "build-and-sync.sh" "doctor.sh" "release.sh" "deploy.sh" "upgrade.sh");
    }

    let server = read_fixture_file(&dir, "http-service/app/server.mjs");
    assert_contains_all!(server => "/echo" "SORACLOUD_LEASE_VOLUME_APP_DATA_DIR");
    assert_contains_none!(server => "/search" "/airports/search");

    let container: SoraContainerManifestV1 =
        load_json(&dir.join("container_manifest.json")).expect("container manifest");
    assert_eq!(container.runtime, SoraContainerRuntimeV1::Inrou);
    assert_eq!(container.bundle_path, "/app/server.mjs");
    assert!(container.inrou.is_some());

    let service: SoraServiceManifestV1 =
        load_json(&dir.join("service_manifest.json")).expect("service manifest");
    assert_eq!(
        service.execution_plane,
        SoraServiceExecutionPlaneV1::HttpService
    );
    assert_eq!(service_route_prefix(&service), Some("/api/v1"));
    assert_eq!(service.replicas.get(), 1);
    assert!(service.handlers.is_empty());
    assert_eq!(service.lease_volumes.len(), 2);
    assert_eq!(
        service.lease_volumes[0].kind,
        SoraLeaseVolumeKindV1::PersistentRootLeaseVolume
    );
    assert_eq!(service.lease_volumes[1].volume_name.as_ref(), "app_data");
}

#[test]
fn generated_http_service_scaffold_smoke_serves_health_and_echo() {
    let dir = init_http_service_fixture("http_service_smoke");

    let server_path = dir.join("http-service/app/server.mjs");
    if !node_available() {
        let server = fs::read_to_string(&server_path).expect("read http-service server");
        assert_contains_all!(server => "/echo" "SORACLOUD_LEASE_VOLUME_APP_DATA_DIR");
        return;
    }

    let harness_path = dir.join("http_service_smoke.mjs");
    let app_data_dir = dir.join("app-data");
    let mut script = include_str!(
        "../test_assets/generated_http_service_scaffold_smoke_serves_health_and_echo.mjs"
    )
    .to_owned();
    script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
    script = script.replace("__APP_DATA_DIR__", &js_string_literal(&app_data_dir));
    fs::write(&harness_path, script).expect("write http-service smoke harness");
    run_node_harness(&harness_path);
}

#[test]
fn local_plan_http_service_reports_workspace_scripts_and_hosted_runtime() {
    let dir = init_http_service_fixture("http_service_local_plan");

    let output = LocalPlanArgs {
        container: dir.join("container_manifest.json"),
        service: dir.join("service_manifest.json"),
    }
    .run()
    .expect("plan should succeed");

    assert_eq!(output.service_name, "echo_console");
    assert_eq!(output.execution_plane, "HttpService");
    assert_eq!(output.runtime, "Inrou");
    assert_eq!(output.route_path_prefix.as_deref(), Some("/api/v1"));
    assert_eq!(output.replica_count, 1);
    assert_eq!(output.lease_volume_count, 2);
    assert_eq!(output.handler_count, 0);
    assert!(output.workspace_dir.contains("http_service_local_plan"));
    assert_core_workspace_scripts(&output.workspace_scripts);
    assert!(service_plan_has_route(
        &output.routes,
        "hosted_http_prefix",
        "/api/v1"
    ));
    assert!(text_items_contain(
        &output.notes,
        "hosted HttpService + Inrou"
    ));
}

#[test]
fn local_plan_single_api_service_reports_deterministic_handler_routes() {
    let dir = init_app_fixture("single_api_service_local_plan", AppInitTemplate::SingleApi);

    let output = LocalPlanArgs {
        container: dir.join("services/api/container_manifest.json"),
        service: dir.join("services/api/service_manifest.json"),
    }
    .run()
    .expect("plan should succeed");

    assert_eq!(output.service_name, "travel-ops_api");
    assert_eq!(output.execution_plane, "DeterministicService");
    assert_eq!(output.runtime, "Ivm");
    assert_eq!(output.route_path_prefix.as_deref(), Some("/api"));
    assert_eq!(output.handler_count, 1);
    assert_eq!(output.state_binding_count, 0);
    assert_eq!(output.lease_volume_count, 0);
    assert!(output.workspace_dir.contains("services/api"));
    assert!(optional_path_ends_with(
        &output.workspace_scripts.local_dev,
        "dev.sh"
    ));
    assert_eq!(output.workspace_scripts.build_and_sync, None);
    assert_eq!(output.workspace_scripts.deploy, None);
    assert_eq!(output.workspace_scripts.upgrade, None);
    assert!(service_plan_has_route(
        &output.routes,
        "service_prefix",
        "/api"
    ));
    assert!(output.routes.iter().any(|route| {
        route.route_kind == "handler"
            && route.handler_name.as_deref() == Some("healthz")
            && route.path == "/api/healthz"
            && route.handler_class.as_deref() == Some("Query")
    }));
    assert!(text_items_contain(&output.notes, "deterministic IVM"));
}

#[test]
fn local_dev_http_service_dry_run_reports_manifest_adjacent_script() {
    let dir = init_http_service_fixture("http_service_local_dev_dry_run");

    let output = run_service_local_dev_fixture(&dir, true);

    assert_eq!(output.mode, "dry_run");
    assert_eq!(output.execution_plane, "HttpService");
    assert_eq!(output.runtime, "Inrou");
    assert_eq!(output.command, vec!["./dev.sh".to_owned()]);
    assert!(output.script_path.ends_with("dev.sh"));
    assert!(
        output
            .working_dir
            .contains("http_service_local_dev_dry_run")
    );
    assert_eq!(output.route_path_prefix.as_deref(), Some("/api/v1"));
    assert_eq!(output.replica_count, 1);
    assert_eq!(output.lease_volume_count, 2);
    assert!(optional_path_ends_with(
        &output.workspace_scripts.local_dev,
        "dev.sh"
    ));
    assert!(service_plan_has_route(
        &output.routes,
        "hosted_http_prefix",
        "/api/v1"
    ));
    assert!(text_items_contain(
        &output.notes,
        "hosted HttpService + Inrou"
    ));
}

#[test]
fn local_dev_http_service_executes_manifest_adjacent_script() {
    if !bash_available() {
        return;
    }

    let dir = init_http_service_fixture("http_service_local_dev_run");

    let _local_dev_script = install_executable_test_script(
        &dir,
        "dev.sh",
        include_str!("../test_assets/local_dev_http_service_executes_manifest_adjacent_script.sh"),
    );

    let output = run_service_local_dev_fixture(&dir, false);

    assert_eq!(output.mode, "completed");
    assert_eq!(output.execution_plane, "HttpService");
    assert_eq!(output.runtime, "Inrou");
    assert_eq!(output.route_path_prefix.as_deref(), Some("/api/v1"));
    assert!(optional_path_ends_with(
        &output.workspace_scripts.build_and_sync,
        "build-and-sync.sh"
    ));
    assert_eq!(output.command, vec!["./dev.sh".to_owned()]);
    assert!(
        dir.join("http-service-dev-ran.txt").exists(),
        "dev command should run the manifest-adjacent script"
    );
}

#[test]
fn local_dev_http_service_treats_interrupt_exit_as_successful_session_end() {
    if !bash_available() {
        return;
    }

    let dir = init_http_service_fixture("http_service_local_dev_interrupt");

    let _local_dev_script = install_executable_test_script(
        &dir,
        "dev.sh",
        include_str!(
            "../test_assets/local_dev_http_service_treats_interrupt_exit_as_successful_session_end.sh"
        ),
    );

    let output = run_service_local_dev_fixture(&dir, false);

    assert_eq!(output.mode, "interrupted");
    assert_eq!(output.exit_status, Some(130));
    assert_eq!(output.route_path_prefix.as_deref(), Some("/api/v1"));
    assert!(optional_path_ends_with(
        &output.workspace_scripts.upgrade,
        "upgrade.sh"
    ));
    assert!(text_items_contain(&output.notes, "interactive interrupt"));
}

#[test]
fn build_and_sync_http_service_executes_manifest_adjacent_script() {
    if !bash_available() {
        return;
    }

    let dir = init_http_service_fixture("http_service_build_and_sync_run");

    let _build_and_sync_script = install_executable_test_script(
        &dir,
        "build-and-sync.sh",
        include_str!(
            "../test_assets/build_and_sync_http_service_executes_manifest_adjacent_script.sh"
        ),
    );

    let output = BuildAndSyncArgs {
        container: dir.join("container_manifest.json"),
        service: dir.join("service_manifest.json"),
        dry_run: false,
    }
    .run()
    .expect("build-and-sync execution should succeed");

    assert_eq!(output.mode, "completed");
    assert_eq!(output.execution_plane, "HttpService");
    assert_eq!(output.runtime, "Inrou");
    assert_eq!(output.route_path_prefix.as_deref(), Some("/api/v1"));
    assert_eq!(output.lease_volume_count, 2);
    assert!(optional_path_ends_with(
        &output.workspace_scripts.deploy,
        "deploy.sh"
    ));
    assert_eq!(output.command, vec!["./build-and-sync.sh".to_owned()]);
    assert!(
        dir.join("http-service-build-and-sync-ran.txt").exists(),
        "build-and-sync command should run the manifest-adjacent script"
    );
    assert!(text_items_contain(
        &output.notes,
        "build-and-sync completed"
    ));
}

#[test]
fn deploy_workspace_http_service_dry_run_reports_manifest_adjacent_script() {
    let dir = init_http_service_fixture("http_service_deploy_workspace_dry_run");

    let output = WorkspaceMutationArgs {
        container: dir.join("container_manifest.json"),
        service: dir.join("service_manifest.json"),
        initial_configs: None,
        initial_secrets: None,
        control: live_control("http://127.0.0.1:8080", Some("token"), 37),
        dry_run: true,
    }
    .run(MutationMode::Deploy)
    .expect("deploy dry-run should succeed");

    assert_eq!(output.mode, "dry_run");
    assert_eq!(output.script_name, "deploy.sh");
    assert_eq!(output.execution_plane, "HttpService");
    assert_eq!(output.runtime, "Inrou");
    assert_eq!(output.torii_url, "http://127.0.0.1:8080");
    assert!(output.uses_api_token);
    assert_eq!(output.route_path_prefix.as_deref(), Some("/api/v1"));
    assert_eq!(output.state_binding_count, 0);
    assert_eq!(output.lease_volume_count, 2);
    assert!(optional_path_ends_with(
        &output.workspace_scripts.deploy,
        "deploy.sh"
    ));
    assert_eq!(
        output.command,
        vec![
            "./deploy.sh".to_owned(),
            "--timeout-secs".to_owned(),
            "37".to_owned(),
        ]
    );
    assert!(output.script_path.ends_with("deploy.sh"));
    assert!(text_items_contain(&output.notes, "exporting TORII_URL"));
}

#[test]
fn deploy_workspace_http_service_executes_manifest_adjacent_script() {
    if !bash_available() {
        return;
    }

    let dir = init_http_service_fixture("http_service_deploy_workspace_run");

    let configs_path = dir.join("materials").join("configs.json");
    let secrets_path = dir.join("materials").join("secrets.json");
    fs::create_dir_all(configs_path.parent().expect("materials parent"))
        .expect("create materials dir");
    fs::write(&configs_path, "{}").expect("write configs");
    fs::write(&secrets_path, "{}").expect("write secrets");
    let resolved_configs = fs::canonicalize(&configs_path).expect("canonicalize configs");
    let resolved_secrets = fs::canonicalize(&secrets_path).expect("canonicalize secrets");

    let _deploy_script = install_executable_test_script(
        &dir,
        "deploy.sh",
        include_str!(
            "../test_assets/deploy_workspace_http_service_executes_manifest_adjacent_script.sh"
        ),
    );

    let output = WorkspaceMutationArgs {
        container: dir.join("container_manifest.json"),
        service: dir.join("service_manifest.json"),
        initial_configs: Some(configs_path),
        initial_secrets: Some(secrets_path),
        control: live_control("http://127.0.0.1:8080", Some("top-secret"), 27),
        dry_run: false,
    }
    .run(MutationMode::Deploy)
    .expect("deploy execution should succeed");

    assert_eq!(output.mode, "completed");
    assert_eq!(output.exit_status, Some(0));
    assert_eq!(output.script_name, "deploy.sh");
    assert_eq!(output.execution_plane, "HttpService");
    assert_eq!(output.runtime, "Inrou");
    assert_eq!(output.torii_url, "http://127.0.0.1:8080");
    assert!(output.uses_api_token);
    assert_eq!(output.route_path_prefix.as_deref(), Some("/api/v1"));
    assert!(optional_path_ends_with(
        &output.workspace_scripts.local_dev,
        "dev.sh"
    ));
    assert_fixture_file_eq(&dir, "deploy-torii.txt", "http://127.0.0.1:8080");
    assert_fixture_file_eq(&dir, "deploy-token.txt", "top-secret");
    let args = fs::read_to_string(dir.join("deploy-args.txt")).expect("read deploy args");
    assert!(args.contains("--initial-configs"));
    assert!(args.contains(resolved_configs.to_string_lossy().as_ref()));
    assert!(args.contains("--initial-secrets"));
    assert!(args.contains(resolved_secrets.to_string_lossy().as_ref()));
    assert_contains_all!(args => "--timeout-secs" "27");
    assert!(text_items_contain(&output.notes, "deploy completed"));
}

#[test]
fn upgrade_workspace_http_service_executes_manifest_adjacent_script() {
    if !bash_available() {
        return;
    }

    let dir = init_http_service_fixture("http_service_upgrade_workspace_run");

    let _upgrade_script = install_executable_test_script(
        &dir,
        "upgrade.sh",
        include_str!(
            "../test_assets/upgrade_workspace_http_service_executes_manifest_adjacent_script.sh"
        ),
    );

    let output = WorkspaceMutationArgs {
        container: dir.join("container_manifest.json"),
        service: dir.join("service_manifest.json"),
        initial_configs: None,
        initial_secrets: None,
        control: live_control("http://127.0.0.1:8080", None, 19),
        dry_run: false,
    }
    .run(MutationMode::Upgrade)
    .expect("upgrade execution should succeed");

    assert_eq!(output.mode, "completed");
    assert_eq!(output.exit_status, Some(0));
    assert_eq!(output.script_name, "upgrade.sh");
    assert_eq!(output.route_path_prefix.as_deref(), Some("/api/v1"));
    assert!(optional_path_ends_with(
        &output.workspace_scripts.upgrade,
        "upgrade.sh"
    ));
    assert_fixture_file_eq(&dir, "upgrade-torii.txt", "http://127.0.0.1:8080");
    let args = fs::read_to_string(dir.join("upgrade-args.txt")).expect("read upgrade args");
    assert_contains_all!(args => "--timeout-secs" "19");
    assert!(text_items_contain(&output.notes, "upgrade completed"));
}

#[test]
fn init_site_template_scaffolds_vue_and_sorafs_workflow() {
    let dir = temp_dir("site_template");
    let output = init_service_template(&dir, "docs_portal", InitTemplate::Site);

    assert_eq!(output.template, "site");
    assert!(!dir.join("registry.json").exists());
    assert_paths_exist!(dir => "site/package.json" "site/src/App.vue");

    let readme = read_fixture_file(&dir, "site/README.md");
    assert_contains_all!(readme => "iroha app sorafs toolkit pack" "alias-namespace soradns");

    let container: SoraContainerManifestV1 =
        load_json(&dir.join("container_manifest.json")).expect("container manifest");
    assert_eq!(container.runtime, SoraContainerRuntimeV1::Ivm);
    let service: SoraServiceManifestV1 =
        load_json(&dir.join("service_manifest.json")).expect("service manifest");
    assert_eq!(service_route_prefix(&service), Some("/"));
    assert_eq!(service.handlers.len(), 1);
    assert_eq!(service.handlers[0].handler_name.as_ref(), "assets");
    assert_eq!(service.handlers[0].class, SoraServiceHandlerClassV1::Asset);
    assert_eq!(service.artifacts.len(), 1);
    assert_eq!(service.artifacts[0].kind, SoraArtifactKindV1::StaticAsset);
    assert_eq!(
        service.artifacts[0].handler_name.as_ref().map(Name::as_ref),
        Some("assets")
    );
}

#[test]
fn init_webapp_template_scaffolds_frontend_and_api() {
    let dir = temp_dir("webapp_template");
    let output = init_service_template(&dir, "agent_console", InitTemplate::Webapp);

    assert_eq!(output.template, "webapp");
    assert_paths_exist!(dir => "webapp/frontend/package.json" "webapp/api/server.mjs");

    let api = read_fixture_file(&dir, "webapp/api/server.mjs");
    assert_contains_all!(api => "/api/auth/challenge" "/api/auth/login" "/api/auth/logout" "/api/auth/me" "AUTH_CHALLENGE_REPLAYED");
    assert!(
        !api.contains("verifyChainIdentity"),
        "placeholder auth stub must be removed from webapp scaffold"
    );
    assert!(
        !api.contains("TODO"),
        "placeholder TODO markers must be removed from webapp scaffold auth"
    );

    let readme = read_fixture_file(&dir, "webapp/README.md");
    assert_contains_all!(readme => "SESSION_HMAC_KEY" "AUTH_SESSION_TTL_SECS" "AUTH_CHALLENGE_TTL_SECS" "AUTH_CAPABILITY_MAP_JSON" "AUTH_REQUIRE_EXTERNAL_SHARED_STATE" "PUBLIC_BASE_URL");

    let service: SoraServiceManifestV1 =
        load_json(&dir.join("service_manifest.json")).expect("service manifest");
    assert_eq!(service_route_prefix(&service), Some("/api"));
    assert_state_bindings(
        &service,
        &[
            ("/state/auth/challenges", None, None),
            ("/state/auth/sessions", None, None),
        ],
    );
    assert_eq!(service.handlers.len(), 2);
    assert_handler_classes(
        &service,
        &[
            (0, SoraServiceHandlerClassV1::Query),
            (1, SoraServiceHandlerClassV1::Update),
        ],
    );
    assert_handler_mailboxes(&service, &[(1, "updates")]);
    assert_eq!(service.artifacts.len(), 1);
    assert_eq!(service.artifacts[0].kind, SoraArtifactKindV1::Journal);
    assert_eq!(
        service.artifacts[0].handler_name.as_ref().map(Name::as_ref),
        Some("update")
    );
}

#[test]
fn init_pii_app_template_scaffolds_private_policy_workflows() {
    let dir = temp_dir("pii_app_template");
    let output = init_service_template(&dir, "clinic_console", InitTemplate::PiiApp);

    assert_eq!(output.template, "pii-app");
    assert_paths_exist!(dir => "pii-app/frontend/package.json" "pii-app/api/server.mjs");
    assert!(
        dir.join("pii-app/policy/consent_policy_template.json")
            .exists()
    );
    assert!(
        dir.join("pii-app/policy/retention_policy_template.json")
            .exists()
    );
    assert!(
        dir.join("pii-app/policy/deletion_workflow_template.json")
            .exists()
    );

    let readme = read_fixture_file(&dir, "pii-app/README.md");
    assert_contains_all!(readme => "consent_policy_template.json" "retention_policy_template.json" "deletion_workflow_template.json" "AUTH_CAPABILITY_MAP_JSON" "AUTH_REQUIRE_EXTERNAL_SHARED_STATE");

    let api = read_fixture_file(&dir, "pii-app/api/server.mjs");
    assert_contains_all!(api => "/pii/api/auth/challenge" "/pii/api/auth/login" "requireAuthenticatedSession" "pii.records.read" "pii.consent.grant" "pii.consent.revoke" "pii.records.retention.sweep" "pii.records.delete");
    assert!(
        !api.contains("verifyChainIdentity"),
        "placeholder auth stub must be removed from pii-app scaffold"
    );
    assert!(
        !api.contains("TODO"),
        "placeholder TODO markers must be removed from pii-app scaffold auth"
    );

    let service: SoraServiceManifestV1 =
        load_json(&dir.join("service_manifest.json")).expect("service manifest");
    assert_eq!(service_route_prefix(&service), Some("/pii/api"));
    assert_state_bindings(
        &service,
        &[
            (
                "/state/pii/records",
                Some("pii_records"),
                Some(SoraStateEncryptionV1::FheCiphertext),
            ),
            ("/state/pii/consent", Some("pii_consent_events"), None),
            ("/state/auth/challenges", None, None),
            ("/state/auth/sessions", None, None),
        ],
    );
    assert_eq!(service.handlers.len(), 3);
    assert_handler_classes(
        &service,
        &[
            (0, SoraServiceHandlerClassV1::Query),
            (1, SoraServiceHandlerClassV1::Update),
            (2, SoraServiceHandlerClassV1::PrivateUpdate),
        ],
    );
    assert_handler_mailboxes(&service, &[(1, "updates"), (2, "private_updates")]);
    assert_eq!(service.artifacts.len(), 2);
    assert_eq!(service.artifacts[0].kind, SoraArtifactKindV1::Journal);
    assert_eq!(service.artifacts[1].kind, SoraArtifactKindV1::Checkpoint);
}

#[test]
fn app_init_single_api_template_scaffolds_admissible_root_binding_service() {
    let dir = temp_dir("single_api_template");
    let output = init_app_template(&dir, AppInitTemplate::SingleApi);

    assert_eq!(output.template, "single-api");
    assert_paths_exist!(dir => "web/package.json" "web/src/App.vue" "services/api/contract/api_service.ko" "services/api/dev-server.mjs" "services/api/dev.sh" "services/api/build.sh" "services/api/verify-build.sh" "dev.sh" "build-and-sync.sh" "deploy.sh" "upgrade.sh");
    #[cfg(unix)]
    assert_executable_paths(
        &dir,
        &[
            "services/api/dev.sh",
            "services/api/build.sh",
            "services/api/verify-build.sh",
            "dev.sh",
            "build-and-sync.sh",
            "deploy.sh",
            "upgrade.sh",
        ],
    );
    assert!(
        output
            .template_artifacts
            .iter()
            .any(|path| path.ends_with("services/api/build.sh"))
    );

    let manifest: SoracloudAppManifestV1 =
        load_json(&dir.join("app_manifest.json")).expect("app manifest");
    assert_eq!(
        manifest
            .static_site
            .as_ref()
            .map(|site| site.publish_mode.as_str()),
        Some(APP_STATIC_SITE_PUBLISH_MODE_ROOT_BINDING)
    );
    assert_eq!(manifest.services.len(), 1);
    assert_eq!(
        manifest.services[0].bundle_file.as_deref(),
        Some("services/api/build/api-service.to")
    );

    let container: SoraContainerManifestV1 =
        load_json(&dir.join("services/api/container_manifest.json")).expect("container");
    let service: SoraServiceManifestV1 =
        load_json(&dir.join("services/api/service_manifest.json")).expect("service");
    assert_eq!(container.runtime, SoraContainerRuntimeV1::Ivm);
    assert_eq!(
        service.execution_plane,
        SoraServiceExecutionPlaneV1::DeterministicService
    );
    assert_eq!(service_route_prefix(&service), Some("/api"));
    assert_eq!(service.handlers.len(), 1);
    assert_eq!(service.handlers[0].handler_name.as_ref(), "healthz");
    assert_eq!(service.handlers[0].class, SoraServiceHandlerClassV1::Query);
    assert_eq!(service.handlers[0].route_path.as_deref(), Some("/healthz"));
    assert_eq!(
        service.handlers[0].certified_response,
        SoraCertifiedResponsePolicyV1::AuditReceipt
    );

    let frontend_app = read_fixture_file(&dir, "web/src/App.vue");
    assert!(frontend_app.contains("fetch(\"/api/healthz\")"));
    let frontend_vite = read_fixture_file(&dir, "web/vite.config.ts");
    assert_contains_all!(frontend_vite => "SORACLOUD_SINGLE_API_DEV_PROXY_TARGET" "\"/api\"");

    let contract = read_fixture_file(&dir, "services/api/contract/api_service.ko");
    assert_contains_all!(contract => "seiyaku travel_ops_api_service {" "view fn serve_healthz");
    let dev_server = read_fixture_file(&dir, "services/api/dev-server.mjs");
    assert_contains_all!(dev_server => "/api/healthz" "local_dev_shim");

    let api_readme = read_fixture_file(&dir, "services/api/README.md");
    assert_contains_all!(api_readme => "./dev.sh" "./verify-build.sh" "koto build");

    let readme = read_fixture_file(&dir, "README.md");
    assert_contains_all!(readme => "./dev.sh" "./build-and-sync.sh" "IROHA_BIN" "IROHA_MANIFEST_PATH" "IROHA_CARGO_HOME" "IROHA_CARGO_TARGET_DIR" "app dev --manifest ./app_manifest.json" "app build --manifest ./app_manifest.json" "app doctor --manifest ./app_manifest.json" "app release --manifest ./app_manifest.json" "TORII_URL=http://127.0.0.1:8080 ./deploy.sh");
    assert!(readme.contains(
            "iroha soracloud app deploy --manifest ./app_manifest.json --torii-url http://127.0.0.1:8080"
        ));
    assert!(readme.contains("TORII_URL=http://127.0.0.1:8080 ./upgrade.sh"));
    assert!(readme.contains(
            "iroha soracloud app upgrade --manifest ./app_manifest.json --torii-url http://127.0.0.1:8080"
        ));
    assert_contains_all!(readme => "https://travel-ops.sora/api/healthz" "./verify-build.sh" "app plan --manifest ./app_manifest.json" "workspace_dir" "workspace_scripts" "root `hostname`" "child service scripts");
    assert!(readme.contains(
            "iroha soracloud app status --manifest ./app_manifest.json --torii-url http://127.0.0.1:8080"
        ));
    assert_contains_all!(readme => "Torii control-plane status" "publish projection" "top-level `routes` split" "root `manifest_path`" "root `workspace_scripts`" "services/api/container_manifest.json" "services/api/service_manifest.json" "attach the same local `service_plan` projection");
    let upgrade_sh = read_fixture_file(&dir, "upgrade.sh");
    assert_contains_all!(upgrade_sh => "soracloud app upgrade" "\"$SCRIPT_DIR/build-and-sync.sh\"" "IROHA_BIN" "IROHA_MANIFEST_PATH" "IROHA_CARGO_HOME" "IROHA_CARGO_TARGET_DIR" "exec \"${IROHA_CMD[@]}\"");
    let build_and_sync_sh = read_fixture_file(&dir, "build-and-sync.sh");
    assert_contains_all!(build_and_sync_sh => "IROHA_BIN" "IROHA_MANIFEST_PATH" "IROHA_CARGO_HOME" "IROHA_CARGO_TARGET_DIR" "\"${IROHA_CMD[@]}\"");
    if bash_available() {
        bash_syntax_checks!(dir => "dev.sh" "build-and-sync.sh" "deploy.sh" "upgrade.sh");
    }

    let bundle = SoraDeploymentBundleV1 {
        schema_version: SORA_DEPLOYMENT_BUNDLE_VERSION_V1,
        container,
        service,
    };
    bundle
        .validate_for_admission()
        .expect("single-api scaffold should be admissible");
}

#[test]
fn generated_single_api_dev_server_smoke_serves_healthz() {
    let dir = init_app_fixture("single_api_dev_smoke", AppInitTemplate::SingleApi);

    let server_path = dir.join("services/api/dev-server.mjs");
    if !node_available() {
        let server = fs::read_to_string(&server_path).expect("read single-api dev server");
        assert_contains_all!(server => "/api/healthz" "local_dev_shim");
        return;
    }

    let harness_path = dir.join("single_api_dev_smoke.mjs");
    let mut script =
        include_str!("../test_assets/generated_single_api_dev_server_smoke_serves_healthz.mjs")
            .to_owned();
    script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
    fs::write(&harness_path, script).expect("write single-api dev smoke harness");
    run_node_harness(&harness_path);
}

#[test]
fn normalized_contract_identifier_rewrites_dns_labels_into_koto_safe_names() {
    assert_eq!(normalized_contract_identifier("travel-ops"), "travel_ops");
    assert_eq!(normalized_contract_identifier("travel ops"), "travel_ops");
    assert_eq!(
        normalized_contract_identifier("9lives-api"),
        "sora_9lives_api"
    );
    assert_eq!(normalized_contract_identifier("---"), "sora_contract");
}

#[test]
fn app_init_split_app_template_scaffolds_live_and_vault_services() {
    let dir = temp_dir("split_app_template");
    let output = init_app_template(&dir, AppInitTemplate::SplitApp);

    assert_eq!(output.template, "split-app");
    assert_paths_exist!(dir => "frontend/src/App.vue" "services/live/app/server.mjs" "services/live/dev.sh" "services/live/inrou/README.md" "services/live/inrou/x86_64/.gitkeep" "services/live/inrou/aarch64/.gitkeep" "services/vault/contract/vault_api.ko" "services/vault/dev-server.mjs" "services/vault/dev.sh" "services/vault/verify-build.sh" "dev.sh" "build-and-sync.sh" "deploy.sh" "upgrade.sh");
    #[cfg(unix)]
    assert_executable_paths(
        &dir,
        &[
            "services/live/build.sh",
            "services/live/dev.sh",
            "services/vault/build.sh",
            "services/vault/dev.sh",
            "services/vault/verify-build.sh",
            "dev.sh",
            "build-and-sync.sh",
            "doctor.sh",
            "release.sh",
            "deploy.sh",
            "upgrade.sh",
        ],
    );

    let manifest: SoracloudAppManifestV1 =
        load_json(&dir.join("app_manifest.json")).expect("app manifest");
    assert_eq!(
        manifest
            .static_site
            .as_ref()
            .map(|site| site.dist_dir.as_str()),
        Some("frontend/dist")
    );
    assert_eq!(
        manifest
            .static_site
            .as_ref()
            .map(|site| site.publish_mode.as_str()),
        Some(APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY)
    );
    assert_eq!(manifest.services.len(), 2);
    assert!(
        manifest
            .services
            .iter()
            .any(|service| service.bundle_file.as_deref()
                == Some("services/live/build/live-api.tgz"))
    );
    assert!(
        manifest
            .services
            .iter()
            .any(|service| service.bundle_file.as_deref()
                == Some("services/vault/build/vault-api.to"))
    );

    let live_container: SoraContainerManifestV1 =
        load_json(&dir.join("services/live/container_manifest.json")).expect("live container");
    let live_service: SoraServiceManifestV1 =
        load_json(&dir.join("services/live/service_manifest.json")).expect("live service");
    assert_eq!(live_container.runtime, SoraContainerRuntimeV1::Inrou);
    assert_eq!(
        live_service.execution_plane,
        SoraServiceExecutionPlaneV1::HttpService
    );
    assert_eq!(service_route_prefix(&live_service), Some("/api/v1"));
    assert_eq!(live_service.replicas.get(), 1);
    assert_eq!(live_service.lease_volumes.len(), 5);
    let inrou = live_container.inrou.expect("live inrou manifest");
    assert_eq!(inrou.guest_os, SoraInrouGuestOsV1::DebianSlim);
    let x86_64 = inrou_guest_image(&inrou, SoraInrouGuestIsaV1::X8664);
    let aarch64 = inrou_guest_image(&inrou, SoraInrouGuestIsaV1::Aarch64);
    assert_eq!(x86_64.kernel_image_path, "/inrou/x86_64/vmlinux");
    assert_eq!(x86_64.rootfs_image_path, "/inrou/x86_64/rootfs.ext4");
    assert_eq!(aarch64.kernel_image_path, "/inrou/aarch64/vmlinux");
    assert_eq!(aarch64.rootfs_image_path, "/inrou/aarch64/rootfs.ext4");
    assert_eq!(
        inrou.ssh_authorized_keys,
        vec!["ssh-ed25519 CHANGE_ME soracloud-inrou-template".to_owned()]
    );

    let live_server = read_fixture_file(&dir, "services/live/app/server.mjs");
    assert_contains_all!(live_server => "/airports/search" "/filters/metadata" "/luxury/catalog" "/links/resolve");
    assert!(
        !live_server.contains("\"BNE\""),
        "split-app live scaffold must not fabricate airport defaults"
    );
    assert!(
        !live_server.contains("\"HND\""),
        "split-app live scaffold must not fabricate destination defaults"
    );
    assert!(
        !live_server.contains("\"business\""),
        "split-app live scaffold must not fabricate cabin defaults"
    );
    let live_inrou_readme = read_fixture_file(&dir, "services/live/inrou/README.md");
    assert_contains_all!(live_inrou_readme => "x86_64/vmlinux" "aarch64/vmlinux");

    let vault_container: SoraContainerManifestV1 =
        load_json(&dir.join("services/vault/container_manifest.json")).expect("vault container");
    let vault_service: SoraServiceManifestV1 =
        load_json(&dir.join("services/vault/service_manifest.json")).expect("vault service");
    assert_eq!(vault_container.runtime, SoraContainerRuntimeV1::Ivm);
    assert_eq!(
        vault_service.execution_plane,
        SoraServiceExecutionPlaneV1::DeterministicService
    );
    assert!(service_has_state_binding(
        &vault_service,
        "/state/users/preferences"
    ));
    assert!(service_has_state_binding(
        &vault_service,
        "/state/users/saved_searches"
    ));
    for (route, expected) in [
        ("/auth/login", true),
        ("/auth/me", true),
        ("/v1/user/saved-searches", true),
        ("/auth/health", false),
    ] {
        assert_eq!(service_has_handler_route(&vault_service, route), expected);
    }

    let vault_contract = read_fixture_file(&dir, "services/vault/contract/vault_api.ko");
    assert!(vault_contract.contains("seiyaku travel_ops_vault_api {"));
    assert!(!vault_contract.contains("seiyaku travel-ops_vault_api {"));
    assert_contains_all!(vault_contract => "serve_saved_searches" "store_saved_search");
    assert_contains_none!(vault_contract => "serve_auth_health" "saved_items");

    let frontend_package = read_fixture_file(&dir, "frontend/package.json");
    assert!(frontend_package.contains("validate-production-env.mjs"));
    let frontend_guard = read_fixture_file(&dir, "frontend/scripts/validate-production-env.mjs");
    assert_contains_all!(frontend_guard => "VITE_PUBLIC_API_BASE must be exactly '/api'" "VITE_DATA_MODE must be exactly 'live'");
    let frontend_vite = read_fixture_file(&dir, "frontend/vite.config.ts");
    assert_contains_all!(frontend_vite => "SORACLOUD_LIVE_DEV_PROXY_TARGET" "SORACLOUD_VAULT_DEV_PROXY_TARGET" "\"/api/auth\"" "\"/api/v1/user\"" "\"/api/v1/search\"" "rewrite: rewriteApiPrefix" "path.replace(/^\\/api/, \"\")");
    let frontend_app = read_fixture_file(&dir, "frontend/src/App.vue");
    assert!(
        frontend_app.contains("const apiBase = import.meta.env.VITE_PUBLIC_API_BASE ?? \"/api\";")
    );
    assert!(!frontend_app.contains("destination: \"HND\""));

    let live_readme = read_fixture_file(&dir, "services/live/README.md");
    assert_contains_all!(live_readme => "SORACLOUD_LEASE_VOLUME_*" "build/live-api.tgz" "./dev.sh");

    let vault_readme = read_fixture_file(&dir, "services/vault/README.md");
    assert_contains_all!(vault_readme => "deterministic IVM plane" "build/vault-api.to" "./dev.sh" "local HTTP shim" "./verify-build.sh" "koto build");

    let app_readme = read_fixture_file(&dir, "README.md");
    assert_contains_all!(app_readme => "/sorafs/cid/" "share `/api` on the host origin" "without manual pin" "SSH-only steps" "app plan" "workspace_dir" "workspace_scripts" "root `hostname`" "child service scripts");
    assert!(app_readme.contains(
            "iroha soracloud app status --manifest ./app_manifest.json --torii-url http://127.0.0.1:8080"
        ));
    assert_contains_all!(app_readme => "Torii control-plane status" "publish projection" "top-level mixed `routes` split" "root `manifest_path`" "root `workspace_scripts`" "./dev.sh" "app dev --manifest ./app_manifest.json" "./build-and-sync.sh" "IROHA_BIN" "IROHA_MANIFEST_PATH" "IROHA_CARGO_HOME" "IROHA_CARGO_TARGET_DIR" "app build --manifest ./app_manifest.json" "./doctor.sh" "./release.sh" "app doctor --manifest ./app_manifest.json" "app release --manifest ./app_manifest.json" "app doctor --manifest ./app_manifest.json" "app release --manifest ./app_manifest.json" "TORII_URL=http://127.0.0.1:8080 ./deploy.sh" "TORII_URL=http://127.0.0.1:8080 ./release.sh" "TORII_URL=http://127.0.0.1:8080 ./upgrade.sh");
    assert!(app_readme.contains(
            "iroha soracloud app upgrade --manifest ./app_manifest.json --torii-url http://127.0.0.1:8080"
        ));
    assert_contains_all!(app_readme => "services/live" "services/vault" "services/live/container_manifest.json" "services/live/service_manifest.json" "services/vault/container_manifest.json" "services/vault/service_manifest.json" "attach the same local `service_plan` projection");
    let build_and_sync_sh = read_fixture_file(&dir, "build-and-sync.sh");
    assert_contains_all!(build_and_sync_sh => "IROHA_BIN" "IROHA_MANIFEST_PATH" "IROHA_CARGO_HOME" "IROHA_CARGO_TARGET_DIR" "\"${IROHA_CMD[@]}\"");
    let upgrade_sh = read_fixture_file(&dir, "upgrade.sh");
    assert_contains_all!(upgrade_sh => "soracloud app upgrade" "\"$SCRIPT_DIR/doctor.sh\"" "IROHA_BIN" "IROHA_MANIFEST_PATH" "IROHA_CARGO_HOME" "IROHA_CARGO_TARGET_DIR" "exec \"${IROHA_CMD[@]}\"");
    let deploy_sh = read_fixture_file(&dir, "deploy.sh");
    assert!(deploy_sh.contains("\"$SCRIPT_DIR/release.sh\""));
    let doctor_sh = read_fixture_file(&dir, "doctor.sh");
    assert_contains_all!(doctor_sh => "\"$SCRIPT_DIR/build-and-sync.sh\"" "IROHA_BIN" "IROHA_MANIFEST_PATH" "IROHA_CARGO_HOME" "IROHA_CARGO_TARGET_DIR" "exec \"${IROHA_CMD[@]}\"");
    let release_sh = read_fixture_file(&dir, "release.sh");
    assert_contains_all!(release_sh => "\"$SCRIPT_DIR/doctor.sh\"" "soracloud app release" "IROHA_BIN" "IROHA_MANIFEST_PATH" "IROHA_CARGO_HOME" "IROHA_CARGO_TARGET_DIR" "exec \"${IROHA_CMD[@]}\"");
    if bash_available() {
        bash_syntax_checks!(dir => "dev.sh" "build-and-sync.sh" "doctor.sh" "release.sh" "deploy.sh" "upgrade.sh");
    }
}

#[test]
fn app_init_split_app_existing_repo_template_omits_starter_sources() {
    let dir = temp_dir("split_app_existing_repo_template");
    let output = AppInitArgs {
        output_dir: dir.clone(),
        app_name: "travel_ops".to_owned(),
        app_version: "1.0.0".to_owned(),
        template: AppInitTemplate::SplitApp,
        existing_repo: true,
        public_host: None,
        static_site_dist_dir: None,
        overwrite: false,
    }
    .run()
    .expect("split-app existing-repo init should succeed");

    assert_eq!(output.template, "split-app");
    assert_paths_exist!(dir => "app_manifest.json" "services/live/container_manifest.json" "services/live/service_manifest.json" "services/vault/container_manifest.json" "services/vault/service_manifest.json" "build-and-sync.sh" "doctor.sh" "release.sh" "deploy.sh" "upgrade.sh" "README.md");
    assert_paths_absent!(dir => "frontend" "dev.sh" "services/live/app/server.mjs" "services/live/dev.sh" "services/live/build.sh" "services/vault/contract/vault_api.ko" "services/vault/dev-server.mjs" "services/vault/dev.sh" "services/vault/build.sh" "services/vault/verify-build.sh");

    let manifest: SoracloudAppManifestV1 =
        load_json(&dir.join("app_manifest.json")).expect("app manifest");
    assert_eq!(
        manifest
            .static_site
            .as_ref()
            .map(|site| site.dist_dir.as_str()),
        Some("frontend/dist")
    );
    assert_eq!(
        manifest.services.len(),
        2,
        "existing-repo mode must still wire both services into the app manifest"
    );

    let build_and_sync_sh = read_fixture_file(&dir, "build-and-sync.sh");
    assert_contains_all!(build_and_sync_sh => "replace build-and-sync.sh with your real" "soracloud service sync-manifests");
    assert_contains_none!(build_and_sync_sh => "npm install" "services/live" "services/vault");

    let app_readme = read_fixture_file(&dir, "README.md");
    assert_contains_all!(app_readme => "Existing-Repo Template" "does not generate starter source" "replace `build-and-sync.sh`");
    assert!(!app_readme.contains("./dev.sh"));

    if bash_available() {
        bash_syntax_checks!(dir => "build-and-sync.sh" "doctor.sh" "release.sh" "deploy.sh" "upgrade.sh");
    }
}

#[test]
fn app_init_existing_repo_rejects_non_split_templates() {
    let dir = temp_dir("single_api_existing_repo_template");
    let err = AppInitArgs {
        output_dir: dir,
        app_name: "travel_ops".to_owned(),
        app_version: "1.0.0".to_owned(),
        template: AppInitTemplate::SingleApi,
        existing_repo: true,
        public_host: None,
        static_site_dist_dir: None,
        overwrite: false,
    }
    .run()
    .expect_err("existing-repo should be rejected for single-api");
    assert!(
        err.to_string()
            .contains("--existing-repo is only supported with --template split-app")
    );
}

#[test]
fn app_init_split_app_template_accepts_public_host_and_dist_dir_overrides() {
    let dir = temp_dir("split_app_template_overrides");
    let output = AppInitArgs {
        output_dir: dir.clone(),
        app_name: "hayahi".to_owned(),
        app_version: "1.0.0".to_owned(),
        template: AppInitTemplate::SplitApp,
        existing_repo: false,
        public_host: Some("taira.sora.org".to_owned()),
        static_site_dist_dir: Some("../../apps/web/dist".to_owned()),
        overwrite: false,
    }
    .run()
    .expect("split-app init with overrides should succeed");

    assert_eq!(output.public_url, "https://taira.sora.org");

    let manifest: SoracloudAppManifestV1 =
        load_json(&dir.join("app_manifest.json")).expect("app manifest");
    assert_eq!(manifest.public_url, "https://taira.sora.org");
    assert_eq!(
        manifest
            .static_site
            .as_ref()
            .map(|site| site.dist_dir.as_str()),
        Some("../../apps/web/dist")
    );

    let live_service: SoraServiceManifestV1 =
        load_json(&dir.join("services/live/service_manifest.json")).expect("live service");
    assert_eq!(
        live_service.route.as_ref().map(|route| route.host.as_str()),
        Some("taira.sora.org")
    );

    let vault_container: SoraContainerManifestV1 =
        load_json(&dir.join("services/vault/container_manifest.json")).expect("vault container");
    assert_eq!(
        vault_container
            .env
            .get("PUBLIC_BASE_URL")
            .map(String::as_str),
        Some("https://taira.sora.org")
    );

    let vault_service: SoraServiceManifestV1 =
        load_json(&dir.join("services/vault/service_manifest.json")).expect("vault service");
    assert_eq!(
        vault_service
            .route
            .as_ref()
            .map(|route| route.host.as_str()),
        Some("taira.sora.org")
    );
}

#[test]
fn app_local_plan_split_app_reports_mixed_routes_and_cid_gateway() {
    let dir = init_app_fixture("split_app_local_plan", AppInitTemplate::SplitApp);

    let output = AppLocalPlanArgs {
        manifest: dir.join("app_manifest.json"),
    }
    .run()
    .expect("plan should succeed");

    assert_eq!(output.app_name, "travel_ops");
    assert!(output.manifest_path.ends_with("app_manifest.json"));
    assert_eq!(output.hostname, "travel-ops.sora");
    assert!(output.has_mixed_planes);
    assert_eq!(output.hosted_http_service_count, 1);
    assert_eq!(output.deterministic_service_count, 1);
    assert!(output.workspace_dir.contains("split_app_local_plan"));
    assert_core_workspace_scripts(&output.workspace_scripts);
    assert_eq!(
        output
            .frontend
            .as_ref()
            .and_then(|frontend| frontend.cid_gateway_url_template.as_deref()),
        Some("https://travel-ops.sora/sorafs/cid/<cid>")
    );
    assert_app_service_plans(&output.services, &[LIVE_APP_SERVICE, VAULT_APP_SERVICE]);
    assert!(
        output
            .routes
            .iter()
            .any(|route| route.service_name == "travel-ops_live"
                && route.route_kind == "hosted_http_prefix"
                && route.path == "/api/v1")
    );
    assert!(
        output
            .routes
            .iter()
            .any(|route| route.service_name == "travel-ops_vault"
                && route.route_kind == "handler"
                && route.handler_name.as_deref() == Some("auth_me")
                && route.path == "/api/auth/me")
    );
    assert!(
        output
            .routes
            .iter()
            .any(|route| route.service_name == "travel-ops_vault"
                && route.route_kind == "handler"
                && route.handler_name.as_deref() == Some("user_preferences_put")
                && route.path == "/api/v1/user/preferences"
                && route.handler_class.as_deref() == Some("PrivateUpdate"))
    );
    assert!(output.notes.iter().any(|note| note.contains("CID-only")));
}

#[test]
fn app_local_plan_single_api_reports_child_service_workspace() {
    let dir = init_app_fixture("single_api_app_local_plan", AppInitTemplate::SingleApi);

    let output = AppLocalPlanArgs {
        manifest: dir.join("app_manifest.json"),
    }
    .run()
    .expect("app plan should succeed");

    assert!(output.manifest_path.ends_with("app_manifest.json"));
    assert_eq!(output.hostname, "travel-ops.sora");
    assert!(!output.has_mixed_planes);
    assert_eq!(output.hosted_http_service_count, 0);
    assert_eq!(output.deterministic_service_count, 1);
    assert_eq!(output.services.len(), 1);
    assert_app_service_plans(&output.services, &[API_APP_SERVICE]);
}

#[test]
fn app_local_dev_split_app_dry_run_reports_manifest_adjacent_script() {
    let dir = init_app_fixture("split_app_local_dev_dry_run", AppInitTemplate::SplitApp);

    let output = run_app_local_dev_fixture(&dir, true);

    assert_app_workspace_identity(&output, "split_app_local_dev_dry_run", "dry_run", 2);
    assert!(output.manifest_path.ends_with("app_manifest.json"));
    assert_core_workspace_scripts(&output.workspace_scripts);
    assert!(output.has_mixed_planes);
    assert_eq!(output.hosted_http_service_count, 1);
    assert_eq!(output.deterministic_service_count, 1);
    assert_eq!(output.command, vec!["./dev.sh".to_owned()]);
    assert!(output.script_path.ends_with("dev.sh"));
    assert!(output.working_dir.contains("split_app_local_dev_dry_run"));
    assert!(
        output
            .services
            .iter()
            .any(|service| service.service_name == "travel-ops_live")
    );
    assert!(app_plan_has_route(
        &output.routes,
        "travel-ops_live",
        "/api/v1"
    ));
    assert!(text_items_contain(
        &output.notes,
        "mixed app plan includes both hosted HttpService + Inrou"
    ));
}

#[test]
fn app_local_dev_executes_manifest_adjacent_script() {
    if !bash_available() {
        return;
    }

    let dir = init_app_fixture("single_api_local_dev_run", AppInitTemplate::SingleApi);

    let _local_dev_script = install_executable_test_script(
        &dir,
        "dev.sh",
        include_str!("../test_assets/app_local_dev_executes_manifest_adjacent_script.sh"),
    );

    let output = run_app_local_dev_fixture(&dir, false);

    assert_app_workspace_identity(&output, "single_api_local_dev_run", "completed", 1);
    assert!(optional_path_ends_with(
        &output.workspace_scripts.local_dev,
        "dev.sh"
    ));
    assert_eq!(output.exit_status, Some(0));
    assert_eq!(output.command, vec!["./dev.sh".to_owned()]);
    assert!(app_plan_has_route(
        &output.routes,
        "travel-ops_api",
        "/api/healthz"
    ));
    assert!(
        dir.join("dev-ran.txt").exists(),
        "dev command should run the manifest-adjacent script"
    );
}
