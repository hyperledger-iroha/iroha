#[test]
fn reconcile_once_synthesizes_generated_hf_bundle_without_sorafs_importer() -> Result<()> {
    let mut state = test_state()?;
    let source_id = Hash::new(b"generated-hf-source");
    let pool_id = Hash::new(b"generated-hf-pool");
    let lease_asset_definition_id = AssetDefinitionId::from_uuid_bytes([
        0x55, 0x0e, 0x84, 0x00, 0xe2, 0x9b, 0x41, 0xd4, 0xa7, 0x16, 0x44, 0x66, 0x55, 0x44, 0x00,
        0x01,
    ])
    .expect("asset definition");
    let bundle = iroha_core::soracloud_runtime::build_soracloud_hf_generated_service_bundle(
        "hf_generated_service"
            .parse()
            .expect("valid generated service name"),
        &source_id.to_string(),
        "openai/gpt-oss",
        "main",
        "gpt-oss",
    );
    let apartment_manifest =
        iroha_core::soracloud_runtime::build_soracloud_hf_generated_agent_manifest(
            "hf_generated_agent"
                .parse()
                .expect("valid generated apartment name"),
            &bundle,
        );

    {
        let world = test_world(&mut state);
        insert_service_deployment_fixture(world, &bundle);
        let mut apartment = sample_agent_record()?;
        apartment.manifest_hash = Hash::new(Encode::encode(&apartment_manifest));
        apartment.manifest = apartment_manifest.clone();
        apartment.lease_expires_sequence = 128;
        apartment.process_generation = 1;
        apartment.last_active_sequence = 1;
        apartment.revoked_policy_capabilities.clear();
        apartment.autonomy_budget_ceiling_units = 1_000;
        apartment.autonomy_budget_remaining_units = 1_000;
        world
            .soracloud_agent_apartments_mut_for_testing()
            .insert(apartment_manifest.apartment_name.to_string(), apartment);
        insert_hf_lease_fixture(
            world,
            &bundle,
            HfLeaseFixture {
                source_id,
                pool_id,
                repo_id: "openai/gpt-oss",
                resolved_revision: "main",
                model_name: "gpt-oss",
                normalized_runtime_hash: Hash::new(b"generated-hf-runtime"),
                lease_asset_definition_id,
                apartment_bindings: BTreeSet::from([apartment_manifest.apartment_name.to_string()]),
            },
        );
    }

    let temp_dir = tempfile::tempdir()?;
    write_hf_import_manifest_fixture(&temp_dir, source_id, "gpt-oss")?;
    let manager = test_runtime_manager(&temp_dir, &state);
    manager.reconcile_once()?;

    let snapshot = manager.snapshot.read().clone();
    let service_plan = snapshot
        .services
        .get("hf_generated_service")
        .and_then(|versions| versions.get("hf.generated.v1"))
        .expect("generated service plan");
    assert!(service_plan.bundle_available_locally);
    assert_eq!(service_plan.artifacts.len(), 1);

    let projection = snapshot
        .hf_sources
        .get(&source_id.to_string())
        .cloned()
        .expect("generated hf projection");
    assert_eq!(
        projection.runtime_status,
        SoracloudRuntimeHfSourceStatus::Ready
    );
    assert_eq!(
        projection.materialized_service_names,
        vec!["hf_generated_service".to_owned()]
    );
    assert_eq!(
        projection.materialized_apartment_names,
        vec!["hf_generated_agent".to_owned()]
    );

    let cached_bundle = temp_dir
        .path()
        .join("artifacts")
        .join(hash_cache_name(bundle.container.bundle_hash));
    assert!(cached_bundle.exists());
    assert_eq!(
        fs::read(cached_bundle)?,
        iroha_core::soracloud_runtime::soracloud_hf_generated_service_contract_artifact()
    );
    Ok(())
}

#[test]
fn hf_import_file_selected_matches_exact_and_suffix_patterns() {
    let allowlist = vec![
        "config.json".to_owned(),
        "*.safetensors".to_owned(),
        "tokenizer.json".to_owned(),
    ];
    assert!(hf_import_file_selected("config.json", &allowlist));
    assert!(hf_import_file_selected("MODEL.SAFETENSORS", &allowlist));
    assert!(hf_import_file_selected("tokenizer.json", &allowlist));
    assert!(!hf_import_file_selected("README.md", &allowlist));
    assert!(!hf_import_file_selected("config.yaml", &allowlist));
}

#[test]
fn hf_url_helpers_build_expected_routes() -> Result<()> {
    let info = hf_model_info_url("huggingface.co/api", "openai-community/gpt2", "main")?;
    let file = hf_repo_file_url(
        "https://huggingface.co",
        "openai-community/gpt2",
        "main",
        "config.json",
    )?;
    let inference = hf_inference_url(
        "router.huggingface.co/hf-inference/models",
        "openai-community/gpt2",
    )?;
    assert_eq!(
        info.as_str(),
        "https://huggingface.co/api/models/openai-community/gpt2/revision/main"
    );
    assert_eq!(
        file.as_str(),
        "https://huggingface.co/openai-community/gpt2/resolve/main/config.json"
    );
    assert_eq!(
        inference.as_str(),
        "https://router.huggingface.co/hf-inference/models/openai-community/gpt2"
    );
    Ok(())
}

#[test]
fn reconcile_once_imports_hf_source_into_shared_local_cache() -> Result<()> {
    let mut state = test_state()?;
    let fixture = GeneratedHfServiceFixture::gpt2(&mut state, "hf_import_service")?;
    let config_json = br#"{"model_type":"gpt2"}"#.to_vec();
    let tokenizer_json = br#"{"version":"1.0"}"#.to_vec();
    let model_info = norito::json!({
        "sha": "commit-123",
        "pipeline_tag": "text-generation",
        "library_name": "transformers",
        "tags": ["text-generation", "causal-lm"],
        "siblings": [
            {"rfilename": "config.json"},
            {"rfilename": "tokenizer.json"},
            {"rfilename": "weights.safetensors"},
            {"rfilename": "README.md"}
        ]
    });
    let model_info_body = norito::json::to_vec(&model_info)?;

    let mut routes = BTreeMap::new();
    routes.insert(
        (
            "GET".to_owned(),
            "/api/models/openai-community/gpt2/revision/main".to_owned(),
        ),
        HttpFixtureResponse::json(model_info_body),
    );
    routes.insert(
        (
            "HEAD".to_owned(),
            "/openai-community/gpt2/resolve/main/config.json".to_owned(),
        ),
        HttpFixtureResponse::head_ok(
            "application/json",
            u64::try_from(config_json.len()).expect("fixture length fits in u64"),
        ),
    );
    routes.insert(
        (
            "GET".to_owned(),
            "/openai-community/gpt2/resolve/main/config.json".to_owned(),
        ),
        HttpFixtureResponse::json(config_json.clone()),
    );
    routes.insert(
        (
            "HEAD".to_owned(),
            "/openai-community/gpt2/resolve/main/tokenizer.json".to_owned(),
        ),
        HttpFixtureResponse::head_ok(
            "application/json",
            u64::try_from(tokenizer_json.len()).expect("fixture length fits in u64"),
        ),
    );
    routes.insert(
        (
            "GET".to_owned(),
            "/openai-community/gpt2/resolve/main/tokenizer.json".to_owned(),
        ),
        HttpFixtureResponse::json(tokenizer_json.clone()),
    );
    routes.insert(
        (
            "HEAD".to_owned(),
            "/openai-community/gpt2/resolve/main/weights.safetensors".to_owned(),
        ),
        HttpFixtureResponse::head_ok("application/octet-stream", 1_024),
    );
    let (server, _captured) = spawn_recording_http_route_fixture(routes)?;

    let temp_dir = tempfile::tempdir()?;
    let mut config = hf_runtime_config(&temp_dir, &server);
    config.hf.import_file_allowlist = vec![
        "config.json".to_owned(),
        "tokenizer.json".to_owned(),
        "*.safetensors".to_owned(),
    ];
    config.hf.import_max_file_bytes = 128;
    config.hf.import_max_total_bytes = 512;

    let manager = SoracloudRuntimeManager::new(config, Arc::clone(&state));
    manager.reconcile_once()?;

    let source_id = fixture.source_id.to_string();
    let manifest = read_hf_import_manifest(temp_dir.path(), &source_id)?
        .expect("reconcile should write an HF import manifest");
    assert_eq!(manifest.source_id, source_id);
    assert_eq!(manifest.repo_id, "openai-community/gpt2");
    assert_eq!(manifest.requested_revision, "main");
    assert_eq!(manifest.resolved_commit.as_deref(), Some("commit-123"));
    assert_eq!(manifest.pipeline_tag.as_deref(), Some("text-generation"));
    assert_eq!(manifest.library_name.as_deref(), Some("transformers"));
    assert_eq!(manifest.imported_files.len(), 2);
    assert_eq!(
        manifest
            .imported_files
            .iter()
            .map(|file| file.path.clone())
            .collect::<Vec<_>>(),
        vec!["config.json".to_owned(), "tokenizer.json".to_owned()]
    );
    assert!(
        manifest
            .skipped_files
            .iter()
            .any(|entry| entry.contains("weights.safetensors"))
    );
    assert_eq!(
        fs::read(&manifest.imported_files[0].local_path)?,
        config_json
    );
    assert_eq!(
        fs::read(&manifest.imported_files[1].local_path)?,
        tokenizer_json
    );
    let projection = manager
        .snapshot
        .read()
        .hf_sources
        .get(&fixture.source_id.to_string())
        .cloned()
        .expect("runtime snapshot should include the imported HF source");
    assert_eq!(
        projection.runtime_status,
        SoracloudRuntimeHfSourceStatus::Ready
    );
    Ok(())
}

#[test]
fn reconcile_once_records_hf_import_error_manifest_on_failure() -> Result<()> {
    let mut state = test_state()?;
    let fixture = GeneratedHfServiceFixture::gpt2(&mut state, "hf_import_failure_service")?;
    let (server, _captured) = spawn_gpt2_model_info_failure_fixture()?;

    let temp_dir = tempfile::tempdir()?;
    let config = hf_runtime_config(&temp_dir, &server);

    let manager = SoracloudRuntimeManager::new(config, Arc::clone(&state));
    manager.reconcile_once()?;

    let manifest = read_hf_import_manifest(temp_dir.path(), &fixture.source_id.to_string())?
        .expect("failed imports should still leave an HF error manifest");
    assert!(manifest.imported_files.is_empty());
    assert!(manifest.import_error.is_some());
    assert!(
        manifest
            .import_error
            .as_deref()
            .is_some_and(|message| message.contains("returned 500"))
    );
    let projection = manager
        .snapshot
        .read()
        .hf_sources
        .get(&fixture.source_id.to_string())
        .cloned()
        .expect("runtime snapshot should include the failed HF source");
    assert_eq!(
        projection.runtime_status,
        SoracloudRuntimeHfSourceStatus::Failed
    );
    assert!(
        projection
            .last_error
            .as_deref()
            .is_some_and(|message| message.contains("returned 500"))
    );
    Ok(())
}

#[test]
fn reconcile_once_reports_warmup_no_show_for_local_warming_host_import_failure() -> Result<()> {
    let mut state = test_state()?;
    let fixture = GeneratedHfServiceFixture::gpt2(&mut state, "hf_import_warmup_no_show")?;
    let local_peer_id = "12D3KooWLocalWarmupNoShowRuntimeHost";
    let placement_id = fixture.place(&mut state, HF_PRIMARY, HF_WARMING, local_peer_id);
    let (server, _captured) = spawn_gpt2_model_info_failure_fixture()?;

    let temp_dir = tempfile::tempdir()?;
    let config = hf_runtime_config(&temp_dir, &server);
    let mutation_sink = Arc::new(RecordingRuntimeMutationSink::default());

    let manager = SoracloudRuntimeManager::new(
        config.with_local_host_identity(ALICE_ID.clone(), local_peer_id),
        Arc::clone(&state),
    )
    .with_mutation_sink(mutation_sink.clone());
    manager.reconcile_once()?;

    assert_single_violation_report(
        &mutation_sink,
        &ALICE_ID,
        Some(placement_id),
        SoraModelHostViolationKindV1::WarmupNoShow,
        Some("failed before readiness"),
        stringify!(reconcile_once_reports_warmup_no_show_for_local_warming_host_import_failure),
    );
    Ok(())
}

#[test]
fn execute_local_read_generated_hf_metadata_reports_import_manifest() -> Result<()> {
    let mut state = test_state()?;
    let fixture = GeneratedHfServiceFixture::gpt2(&mut state, "hf_metadata_service")?;
    fixture.make_public(&mut state);
    let config_json = br#"{"model_type":"gpt2"}"#.to_vec();
    let routes = gpt2_config_import_routes("commit-456", &config_json)?;
    let (server, _captured) = spawn_recording_http_route_fixture(routes)?;

    let temp_dir = tempfile::tempdir()?;
    let mut config = gpt2_import_runtime_config(&temp_dir, &server);
    config.hf.allow_inference_bridge_fallback = true;
    config.hf.inference_credential_provider = Some(test_hf_credential_provider_binding());

    let manager = SoracloudRuntimeManager::new(config, Arc::clone(&state))
        .with_hf_inference_credential_provider(test_hf_credential_provider("hf-runtime-token"));
    manager.reconcile_once()?;
    let handle = test_runtime_handle(&manager, Arc::clone(&state));

    let response = handle
        .execute_local_read(SoracloudLocalReadRequest {
            observed_height: 0,
            observed_block_hash: None,
            service_name: fixture.bundle.service.service_name.to_string(),
            service_version: fixture.bundle.service.service_version.clone(),
            handler_name: "metadata".to_owned(),
            handler_class: iroha_core::soracloud_runtime::SoracloudLocalReadKind::Query,
            request_method: "GET".to_owned(),
            request_path: "/metadata".to_owned(),
            handler_path: "/metadata".to_owned(),
            request_query: None,
            request_headers: BTreeMap::new(),
            request_body: Vec::new(),
            request_commitment: Hash::new(b"hf-metadata-request"),
        })
        .map_err(|error| eyre::eyre!("{error:?}"))?;

    let decoded: HfGeneratedMetadataResponse = norito::json::from_slice(&response.response_bytes)?;
    assert!(decoded.imported);
    assert_eq!(decoded.repo_id, "openai-community/gpt2");
    assert_eq!(decoded.requested_revision, "main");
    assert_eq!(decoded.resolved_commit.as_deref(), Some("commit-456"));
    assert_eq!(decoded.imported_file_count, 1);
    assert_eq!(decoded.imported_total_bytes, config_json.len() as u64);
    assert_eq!(decoded.imported_files[0].path, "config.json");
    assert!(decoded.inference_local_enabled);
    assert!(decoded.inference_bridge_enabled);
    assert_eq!(
        response.certified_by,
        SoraCertifiedResponsePolicyV1::AuditReceipt
    );
    assert!(response.runtime_receipt.is_some());
    Ok(())
}

#[test]
fn reconcile_once_imports_generated_hf_source_only_for_locally_assigned_host() -> Result<()> {
    let mut state = test_state()?;
    let fixture = GeneratedHfServiceFixture::gpt2(&mut state, "hf_local_assignment_import")?;
    let local_peer_id = "12D3KooWLocalAssignedRuntimeHost";
    fixture.place(&mut state, HF_PRIMARY, HF_WARM, local_peer_id);
    let config_json = br#"{"model_type":"gpt2"}"#.to_vec();
    let routes = gpt2_config_import_routes("commit-assigned-123", &config_json)?;
    let (server, _captured) = spawn_recording_http_route_fixture(routes)?;

    let temp_dir = tempfile::tempdir()?;
    let config = gpt2_import_runtime_config(&temp_dir, &server);

    let unassigned_manager = SoracloudRuntimeManager::new(
        config
            .clone()
            .with_local_host_identity(ALICE_ID.clone(), "12D3KooWUnassignedRuntimeHost"),
        Arc::clone(&state),
    );
    unassigned_manager.reconcile_once()?;
    assert!(
        read_hf_import_manifest(temp_dir.path(), &fixture.source_id.to_string())?.is_none(),
        "HF sources should stay metadata-only on unassigned hosts",
    );

    let assigned_manager = SoracloudRuntimeManager::new(
        config.with_local_host_identity(ALICE_ID.clone(), local_peer_id),
        Arc::clone(&state),
    );
    assigned_manager.reconcile_once()?;
    assert!(
        read_hf_import_manifest(temp_dir.path(), &fixture.source_id.to_string())?.is_some(),
        "assigned hosts should materialize the canonical HF import",
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn reconcile_task_imports_generated_hf_source_without_panicking() -> Result<()> {
    let mut state = test_state()?;
    let fixture = GeneratedHfServiceFixture::gpt2(&mut state, "hf_async_reconcile_import")?;
    let local_peer_id = "12D3KooWAsyncReconcileRuntimeHost";
    fixture.place(&mut state, HF_PRIMARY, HF_WARM, local_peer_id);
    let config_json = br#"{"model_type":"gpt2"}"#.to_vec();
    let routes = gpt2_config_import_routes("commit-async-reconcile-123", &config_json)?;
    let (server, _captured) = spawn_recording_http_route_fixture(routes)?;

    let temp_dir = tempfile::tempdir()?;
    let config = gpt2_import_runtime_config(&temp_dir, &server);

    let manager = Arc::new(SoracloudRuntimeManager::new(
        config.with_local_host_identity(ALICE_ID.clone(), local_peer_id),
        Arc::clone(&state),
    ));
    let shutdown = ShutdownSignal::new();
    let task = Arc::clone(&manager).spawn_reconcile_task(shutdown.clone());
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if read_hf_import_manifest(temp_dir.path(), &fixture.source_id.to_string())?.is_some() {
                break Ok::<(), eyre::Report>(());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .map_err(|_| eyre::eyre!("timed out waiting for background HF import manifest"))??;
    shutdown.send();
    task.await.expect("reconcile task should shut down cleanly");

    assert!(
        read_hf_import_manifest(temp_dir.path(), &fixture.source_id.to_string())?.is_some(),
        "background reconcile should import the assigned HF source without panicking",
    );
    Ok(())
}

#[derive(Clone, Copy)]
enum HfBridgeFailureCase {
    MissingCredentialProvider,
    MissingRequestOptIn,
}

fn assert_generated_hf_bridge_failure(case: HfBridgeFailureCase) -> Result<()> {
    let (service_name, commitment, expected_error, expected_message) = match case {
        HfBridgeFailureCase::MissingCredentialProvider => (
            "hf_infer_requires_provider",
            b"hf-infer-no-credential-provider".as_slice(),
            "generated HF inference should require an injected credential provider",
            "requires a qualified runtime credential provider",
        ),
        HfBridgeFailureCase::MissingRequestOptIn => (
            "hf_infer_no_bridge_opt_in",
            b"hf-infer-no-bridge-opt-in".as_slice(),
            "generated HF inference should fail closed without bridge opt-in",
            "has no enabled runtime backend",
        ),
    };
    let mut state = test_state()?;
    let fixture = GeneratedHfServiceFixture::gpt2(&mut state, service_name)?;
    fixture.make_public(&mut state);
    let (server, _captured) = spawn_recording_http_route_fixture(BTreeMap::new())?;

    let temp_dir = tempfile::tempdir()?;
    let mut config = hf_runtime_config(&temp_dir, &server);
    config.hf.inference_base_url = format!("{}/hf-inference/models", server.base_url);
    config.hf.local_execution_enabled = false;
    config.hf.allow_inference_bridge_fallback = true;
    config.hf.inference_credential_provider = Some(test_hf_credential_provider_binding());
    let manager = SoracloudRuntimeManager::new(config, Arc::clone(&state));
    let manager = match case {
        HfBridgeFailureCase::MissingCredentialProvider => manager,
        HfBridgeFailureCase::MissingRequestOptIn => manager
            .with_hf_inference_credential_provider(test_hf_credential_provider("hf-test-token")),
    };
    manager.reconcile_once()?;
    let handle = test_runtime_handle(&manager, Arc::clone(&state));

    let mut request =
        generated_hf_infer_request(&fixture, br#"{"inputs":"hello"}"#.to_vec(), commitment);
    if matches!(case, HfBridgeFailureCase::MissingCredentialProvider) {
        request.request_headers = BTreeMap::from([(
            HF_ALLOW_BRIDGE_FALLBACK_HEADER_V1.to_owned(),
            "1".to_owned(),
        )]);
    }
    let error = handle
        .execute_local_read(request)
        .expect_err(expected_error);
    assert_eq!(error.kind, SoracloudRuntimeExecutionErrorKind::Unavailable);
    assert!(error.message.contains(expected_message));
    Ok(())
}

#[test]
fn execute_local_read_generated_hf_infer_requires_injected_credential_provider() -> Result<()> {
    assert_generated_hf_bridge_failure(HfBridgeFailureCase::MissingCredentialProvider)
}

#[test]
fn runtime_start_rejects_missing_hf_credential_provider() -> Result<()> {
    let state = test_state()?;
    let temp_dir = tempfile::tempdir()?;
    let mut config = test_runtime_manager_config(temp_dir.path().to_path_buf());
    config.hf.allow_inference_bridge_fallback = true;
    config.hf.inference_credential_provider = Some(test_hf_credential_provider_binding());

    let error = match SoracloudRuntimeManager::new(config, state).start(ShutdownSignal::new()) {
        Ok(_) => panic!("startup must reject a missing HF credential provider"),
        Err(error) => error,
    };
    assert!(
        error
            .to_string()
            .contains("requires a deployment-owned credential provider")
    );
    Ok(())
}

#[test]
fn execute_local_read_generated_hf_infer_does_not_bridge_without_explicit_opt_in() -> Result<()> {
    assert_generated_hf_bridge_failure(HfBridgeFailureCase::MissingRequestOptIn)
}

#[test]
fn execute_local_read_generated_hf_infer_executes_imported_model_locally() -> Result<()> {
    let mut state = test_state()?;
    let fixture = GeneratedHfServiceFixture::gpt2(&mut state, "hf_local_infer_service")?;
    fixture.make_public(&mut state);
    let local_peer_id = "12D3KooWLocalInferRuntimeHost";
    let placement_id = fixture.place(&mut state, HF_PRIMARY, HF_WARM, local_peer_id);
    let config_json =
        br#"{"model_type":"gpt2","_soracloud_fixture":{"mode":"echo","prefix":"local:"}}"#.to_vec();
    let routes = gpt2_config_import_routes("commit-local-123", &config_json)?;
    let (server, _captured) = spawn_recording_http_route_fixture(routes)?;

    let temp_dir = tempfile::tempdir()?;
    let manager = gpt2_local_runtime_manager(&temp_dir, &server, &state, local_peer_id);
    manager.reconcile_once()?;
    let handle = test_runtime_handle(&manager, Arc::clone(&state));

    let request_body =
        br#"{"inputs":"Hello from Soracloud","parameters":{"max_new_tokens":4}}"#.to_vec();
    let mut request =
        generated_hf_json_infer_request(&fixture, request_body, b"hf-local-infer-request");
    request.request_query = Some("wait_for_model=true".to_owned());
    let response = handle
        .execute_local_read(request)
        .map_err(|error| eyre::eyre!("{error:?}"))?;

    let decoded: norito::json::Value = norito::json::from_slice(&response.response_bytes)?;
    for (key, expected) in [
        ("backend", "local_fixture"),
        ("repo_id", "openai-community/gpt2"),
        ("inputs", "Hello from Soracloud"),
        ("text", "local:Hello from Soracloud"),
    ] {
        assert_json_str(&decoded, key, expected);
    }
    assert_eq!(response.content_type.as_deref(), Some("application/json"));
    assert_eq!(
        response.certified_by,
        SoraCertifiedResponsePolicyV1::AuditReceipt
    );
    let runtime_receipt = response
        .runtime_receipt
        .as_ref()
        .expect("generated HF local inference should emit a runtime receipt");
    let expected_validator = ALICE_ID.clone();
    assert_eq!(runtime_receipt.placement_id, Some(placement_id));
    assert_eq!(
        runtime_receipt.selected_validator_account_id.as_ref(),
        Some(&expected_validator)
    );
    assert_eq!(
        runtime_receipt.selected_peer_id.as_deref(),
        Some(local_peer_id)
    );
    Ok(())
}

#[test]
fn execute_local_read_generated_hf_infer_reuses_resident_worker_across_calls() -> Result<()> {
    let mut state = test_state()?;
    let fixture = GeneratedHfServiceFixture::gpt2(&mut state, "hf_local_worker_reuse_service")?;
    fixture.make_public(&mut state);
    let local_peer_id = "12D3KooWLocalReuseRuntimeHost";
    fixture.place(&mut state, HF_PRIMARY, HF_WARM, local_peer_id);
    let config_json =
        br#"{"model_type":"gpt2","_soracloud_fixture":{"mode":"echo","prefix":"reuse:"}}"#.to_vec();
    let routes = gpt2_config_import_routes("commit-local-reuse-123", &config_json)?;
    let (server, _captured) = spawn_recording_http_route_fixture(routes)?;

    let temp_dir = tempfile::tempdir()?;
    let manager = gpt2_local_runtime_manager(&temp_dir, &server, &state, local_peer_id);
    manager.reconcile_once()?;
    let handle = test_runtime_handle(&manager, Arc::clone(&state));

    let first = handle
        .execute_local_read(generated_hf_json_infer_request(
            &fixture,
            br#"{"inputs":"first"}"#.to_vec(),
            b"hf-local-worker-reuse-first",
        ))
        .map_err(|error| eyre::eyre!("{error:?}"))?;
    let second = handle
        .execute_local_read(generated_hf_json_infer_request(
            &fixture,
            br#"{"inputs":"second"}"#.to_vec(),
            b"hf-local-worker-reuse-second",
        ))
        .map_err(|error| eyre::eyre!("{error:?}"))?;

    let first_json: norito::json::Value = norito::json::from_slice(&first.response_bytes)?;
    let second_json: norito::json::Value = norito::json::from_slice(&second.response_bytes)?;
    assert_eq!(
        first_json
            .get("worker_instance_id")
            .and_then(norito::json::Value::as_str),
        second_json
            .get("worker_instance_id")
            .and_then(norito::json::Value::as_str)
    );
    assert_json_str(&first_json, "text", "reuse:first");
    assert_json_str(&second_json, "text", "reuse:second");
    assert_eq!(manager.hf_local_workers.lock().len(), 1);
    Ok(())
}

#[test]
fn reconcile_once_starts_resident_worker_for_local_warm_replica() -> Result<()> {
    let mut state = test_state()?;
    let fixture = GeneratedHfServiceFixture::gpt2(&mut state, "hf_replica_worker_probe_service")?;
    let local_peer_id = "12D3KooWReplicaProbeRuntimeHost";
    fixture.place(&mut state, HF_REPLICA, HF_WARM, local_peer_id);
    let config_json =
        br#"{"model_type":"gpt2","_soracloud_fixture":{"mode":"echo","prefix":"probe:"}}"#.to_vec();
    let routes = gpt2_config_import_routes("commit-replica-probe-123", &config_json)?;
    let (server, _captured) = spawn_recording_http_route_fixture(routes)?;

    let temp_dir = tempfile::tempdir()?;
    let manager = gpt2_local_runtime_manager(&temp_dir, &server, &state, local_peer_id);
    manager.reconcile_once()?;

    assert_eq!(manager.hf_local_workers.lock().len(), 1);
    Ok(())
}

#[test]
fn reconcile_once_submits_model_host_heartbeat_after_successful_warming_probe() -> Result<()> {
    let mut state = test_state()?;
    let fixture =
        GeneratedHfServiceFixture::gpt2(&mut state, "hf_warming_probe_heartbeat_service")?;
    let local_peer_id = "12D3KooWWarmingProbeRuntimeHost";
    fixture.place(&mut state, HF_PRIMARY, HF_WARMING, local_peer_id);
    let current_heartbeat_expiry_ms = soracloud_runtime_observed_at_ms().saturating_add(20_000);
    insert_local_model_host_capability_fixture(
        &mut state,
        &ALICE_ID,
        local_peer_id,
        current_heartbeat_expiry_ms,
    );
    let config_json =
        br#"{"model_type":"gpt2","_soracloud_fixture":{"mode":"echo","prefix":"warm:"}}"#.to_vec();
    let routes = gpt2_config_import_routes("commit-warming-heartbeat-123", &config_json)?;
    let (server, _captured) = spawn_recording_http_route_fixture(routes)?;

    let temp_dir = tempfile::tempdir()?;
    let mutation_sink = Arc::new(RecordingRuntimeMutationSink::default());

    let manager = gpt2_local_runtime_manager(&temp_dir, &server, &state, local_peer_id)
        .with_mutation_sink(mutation_sink.clone());
    manager.reconcile_once()?;

    let heartbeats = mutation_sink.submitted_model_host_heartbeats();
    assert_eq!(heartbeats.len(), 1);
    assert_eq!(heartbeats[0].validator_account_id, *ALICE_ID);
    assert!(heartbeats[0].heartbeat_expires_at_ms > current_heartbeat_expiry_ms);
    assert_eq!(
        heartbeats[0].provenance.signer,
        ALICE_KEYPAIR.public_key().clone()
    );
    assert_eq!(manager.hf_local_workers.lock().len(), 1);
    assert!(mutation_sink.submitted_violation_reports().is_empty());
    Ok(())
}

#[test]
fn reconcile_once_reports_advert_contradiction_for_local_peer_mismatch() -> Result<()> {
    let mut state = test_state()?;
    insert_local_model_host_capability_fixture(
        &mut state,
        &ALICE_ID,
        "12D3KooWAdvertisedDifferentPeer",
        soracloud_runtime_observed_at_ms().saturating_add(30_000),
    );
    let (mutation_sink, manager) = mutation_test_manager(&state, "12D3KooWActualLocalPeer");

    manager.reconcile_once()?;

    assert_single_violation_report(
        &mutation_sink,
        &ALICE_ID,
        None,
        SoraModelHostViolationKindV1::AdvertContradiction,
        Some("does not match the authoritative model-host advert peer id"),
        stringify!(reconcile_once_reports_advert_contradiction_for_local_peer_mismatch),
    );
    Ok(())
}

struct GeneratedHfRoutingFixture {
    service: GeneratedHfServiceFixture,
    placement_id: Hash,
    mutation_sink: Arc<RecordingRuntimeMutationSink>,
    handle: SoracloudRuntimeManagerHandle,
}

impl GeneratedHfRoutingFixture {
    fn new(
        service_name: &str,
        local_peer_id: &str,
        role: SoraHfPlacementHostRoleV1,
        status: SoraHfPlacementHostStatusV1,
        primary_status: Option<SoraHfPlacementHostStatusV1>,
    ) -> Result<Self> {
        let mut state = test_state()?;
        let service = GeneratedHfServiceFixture::gpt2(&mut state, service_name)?;
        let placement_id = service.place(&mut state, role, status, local_peer_id);
        if let Some(primary_status) = primary_status {
            set_generated_hf_primary_assignment_status(&mut state, &service, primary_status);
        }
        let (mutation_sink, manager) = mutation_test_manager(&state, local_peer_id);
        let handle = test_runtime_handle(&manager, Arc::clone(&state));
        Ok(Self {
            service,
            placement_id,
            mutation_sink,
            handle,
        })
    }

    fn infer_request(&self, commitment_preimage: &[u8]) -> SoracloudLocalReadRequest {
        generated_hf_infer_request(
            &self.service,
            br#"{"inputs":"hello"}"#.to_vec(),
            commitment_preimage,
        )
    }

    fn request_reconcile_twice(&self, commitment_preimage: &[u8], error_message: &str) {
        let request = self.infer_request(commitment_preimage);
        let error = SoracloudRuntimeExecutionError::new(
            SoracloudRuntimeExecutionErrorKind::Unavailable,
            error_message,
        );
        self.handle.request_generated_hf_reconcile(&request, &error);
        self.handle.request_generated_hf_reconcile(&request, &error);
    }

    fn request_responder_reconcile(
        &self,
        commitment_preimage: &[u8],
        responder_peer_id: &str,
        repeat: bool,
    ) {
        let request = self.infer_request(commitment_preimage);
        self.handle.request_generated_hf_proxy_responder_reconcile(
            &request,
            responder_peer_id,
            "12D3KooWGeneratedHfFixturePrimary",
        );
        if repeat {
            self.handle.request_generated_hf_proxy_responder_reconcile(
                &request,
                responder_peer_id,
                "12D3KooWGeneratedHfFixturePrimary",
            );
        }
    }

    fn assert_no_violation(&self, reconcile_count: usize) {
        assert!(self.mutation_sink.submitted_violation_reports().is_empty());
        assert_eq!(
            self.mutation_sink.submitted_model_host_reconciles(),
            reconcile_count
        );
    }
}

fn assert_single_hf_violation(
    fixture: &GeneratedHfRoutingFixture,
    validator_account_id: &AccountId,
    kind: SoraModelHostViolationKindV1,
    detail_contains: Option<&str>,
    label: &str,
) {
    assert_single_violation_report(
        &fixture.mutation_sink,
        validator_account_id,
        Some(fixture.placement_id),
        kind,
        detail_contains,
        label,
    );
}

fn assert_single_violation_report(
    mutation_sink: &RecordingRuntimeMutationSink,
    validator_account_id: &AccountId,
    placement_id: Option<Hash>,
    kind: SoraModelHostViolationKindV1,
    detail_contains: Option<&str>,
    label: &str,
) {
    let reports = mutation_sink.submitted_violation_reports();
    assert_eq!(reports.len(), 1, "{label}");
    assert_eq!(
        reports[0].validator_account_id, *validator_account_id,
        "{label}"
    );
    assert_eq!(reports[0].kind, kind, "{label}");
    assert_eq!(reports[0].placement_id, placement_id, "{label}");
    if let Some(detail_contains) = detail_contains {
        assert!(
            reports[0]
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains(detail_contains)),
            "{label}"
        );
    }
    assert_eq!(
        mutation_sink.submitted_model_host_reconciles(),
        1,
        "{label}"
    );
}

#[derive(Clone, Copy)]
enum HfRoutingAction {
    ProxyFailure(&'static str, &'static str),
    LocalProxyFailure(&'static str),
    Reconcile(&'static str),
    Responder(&'static str, bool),
}

#[derive(Clone, Copy)]
enum HfRoutingExpected {
    NoViolation(usize),
    Violation(bool, SoraModelHostViolationKindV1, Option<&'static str>),
}

#[test]
fn generated_hf_routing_failure_scenarios() -> Result<()> {
    use HfRoutingAction::{LocalProxyFailure, ProxyFailure, Reconcile, Responder};
    use HfRoutingExpected::{NoViolation, Violation};
    use SoraModelHostViolationKindV1::{AssignedHeartbeatMiss, WarmupNoShow};
    let cases = [
        (
            "report_generated_hf_proxy_failure_reports_primary_host_violation",
            HF_REPLICA,
            HF_WARM,
            None,
            ProxyFailure(
                "12D3KooWGeneratedHfFixturePrimary",
                "proxy request timed out",
            ),
            Violation(true, AssignedHeartbeatMiss, Some("targeting primary peer")),
        ),
        (
            "report_generated_hf_local_proxy_failure_reports_local_replica_violation",
            HF_REPLICA,
            HF_WARM,
            None,
            LocalProxyFailure("Soracloud proxy routing requires an attached P2P network"),
            Violation(
                false,
                AssignedHeartbeatMiss,
                Some("failed to forward generated-HF proxy traffic"),
            ),
        ),
        (
            "request_generated_hf_reconcile_submits_reconcile_when_no_warm_primary",
            HF_REPLICA,
            HF_WARM,
            Some(HF_WARMING),
            Reconcile("generated HF service has no warm authoritative primary host"),
            NoViolation(1),
        ),
        (
            "request_generated_hf_reconcile_reports_warm_primary_authority_failure",
            HF_PRIMARY,
            HF_WARM,
            None,
            Reconcile("authoritative primary rejected proxy execution"),
            Violation(
                false,
                AssignedHeartbeatMiss,
                Some("local authoritative primary peer"),
            ),
        ),
        (
            "request_generated_hf_reconcile_reports_warming_primary_authority_failure",
            HF_PRIMARY,
            HF_WARMING,
            None,
            Reconcile("warming primary rejected proxy execution"),
            Violation(
                false,
                WarmupNoShow,
                Some("local authoritative primary peer"),
            ),
        ),
        (
            "request_generated_hf_reconcile_submits_reconcile_for_assigned_replica_authority_failure",
            HF_REPLICA,
            HF_WARM,
            None,
            Reconcile(
                "local peer rejected generated-HF proxy execution because it is not the authoritative warm primary",
            ),
            NoViolation(1),
        ),
        (
            "request_generated_hf_proxy_responder_reconcile_submits_for_assigned_replica",
            HF_REPLICA,
            HF_WARM,
            None,
            Responder("assigned", true),
            Violation(
                false,
                AssignedHeartbeatMiss,
                Some("answered a generated-HF proxy response"),
            ),
        ),
        (
            "request_generated_hf_proxy_responder_reconcile_reports_warming_responder_no_show",
            HF_REPLICA,
            HF_WARMING,
            None,
            Responder("assigned", false),
            Violation(false, WarmupNoShow, None),
        ),
        (
            "request_generated_hf_proxy_responder_reconcile_ignores_unassigned_responder",
            HF_REPLICA,
            HF_WARM,
            None,
            Responder("12D3KooWUnexpectedUnassignedResponder", false),
            NoViolation(0),
        ),
    ];

    for (label, role, status, primary_status, action, expected) in cases {
        let fixture = GeneratedHfRoutingFixture::new(label, label, role, status, primary_status)?;
        match action {
            ProxyFailure(target_peer, error) => fixture.handle.report_generated_hf_proxy_failure(
                &fixture.infer_request(label.as_bytes()),
                target_peer,
                &SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::Unavailable,
                    error,
                ),
            ),
            LocalProxyFailure(error) => fixture.handle.report_generated_hf_local_proxy_failure(
                &fixture.infer_request(label.as_bytes()),
                &SoracloudRuntimeExecutionError::new(
                    SoracloudRuntimeExecutionErrorKind::Unavailable,
                    error,
                ),
            ),
            Reconcile(error) => fixture.request_reconcile_twice(label.as_bytes(), error),
            Responder(peer, repeat) => {
                fixture.request_responder_reconcile(
                    label.as_bytes(),
                    if peer == "assigned" { label } else { peer },
                    repeat,
                );
            }
        }
        match expected {
            Violation(bob, kind, detail) => assert_single_hf_violation(
                &fixture,
                if bob { &BOB_ID } else { &ALICE_ID },
                kind,
                detail,
                label,
            ),
            NoViolation(reconcile_count) => {
                assert!(
                    fixture
                        .mutation_sink
                        .submitted_violation_reports()
                        .is_empty(),
                    "{label}"
                );
                assert_eq!(
                    fixture.mutation_sink.submitted_model_host_reconciles(),
                    reconcile_count,
                    "{label}"
                );
            }
        }
    }
    Ok(())
}

#[test]
fn execute_local_read_generated_hf_infer_reports_primary_worker_failure_once() -> Result<()> {
    let mut state = test_state()?;
    let fixture = GeneratedHfServiceFixture::gpt2(&mut state, "hf_local_worker_failure_service")?;
    fixture.make_public(&mut state);
    let local_peer_id = "12D3KooWLocalWorkerFailureRuntimeHost";
    let placement_id = fixture.place(&mut state, HF_PRIMARY, HF_WARM, local_peer_id);
    let config_json = br#"{"model_type":"gpt2","_soracloud_fixture":{"mode":"explode"}}"#.to_vec();
    let routes = gpt2_config_import_routes("commit-local-worker-failure-123", &config_json)?;
    let (server, _captured) = spawn_recording_http_route_fixture(routes)?;

    let temp_dir = tempfile::tempdir()?;
    let mutation_sink = Arc::new(RecordingRuntimeMutationSink::default());

    let manager = gpt2_local_runtime_manager(&temp_dir, &server, &state, local_peer_id)
        .with_mutation_sink(mutation_sink.clone());
    manager.reconcile_once()?;
    let handle = test_runtime_handle(&manager, Arc::clone(&state));

    let build_request = || {
        generated_hf_json_infer_request(
            &fixture,
            br#"{"inputs":"failure"}"#.to_vec(),
            b"hf-local-worker-failure",
        )
    };

    let first_error = handle
        .execute_local_read(build_request())
        .expect_err("generated HF inference should fail when the resident worker errors");
    assert_eq!(
        first_error.kind,
        SoracloudRuntimeExecutionErrorKind::Unavailable
    );
    assert!(
        first_error
            .message
            .contains("unsupported _soracloud_fixture mode")
    );
    let second_error = handle
        .execute_local_read(build_request())
        .expect_err("failure should remain visible on repeated calls");
    assert_eq!(
        second_error.kind,
        SoracloudRuntimeExecutionErrorKind::Unavailable
    );

    assert_single_violation_report(
        &mutation_sink,
        &ALICE_ID,
        Some(placement_id),
        SoraModelHostViolationKindV1::AssignedHeartbeatMiss,
        Some("primary host"),
        stringify!(execute_local_read_generated_hf_infer_reports_primary_worker_failure_once),
    );
    Ok(())
}

#[test]
fn reconcile_once_reports_warm_replica_worker_failure() -> Result<()> {
    let mut state = test_state()?;
    let fixture = GeneratedHfServiceFixture::gpt2(&mut state, "hf_replica_worker_failure_service")?;
    let local_peer_id = "12D3KooWReplicaWorkerFailureRuntimeHost";
    let placement_id = fixture.place(&mut state, HF_REPLICA, HF_WARM, local_peer_id);
    let config_json = br#"{"model_type":"gpt2","_soracloud_fixture":{"mode":"explode"}}"#.to_vec();
    let routes = gpt2_config_import_routes("commit-replica-worker-failure-123", &config_json)?;
    let (server, _captured) = spawn_recording_http_route_fixture(routes)?;

    let temp_dir = tempfile::tempdir()?;
    let mutation_sink = Arc::new(RecordingRuntimeMutationSink::default());

    let manager = gpt2_local_runtime_manager(&temp_dir, &server, &state, local_peer_id)
        .with_mutation_sink(mutation_sink.clone());
    manager.reconcile_once()?;

    assert_single_violation_report(
        &mutation_sink,
        &ALICE_ID,
        Some(placement_id),
        SoraModelHostViolationKindV1::AssignedHeartbeatMiss,
        Some("warm replica host"),
        stringify!(reconcile_once_reports_warm_replica_worker_failure),
    );
    assert_eq!(manager.hf_local_workers.lock().len(), 1);
    Ok(())
}

#[test]
fn execute_local_read_generated_hf_infer_rejects_local_replica_without_proxy() -> Result<()> {
    let mut state = test_state()?;
    let fixture = GeneratedHfServiceFixture::gpt2(&mut state, "hf_replica_infer_service")?;
    fixture.make_public(&mut state);
    let local_peer_id = "12D3KooWReplicaRuntimeHost";
    fixture.place(&mut state, HF_REPLICA, HF_WARM, local_peer_id);

    let temp_dir = tempfile::tempdir()?;
    let manager = test_local_runtime_manager(&temp_dir, &state, local_peer_id);
    let handle = test_runtime_handle(&manager, Arc::clone(&state));

    let error = handle
        .execute_local_read(generated_hf_json_infer_request(
            &fixture,
            br#"{"inputs":"hello"}"#.to_vec(),
            b"hf-replica-infer-request",
        ))
        .expect_err("replica hosts should fail closed until proxy-to-primary is implemented");
    assert_eq!(error.kind, SoracloudRuntimeExecutionErrorKind::Unavailable);
    assert!(error.message.contains("replica"));
    Ok(())
}

#[test]
fn execute_local_read_generated_hf_infer_forwards_request_to_inference_bridge() -> Result<()> {
    let mut state = test_state()?;
    let fixture = GeneratedHfServiceFixture::gpt2(&mut state, "hf_infer_service")?;
    fixture.make_public(&mut state);
    let config_json = br#"{"model_type":"gpt2"}"#.to_vec();
    let inference_body = br#"{"generated_text":"hello from hf"}"#.to_vec();
    let mut routes = gpt2_config_import_routes("commit-789", &config_json)?;
    routes.insert(
        (
            "POST".to_owned(),
            "/hf-inference/models/openai-community/gpt2?wait_for_model=true".to_owned(),
        ),
        HttpFixtureResponse::json(inference_body.clone())
            .with_header("Content-Encoding", "identity"),
    );
    let (server, captured) = spawn_recording_http_route_fixture(routes)?;

    let temp_dir = tempfile::tempdir()?;
    let mut config = hf_runtime_config(&temp_dir, &server);
    config.hf.inference_base_url = format!("{}/hf-inference/models", server.base_url);
    config.hf.local_execution_enabled = false;
    config.hf.allow_inference_bridge_fallback = true;
    config.hf.import_file_allowlist = vec!["config.json".to_owned()];
    config.hf.inference_credential_provider = Some(test_hf_credential_provider_binding());

    let manager = SoracloudRuntimeManager::new(config, Arc::clone(&state))
        .with_hf_inference_credential_provider(test_hf_credential_provider("hf-test-token"));
    manager.reconcile_once()?;
    let handle = test_runtime_handle(&manager, Arc::clone(&state));

    let request_body = br#"{"inputs":"Hello from Soracloud"}"#.to_vec();
    let mut request =
        generated_hf_json_infer_request(&fixture, request_body.clone(), b"hf-infer-request");
    request.request_query = Some("wait_for_model=true".to_owned());
    request.request_headers.extend([
        ("accept".to_owned(), "application/json".to_owned()),
        (
            HF_ALLOW_BRIDGE_FALLBACK_HEADER_V1.to_owned(),
            "1".to_owned(),
        ),
    ]);
    let response = handle
        .execute_local_read(request)
        .map_err(|error| eyre::eyre!("{error:?}"))?;

    assert_eq!(response.response_bytes, inference_body);
    assert_eq!(response.content_type.as_deref(), Some("application/json"));
    assert_eq!(response.content_encoding.as_deref(), Some("identity"));
    assert_eq!(
        response.certified_by,
        SoraCertifiedResponsePolicyV1::AuditReceipt
    );
    assert!(response.runtime_receipt.is_some());

    let captured = captured.lock().expect("fixture capture mutex").clone();
    let inference_request = captured
        .iter()
        .find(|request| {
            request.method == "POST"
                && request.path == "/hf-inference/models/openai-community/gpt2?wait_for_model=true"
        })
        .cloned()
        .expect("fixture should capture the forwarded inference request");
    assert_eq!(
        inference_request
            .headers
            .get("authorization")
            .map(String::as_str),
        Some("Bearer hf-test-token")
    );
    assert_eq!(
        inference_request
            .headers
            .get("content-type")
            .map(String::as_str),
        Some("application/json")
    );
    assert_eq!(
        inference_request.headers.get("accept").map(String::as_str),
        Some("application/json")
    );
    assert_eq!(inference_request.body, request_body);
    Ok(())
}

#[test]
fn reconcile_once_prunes_stale_materializations_and_reports_missing_bundle_cache() -> Result<()> {
    let mut state = test_state()?;
    let mut bundle = load_deployment_bundle_fixture()?;
    let bundle_bytes = simple_soracloud_contract_artifact(&["update"]);
    let _artifact_payloads =
        assign_fixture_artifact_hashes(&mut bundle, &bundle_bytes, "missing-bundle");
    insert_service_runtime_fixture(test_world(&mut state), &bundle);

    let temp_dir = tempfile::tempdir()?;
    let stale_dir = temp_dir.path().join("services/stale_service/stale_version");
    fs::create_dir_all(&stale_dir)?;
    fs::write(stale_dir.join("runtime_plan.json"), "{}")?;

    let manager = test_runtime_manager(&temp_dir, &state);
    manager.reconcile_once()?;

    let snapshot = manager.snapshot.read().clone();
    let bundle_plan = web_portal_plan(&snapshot, "2026.02.0", "bundle plan present");
    assert!(!bundle_plan.bundle_available_locally);
    assert_eq!(
        bundle_plan.health_status,
        SoraServiceHealthStatusV1::Hydrating
    );
    assert!(
        bundle_plan
            .artifacts
            .iter()
            .any(|artifact| artifact.kind == SoraArtifactKindV1::Bundle
                && !artifact.available_locally)
    );
    assert!(!temp_dir.path().join("services/stale_service").exists());
    Ok(())
}

#[test]
fn reconcile_once_marks_hydrated_ivm_service_healthy_without_runtime_state() -> Result<()> {
    let mut state = test_state()?;
    let mut bundle = load_deployment_bundle_fixture()?;
    bundle.service.artifacts.clear();
    let bundle_bytes = simple_soracloud_contract_artifact(&["query"]);
    bundle.container.bundle_hash = Hash::new(&bundle_bytes);
    insert_service_deployment_fixture(test_world(&mut state), &bundle);

    let temp_dir = tempfile::tempdir()?;
    seed_bundle_cache(&temp_dir, &bundle, &bundle_bytes)?;

    let manager = test_runtime_manager(&temp_dir, &state);
    manager.reconcile_once()?;

    let snapshot = manager.snapshot.read().clone();
    let plan = snapshot
        .services
        .get(bundle.service.service_name.as_ref())
        .and_then(|versions| versions.get(&bundle.service.service_version))
        .expect("hydrated IVM service plan");
    assert_eq!(plan.runtime, SoraContainerRuntimeV1::Ivm);
    assert!(plan.bundle_available_locally);
    assert_eq!(plan.health_status, SoraServiceHealthStatusV1::Healthy);
    assert!(
        plan.artifacts
            .iter()
            .all(|artifact| artifact.available_locally)
    );
    Ok(())
}

#[test]
fn reconcile_once_projects_http_service_inrou_runtime_into_snapshot() -> Result<()> {
    let mut state = test_state()?;
    let bundle = load_http_inrou_bundle_fixture()?;
    let expected_process_generation =
        insert_service_deployment_fixture(test_world(&mut state), &bundle);
    let local_peer_id = "12D3KooWHttpServiceInrouRuntimeHost";
    insert_inrou_service_placement_fixture(
        &mut state,
        &bundle,
        local_peer_id,
        1..=bundle.service.replicas.get(),
    );

    let temp_dir = tempfile::tempdir()?;
    let manager = test_local_runtime_manager(&temp_dir, &state, local_peer_id);
    manager.reconcile_once()?;
    let snapshot = manager.snapshot.read().clone();
    let plan = snapshot
        .services
        .get(bundle.service.service_name.as_ref())
        .and_then(|versions| versions.get(&bundle.service.service_version))
        .expect("Inrou runtime plan present");
    assert_eq!(plan.runtime, SoraContainerRuntimeV1::Inrou);
    assert_eq!(plan.process_generation, Some(expected_process_generation));
    assert_eq!(plan.desired_replica_count, bundle.service.replicas.get());
    assert_eq!(
        plan.local_replica_slots,
        (1..=bundle.service.replicas.get()).collect::<Vec<_>>()
    );
    assert_eq!(plan.health_status, SoraServiceHealthStatusV1::Hydrating);
    Ok(())
}

#[test]
fn reconcile_once_stamps_snapshot_with_local_peer_identity() -> Result<()> {
    let mut state = test_state()?;
    let bundle = load_http_inrou_bundle_fixture()?;
    insert_service_deployment_fixture(test_world(&mut state), &bundle);

    let local_peer_id = "12D3KooWSnapshotOriginRuntimeHost";
    let temp_dir = tempfile::tempdir()?;
    let manager = test_local_runtime_manager(&temp_dir, &state, local_peer_id);
    manager.reconcile_once()?;

    let snapshot = manager.snapshot.read().clone();
    assert_eq!(snapshot.local_peer_id.as_deref(), Some(local_peer_id));
    Ok(())
}

#[test]
fn reconcile_once_proxy_only_inrou_host_does_not_publish_replica_runtime_state() -> Result<()> {
    let mut state = test_state()?;
    let bundle = sample_inrou_test_bundle()?;
    let local_peer_id = "12D3KooWProxyOnlyRuntimeHost";
    insert_service_deployment_fixture(test_world(&mut state), &bundle);
    insert_inrou_service_placement_fixture(&mut state, &bundle, local_peer_id, 1..=1);

    let temp_dir = tempfile::tempdir()?;
    let mut config = test_runtime_manager_config(temp_dir.path().to_path_buf())
        .with_local_host_identity(ALICE_ID.clone(), local_peer_id);
    config.inrou.proxy_only = true;
    let mutation_sink = Arc::new(RecordingRuntimeMutationSink::default());
    let manager = SoracloudRuntimeManager::new(config, Arc::clone(&state))
        .with_mutation_sink(mutation_sink.clone());

    manager.reconcile_once()?;

    let capabilities = mutation_sink.submitted_inrou_host_capabilities();
    assert_eq!(capabilities.len(), 1);
    assert!(capabilities[0].capability.proxy_only);
    assert_eq!(capabilities[0].capability.max_hosted_replica_capacity, 0);
    assert!(
        mutation_sink
            .submitted_inrou_replica_runtime_states()
            .is_empty()
    );
    let snapshot = manager.snapshot.read().clone();
    let plan = snapshot
        .services
        .get(bundle.service.service_name.as_ref())
        .and_then(|versions| versions.get(&bundle.service.service_version))
        .expect("Inrou runtime plan present");
    assert_eq!(plan.runtime, SoraContainerRuntimeV1::Inrou);
    assert_eq!(plan.process_generation, None);
    assert!(plan.local_replica_slots.is_empty());
    assert!(plan.local_replicas.is_empty());
    assert!(manager.hosted_http_workers.lock().is_empty());
    Ok(())
}

#[test]
fn reconcile_once_materializes_canary_http_service_inrou_runtime_state() -> Result<()> {
    let mut state = test_state()?;
    let mut active_bundle = load_http_inrou_bundle_fixture()?;
    active_bundle.service.artifacts.clear();

    let mut canary_bundle = active_bundle.clone();
    canary_bundle.service.service_version = "2026.03.0".to_string();
    canary_bundle.container.bundle_path = "/bundles/web_portal_canary.to".to_string();

    let active_bundle_bytes = simple_soracloud_contract_artifact(&["entry_active"]);
    let canary_bundle_bytes = simple_soracloud_contract_artifact(&["entry_canary"]);
    active_bundle.container.bundle_hash = Hash::new(&active_bundle_bytes);
    canary_bundle.container.bundle_hash = Hash::new(&canary_bundle_bytes);

    let mut deployment = sample_deployment_state(&active_bundle);
    let expected_process_generation = deployment.process_generation;
    deployment.revision_count = 2;
    deployment.active_rollout = Some(SoraServiceRolloutStateV1 {
        schema_version: SORA_SERVICE_ROLLOUT_STATE_VERSION_V1,
        rollout_handle: "rollout-2026-03".to_string(),
        baseline_version: Some(active_bundle.service.service_version.clone()),
        candidate_version: canary_bundle.service.service_version.clone(),
        canary_percent: 20,
        traffic_percent: 20,
        stage: SoraRolloutStageV1::Canary,
        health_failures: 0,
        max_health_failures: 3,
        health_window_secs: 60,
        created_sequence: 17,
        updated_sequence: 29,
    });
    deployment.last_rollout = deployment.active_rollout.clone();

    {
        let world = test_world(&mut state);
        insert_service_revision_fixture(world, &active_bundle);
        insert_service_revision_fixture(world, &canary_bundle);
        world
            .soracloud_service_deployments_mut_for_testing()
            .insert(active_bundle.service.service_name.clone(), deployment);
    }
    let local_peer_id = "12D3KooWCanaryHttpServiceInrouRuntimeHost";
    insert_inrou_service_placement_fixture(&mut state, &active_bundle, local_peer_id, 1..=1);
    insert_inrou_service_placement_fixture(&mut state, &canary_bundle, local_peer_id, 1..=1);

    let temp_dir = tempfile::tempdir()?;
    let artifacts_root = seed_bundle_cache(&temp_dir, &active_bundle, &active_bundle_bytes)?;
    fs::write(
        artifacts_root.join(hash_cache_name(canary_bundle.container.bundle_hash)),
        &canary_bundle_bytes,
    )?;

    let manager = test_local_runtime_manager(&temp_dir, &state, local_peer_id);
    manager.reconcile_once()?;

    let snapshot = manager.snapshot.read().clone();
    let active_plan = web_portal_plan(&snapshot, "2026.02.0", "active service plan present");
    let canary_plan = web_portal_plan(&snapshot, "2026.03.0", "canary service plan present");

    assert_eq!(
        active_plan.process_generation,
        Some(expected_process_generation)
    );
    assert_eq!(
        canary_plan.process_generation,
        Some(expected_process_generation)
    );
    assert_eq!(
        canary_plan.role,
        SoracloudRuntimeRevisionRole::CanaryCandidate
    );
    assert_eq!(
        active_plan.health_status,
        SoraServiceHealthStatusV1::Degraded
    );
    assert_eq!(
        canary_plan.health_status,
        SoraServiceHealthStatusV1::Degraded
    );
    for version in ["2026.02.0", "2026.03.0"] {
        assert!(
            temp_dir
                .path()
                .join("services/web_portal")
                .join(version)
                .join(SORACLOUD_HOSTED_HTTP_RUNTIME_STATE_FILE_V1)
                .exists()
        );
    }
    Ok(())
}

#[test]
fn reconcile_once_materializes_replica_runtime_state_summary_for_multi_replica_http_service()
-> Result<()> {
    let mut state = test_state()?;
    let mut bundle = load_http_inrou_bundle_fixture()?;
    bundle.service.replicas = std::num::NonZeroU16::new(2).expect("replicas");
    bundle.service.artifacts.clear();
    bundle.service.lease_volumes = vec![
        iroha_data_model::soracloud::SoraLeaseVolumeBindingV1 {
            volume_name: "root_disk".parse().expect("volume"),
            kind: SoraLeaseVolumeKindV1::PersistentRootLeaseVolume,
            storage_class: iroha_data_model::sorafs::pin_registry::StorageClass::Warm,
            mount_path: "/".to_owned(),
            max_total_bytes: std::num::NonZeroU64::new(8 * 1024 * 1024 * 1024).expect("bytes"),
        },
        iroha_data_model::soracloud::SoraLeaseVolumeBindingV1 {
            volume_name: "index_state".parse().expect("volume"),
            kind: SoraLeaseVolumeKindV1::ServiceLeaseVolume,
            storage_class: iroha_data_model::sorafs::pin_registry::StorageClass::Warm,
            mount_path: "/var/lib/ton-indexer".to_owned(),
            max_total_bytes: std::num::NonZeroU64::new(1024 * 1024).expect("bytes"),
        },
    ];

    let bundle_bytes = simple_soracloud_contract_artifact(&["entry_active"]);
    bundle.container.bundle_hash = Hash::new(&bundle_bytes);
    insert_service_deployment_fixture(test_world(&mut state), &bundle);
    let local_peer_id = "12D3KooWMultiReplicaHttpServiceInrouRuntimeHost";
    insert_inrou_service_placement_fixture(&mut state, &bundle, local_peer_id, 1..=2);

    let temp_dir = tempfile::tempdir()?;
    seed_bundle_cache(&temp_dir, &bundle, &bundle_bytes)?;

    let manager = test_local_runtime_manager(&temp_dir, &state, local_peer_id);
    manager.reconcile_once()?;

    let service_dir = temp_dir.path().join("services/web_portal/2026.02.0");
    let summary = read_hosted_http_runtime_state(&service_dir)?;
    let snapshot = manager.snapshot.read().clone();
    let plan = web_portal_plan(&snapshot, "2026.02.0", "replicated Inrou plan present");
    assert_eq!(plan.desired_replica_count, 2);
    if inrou_host_platform_supports_local_materialization() {
        let summary = summary.expect("revision runtime summary should be written");
        assert_eq!(plan.local_replica_slots, vec![1, 2]);
        assert_eq!(plan.local_replicas.len(), 2);
        assert_eq!(summary.replicas.len(), 2);
        assert_eq!(summary.health_status, SoraServiceHealthStatusV1::Degraded);
        assert!(summary.listen_base_url.is_none());
        let mut shared_materialization_dirs = Vec::new();
        for slot in 1_u16..=2 {
            let index = usize::from(slot - 1);
            let replica = &plan.local_replicas[index];
            assert_eq!(replica.replica_slot, slot);
            assert_eq!(replica.health_status, SoraServiceHealthStatusV1::Degraded);
            let replica_dir = format!("replicas/replica-{slot:04}");
            assert!(
                replica
                    .materialization_dir
                    .ends_with(&format!("services/web_portal/2026.02.0/{replica_dir}"))
            );
            assert_eq!(summary.replicas[index].replica_slot, slot);
            assert!(
                service_dir
                    .join(&replica_dir)
                    .join("runtime_plan.json")
                    .exists()
            );
            assert!(
                service_dir
                    .join(&replica_dir)
                    .join(SORACLOUD_HOSTED_HTTP_RUNTIME_STATE_FILE_V1)
                    .exists()
            );

            let replica_plan: SoracloudRuntimeServicePlan =
                read_json_optional(&service_dir.join(&replica_dir).join("runtime_plan.json"))?
                    .expect("replica runtime plan");
            let root = replica_plan
                .lease_volumes
                .iter()
                .find(|volume| volume.kind == SoraLeaseVolumeKindV1::PersistentRootLeaseVolume)
                .expect("replica root volume");
            assert!(root.local_materialization_dir.ends_with(&format!(
                "service_data/web_portal/revisions/2026.02.0/volumes/per-replica/replica-{slot:04}/root_disk"
            )));
            shared_materialization_dirs.push(
                replica_plan
                    .lease_volumes
                    .iter()
                    .find(|volume| volume.kind == SoraLeaseVolumeKindV1::ServiceLeaseVolume)
                    .expect("replica shared service volume")
                    .local_materialization_dir
                    .clone(),
            );
        }
        assert_eq!(
            shared_materialization_dirs[0],
            shared_materialization_dirs[1]
        );
        assert!(
            shared_materialization_dirs[0].ends_with(
                "service_data/web_portal/revisions/2026.02.0/volumes/shared/index_state"
            )
        );
    } else {
        assert!(summary.is_none());
        assert!(plan.local_replica_slots.is_empty());
        assert!(plan.local_replicas.is_empty());
        assert!(
            !service_dir
                .join("replicas/replica-0001/runtime_plan.json")
                .exists()
        );
        assert!(
            !service_dir
                .join("replicas/replica-0002/runtime_plan.json")
                .exists()
        );
    }
    Ok(())
}

#[test]
fn reconcile_once_retries_http_service_runtime_state_until_authoritative_state_catches_up()
-> Result<()> {
    let mut state = test_state()?;
    let mut bundle = load_http_inrou_bundle_fixture()?;
    bundle.container.inrou = Some(iroha_data_model::soracloud::SoraInrouManifestV1 {
        schema_version: iroha_data_model::soracloud::SORA_INROU_MANIFEST_VERSION_V1,
        guest_os: iroha_data_model::soracloud::SoraInrouGuestOsV1::DebianSlim,
        guest_images: BTreeMap::from([
            (
                SoraInrouGuestIsaV1::X8664,
                SoraInrouGuestImageV1 {
                    kernel_image_path: "/inrou/x86_64/vmlinux".to_owned(),
                    rootfs_image_path: "/inrou/x86_64/rootfs.ext4".to_owned(),
                    initrd_image_path: None,
                    distribution: Default::default(),
                    published_artifact: None,
                },
            ),
            (
                SoraInrouGuestIsaV1::Aarch64,
                SoraInrouGuestImageV1 {
                    kernel_image_path: "/inrou/aarch64/vmlinux".to_owned(),
                    rootfs_image_path: "/inrou/aarch64/rootfs.ext4".to_owned(),
                    initrd_image_path: None,
                    distribution: Default::default(),
                    published_artifact: None,
                },
            ),
        ]),
        bootstrap_user_data_path: None,
        ssh_authorized_keys: vec!["ssh-ed25519 test-key irohad-tests".to_owned()],
    });
    let local_peer_id = "12D3KooWHostedRuntimeStateReplica";
    insert_service_deployment_fixture(test_world(&mut state), &bundle);
    insert_inrou_service_placement_fixture(&mut state, &bundle, local_peer_id, 1..=1);

    let temp_dir = tempfile::tempdir()?;
    let mutation_sink = Arc::new(RecordingRuntimeMutationSink::default());
    let manager = test_local_runtime_manager(&temp_dir, &state, local_peer_id)
        .with_mutation_sink(mutation_sink.clone());

    manager.reconcile_once()?;
    manager.reconcile_once()?;

    let submitted_states = mutation_sink.submitted_inrou_replica_runtime_states();
    if inrou_host_platform_supports_local_materialization() {
        assert_eq!(
            submitted_states.len(),
            2,
            "hosted replica runtime state must be retried while the authoritative chain state is still missing"
        );
        let submitted_state = &submitted_states[0].state;
        assert_eq!(submitted_state.service_name, bundle.service.service_name);
        assert_eq!(
            submitted_state.service_version,
            bundle.service.service_version
        );
        assert_eq!(submitted_state.replica_slot, 1);
        assert_eq!(submitted_state.validator_account_id, *ALICE_ID);
        assert_eq!(submitted_state.peer_id, local_peer_id);
        assert_eq!(
            submitted_state.materialized_bundle_hash,
            bundle.container.bundle_hash
        );
    } else {
        assert!(
            submitted_states.is_empty(),
            "unsupported hosts should not publish authoritative placed-replica Inrou runtime state"
        );
    }
    Ok(())
}

#[test]
fn submit_http_service_lease_usage_update_deduplicates_until_authoritative_state_catches_up()
-> Result<()> {
    let mut state = test_state()?;
    let bundle = load_http_inrou_bundle_fixture()?;
    let deployment_state = sample_deployment_state(&bundle);
    {
        let world = test_world(&mut state);
        world
            .soracloud_service_deployments_mut_for_testing()
            .insert(
                bundle.service.service_name.clone(),
                deployment_state.clone(),
            );
    }

    let temp_dir = tempfile::tempdir()?;
    let mutation_sink = Arc::new(RecordingRuntimeMutationSink::default());
    let manager = SoracloudRuntimeManager::new(
        test_runtime_manager_config(temp_dir.path().to_path_buf()),
        Arc::clone(&state),
    )
    .with_mutation_sink(mutation_sink.clone());

    let view = state.view();
    manager.submit_http_service_lease_usage_update(
        &view,
        bundle.service.service_name.as_ref(),
        &bundle.service.service_version,
        8 * 1024 * 1024,
    );
    manager.submit_http_service_lease_usage_update(
        &view,
        bundle.service.service_name.as_ref(),
        &bundle.service.service_version,
        8 * 1024 * 1024,
    );
    drop(view);

    let submitted_usage = mutation_sink.submitted_service_lease_usage();
    assert_eq!(
        submitted_usage.len(),
        1,
        "identical lease-usage reports should be deduplicated until chain state catches up"
    );
    assert_eq!(submitted_usage[0].accounted_egress_bytes, 8 * 1024 * 1024);

    let mut caught_up_state = test_state()?;
    let mut caught_up_deployment = deployment_state.clone();
    caught_up_deployment
        .service_lease
        .as_mut()
        .expect("lease")
        .accounted_egress_bytes = 8 * 1024 * 1024;
    {
        let world = &mut Arc::get_mut(&mut caught_up_state)
            .expect("unique caught-up test state")
            .world;
        world
            .soracloud_service_deployments_mut_for_testing()
            .insert(bundle.service.service_name.clone(), caught_up_deployment);
    }
    let caught_up_manager = SoracloudRuntimeManager::new(
        test_runtime_manager_config(temp_dir.path().to_path_buf()),
        Arc::clone(&caught_up_state),
    )
    .with_mutation_sink(mutation_sink.clone());
    let caught_up_view = caught_up_state.view();
    caught_up_manager.submit_http_service_lease_usage_update(
        &caught_up_view,
        bundle.service.service_name.as_ref(),
        &bundle.service.service_version,
        8 * 1024 * 1024,
    );
    drop(caught_up_view);

    assert_eq!(
        mutation_sink.submitted_service_lease_usage().len(),
        1,
        "no additional lease-usage report should be submitted once authoritative state matches"
    );
    Ok(())
}

#[test]
fn reconcile_once_prunes_cache_buckets_by_authoritative_sequence_and_refreshes_snapshot()
-> Result<()> {
    let mut state = test_state()?;
    let mut active_bundle = load_deployment_bundle_fixture()?;
    let mut canary_bundle = active_bundle.clone();
    canary_bundle.service.service_version = "2026.03.0".to_string();
    canary_bundle.container.bundle_path = "/bundles/web_portal_canary.to".to_string();

    let active_bundle_bytes = simple_soracloud_contract_artifact(&["entry_active"]);
    let canary_bundle_bytes = simple_soracloud_contract_artifact(&["entry_canary"]);
    active_bundle.container.bundle_hash = Hash::new(&active_bundle_bytes);
    canary_bundle.container.bundle_hash = Hash::new(&canary_bundle_bytes);

    let active_asset_bytes = b"active-asset".to_vec();
    let canary_asset_bytes = b"canary-asset".to_vec();
    active_bundle.service.artifacts[0].artifact_hash = Hash::new(&active_asset_bytes);
    active_bundle.service.artifacts[0].artifact_path = "/public/active.html".to_string();
    canary_bundle.service.artifacts[0].artifact_hash = Hash::new(&canary_asset_bytes);
    canary_bundle.service.artifacts[0].artifact_path = "/public/canary.html".to_string();

    let mut deployment = sample_deployment_state(&active_bundle);
    deployment.revision_count = 2;
    deployment.active_rollout = Some(SoraServiceRolloutStateV1 {
        schema_version: SORA_SERVICE_ROLLOUT_STATE_VERSION_V1,
        rollout_handle: "rollout-2026-03".to_string(),
        baseline_version: Some(active_bundle.service.service_version.clone()),
        candidate_version: canary_bundle.service.service_version.clone(),
        canary_percent: 20,
        traffic_percent: 20,
        stage: SoraRolloutStageV1::Canary,
        health_failures: 0,
        max_health_failures: 3,
        health_window_secs: 60,
        created_sequence: 17,
        updated_sequence: 29,
    });
    deployment.last_rollout = deployment.active_rollout.clone();

    let mut runtime = sample_runtime_state(&active_bundle);
    runtime.rollout_handle = Some("rollout-2026-03".to_string());

    {
        let world = test_world(&mut state);
        insert_service_revision_fixture(world, &active_bundle);
        insert_service_revision_fixture(world, &canary_bundle);
        world
            .soracloud_service_deployments_mut_for_testing()
            .insert(active_bundle.service.service_name.clone(), deployment);
        world
            .soracloud_service_runtime_mut_for_testing()
            .insert(active_bundle.service.service_name.clone(), runtime);
    }

    let temp_dir = tempfile::tempdir()?;
    let artifacts_root = seed_bundle_cache(&temp_dir, &active_bundle, &active_bundle_bytes)?;
    fs::write(
        artifacts_root.join(hash_cache_name(canary_bundle.container.bundle_hash)),
        &canary_bundle_bytes,
    )?;
    fs::write(
        artifacts_root.join(hash_cache_name(
            active_bundle.service.artifacts[0].artifact_hash,
        )),
        &active_asset_bytes,
    )?;
    fs::write(
        artifacts_root.join(hash_cache_name(
            canary_bundle.service.artifacts[0].artifact_hash,
        )),
        &canary_asset_bytes,
    )?;

    let mut config = test_runtime_manager_config(temp_dir.path().to_path_buf());
    config.cache_budgets.bundle_bytes = std::num::NonZeroU64::new(
        u64::try_from(active_bundle_bytes.len().max(canary_bundle_bytes.len()))
            .expect("bundle size fits in u64"),
    )
    .expect("nonzero bundle budget");
    config.cache_budgets.static_asset_bytes = std::num::NonZeroU64::new(
        u64::try_from(active_asset_bytes.len().max(canary_asset_bytes.len()))
            .expect("asset size fits in u64"),
    )
    .expect("nonzero asset budget");

    let manager = SoracloudRuntimeManager::new(config, Arc::clone(&state));
    manager.reconcile_once()?;

    let snapshot = manager.snapshot.read().clone();
    let active_plan = web_portal_plan(&snapshot, "2026.02.0", "active service plan present");
    let canary_plan = web_portal_plan(&snapshot, "2026.03.0", "canary service plan present");
    let active_asset_plan = active_plan
        .artifacts
        .iter()
        .find(|artifact| artifact.kind == SoraArtifactKindV1::StaticAsset)
        .expect("active static asset plan");
    let canary_asset_plan = canary_plan
        .artifacts
        .iter()
        .find(|artifact| artifact.kind == SoraArtifactKindV1::StaticAsset)
        .expect("canary static asset plan");

    assert!(!active_plan.bundle_available_locally);
    assert!(canary_plan.bundle_available_locally);
    assert!(!active_asset_plan.available_locally);
    assert!(canary_asset_plan.available_locally);
    assert!(
        !artifacts_root
            .join(hash_cache_name(active_bundle.container.bundle_hash))
            .exists()
    );
    assert!(
        artifacts_root
            .join(hash_cache_name(canary_bundle.container.bundle_hash))
            .exists()
    );
    assert!(
        !artifacts_root
            .join(hash_cache_name(
                active_bundle.service.artifacts[0].artifact_hash
            ))
            .exists()
    );
    assert!(
        artifacts_root
            .join(hash_cache_name(
                canary_bundle.service.artifacts[0].artifact_hash
            ))
            .exists()
    );
    Ok(())
}

#[test]
fn reconcile_once_prunes_tied_cache_candidates_by_stable_key() -> Result<()> {
    let state = test_state()?;
    let temp_dir = tempfile::tempdir()?;
    let journals_root = temp_dir.path().join("journals");
    fs::create_dir_all(&journals_root)?;

    let first_hash = Hash::new(b"journal-alpha");
    let second_hash = Hash::new(b"journal-omega");
    let payload = b"journal-entry".to_vec();
    let first_name = hash_cache_name(first_hash);
    let second_name = hash_cache_name(second_hash);
    let first_path = journals_root.join(&first_name);
    let second_path = journals_root.join(&second_name);
    fs::write(&first_path, &payload)?;
    fs::write(&second_path, &payload)?;

    let mut config = test_runtime_manager_config(temp_dir.path().to_path_buf());
    config.cache_budgets.journal_bytes =
        std::num::NonZeroU64::new(u64::try_from(payload.len()).expect("payload size fits"))
            .expect("nonzero journal budget");

    let manager = SoracloudRuntimeManager::new(config, Arc::clone(&state));
    manager.reconcile_once()?;

    let (removed, retained) = if first_name <= second_name {
        (first_path, second_path)
    } else {
        (second_path, first_path)
    };
    assert!(!removed.exists());
    assert!(retained.exists());
    Ok(())
}

fn assert_hydrated_service_artifacts(
    manager: &SoracloudRuntimeManager,
    temp_dir: &tempfile::TempDir,
    bundle: &SoraDeploymentBundleV1,
    bundle_bytes: &[u8],
    artifact_payloads: &[Vec<u8>],
) -> Result<()> {
    let snapshot = manager.snapshot.read().clone();
    let plan = web_portal_plan(&snapshot, "2026.02.0", "hydrated service plan");
    assert!(plan.bundle_available_locally);
    assert_eq!(plan.health_status, SoraServiceHealthStatusV1::Healthy);
    assert!(
        plan.artifacts
            .iter()
            .all(|artifact| artifact.available_locally)
    );
    let artifacts_root = temp_dir.path().join("artifacts");
    assert_eq!(
        fs::read(artifacts_root.join(hash_cache_name(bundle.container.bundle_hash)))?.as_slice(),
        bundle_bytes
    );
    for (artifact, payload) in bundle.service.artifacts.iter().zip(artifact_payloads) {
        assert_eq!(
            fs::read(artifacts_root.join(hash_cache_name(artifact.artifact_hash)))?.as_slice(),
            payload.as_slice()
        );
    }
    Ok(())
}

#[test]
fn reconcile_once_hydrates_hash_matched_local_sorafs_artifacts() -> Result<()> {
    for (label, handlers, fixture_label, approve) in [
        (
            "reconcile_once_hydrates_missing_artifacts_from_committed_sorafs_store",
            &["update", "private_update"][..],
            "hydrated-from-sorafs",
            true,
        ),
        (
            "reconcile_once_hydrates_hash_matched_local_sorafs_artifacts_without_pin_registry",
            &["update"][..],
            "uncommitted-sorafs",
            false,
        ),
    ] {
        let mut state = test_state()?;
        let mut bundle = load_deployment_bundle_fixture()?;
        let bundle_bytes = simple_soracloud_contract_artifact(handlers);
        let artifact_payloads =
            assign_fixture_artifact_hashes(&mut bundle, &bundle_bytes, fixture_label);
        insert_service_runtime_fixture(test_world(&mut state), &bundle);

        let temp_dir = tempfile::tempdir()?;
        let sorafs_node = test_sorafs_node(&temp_dir);
        let mut manifests = vec![ingest_sorafs_payload(&sorafs_node, &bundle_bytes)?];
        for payload in &artifact_payloads {
            manifests.push(ingest_sorafs_payload(&sorafs_node, payload)?);
        }
        if approve {
            approve_sorafs_manifests(&state, &manifests)?;
        }
        let manager = SoracloudRuntimeManager::new(
            test_runtime_manager_config(temp_dir.path().to_path_buf()),
            Arc::clone(&state),
        )
        .with_sorafs_node(sorafs_node);
        manager.reconcile_once()?;
        assert_hydrated_service_artifacts(
            &manager,
            &temp_dir,
            &bundle,
            &bundle_bytes,
            &artifact_payloads,
        )
        .wrap_err(label)?;
    }
    Ok(())
}

#[test]
fn reconcile_once_hydrates_missing_artifacts_from_committed_remote_sorafs_provider() -> Result<()> {
    let mut state = test_state()?;
    let mut bundle = load_deployment_bundle_fixture()?;
    bundle.service.artifacts.truncate(1);
    let bundle_bytes = simple_soracloud_contract_artifact(&["update"]);
    let artifact_payloads =
        assign_fixture_artifact_hashes(&mut bundle, &bundle_bytes, "remote-provider");
    insert_service_runtime_fixture(test_world(&mut state), &bundle);

    let provider_id = [0x11; 32];
    let remote_payloads = std::iter::once(bundle_bytes.clone())
        .chain(artifact_payloads.iter().cloned())
        .collect::<Vec<_>>();
    let remote_fixtures = remote_payloads
        .iter()
        .enumerate()
        .map(|(index, payload)| {
            build_remote_manifest_fixture(
                payload,
                provider_id,
                u8::try_from(index + 1).expect("fixture index fits in u8"),
            )
        })
        .collect::<Result<Vec<_>>>()?;
    approve_remote_hydration_sources(&state, &remote_fixtures)?;

    let server = spawn_remote_hydration_fixture(&remote_fixtures)?;
    let provider_cache = test_provider_cache(&server.base_url, provider_id)?;

    let temp_dir = tempfile::tempdir()?;
    let manager = SoracloudRuntimeManager::new(
        test_runtime_manager_config(temp_dir.path().to_path_buf()),
        Arc::clone(&state),
    )
    .with_sorafs_provider_cache(provider_cache);
    manager.reconcile_once()?;
    assert_hydrated_service_artifacts(
        &manager,
        &temp_dir,
        &bundle,
        &bundle_bytes,
        &artifact_payloads,
    )
}

#[test]
fn reconcile_once_skips_remote_sorafs_payloads_that_do_not_match_expected_hash() -> Result<()> {
    let mut state = test_state()?;
    let mut bundle = load_deployment_bundle_fixture()?;
    bundle.service.artifacts.clear();
    let bundle_bytes = simple_soracloud_contract_artifact(&["update"]);
    bundle.container.bundle_hash = Hash::new(&bundle_bytes);
    insert_service_runtime_fixture(test_world(&mut state), &bundle);

    let provider_id = [0x11; 32];
    let remote_fixture = build_remote_manifest_fixture(b"wrong-remote-bundle", provider_id, 1)?;
    approve_remote_hydration_sources(&state, std::slice::from_ref(&remote_fixture))?;

    let server = spawn_remote_hydration_fixture(std::slice::from_ref(&remote_fixture))?;
    let provider_cache = test_provider_cache(&server.base_url, provider_id)?;

    let temp_dir = tempfile::tempdir()?;
    let manager = SoracloudRuntimeManager::new(
        test_runtime_manager_config(temp_dir.path().to_path_buf()),
        Arc::clone(&state),
    )
    .with_sorafs_provider_cache(provider_cache);
    manager.reconcile_once()?;

    let snapshot = manager.snapshot.read().clone();
    let plan = web_portal_plan(&snapshot, "2026.02.0", "service plan");
    assert!(!plan.bundle_available_locally);
    assert_eq!(plan.health_status, SoraServiceHealthStatusV1::Hydrating);
    assert!(
        !temp_dir
            .path()
            .join("artifacts")
            .join(hash_cache_name(bundle.container.bundle_hash))
            .exists()
    );
    Ok(())
}

#[test]
fn restore_persisted_snapshot_rehydrates_missing_artifacts_from_committed_sorafs_store()
-> Result<()> {
    let mut state = test_state()?;
    let mut bundle = load_deployment_bundle_fixture()?;
    let bundle_bytes = simple_soracloud_contract_artifact(&["update", "private_update"]);
    let artifact_payloads =
        assign_fixture_artifact_hashes(&mut bundle, &bundle_bytes, "restart-rehydrate");
    insert_service_runtime_fixture(test_world(&mut state), &bundle);

    let temp_dir = tempfile::tempdir()?;
    let sorafs_node = test_sorafs_node(&temp_dir);
    let mut committed_manifests = vec![ingest_sorafs_payload(&sorafs_node, &bundle_bytes)?];
    for payload in &artifact_payloads {
        committed_manifests.push(ingest_sorafs_payload(&sorafs_node, payload)?);
    }
    approve_sorafs_manifests(&state, &committed_manifests)?;

    let manager = SoracloudRuntimeManager::new(
        test_runtime_manager_config(temp_dir.path().to_path_buf()),
        Arc::clone(&state),
    )
    .with_sorafs_node(sorafs_node.clone());
    manager.reconcile_once()?;

    let bundle_cache_path = temp_dir
        .path()
        .join("artifacts")
        .join(hash_cache_name(bundle.container.bundle_hash));
    let artifact_cache_paths = bundle
        .service
        .artifacts
        .iter()
        .map(|artifact| {
            temp_dir
                .path()
                .join("artifacts")
                .join(hash_cache_name(artifact.artifact_hash))
        })
        .collect::<Vec<_>>();
    fs::remove_file(&bundle_cache_path)?;
    for path in &artifact_cache_paths {
        fs::remove_file(path)?;
    }

    let restarted_manager = SoracloudRuntimeManager::new(
        test_runtime_manager_config(temp_dir.path().to_path_buf()),
        Arc::clone(&state),
    )
    .with_sorafs_node(sorafs_node);
    assert!(restarted_manager.restore_persisted_snapshot()?);
    restarted_manager.reconcile_once()?;

    let snapshot = restarted_manager.snapshot.read().clone();
    let plan = web_portal_plan(&snapshot, "2026.02.0", "restarted service plan");
    assert!(plan.bundle_available_locally);
    assert!(
        plan.artifacts
            .iter()
            .all(|artifact| artifact.available_locally)
    );
    assert_eq!(fs::read(bundle_cache_path)?, bundle_bytes);
    for (path, payload) in artifact_cache_paths.iter().zip(artifact_payloads) {
        assert_eq!(fs::read(path)?, payload);
    }
    Ok(())
}

#[test]
fn startup_rejects_invalid_persisted_snapshot_before_returning_handle() -> Result<()> {
    let state = test_state()?;
    let temp_dir = tempfile::tempdir()?;
    fs::write(
        temp_dir.path().join("runtime_snapshot.json"),
        b"{not-valid-json",
    )?;
    let manager = SoracloudRuntimeManager::new(
        test_runtime_manager_config(temp_dir.path().to_path_buf()),
        state,
    );

    let result = manager.start(ShutdownSignal::new());
    let Err(error) = result else {
        panic!("invalid persisted state must not yield a runtime handle");
    };
    assert!(
        error
            .to_string()
            .contains("restore persisted Soracloud runtime-manager snapshot"),
        "unexpected startup error: {error:?}"
    );
    Ok(())
}

#[test]
fn production_startup_rejects_missing_or_unqualified_mutation_sink() -> Result<()> {
    let state = test_state()?;
    let temp_dir = tempfile::tempdir()?;
    let mut config = test_runtime_manager_config(temp_dir.path().to_path_buf());
    config.production_mode = true;
    let manager = SoracloudRuntimeManager::new(config.clone(), Arc::clone(&state));
    let Err(error) = manager.start(ShutdownSignal::new()) else {
        panic!("production startup without a sink must fail");
    };
    let rendered = format!("{error:#}");
    assert!(
        rendered.contains("requires a qualified mutation sink"),
        "unexpected startup error: {rendered}"
    );

    let manager = SoracloudRuntimeManager::new(config, state)
        .with_mutation_sink(Arc::new(RecordingRuntimeMutationSink::default()));
    let Err(error) = manager.start(ShutdownSignal::new()) else {
        panic!("production startup with a recording sink must fail");
    };
    let rendered = format!("{error:#}");
    assert!(
        rendered.contains("not backed by a qualified production signer"),
        "unexpected startup error: {rendered}"
    );
    Ok(())
}

#[test]
fn restore_persisted_snapshot_preserves_last_snapshot_if_reconcile_fails() -> Result<()> {
    let mut state = test_state()?;
    let mut bundle = load_deployment_bundle_fixture()?;
    let bundle_bytes = simple_soracloud_contract_artifact(&["update"]);
    let artifact_payloads =
        assign_fixture_artifact_hashes(&mut bundle, &bundle_bytes, "restore-last-snapshot");
    insert_service_runtime_fixture(test_world(&mut state), &bundle);

    let temp_dir = tempfile::tempdir()?;
    seed_fixture_artifact_cache(&temp_dir, &bundle, &bundle_bytes, &artifact_payloads)?;
    let manager = test_runtime_manager(&temp_dir, &state);
    manager.reconcile_once()?;
    let expected_snapshot = manager.snapshot.read().clone();
    assert!(expected_snapshot.services.contains_key("web_portal"));
    drop(manager);

    let removed = test_world(&mut state)
        .soracloud_service_revisions_mut_for_testing()
        .remove((
            bundle.service.service_name.to_string(),
            bundle.service.service_version.clone(),
        ));
    assert!(removed.is_some());
    let manager = Arc::new(test_runtime_manager(&temp_dir, &state));
    let error = manager
        .initialize_for_startup()
        .expect_err("startup must fail without the admitted revision bundle");
    let error_detail = format!("{error:#}");
    assert!(
        error_detail.contains("references missing admitted revision"),
        "unexpected reconcile error: {error:?}"
    );
    assert_eq!(manager.snapshot.read().clone(), expected_snapshot);
    Ok(())
}
