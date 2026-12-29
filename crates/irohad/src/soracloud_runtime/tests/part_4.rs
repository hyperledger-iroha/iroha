fn asset_local_read_request(bundle: &SoraDeploymentBundleV1) -> SoracloudLocalReadRequest {
    SoracloudLocalReadRequest {
        observed_height: 0,
        observed_block_hash: None,
        service_name: bundle.service.service_name.to_string(),
        service_version: bundle.service.service_version.clone(),
        handler_name: "assets".to_owned(),
        handler_class: iroha_core::soracloud_runtime::SoracloudLocalReadKind::Asset,
        request_method: "GET".to_owned(),
        request_path: "/app/assets".to_owned(),
        handler_path: "/".to_owned(),
        request_query: None,
        request_headers: BTreeMap::new(),
        request_body: Vec::new(),
        request_commitment: Hash::new(b"asset-request"),
    }
}

fn query_local_read_request(
    bundle: &SoraDeploymentBundleV1,
    request_body: Vec<u8>,
    commitment_preimage: &[u8],
) -> SoracloudLocalReadRequest {
    SoracloudLocalReadRequest {
        observed_height: 0,
        observed_block_hash: None,
        service_name: bundle.service.service_name.to_string(),
        service_version: bundle.service.service_version.clone(),
        handler_name: "query".to_owned(),
        handler_class: iroha_core::soracloud_runtime::SoracloudLocalReadKind::Query,
        request_method: "GET".to_owned(),
        request_path: "/app/query".to_owned(),
        handler_path: "/".to_owned(),
        request_query: None,
        request_headers: BTreeMap::new(),
        request_body,
        request_commitment: Hash::new(commitment_preimage),
    }
}

fn materialized_root_volume_fixture() -> Result<(tempfile::TempDir, SoracloudRuntimeLeaseVolumePlan)>
{
    let bundle = sample_inrou_test_bundle()?;
    let (temp_dir, replica_plan, _cache_key) = materialize_inrou_replica_plan_for_tests(&bundle)?;
    let root_volume = replica_plan
        .lease_volumes
        .into_iter()
        .find(|volume| volume.kind == SoraLeaseVolumeKindV1::PersistentRootLeaseVolume)
        .expect("root volume");
    Ok((temp_dir, root_volume))
}

fn sample_session_state_entry(bundle: &SoraDeploymentBundleV1) -> SoraServiceStateEntryV1 {
    SoraServiceStateEntryV1 {
        schema_version: iroha_data_model::soracloud::SORA_SERVICE_STATE_ENTRY_VERSION_V1,
        service_name: bundle.service.service_name.clone(),
        service_version: bundle.service.service_version.clone(),
        binding_name: "session_store".parse().expect("valid binding"),
        state_key: "/state/session/alice".to_owned(),
        encryption: iroha_data_model::soracloud::SoraStateEncryptionV1::ClientCiphertext,
        payload: b"alice-session".to_vec(),
        payload_bytes: std::num::NonZeroU64::new(13).expect("nonzero"),
        payload_commitment: Hash::new(b"alice-session"),
        fhe_public_key_digest: None,
        fhe_residual_multiple_bound: None,
        fhe_bound_mode: None,
        last_update_sequence: 4,
        governance_tx_hash: Hash::new(b"gov-session"),
        source_action: SoraServiceLifecycleActionV1::StateMutation,
    }
}

#[test]
fn execute_local_read_serves_hydrated_asset_with_committed_binding() -> Result<()> {
    let mut bundle = load_deployment_bundle_fixture()?;
    let bundle_bytes = b"ivm bundle bytes".to_vec();
    let asset_bytes = b"<html><body>portal</body></html>".to_vec();
    bundle.container.bundle_hash = Hash::new(&bundle_bytes);
    bundle.service.artifacts[0].artifact_hash = Hash::new(&asset_bytes);
    let fixture = ivm_execution_fixture(
        bundle,
        &bundle_bytes,
        Some(&asset_bytes),
        IvmAuthoritativeFixture::Runtime,
    )?;

    let response = fixture
        .handle
        .execute_local_read(asset_local_read_request(&fixture.bundle))
        .map_err(|error| eyre::eyre!("{error:?}"))?;

    assert_eq!(response.response_bytes, asset_bytes);
    assert_eq!(
        response.content_type.as_deref(),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(
        response.certified_by,
        SoraCertifiedResponsePolicyV1::StateCommitment
    );
    assert!(response.runtime_receipt.is_none());
    assert_eq!(response.bindings.len(), 1);
    assert_eq!(
        response.bindings[0].artifact_hash,
        Some(fixture.bundle.service.artifacts[0].artifact_hash)
    );
    Ok(())
}

#[test]
fn execute_local_read_rejects_internal_service_route() -> Result<()> {
    let mut bundle = load_deployment_bundle_fixture()?;
    let bundle_bytes = b"ivm bundle bytes".to_vec();
    let asset_bytes = b"<html><body>portal</body></html>".to_vec();
    bundle.container.bundle_hash = Hash::new(&bundle_bytes);
    bundle.service.artifacts[0].artifact_hash = Hash::new(&asset_bytes);
    bundle
        .service
        .route
        .as_mut()
        .expect("fixture route")
        .visibility = iroha_data_model::soracloud::SoraRouteVisibilityV1::Internal;
    let fixture = ivm_execution_fixture(
        bundle,
        &bundle_bytes,
        Some(&asset_bytes),
        IvmAuthoritativeFixture::Runtime,
    )?;

    let error = fixture
        .handle
        .execute_local_read(asset_local_read_request(&fixture.bundle))
        .expect_err("internal routes must not execute through public local-read");

    assert_eq!(
        error.kind,
        SoracloudRuntimeExecutionErrorKind::InvalidRequest
    );
    assert!(error.message.contains("local-read route is not public"));
    Ok(())
}

#[test]
fn execute_local_read_runs_query_handler_from_admitted_ivm_bundle() -> Result<()> {
    let mut bundle = load_deployment_bundle_fixture()?;
    let query_entrypoint = bundle_handler(&bundle, "query").entrypoint;
    let query_body = make_pointer_tlv(PointerType::Json, br#"{"ok":true}"#);
    let bundle_bytes = simple_soracloud_contract_artifact(&[query_entrypoint.as_str()]);
    bundle.container.bundle_hash = Hash::new(&bundle_bytes);
    let fixture = ivm_execution_fixture(
        bundle,
        &bundle_bytes,
        None,
        IvmAuthoritativeFixture::RuntimeWithSession,
    )?;

    let request = query_local_read_request(&fixture.bundle, query_body, b"query-request");
    let response = fixture
        .handle
        .execute_local_read(request.clone())
        .map_err(|error| eyre::eyre!("{error:?}"))?;

    assert_eq!(response.response_bytes, br#"{"ok":true}"#);
    assert_eq!(response.content_type.as_deref(), Some("application/json"));
    assert_eq!(
        response.certified_by,
        SoraCertifiedResponsePolicyV1::AuditReceipt
    );
    assert!(response.runtime_receipt.is_some());
    assert!(response.bindings.is_empty());

    let cold = fixture.handle.ivm_runtime_cache_stats();
    assert_cold_ivm_runtime_cache(&cold);

    let warm_response = fixture
        .handle
        .execute_local_read(request)
        .map_err(|error| eyre::eyre!("{error:?}"))?;
    assert_eq!(warm_response.response_bytes, response.response_bytes);
    let warm = fixture.handle.ivm_runtime_cache_stats();
    assert_warm_ivm_runtime_cache(&warm, &cold);
    Ok(())
}

#[test]
fn execute_local_read_passes_query_metadata_in_r11() -> Result<()> {
    let mut bundle = load_deployment_bundle_fixture()?;
    let query_entrypoint = bundle_handler(&bundle, "query").entrypoint;
    let copy_metadata_to_r10 =
        ivm::encoding::wide::encode_ri(ivm::instruction::wide::arithmetic::ADDI, 10, 11, 0);
    let bundle_bytes = soracloud_contract_artifact_with_words(
        &[query_entrypoint.as_str()],
        &[copy_metadata_to_r10, ivm::encoding::wide::encode_halt()],
    );
    bundle.container.bundle_hash = Hash::new(&bundle_bytes);
    let fixture = ivm_execution_fixture(
        bundle,
        &bundle_bytes,
        None,
        IvmAuthoritativeFixture::Runtime,
    )?;

    let response = fixture
        .handle
        .execute_local_read(SoracloudLocalReadRequest {
            observed_height: 0,
            observed_block_hash: None,
            service_name: fixture.bundle.service.service_name.to_string(),
            service_version: fixture.bundle.service.service_version.clone(),
            handler_name: "query".to_owned(),
            handler_class: iroha_core::soracloud_runtime::SoracloudLocalReadKind::Query,
            request_method: "POST".to_owned(),
            request_path: "/app/query/profile".to_owned(),
            handler_path: "/profile".to_owned(),
            request_query: Some("verbose=1".to_owned()),
            request_headers: BTreeMap::from([("accept".to_owned(), "application/json".to_owned())]),
            request_body: br#"{"hello":"world"}"#.to_vec(),
            request_commitment: Hash::new(b"query-request-r11"),
        })
        .map_err(|error| eyre::eyre!("{error:?}"))?;

    assert_eq!(response.content_type.as_deref(), Some("application/json"));
    let decoded: norito::json::Value = norito::json::from_slice(&response.response_bytes)?;
    for (key, expected) in [
        ("request_path", "/app/query/profile"),
        ("handler_path", "/profile"),
        ("request_query", "verbose=1"),
    ] {
        assert_json_str(&decoded, key, expected);
    }
    assert_json_bool(&decoded, "request_body_is_tlv", false);
    Ok(())
}

#[test]
fn execute_ordered_mailbox_runs_update_handler_from_admitted_ivm_bundle() -> Result<()> {
    let mut bundle = load_deployment_bundle_fixture()?;
    let artifact_bytes =
        simple_soracloud_contract_artifact(&["apply_update", "apply_private_update"]);
    bundle.container.bundle_hash = Hash::new(&artifact_bytes);
    let fixture =
        ivm_execution_fixture(bundle, &artifact_bytes, None, IvmAuthoritativeFixture::None)?;
    let request = sample_ordered_request(&fixture.bundle, "update", b"hello-update".to_vec());

    let result = fixture
        .handle
        .execute_ordered_mailbox(request.clone())
        .map_err(|error| eyre::eyre!("{error:?}"))?;

    assert!(result.state_mutations.is_empty());
    assert!(result.outbound_mailbox_messages.is_empty());
    let runtime_state = result.runtime_state.expect("runtime state");
    assert_eq!(
        runtime_state.health_status,
        SoraServiceHealthStatusV1::Healthy
    );
    assert_eq!(runtime_state.pending_mailbox_message_count, 0);
    assert_eq!(
        result.runtime_receipt.handler_class,
        SoraServiceHandlerClassV1::Update
    );
    assert_eq!(
        result.runtime_receipt.request_commitment,
        request.mailbox_message.payload_commitment
    );
    assert_eq!(
        result.runtime_receipt.mailbox_message_id,
        Some(request.mailbox_message.message_id)
    );
    assert_ne!(
        result.runtime_receipt.result_commitment,
        Hash::prehashed([0; Hash::LENGTH])
    );

    let cold = fixture.handle.ivm_runtime_cache_stats();
    assert_cold_ivm_runtime_cache(&cold);

    let warm = fixture
        .handle
        .execute_ordered_mailbox(request)
        .map_err(|error| eyre::eyre!("{error:?}"))?;
    assert_eq!(
        warm.runtime_state
            .expect("warm runtime state")
            .health_status,
        SoraServiceHealthStatusV1::Healthy
    );
    let warm_stats = fixture.handle.ivm_runtime_cache_stats();
    assert_warm_ivm_runtime_cache(&warm_stats, &cold);
    Ok(())
}

#[test]
fn failed_ordered_mailbox_execution_returns_the_warmed_runtime() -> Result<()> {
    let mut bundle = load_deployment_bundle_fixture()?;
    let artifact_bytes = simple_soracloud_contract_artifact(&["apply_update"]);
    bundle.container.bundle_hash = Hash::new(&artifact_bytes);
    let fixture =
        ivm_execution_fixture(bundle, &artifact_bytes, None, IvmAuthoritativeFixture::None)?;
    let oversized_payload = vec![0xA5; Memory::INPUT_SIZE as usize];
    let request = sample_ordered_request(&fixture.bundle, "update", oversized_payload);

    for expected_reuses in [0, 1] {
        let result = fixture
            .handle
            .execute_ordered_mailbox(request.clone())
            .map_err(|error| eyre::eyre!("{error:?}"))?;
        assert_eq!(
            result
                .runtime_state
                .expect("failure runtime state")
                .health_status,
            SoraServiceHealthStatusV1::Degraded
        );
        let stats = fixture.handle.ivm_runtime_cache_stats();
        assert_eq!(stats.runtime_allocations, 1);
        assert_eq!(stats.prepared_loads, 1);
        assert_eq!(stats.runtime_reuses, expected_reuses);
        assert_eq!(stats.idle_runtimes, 1);
    }
    let stats = fixture.handle.ivm_runtime_cache_stats();
    assert_eq!(stats.artifact_reads, 1);
    assert_eq!(stats.artifact_hashes, 1);
    assert_eq!(stats.contract_preparations, 1);
    assert_eq!(stats.dirty_resets, 2);
    assert_eq!(stats.runtime_returns, 2);
    Ok(())
}

#[test]
fn execute_ordered_mailbox_runs_private_update_handler_from_admitted_ivm_bundle() -> Result<()> {
    let mut bundle = load_deployment_bundle_fixture()?;
    let artifact_bytes =
        simple_soracloud_contract_artifact(&["apply_update", "apply_private_update"]);
    bundle.container.bundle_hash = Hash::new(&artifact_bytes);
    let fixture =
        ivm_execution_fixture(bundle, &artifact_bytes, None, IvmAuthoritativeFixture::None)?;
    let request =
        sample_ordered_request(&fixture.bundle, "private_update", b"secret-input".to_vec());

    let result = fixture
        .handle
        .execute_ordered_mailbox(request)
        .map_err(|error| eyre::eyre!("{error:?}"))?;

    assert!(result.state_mutations.is_empty());
    assert!(result.outbound_mailbox_messages.is_empty());
    assert_eq!(
        result.runtime_receipt.handler_class,
        SoraServiceHandlerClassV1::PrivateUpdate
    );
    assert_eq!(
        result.runtime_state.expect("runtime state").health_status,
        SoraServiceHealthStatusV1::Healthy
    );
    Ok(())
}

#[test]
fn ivm_host_private_runtime_reads_secret_and_credential_material() -> Result<()> {
    let mut bundle = load_deployment_bundle_fixture()?;
    bundle.container.capabilities.network = SoraNetworkPolicyV1::Allowlist(Vec::new());
    let temp_dir = tempfile::tempdir()?;
    let service_root = temp_dir
        .path()
        .join("secrets")
        .join(bundle.service.service_name.to_string())
        .join(bundle.service.service_version.clone())
        .join("db");
    fs::create_dir_all(&service_root)?;
    fs::write(service_root.join("password"), b"super-secret")?;
    let credential_root = temp_dir
        .path()
        .join("credentials")
        .join(bundle.service.service_name.to_string())
        .join(bundle.service.service_version.clone())
        .join("vault");
    fs::create_dir_all(&credential_root)?;
    fs::write(credential_root.join("token"), br#"{"token":"abc"}"#)?;
    fs::write(
        credential_root.join("oversized"),
        vec![0xA5; SORACLOUD_HOST_VARIABLE_RESPONSE_MAX_BYTES + 1],
    )?;

    let private_host = sample_ivm_host(&bundle, &temp_dir, "private_update", b"private".to_vec());
    private_host.require_private_runtime(SYSCALL_SORACLOUD_READ_SECRET)?;
    private_host.require_private_runtime(SYSCALL_SORACLOUD_READ_CREDENTIAL)?;
    assert_eq!(
        private_host.read_material("secrets", "db/password")?,
        Some(b"super-secret".to_vec())
    );
    assert_eq!(
        private_host.read_material("credentials", "vault/token")?,
        Some(br#"{"token":"abc"}"#.to_vec())
    );
    assert_eq!(
        private_host
            .read_material("credentials", "vault/oversized")
            .expect_err("oversized credential response must fail closed"),
        VMError::PermissionDenied
    );

    let public_host = sample_ivm_host(&bundle, &temp_dir, "update", b"public".to_vec());
    let secret_error = public_host
        .require_private_runtime(SYSCALL_SORACLOUD_READ_SECRET)
        .expect_err("public handlers cannot read secrets");
    assert_eq!(secret_error.metered_gas(), Some(ivm::gas::G_SORACLOUD));
    assert!(matches!(
        secret_error.as_unmetered(),
        VMError::NotImplemented {
            syscall: SYSCALL_SORACLOUD_READ_SECRET
        }
    ));
    let credential_error = public_host
        .require_private_runtime(SYSCALL_SORACLOUD_READ_CREDENTIAL)
        .expect_err("public handlers cannot read credentials");
    assert_eq!(credential_error.metered_gas(), Some(ivm::gas::G_SORACLOUD));
    assert!(matches!(
        credential_error.as_unmetered(),
        VMError::NotImplemented {
            syscall: SYSCALL_SORACLOUD_READ_CREDENTIAL
        }
    ));
    Ok(())
}

#[test]
fn ivm_host_private_runtime_prefers_authoritative_service_secret_entry() -> Result<()> {
    let mut bundle = load_deployment_bundle_fixture()?;
    bundle.container.capabilities.network = SoraNetworkPolicyV1::Allowlist(Vec::new());
    let temp_dir = tempfile::tempdir()?;
    let service_root = temp_dir
        .path()
        .join("secrets")
        .join(bundle.service.service_name.to_string())
        .join(bundle.service.service_version.clone())
        .join("db");
    fs::create_dir_all(&service_root)?;
    fs::write(service_root.join("password"), b"filesystem-secret")?;

    let mut private_request =
        sample_ordered_request(&bundle, "private_update", b"private".to_vec());
    private_request.deployment.service_secrets.insert(
        "db/password".to_string(),
        test_service_secret_entry(b"authoritative-secret", [1, 2, 3, 4], 17),
    );
    let private_host = test_ivm_host(private_request, &temp_dir);
    private_host.require_private_runtime(SYSCALL_SORACLOUD_READ_SECRET)?;
    assert_eq!(
        private_host.read_material("secrets", "db/password")?,
        Some(b"authoritative-secret".to_vec())
    );
    Ok(())
}

#[test]
fn ivm_host_public_runtime_reads_authoritative_service_config_entry() -> Result<()> {
    let mut bundle = load_deployment_bundle_fixture()?;
    bundle.container.capabilities.network = SoraNetworkPolicyV1::Allowlist(Vec::new());
    let temp_dir = tempfile::tempdir()?;

    let value_json = Json::from(norito::json!({
        "featureFlag": true,
        "theme": "dawn"
    }));
    let expected_payload = value_json.get().as_bytes().to_vec();
    let mut public_request = sample_ordered_request(&bundle, "update", b"public".to_vec());
    public_request.deployment.service_configs.insert(
        "ui/settings".to_string(),
        test_service_config_entry("ui/settings", value_json, 22),
    );
    let public_host = test_ivm_host(public_request, &temp_dir);

    let response = public_host.read_service_config("ui/settings")?;
    assert!(response.found);
    assert_eq!(response.payload_bytes, expected_payload);
    Ok(())
}

#[test]
fn local_read_public_inputs_encode_trigger_event_json_for_ivm_helpers() {
    let body_tlv = make_pointer_tlv(PointerType::Blob, br#"{"hello":"world"}"#);
    let metadata_value = norito::json::Value::Object(norito::json::Map::from([
        (
            "request_path".to_owned(),
            norito::json::Value::from("/api/auth/me"),
        ),
        (
            "request_method".to_owned(),
            norito::json::Value::from("GET"),
        ),
    ]));
    let metadata_json = Json::from_norito_value_ref(&metadata_value).expect("metadata JSON value");
    let metadata_bytes = norito::to_bytes(&metadata_json).expect("metadata norito bytes");
    let metadata_tlv = make_pointer_tlv(PointerType::Json, &metadata_bytes);

    let inputs = local_read_public_inputs(&body_tlv, &metadata_tlv, 42).expect("public inputs");
    let trigger_event_tlv = inputs
        .get(&public_input_name("trigger_event_json").expect("input name"))
        .expect("trigger event public input");
    let trigger_event_tlv =
        ivm::pointer_abi::validate_tlv_bytes(trigger_event_tlv).expect("valid JSON TLV");
    assert_eq!(trigger_event_tlv.type_id, PointerType::Json);

    let trigger_json: Json =
        norito::decode_from_bytes(trigger_event_tlv.payload).expect("JSON wrapper");
    let trigger_value: norito::json::Value = trigger_json
        .try_into_any_norito()
        .expect("trigger event JSON value");
    assert_json_str(
        &trigger_value,
        "_request_body",
        "7b2268656c6c6f223a22776f726c64227d",
    );
    assert_eq!(
        trigger_value
            .get("_request_meta")
            .and_then(|metadata| metadata.get("request_path"))
            .and_then(norito::json::Value::as_str),
        Some("/api/auth/me")
    );
    assert_json_u64(&trigger_value, "observed_height", 42);
}

#[test]
fn ivm_host_public_runtime_reads_authoritative_service_secret_envelope() -> Result<()> {
    let mut bundle = load_deployment_bundle_fixture()?;
    bundle.container.capabilities.network = SoraNetworkPolicyV1::Allowlist(Vec::new());
    let temp_dir = tempfile::tempdir()?;

    let envelope = test_secret_envelope(b"enveloped-secret", [1, 2, 3, 4]);
    let mut public_request = sample_ordered_request(&bundle, "update", b"public".to_vec());
    public_request.deployment.service_secrets.insert(
        "db/password".to_string(),
        SoraServiceSecretEntryV1 {
            schema_version: iroha_data_model::soracloud::SORA_SERVICE_SECRET_ENTRY_VERSION_V1,
            secret_name: "db/password".to_string(),
            envelope: envelope.clone(),
            last_update_sequence: 23,
        },
    );
    let public_host = test_ivm_host(public_request, &temp_dir);

    let response = public_host.read_service_secret_envelope("db/password");
    assert_eq!(response.envelope, Some(envelope));
    Ok(())
}

#[test]
fn ivm_host_query_runtime_tracks_committed_state_read_bindings() -> Result<()> {
    let bundle = load_deployment_bundle_fixture()?;
    let temp_dir = tempfile::tempdir()?;
    let query_request = sample_ordered_request(&bundle, "query", b"public-query".to_vec());
    let entry = sample_session_state_entry(&bundle);
    let mut committed_entries = BTreeMap::new();
    committed_entries.insert(
        (
            "session_store".to_owned(),
            "/state/session/alice".to_owned(),
        ),
        entry.clone(),
    );
    let mut host = SoracloudIvmHost::new(
        query_request,
        temp_dir.path().to_path_buf(),
        test_runtime_manager_config(temp_dir.path().to_path_buf()).egress,
        committed_entries,
    );
    let request_envelope = SoracloudHostRequestEnvelopeV1 {
        schema_version: iroha_data_model::soracloud::SORACLOUD_HOST_REQUEST_VERSION_V1,
        operation: SoracloudHostOperationV1::ReadCommittedState,
        payload: SoracloudHostRequestPayloadV1::ReadCommittedState(
            iroha_data_model::soracloud::SoracloudReadCommittedStateRequestV1 {
                binding_name: "session_store".parse().expect("valid binding"),
                state_key: "/state/session/alice".to_owned(),
            },
        ),
    };
    let request_payload = norito::to_bytes(&request_envelope)?;
    let request_tlv = make_pointer_tlv(PointerType::SoracloudRequest, &request_payload);
    let mut vm = IVM::new(u64::MAX);
    let request_ptr = vm.alloc_input_tlv(&request_tlv)?;
    vm.set_register(10, request_ptr);

    let quoted = host.prepare_syscall(SYSCALL_SORACLOUD_READ_COMMITTED_STATE, &vm)?;
    assert!(
        host.local_read_bindings().is_empty(),
        "syscall preparation must not record a committed-state observation"
    );
    assert_eq!(host.metering_query_count(), 0);
    assert_eq!(host.metering_allocation_count(), 0);
    let actual = host.syscall(SYSCALL_SORACLOUD_READ_COMMITTED_STATE, &mut vm)?;
    assert!(quoted >= actual);

    let bindings = host.local_read_bindings();
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0], state_entry_binding(&entry));
    assert_eq!(host.metering_query_count(), 1);
    assert_eq!(host.metering_allocation_count(), 1);
    Ok(())
}

#[test]
fn ivm_host_out_of_gas_does_not_query_or_allocate_public_input() -> Result<()> {
    let bundle = load_deployment_bundle_fixture()?;
    let temp_dir = tempfile::tempdir()?;
    let input_name: Name = "request_body".parse()?;
    let input_name_payload = norito::to_bytes(&input_name)?;
    let mut host = sample_ivm_host(&bundle, &temp_dir, "query", b"public-query".to_vec())
        .with_public_inputs(BTreeMap::from([(input_name, b"private-input".to_vec())]));

    let error = run_low_gas_soracloud_syscall(
        &mut host,
        ivm_syscalls::SYSCALL_GET_PUBLIC_INPUT,
        PointerType::Name,
        &input_name_payload,
    )?;
    assert_eq!(error, VMError::OutOfGas);
    assert_eq!(host.metering_query_count(), 0);
    assert_eq!(host.metering_allocation_count(), 0);
    assert!(host.local_read_bindings().is_empty());
    assert!(!host.has_local_read_side_effects());
    Ok(())
}

#[test]
fn ivm_host_out_of_gas_does_not_query_state_material_or_egress() -> Result<()> {
    let bundle = load_deployment_bundle_fixture()?;
    let temp_dir = tempfile::tempdir()?;
    let mut host = sample_ivm_host(&bundle, &temp_dir, "private_update", b"private".to_vec());
    let requests = [
        (
            SYSCALL_SORACLOUD_READ_COMMITTED_STATE,
            SoracloudHostRequestPayloadV1::ReadCommittedState(
                iroha_data_model::soracloud::SoracloudReadCommittedStateRequestV1 {
                    binding_name: "session_store".parse()?,
                    state_key: "/state/session/alice".to_owned(),
                },
            ),
        ),
        (
            SYSCALL_SORACLOUD_READ_CONFIG,
            SoracloudHostRequestPayloadV1::ReadConfig(
                iroha_data_model::soracloud::SoracloudReadConfigRequestV1 {
                    config_name: "ui/settings".to_owned(),
                },
            ),
        ),
        (
            SYSCALL_SORACLOUD_READ_SECRET_ENVELOPE,
            SoracloudHostRequestPayloadV1::ReadSecretEnvelope(
                iroha_data_model::soracloud::SoracloudReadSecretEnvelopeRequestV1 {
                    secret_name: "db/password".to_owned(),
                },
            ),
        ),
        (
            SYSCALL_SORACLOUD_READ_SECRET,
            SoracloudHostRequestPayloadV1::ReadSecret(
                iroha_data_model::soracloud::SoracloudReadSecretRequestV1 {
                    secret_name: "db/password".to_owned(),
                },
            ),
        ),
        (
            SYSCALL_SORACLOUD_READ_CREDENTIAL,
            SoracloudHostRequestPayloadV1::ReadCredential(
                iroha_data_model::soracloud::SoracloudReadCredentialRequestV1 {
                    credential_name: "vault/token".to_owned(),
                },
            ),
        ),
        (
            SYSCALL_SORACLOUD_EGRESS_FETCH,
            SoracloudHostRequestPayloadV1::EgressFetch(SoracloudEgressFetchRequestV1 {
                url: "https://example.com/model.bin".to_owned(),
                max_bytes: 64,
                expected_hash: Some(Hash::new(b"expected-egress-body")),
            }),
        ),
        (
            SYSCALL_SORACLOUD_APPEND_JOURNAL,
            SoracloudHostRequestPayloadV1::AppendJournal(
                iroha_data_model::soracloud::SoracloudAppendJournalRequestV1 {
                    artifact_path: "/journals/test.bin".to_owned(),
                    payload_bytes: b"must-not-stage".to_vec(),
                },
            ),
        ),
    ];

    for (syscall, payload) in requests {
        let envelope = SoracloudHostRequestEnvelopeV1 {
            schema_version: iroha_data_model::soracloud::SORACLOUD_HOST_REQUEST_VERSION_V1,
            operation: payload.operation(),
            payload,
        };
        let request_payload = norito::to_bytes(&envelope)?;
        let error = run_low_gas_soracloud_syscall(
            &mut host,
            syscall,
            PointerType::SoracloudRequest,
            &request_payload,
        )?;
        assert_eq!(error, VMError::OutOfGas, "syscall {syscall:#x}");
        assert_eq!(host.metering_query_count(), 0, "syscall {syscall:#x}");
        assert_eq!(host.metering_allocation_count(), 0, "syscall {syscall:#x}");
        assert!(host.local_read_bindings().is_empty());
        assert!(!host.has_local_read_side_effects());
        assert_eq!(host.egress_requests, 0);
        assert_eq!(host.egress_bytes, 0);
    }
    Ok(())
}

#[test]
fn inrou_tap_firewall_plan_supports_open_and_isolated() -> Result<()> {
    assert_eq!(
        inrou_tap_firewall_plan(&SoraNetworkPolicyV1::Open)?,
        InrouTapFirewallPlan::Open
    );
    assert_eq!(
        inrou_tap_firewall_plan(&SoraNetworkPolicyV1::Isolated)?,
        InrouTapFirewallPlan::Isolated
    );
    Ok(())
}

#[test]
fn inrou_tap_firewall_plan_resolves_allowlist_ipv4_endpoints() -> Result<()> {
    let plan = inrou_tap_firewall_plan(&SoraNetworkPolicyV1::Allowlist(vec![
        SoraNetworkAllowlistEntryV1::new("127.0.0.1", [80, 443]),
    ]))?;
    assert_eq!(
        plan,
        InrouTapFirewallPlan::Allowlist(vec![
            InrouTapResolvedAllowlistEndpoint {
                host: "127.0.0.1".to_owned(),
                address: "127.0.0.1".parse().expect("valid IPv4"),
                port: 80,
            },
            InrouTapResolvedAllowlistEndpoint {
                host: "127.0.0.1".to_owned(),
                address: "127.0.0.1".parse().expect("valid IPv4"),
                port: 443,
            },
        ])
    );
    Ok(())
}

#[test]
fn resolve_inrou_allowlist_endpoints_deduplicates_ipv4_entries() -> Result<()> {
    let endpoints = resolve_inrou_allowlist_endpoints(&[
        SoraNetworkAllowlistEntryV1::new(" 127.0.0.1 ", [443, 443]),
        SoraNetworkAllowlistEntryV1::new("127.0.0.1", [443]),
    ])?;

    assert_eq!(
        endpoints,
        vec![InrouTapResolvedAllowlistEndpoint {
            host: "127.0.0.1".to_owned(),
            address: "127.0.0.1".parse().expect("valid IPv4"),
            port: 443,
        }]
    );
    Ok(())
}

#[test]
fn resolve_inrou_allowlist_endpoints_rejects_ipv6_only_literals() {
    let error =
        resolve_inrou_allowlist_endpoints(&[SoraNetworkAllowlistEntryV1::new("::1", [443])])
            .expect_err("IPv6-only allowlist entries should fail closed");
    let message = error.to_string();
    assert!(message.contains("no IPv4 endpoints"));
    assert!(message.contains("::1"));
}

#[test]
fn resolve_inrou_allowlist_endpoints_rejects_empty_port_lists() {
    let error = resolve_inrou_allowlist_endpoints(&[SoraNetworkAllowlistEntryV1::new(
        "127.0.0.1",
        Vec::<u16>::new(),
    )])
    .expect_err("allowlist entries without ports should fail closed");
    let message = error.to_string();
    assert!(message.contains("no IPv4 endpoints"));
    assert!(message.contains("127.0.0.1"));
    assert!(message.contains("[]"));
}

#[test]
fn inrou_tap_firewall_plan_rejects_allowlist_without_ipv4_endpoints() {
    let error = inrou_tap_firewall_plan(&SoraNetworkPolicyV1::Allowlist(vec![
        SoraNetworkAllowlistEntryV1::new("::1", [443]),
    ]))
    .expect_err("allowlist should fail closed when no IPv4 endpoint is enforceable");
    let message = error.to_string();
    assert!(message.contains("no IPv4 endpoints"));
    assert!(message.contains("::1"));
}

#[test]
fn planned_inrou_tap_firewall_rules_place_allowlist_accepts_above_default_drop() {
    let rules = planned_inrou_tap_firewall_rules(
        "irtest0",
        "172.31.10.2/32",
        &InrouTapFirewallPlan::Allowlist(vec![
            InrouTapResolvedAllowlistEndpoint {
                host: "ton.example".to_owned(),
                address: "127.0.0.1".parse().expect("valid IPv4"),
                port: 443,
            },
            InrouTapResolvedAllowlistEndpoint {
                host: "ton.example".to_owned(),
                address: "127.0.0.2".parse().expect("valid IPv4"),
                port: 8443,
            },
        ]),
    );
    assert_eq!(rules.len(), 8);
    assert_eq!(
        rules.iter().map(|rule| rule.context).collect::<Vec<_>>(),
        [
            "install Inrou shared-storage ingress rule",
            "install Inrou egress masquerade rule",
            "install Inrou established host-input rule",
            "install Inrou host-input default-drop rule",
            "install Inrou return-traffic rule",
            "install Inrou allowlist default-drop rule",
            "install Inrou allowlist forward rule",
            "install Inrou allowlist forward rule",
        ]
    );
    assert_eq!(
        [
            rules[6].args[8].as_str(),
            rules[6].args[10].as_str(),
            rules[7].args[8].as_str(),
            rules[7].args[10].as_str(),
        ],
        ["127.0.0.1", "443", "127.0.0.2", "8443"]
    );
}

#[test]
fn planned_inrou_tap_firewall_rules_allowlist_empty_keeps_default_drop() {
    let rules = planned_inrou_tap_firewall_rules(
        "irtest0",
        "172.31.10.2/32",
        &InrouTapFirewallPlan::Allowlist(Vec::new()),
    );

    assert_eq!(rules.len(), 6);
    assert_eq!(
        rules[5].context,
        "install Inrou allowlist default-drop rule"
    );
    assert_eq!(rules[5].args[0], "-I");
    assert_eq!(rules[5].args[1], "FORWARD");
    assert_eq!(rules[5].args[4], "irtest0");
    assert_eq!(rules[5].args[5], "-j");
    assert_eq!(rules[5].args[6], "DROP");
}

#[test]
fn planned_inrou_tap_firewall_rules_keep_isolated_policy_private() {
    let rules = planned_inrou_tap_firewall_rules(
        "irtest0",
        "172.31.10.2/32",
        &InrouTapFirewallPlan::Isolated,
    );
    assert_eq!(rules.len(), 4);
    assert_eq!(
        rules.iter().map(|rule| rule.context).collect::<Vec<_>>(),
        [
            "install Inrou shared-storage ingress rule",
            "install Inrou established host-input rule",
            "install Inrou host-input default-drop rule",
            "install Inrou isolated forward-drop rule",
        ]
    );
    assert_eq!(rules[0].args[1], "INPUT");
    assert_eq!(rules[0].args[8], "2049");
    assert_eq!(rules[1].args[1], "INPUT");
    assert_eq!(rules[2].args[1], "INPUT");
    assert_eq!(rules[3].args[1], "FORWARD");
    assert_eq!(rules[3].args[6], "DROP");
}

#[test]
fn planned_inrou_tap_firewall_rules_open_policy_keeps_return_path_before_forward_out() {
    let rules =
        planned_inrou_tap_firewall_rules("irtest0", "172.31.10.2/32", &InrouTapFirewallPlan::Open);

    assert_eq!(rules.len(), 6);
    assert_eq!(
        rules.iter().map(|rule| rule.context).collect::<Vec<_>>(),
        [
            "install Inrou shared-storage ingress rule",
            "install Inrou egress masquerade rule",
            "install Inrou established host-input rule",
            "install Inrou host-input default-drop rule",
            "install Inrou return-traffic rule",
            "install Inrou forward-out rule",
        ]
    );
    assert_eq!(rules[4].args[1], "FORWARD");
    assert_eq!(rules[4].args[3], "-o");
    assert_eq!(rules[4].args[4], "irtest0");
    assert_eq!(rules[5].args[1], "FORWARD");
    assert_eq!(rules[5].args[3], "-i");
    assert_eq!(rules[5].args[4], "irtest0");
    assert_eq!(rules[5].args[6], "ACCEPT");
}

#[test]
fn inrou_tap_delete_rule_args_strip_insert_position_and_flip_mode() {
    let delete_args = inrou_tap_delete_rule_args(&[
        "-t".to_owned(),
        "nat".to_owned(),
        "-I".to_owned(),
        "POSTROUTING".to_owned(),
        "1".to_owned(),
        "-s".to_owned(),
        "172.31.10.2/32".to_owned(),
        "-j".to_owned(),
        "MASQUERADE".to_owned(),
    ]);
    assert_eq!(
        delete_args,
        vec![
            "-t".to_owned(),
            "nat".to_owned(),
            "-D".to_owned(),
            "POSTROUTING".to_owned(),
            "-s".to_owned(),
            "172.31.10.2/32".to_owned(),
            "-j".to_owned(),
            "MASQUERADE".to_owned(),
        ]
    );
}

#[test]
fn build_portable_vm_network_plan_projects_host_forwarding_and_restricts_allowlists() -> Result<()>
{
    let open = build_portable_vm_network_plan(8080, &InrouTapFirewallPlan::Open)?;
    assert!(open.netdev.contains("hostfwd=tcp:127.0.0.1:"));
    assert!(!open.netdev.contains("restrict=on"));
    assert!(open.listen_base_url.starts_with("http://127.0.0.1:"));

    let isolated = build_portable_vm_network_plan(8080, &InrouTapFirewallPlan::Isolated)?;
    assert!(isolated.netdev.contains("restrict=on"));
    assert!(isolated.allowlist_hosts.is_empty());

    let allowlist = build_portable_vm_network_plan(
        8080,
        &InrouTapFirewallPlan::Allowlist(vec![InrouTapResolvedAllowlistEndpoint {
            host: "ton.example".to_owned(),
            address: "127.0.0.1".parse().expect("IPv4"),
            port: 443,
        }]),
    )?;
    assert!(allowlist.netdev.contains("restrict=on"));
    assert!(
        allowlist
            .netdev
            .contains("guestfwd=tcp:127.0.0.1:443-tcp:127.0.0.1:443")
    );
    assert_eq!(
        allowlist.allowlist_hosts,
        vec![("ton.example".to_owned(), "127.0.0.1".parse().expect("IPv4"))]
    );
    Ok(())
}

#[test]
fn build_portable_vm_allowlist_hosts_overlay_skips_ip_literals() {
    let overlay = build_portable_vm_allowlist_hosts_overlay(&[
        ("ton.example".to_owned(), "127.0.0.1".parse().expect("IPv4")),
        ("127.0.0.1".to_owned(), "127.0.0.1".parse().expect("IPv4")),
    ])
    .expect("overlay should be generated");
    assert!(overlay.contains("127.0.0.1 ton.example"));
    assert!(!overlay.contains("127.0.0.1 127.0.0.1"));
}

#[test]
#[serial]
fn portable_vm_accel_accepts_explicit_override() -> Result<()> {
    let result = portable_vm_accel_from(Some("tcg"));
    assert_eq!(result?, "tcg");
    Ok(())
}

#[test]
#[serial]
fn portable_vm_accel_rejects_unknown_override() {
    let result = portable_vm_accel_from(Some("nope"));
    assert!(result.is_err());
}

#[test]
fn build_inrou_portable_network_config_matches_predictable_interface_names() {
    let network_config = build_inrou_portable_network_config();
    assert!(network_config.contains("match:\n      name: \"e*\""));
    assert!(network_config.contains("dhcp4: true"));
    assert!(!network_config.contains("  eth0:\n"));
}

#[test]
fn inrou_bundle_member_paths_require_canonical_portable_components() {
    assert_eq!(
        canonical_inrou_bundle_member_components("/app/bin/service")
            .expect("canonical bundle member"),
        ["app", "bin", "service"]
    );
    for invalid in [
        "app/bin/service",
        "/",
        "//app/bin/service",
        "/app/bin/service/",
        "/app/../service",
        "/app/./service",
        "/app/servicé",
        "/app/CON",
        "/app/service:stream",
        "/app/service name",
        "/app/service!",
        "/app/service.",
    ] {
        let _ = canonical_inrou_bundle_member_components(invalid)
            .expect_err("nonportable bundle member must fail");
    }
    let _ = canonical_inrou_bundle_member_components(&format!("/{}", "a".repeat(256)))
        .expect_err("bundle member beyond the canonical USTAR path bound must fail");
}

#[cfg(unix)]
#[test]
fn inrou_bundle_member_resolution_rejects_symbolic_link_escape() -> Result<()> {
    let temp_dir = tempfile::tempdir()?;
    let bundle_root = temp_dir.path().join("bundle");
    let outside = temp_dir.path().join("outside");
    fs::create_dir_all(&bundle_root)?;
    fs::create_dir_all(&outside)?;
    fs::write(outside.join("service"), b"outside")?;
    std::os::unix::fs::symlink(&outside, bundle_root.join("app"))?;

    let _ = resolve_inrou_bundle_member_path(&bundle_root, "/app/service")
        .expect_err("symbolic-link escape must fail");
    Ok(())
}

#[test]
fn build_inrou_user_data_projects_portable_block_mounts_and_allowlist_overlay() -> Result<()> {
    let bundle = sample_inrou_test_bundle()?;
    let (_temp_dir, replica_plan, cache_key) = materialize_inrou_replica_plan_for_tests(&bundle)?;
    let shared_mounts = vec![InrouSharedFilesystemMount {
        mount_path: "/var/lib/ton-indexer".to_owned(),
        kind: InrouSharedFilesystemMountKind::BlockDevice {
            device_serial: "sora-index_state".to_owned(),
            filesystem_type: "ext4".to_owned(),
            mount_options: "rw,nofail".to_owned(),
        },
    }];

    let user_data = build_inrou_user_data(
        &replica_plan,
        &cache_key,
        bundle
            .service
            .route
            .as_ref()
            .expect("route")
            .service_port
            .get(),
        &shared_mounts,
        Some("package_update: true\npackages:\n  - python3-minimal\n"),
        Some("127.0.0.1 api.sora.internal\n10.0.0.5 rpc.sora.internal\n"),
        Some(PortableVmBundleBinding {
            expected_hash: bundle.container.bundle_hash,
            exact_bytes: 21,
            maximum_bytes: 512 * 1024 * 1024,
        }),
    )?;

    for expected in [
        "/dev/disk/by-id/virtio-sora_bundle",
        "/var/lib/soracloud/materialization/bundle",
        "hashlib.blake2b(digest_size=32)",
        "bundle_exact_bytes='21'",
        "bundle_max_bytes='536870912'",
        "while remaining:",
        "source_handle.read(min(65536, remaining))",
        "if total != exact_bytes:",
        ".bundle-stage.XXXXXX",
        ".bundle-backup.XXXXXX",
        "multiple interrupted PortableVm bundle backups",
        "mv -- \"$bundle_backup\" \"$bundle_root\"",
        "mv -- \"$bundle_stage\" \"$bundle_root\"",
        "chown -R inrou:inrou /var/lib/soracloud/service /var/lib/soracloud/materialization",
        "/etc/soracloud/allowlist-hosts",
        "if [ -f /etc/soracloud/allowlist-hosts ]; then",
        "grep -qxF \"$line\" /tmp/soracloud-hosts || echo \"$line\" >> /tmp/soracloud-hosts",
        "/dev/disk/by-id/virtio-sora-index_state",
        "Inrou PortableVm volume mount path is unhealthy; unmounting $mount_path",
        "mkfs.ext4 -F \"$device_path\"",
        "mount -t 'ext4' -o 'rw,nofail' \"$device_path\"",
        "chown inrou:inrou '/var/lib/ton-indexer'",
        "StandardOutput=journal+console",
    ] {
        assert!(user_data.contains(expected));
    }
    for forbidden in [
        ".bundle_hash",
        "urllib",
        "datasource_url",
        "http://",
        "https://",
        "rm -rf \"$bundle_root\"",
        "mount.nfs",
        "virtiofs",
    ] {
        assert!(!user_data.contains(forbidden));
    }
    Ok(())
}

#[test]
fn build_inrou_user_data_rejects_invalid_portable_bundle_lengths() -> Result<()> {
    let bundle = sample_inrou_test_bundle()?;
    let (_temp_dir, replica_plan, cache_key) = materialize_inrou_replica_plan_for_tests(&bundle)?;

    let _ = build_inrou_user_data(
        &replica_plan,
        &cache_key,
        8080,
        &[],
        None,
        None,
        Some(PortableVmBundleBinding {
            expected_hash: bundle.container.bundle_hash,
            exact_bytes: 0,
            maximum_bytes: 1024,
        }),
    )
    .expect_err("empty portable bundle binding must fail");
    let _ = build_inrou_user_data(
        &replica_plan,
        &cache_key,
        8080,
        &[],
        None,
        None,
        Some(PortableVmBundleBinding {
            expected_hash: bundle.container.bundle_hash,
            exact_bytes: 1025,
            maximum_bytes: 1024,
        }),
    )
    .expect_err("portable bundle binding beyond its byte limit must fail");
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn build_inrou_user_data_projects_mounts_overlay_and_replica_env() -> Result<()> {
    let bundle = sample_inrou_test_bundle()?;
    let (_temp_dir, replica_plan, cache_key) = materialize_inrou_replica_plan_for_tests(&bundle)?;
    let shared_mounts = vec![InrouSharedFilesystemMount {
        mount_path: "/var/lib/ton-indexer".to_owned(),
        kind: InrouSharedFilesystemMountKind::Nfs {
            guest_mount_source:
                "172.31.10.1:/srv/soracloud/web_portal/revisions/2026.02.0/volumes/shared/index_state"
                    .to_owned(),
            mount_options: "rw,hard,nofail,proto=tcp,port=2049,vers=4".to_owned(),
        },
    }];

    let user_data = build_inrou_user_data(
        &replica_plan,
        &cache_key,
        bundle
            .service
            .route
            .as_ref()
            .expect("route")
            .service_port
            .get(),
        &shared_mounts,
        Some("package_update: true\npackages:\n  - python3-minimal\n"),
        None,
        None,
    )?;

    for expected in [
        "ssh-ed25519 AAAATESTKEY soracloud-tests",
        "export SORACLOUD_REPLICA_SLOT='1'",
        "export PORT='8080'",
        "/usr/local/bin/inrou-launch.sh",
        "/usr/local/bin/inrou-prepare.sh",
        "PermissionsStartOnly=true",
        "StandardError=journal+console",
        "ExecStartPre=/usr/local/bin/inrou-prepare.sh",
        "systemctl enable --now inrou-app.service",
        "uid: 1000",
        "mount -t nfs -o 'rw,hard,nofail,proto=tcp,port=2049,vers=4'",
        "172.31.10.1:/srv/soracloud/web_portal/revisions/2026.02.0/volumes/shared/index_state",
        "Inrou shared service storage requires mount.nfs in the guest image",
        "package_update: true",
        "python3-minimal",
    ] {
        assert!(user_data.contains(expected));
    }
    assert!(!user_data.contains("apt-get install -y --no-install-recommends nfs-common"));
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn write_inrou_firecracker_config_serializes_boot_source_drives_and_network() -> Result<()> {
    let bundle = sample_inrou_test_bundle()?;
    let temp_dir = tempfile::tempdir()?;
    let kernel_image_path = temp_dir.path().join("vmlinux");
    let initrd_image_path = temp_dir.path().join("initrd.img");
    let root_disk_path = temp_dir.path().join("rootfs.ext4");
    let seed_image_path = temp_dir.path().join("seed.ext4");
    fs::write(&kernel_image_path, b"kernel")?;
    fs::write(&initrd_image_path, b"initrd")?;
    fs::write(&root_disk_path, b"rootfs")?;
    fs::write(&seed_image_path, b"seed")?;

    let config_path = write_inrou_firecracker_config(
        temp_dir.path(),
        &kernel_image_path,
        Some(&initrd_image_path),
        &root_disk_path,
        &seed_image_path,
        &InrouTapNetworkAttachment {
            ip_binary: PathBuf::from("/sbin/ip"),
            iptables_binary: PathBuf::from("/sbin/iptables"),
            exportfs_binary: None,
            tap_name: "irtest0".to_owned(),
            host_ip: "172.31.10.1".to_owned(),
            guest_ip: "172.31.10.2".to_owned(),
            guest_mac: "06:fc:01:02:03:04".to_owned(),
            firewall_plan: InrouTapFirewallPlan::Open,
            installed_firewall_rules: Vec::new(),
            installed_nfs_exports: Vec::new(),
        },
        bundle.container.resources,
    )?;

    let config: norito::json::Value = norito::json::from_slice(&fs::read(&config_path)?)?;
    let boot_source = config
        .get("boot-source")
        .and_then(norito::json::Value::as_object)
        .expect("boot source object");
    let drives = config
        .get("drives")
        .and_then(norito::json::Value::as_array)
        .expect("drive array");
    let machine_config = config
        .get("machine-config")
        .and_then(norito::json::Value::as_object)
        .expect("machine config object");
    let network_interfaces = config
        .get("network-interfaces")
        .and_then(norito::json::Value::as_array)
        .expect("network interfaces");
    let kernel_image_path_string = kernel_image_path.display().to_string();
    let initrd_image_path_string = initrd_image_path.display().to_string();

    assert_json_map_str(
        boot_source,
        "kernel_image_path",
        kernel_image_path_string.as_str(),
    );
    assert_json_map_str(
        boot_source,
        "initrd_path",
        initrd_image_path_string.as_str(),
    );
    assert_eq!(drives.len(), 2);
    assert_json_map_u64(machine_config, "vcpu_count", 1);
    assert_json_map_u64(machine_config, "mem_size_mib", 512);
    let network_interface = network_interfaces
        .first()
        .and_then(norito::json::Value::as_object)
        .expect("network interfaces");
    assert_json_map_str(network_interface, "host_dev_name", "irtest0");
    assert_json_map_str(network_interface, "guest_mac", "06:fc:01:02:03:04");
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn ensure_inrou_root_disk_copies_once_and_reuses_existing_rootfs() -> Result<()> {
    let (temp_dir, root_volume) = materialized_root_volume_fixture()?;
    let base_rootfs_image_path = temp_dir.path().join("base-rootfs.ext4");
    fs::write(&base_rootfs_image_path, b"base-rootfs-v1")?;

    let first_root_disk = ensure_inrou_root_disk(&base_rootfs_image_path, &root_volume)?;
    assert_eq!(fs::read(&first_root_disk)?, b"base-rootfs-v1");

    fs::write(&base_rootfs_image_path, b"base-rootfs-v2")?;
    let second_root_disk = ensure_inrou_root_disk(&base_rootfs_image_path, &root_volume)?;
    assert_eq!(first_root_disk, second_root_disk);
    assert_eq!(fs::read(&second_root_disk)?, b"base-rootfs-v1");
    Ok(())
}

#[cfg(not(windows))]
#[test]
fn ensure_inrou_portable_root_disk_uses_qcow2_overlay_with_backing_file() -> Result<()> {
    let (temp_dir, root_volume) = materialized_root_volume_fixture()?;
    let base_rootfs_image_path = temp_dir.path().join("base-rootfs.ext4");
    fs::write(&base_rootfs_image_path, b"base-rootfs-v1")?;
    let qemu_img = temp_dir.path().join("qemu-img");
    let args_log = temp_dir.path().join("qemu-img.args");
    fs::write(
        &qemu_img,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > {}\nprev=\"\"\nout=\"\"\nfor arg in \"$@\"; do out=\"$prev\"; prev=\"$arg\"; done\nif [ -n \"$out\" ]; then : > \"$out\"; fi\n",
            args_log.display()
        ),
    )?;
    fs::set_permissions(&qemu_img, fs::Permissions::from_mode(0o755))?;

    let root_disk_path =
        ensure_inrou_portable_root_disk(&qemu_img, &base_rootfs_image_path, &root_volume)?;
    assert_eq!(
        root_disk_path.file_name().and_then(|name| name.to_str()),
        Some("rootfs.qcow2")
    );
    let args = fs::read_to_string(args_log)?;
    assert!(args.contains("create"));
    assert!(args.contains("-f"));
    assert!(args.contains("qcow2"));
    assert!(args.contains("-F"));
    assert!(args.contains("raw"));
    assert!(args.contains(base_rootfs_image_path.display().to_string().as_str()));
    assert!(args.contains(root_disk_path.display().to_string().as_str()));
    Ok(())
}

#[cfg(not(windows))]
#[test]
fn ensure_inrou_portable_root_disk_reuses_existing_overlay_without_qemu_img() -> Result<()> {
    let (temp_dir, root_volume) = materialized_root_volume_fixture()?;
    let root_disk_path = PathBuf::from(&root_volume.local_materialization_dir).join("rootfs.qcow2");
    fs::create_dir_all(root_disk_path.parent().expect("root disk parent"))?;
    fs::write(&root_disk_path, b"existing-overlay")?;

    let qemu_img = temp_dir.path().join("qemu-img");
    fs::write(&qemu_img, "#!/bin/sh\nexit 99\n")?;
    fs::set_permissions(&qemu_img, fs::Permissions::from_mode(0o755))?;
    let missing_base_rootfs = temp_dir.path().join("missing-base-rootfs.ext4");

    let reused = ensure_inrou_portable_root_disk(&qemu_img, &missing_base_rootfs, &root_volume)?;

    assert_eq!(reused, root_disk_path);
    assert_eq!(fs::read(&reused)?, b"existing-overlay");
    Ok(())
}

#[cfg(not(windows))]
#[test]
fn ensure_inrou_portable_root_disk_rejects_base_larger_than_budget() -> Result<()> {
    let (temp_dir, mut root_volume) = materialized_root_volume_fixture()?;
    let base_rootfs_image_path = temp_dir.path().join("base-rootfs.ext4");
    fs::write(&base_rootfs_image_path, b"larger-than-budget")?;
    root_volume.max_total_bytes = 4;
    let qemu_img = temp_dir.path().join("missing-qemu-img");

    let error = ensure_inrou_portable_root_disk(&qemu_img, &base_rootfs_image_path, &root_volume)
        .expect_err("oversized base rootfs should fail before qemu-img runs");

    let message = error.to_string();
    assert!(message.contains("exceeds root lease budget"));
    assert!(message.contains(root_volume.volume_name.as_str()));
    let root_disk_path = PathBuf::from(&root_volume.local_materialization_dir).join("rootfs.qcow2");
    assert!(
        !root_disk_path.exists(),
        "oversized base rootfs must not leave a qcow2 overlay behind"
    );
    Ok(())
}

#[cfg(not(windows))]
#[test]
fn ensure_inrou_portable_lease_disks_create_reusable_raw_images() -> Result<()> {
    let bundle = sample_inrou_test_bundle()?;
    let (temp_dir, replica_plan, _cache_key) = materialize_inrou_replica_plan_for_tests(&bundle)?;
    let qemu_img = temp_dir.path().join("qemu-img");
    let args_log = temp_dir.path().join("qemu-img.args");
    fs::write(
        &qemu_img,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" >> {}\nprev=\"\"\nout=\"\"\nfor arg in \"$@\"; do out=\"$prev\"; prev=\"$arg\"; done\nif [ -n \"$out\" ]; then : > \"$out\"; fi\n",
            args_log.display()
        ),
    )?;
    fs::set_permissions(&qemu_img, fs::Permissions::from_mode(0o755))?;

    let disks = ensure_inrou_portable_lease_disks(&qemu_img, &replica_plan)?;
    assert_eq!(disks.len(), 1);
    assert_eq!(
        disks[0]
            .image_path
            .file_name()
            .and_then(|name| name.to_str()),
        Some("lease.raw")
    );
    assert_eq!(disks[0].device_serial, "sora-index_state");
    let first_args = fs::read_to_string(&args_log)?;
    assert!(first_args.contains("create"));
    assert!(first_args.contains("-f"));
    assert!(first_args.contains("raw"));
    assert!(first_args.contains(disks[0].image_path.display().to_string().as_str()));

    fs::write(&args_log, "")?;
    let second_disks = ensure_inrou_portable_lease_disks(&qemu_img, &replica_plan)?;
    assert_eq!(second_disks[0].image_path, disks[0].image_path);
    assert!(fs::read_to_string(&args_log)?.is_empty());
    Ok(())
}

#[test]
#[ignore = "requires unprivileged guest assets plus IROHA_RUN_IGNORED=1 IROHA_INROU_PORTABLE=1"]
fn inrou_portable_smoke_boots_debian_guest_and_serves_healthcheck() -> Result<()> {
    if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1")
        || std::env::var("IROHA_INROU_PORTABLE").ok().as_deref() != Some("1")
    {
        println!(
            "Skipping: set IROHA_RUN_IGNORED=1 IROHA_INROU_PORTABLE=1 to run the PortableVm Inrou smoke test."
        );
        return Ok(());
    }
    require_portable_smoke_prerequisites()?;

    let kernel_image = smoke_required_env_path("IROHA_INROU_PORTABLE_KERNEL_IMAGE")?;
    let rootfs_image = smoke_required_env_path("IROHA_INROU_PORTABLE_ROOTFS_IMAGE")?;
    let initrd_image = optional_smoke_env_path("IROHA_INROU_PORTABLE_INITRD_IMAGE")?;

    let python_http_server = INROU_HEALTH_SERVER_SCRIPT;
    let bootstrap_overlay = "package_update: true\npackages:\n  - python3-minimal\n";
    let temp_dir = tempfile::tempdir()?;
    let bundle_bytes = create_inrou_bundle_archive_for_linux_test(
        temp_dir.path(),
        &kernel_image,
        &rootfs_image,
        initrd_image.as_deref(),
        bootstrap_overlay,
    )?;

    let mut bundle = sample_inrou_test_bundle()?;
    bundle.container.args = vec!["-lc".to_owned(), python_http_server.to_owned()];
    bundle.container.bundle_path = "/bundles/inrou-portable-smoke.tgz".to_owned();
    bundle.container.bundle_hash = Hash::new(&bundle_bytes);
    set_inrou_test_initrd_paths(&mut bundle, initrd_image.is_some());

    let mut state = test_state()?;
    let local_peer_id = "12D3KooWPortableVmSmokePeer";
    insert_service_deployment_fixture(test_world(&mut state), &bundle);
    insert_inrou_service_placement_fixture(&mut state, &bundle, local_peer_id, 1..=1);

    seed_bundle_cache(&temp_dir, &bundle, &bundle_bytes)?;

    let mut config = test_runtime_manager_config(temp_dir.path().to_path_buf())
        .with_local_host_identity(ALICE_ID.clone(), local_peer_id);
    config.inrou.start_grace = Duration::from_secs(240);
    let manager = SoracloudRuntimeManager::new(config, Arc::clone(&state));
    manager.reconcile_once()?;

    let service_dir = inrou_test_service_dir(&temp_dir, &bundle);
    let runtime_state = wait_for_hosted_http_runtime_state_to_be_healthy(
        &manager,
        &service_dir,
        bundle.container.lifecycle.healthcheck_path.as_deref(),
        Duration::from_secs(30),
    )?;
    let replica = runtime_state
        .replicas
        .first()
        .expect("replica runtime state present");
    assert_eq!(manager.hosted_http_workers.lock().len(), 1);
    assert!(
        service_dir
            .join("replicas/replica-0001/inrou_cloud_init/meta-data")
            .exists()
    );
    assert!(
        temp_dir
            .path()
            .join("service_data/web_portal/revisions/2026.02.0/volumes/per-replica/replica-0001/root_disk/rootfs.qcow2")
            .exists()
    );
    assert!(
        temp_dir
            .path()
            .join(
                "service_data/web_portal/revisions/2026.02.0/volumes/shared/index_state/lease.raw"
            )
            .exists()
    );
    probe_hosted_http_health(
        replica
            .listen_base_url
            .as_deref()
            .expect("replica listen base url"),
        bundle.container.lifecycle.healthcheck_path.as_deref(),
    )?;
    Ok(())
}

#[test]
#[ignore = "requires an unprivileged guest plus a complete canonical IROHA_INROU_PORTABLE_SMOKE_BUNDLE_FILE"]
fn inrou_portable_smoke_boots_external_bundle_and_serves_healthcheck() -> Result<()> {
    if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1")
        || std::env::var("IROHA_INROU_PORTABLE").ok().as_deref() != Some("1")
    {
        println!(
            "Skipping: set IROHA_RUN_IGNORED=1 IROHA_INROU_PORTABLE=1 to run the external bundle PortableVm smoke test."
        );
        return Ok(());
    }
    require_portable_smoke_prerequisites()?;

    let external_bundle = smoke_required_env_path("IROHA_INROU_PORTABLE_SMOKE_BUNDLE_FILE")?;
    let external_entrypoint = std::env::var("IROHA_INROU_PORTABLE_SMOKE_ENTRYPOINT")
        .unwrap_or_else(|_| "/app/launch.sh".to_owned());
    let external_healthcheck = std::env::var("IROHA_INROU_PORTABLE_SMOKE_HEALTHCHECK")
        .unwrap_or_else(|_| "/health".to_owned());

    let temp_dir = tempfile::tempdir()?;
    let local_peer_id = "12D3KooWPortableVmExternalBundlePeer";
    let mut config = test_runtime_manager_config(temp_dir.path().to_path_buf())
        .with_local_host_identity(ALICE_ID.clone(), local_peer_id);
    config.inrou.start_grace = Duration::from_secs(240);
    let archive_limits =
        inrou_bundle_archive_limits(&config.inrou, config.cache_budgets.bundle_bytes.get());
    let (external_bundle_file, external_bundle_fingerprint) =
        open_soracloud_artifact_for_validation(&external_bundle).map_err(|error| {
            eyre::eyre!(
                "open external Inrou smoke bundle {} securely: {}",
                external_bundle.display(),
                error.message
            )
        })?;
    let bundle_bytes = read_opened_soracloud_artifact_bounded(
        external_bundle_file,
        &external_bundle,
        &external_bundle_fingerprint,
        archive_limits.max_compressed_bytes,
    )
    .map_err(|error| {
        eyre::eyre!(
            "read external Inrou smoke bundle {} securely: {}",
            external_bundle.display(),
            error.message
        )
    })?;
    visit_gzip_ustar(
        io::Cursor::new(&bundle_bytes),
        archive_limits,
        |_entry, payload| {
            io::copy(payload, &mut io::sink())?;
            Ok(())
        },
    )
    .wrap_err_with(|| {
        format!(
            "validate external Inrou smoke bundle {}",
            external_bundle.display()
        )
    })?;

    let mut bundle = sample_inrou_test_bundle()?;
    bundle.container.entrypoint = external_entrypoint;
    bundle.container.args.clear();
    bundle.container.bundle_path = "/bundles/external-inrou-smoke.tgz".to_owned();
    bundle.container.bundle_hash = Hash::new(&bundle_bytes);
    bundle.container.lifecycle.healthcheck_path = Some(external_healthcheck);
    bundle
        .container
        .inrou
        .as_mut()
        .expect("inrou manifest")
        .bootstrap_user_data_path = None;
    bundle
        .container
        .env
        .insert("APP_ENV".to_owned(), "production".to_owned());
    bundle.container.env.insert(
        "RUST_LOG".to_owned(),
        "hayahi_ingress=debug,tower_http=debug".to_owned(),
    );
    bundle.container.env.insert(
        "SORACLOUD_TEMPLATE".to_owned(),
        "hayahi-live-smoke".to_owned(),
    );
    if let Some(route) = bundle.service.route.as_ref() {
        bundle.container.env.insert(
            "SORACLOUD_HTTP_PORT".to_owned(),
            route.service_port.get().to_string(),
        );
    }
    bundle.service.lease_volumes = vec![
        iroha_data_model::soracloud::SoraLeaseVolumeBindingV1 {
            volume_name: "root_disk".parse().expect("volume"),
            kind: SoraLeaseVolumeKindV1::PersistentRootLeaseVolume,
            storage_class: iroha_data_model::sorafs::pin_registry::StorageClass::Warm,
            mount_path: "/".to_owned(),
            max_total_bytes: std::num::NonZeroU64::new(16 * 1024 * 1024 * 1024).expect("bytes"),
        },
        iroha_data_model::soracloud::SoraLeaseVolumeBindingV1 {
            volume_name: "shared_cache".parse().expect("volume"),
            kind: SoraLeaseVolumeKindV1::ServiceLeaseVolume,
            storage_class: iroha_data_model::sorafs::pin_registry::StorageClass::Hot,
            mount_path: "/lease/shared-cache".to_owned(),
            max_total_bytes: std::num::NonZeroU64::new(512 * 1024 * 1024).expect("bytes"),
        },
    ];

    let mut state = test_state()?;
    insert_service_deployment_fixture(test_world(&mut state), &bundle);
    insert_inrou_service_placement_fixture(&mut state, &bundle, local_peer_id, 1..=1);

    seed_bundle_cache(&temp_dir, &bundle, &bundle_bytes)?;

    let manager = SoracloudRuntimeManager::new(config, Arc::clone(&state));
    manager.reconcile_once()?;

    let service_dir = inrou_test_service_dir(&temp_dir, &bundle);
    let runtime_state = wait_for_hosted_http_runtime_state_to_be_healthy(
        &manager,
        &service_dir,
        bundle.container.lifecycle.healthcheck_path.as_deref(),
        Duration::from_secs(30),
    )?;
    let replica = runtime_state
        .replicas
        .first()
        .expect("replica runtime state present");
    probe_hosted_http_health(
        replica
            .listen_base_url
            .as_deref()
            .expect("replica listen base url"),
        bundle.container.lifecycle.healthcheck_path.as_deref(),
    )?;
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires root on a real Linux/KVM host plus explicit guest assets; set IROHA_RUN_IGNORED=1 IROHA_INROU_LINUX_KVM=1"]
fn inrou_linux_kvm_smoke_boots_debian_guest_and_serves_healthcheck() -> Result<()> {
    if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1")
        || std::env::var("IROHA_INROU_LINUX_KVM").ok().as_deref() != Some("1")
    {
        println!(
            "Skipping: set IROHA_RUN_IGNORED=1 IROHA_INROU_LINUX_KVM=1 to run the Linux/KVM Inrou smoke test."
        );
        return Ok(());
    }
    require_linux_kvm_smoke_prerequisites()?;

    let kernel_image = smoke_required_env_path("IROHA_INROU_LINUX_KVM_KERNEL_IMAGE")?;
    let rootfs_image = smoke_required_env_path("IROHA_INROU_LINUX_KVM_ROOTFS_IMAGE")?;
    let initrd_image = optional_smoke_env_path("IROHA_INROU_LINUX_KVM_INITRD_IMAGE")?;

    let python_http_server = INROU_HEALTH_SERVER_SCRIPT;
    let bootstrap_overlay =
        "package_update: true\npackages:\n  - python3-minimal\n  - nfs-common\n";
    let temp_dir = tempfile::tempdir()?;
    let bundle_bytes = create_inrou_bundle_archive_for_linux_test(
        temp_dir.path(),
        &kernel_image,
        &rootfs_image,
        initrd_image.as_deref(),
        bootstrap_overlay,
    )?;

    let mut bundle = sample_inrou_test_bundle()?;
    bundle.container.args = vec!["-lc".to_owned(), python_http_server.to_owned()];
    bundle.container.bundle_path = "/bundles/inrou-linux-kvm-smoke.tgz".to_owned();
    bundle.container.bundle_hash = Hash::new(&bundle_bytes);
    set_inrou_test_initrd_paths(&mut bundle, initrd_image.is_some());

    let mut state = test_state()?;
    insert_service_deployment_fixture(test_world(&mut state), &bundle);

    seed_bundle_cache(&temp_dir, &bundle, &bundle_bytes)?;

    let mut config = test_runtime_manager_config(temp_dir.path().to_path_buf());
    config.inrou.start_grace = Duration::from_secs(240);
    let manager = SoracloudRuntimeManager::new(config, Arc::clone(&state));
    manager.reconcile_once()?;

    let service_dir = inrou_test_service_dir(&temp_dir, &bundle);
    let runtime_state =
        read_hosted_http_runtime_state(&service_dir)?.expect("hosted runtime state");
    let replica = runtime_state
        .replicas
        .first()
        .expect("replica runtime state present");

    assert_eq!(
        runtime_state.health_status,
        SoraServiceHealthStatusV1::Healthy
    );
    assert_eq!(replica.health_status, SoraServiceHealthStatusV1::Healthy);
    assert_eq!(manager.hosted_http_workers.lock().len(), 1);
    assert!(
        service_dir
            .join("replicas/replica-0001/firecracker-config.json")
            .exists()
    );
    assert!(
        temp_dir
            .path()
            .join("service_data/web_portal/revisions/2026.02.0/volumes/per-replica/replica-0001/root_disk/rootfs.ext4")
            .exists()
    );
    assert!(
        temp_dir
            .path()
            .join(
                "service_data/web_portal/revisions/2026.02.0/volumes/shared/index_state/boot-marker"
            )
            .exists()
    );
    probe_hosted_http_health(
        replica
            .listen_base_url
            .as_deref()
            .expect("replica listen base url"),
        bundle.container.lifecycle.healthcheck_path.as_deref(),
    )?;
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires root on a real Linux/KVM host plus explicit guest assets; set IROHA_RUN_IGNORED=1 IROHA_INROU_LINUX_KVM=1"]
fn inrou_linux_kvm_smoke_shares_service_volume_across_replicas_and_keeps_root_state_isolated()
-> Result<()> {
    if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1")
        || std::env::var("IROHA_INROU_LINUX_KVM").ok().as_deref() != Some("1")
    {
        println!(
            "Skipping: set IROHA_RUN_IGNORED=1 IROHA_INROU_LINUX_KVM=1 to run the Linux/KVM Inrou replica smoke test."
        );
        return Ok(());
    }
    require_linux_kvm_smoke_prerequisites()?;

    let kernel_image = smoke_required_env_path("IROHA_INROU_LINUX_KVM_KERNEL_IMAGE")?;
    let rootfs_image = smoke_required_env_path("IROHA_INROU_LINUX_KVM_ROOTFS_IMAGE")?;
    let initrd_image = optional_smoke_env_path("IROHA_INROU_LINUX_KVM_INITRD_IMAGE")?;

    let python_http_server = r#"cat >/tmp/inrou-shared-volume.py <<'PY'
import os
from http.server import BaseHTTPRequestHandler, HTTPServer

slot = os.environ["SORACLOUD_REPLICA_SLOT"]
root_marker = "/var/lib/soracloud/materialization/root-slot.txt"
os.makedirs("/var/lib/ton-indexer", exist_ok=True)
with open(f"/var/lib/ton-indexer/replica-{slot}.txt", "w", encoding="utf-8") as handle:
    handle.write(f"{slot}\n")
os.makedirs("/var/lib/soracloud/materialization", exist_ok=True)
with open(root_marker, "w", encoding="utf-8") as handle:
    handle.write(f"{slot}\n")

class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/healthz":
            body = b"ok\n"
        elif self.path == "/root-slot":
            with open(root_marker, "rb") as handle:
                body = handle.read()
        else:
            self.send_response(404)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/plain; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_args):
        pass

HTTPServer(("0.0.0.0", int(os.environ["PORT"])), Handler).serve_forever()
PY
exec python3 /tmp/inrou-shared-volume.py
"#;
    let bootstrap_overlay =
        "package_update: true\npackages:\n  - python3-minimal\n  - nfs-common\n";
    let temp_dir = tempfile::tempdir()?;
    let bundle_bytes = create_inrou_bundle_archive_for_linux_test(
        temp_dir.path(),
        &kernel_image,
        &rootfs_image,
        initrd_image.as_deref(),
        bootstrap_overlay,
    )?;

    let mut bundle = sample_inrou_test_bundle()?;
    bundle.container.args = vec!["-lc".to_owned(), python_http_server.to_owned()];
    bundle.container.bundle_path = "/bundles/inrou-linux-kvm-replica-smoke.tgz".to_owned();
    bundle.container.bundle_hash = Hash::new(&bundle_bytes);
    bundle.service.replicas = std::num::NonZeroU16::new(2).expect("replica count");
    set_inrou_test_initrd_paths(&mut bundle, initrd_image.is_some());

    let mut state = test_state()?;
    insert_service_deployment_fixture(test_world(&mut state), &bundle);

    seed_bundle_cache(&temp_dir, &bundle, &bundle_bytes)?;

    let mut config = test_runtime_manager_config(temp_dir.path().to_path_buf());
    config.inrou.start_grace = Duration::from_secs(240);
    let manager = SoracloudRuntimeManager::new(config, Arc::clone(&state));
    manager.reconcile_once()?;

    let service_dir = inrou_test_service_dir(&temp_dir, &bundle);
    let runtime_state =
        read_hosted_http_runtime_state(&service_dir)?.expect("hosted runtime state");
    assert_eq!(runtime_state.replicas.len(), 2);
    assert_eq!(
        runtime_state.health_status,
        SoraServiceHealthStatusV1::Healthy
    );

    let mut observed_root_slots = BTreeSet::new();
    for replica in &runtime_state.replicas {
        assert_eq!(replica.health_status, SoraServiceHealthStatusV1::Healthy);
        let listen_base_url = replica
            .listen_base_url
            .as_deref()
            .expect("replica listen base url");
        probe_hosted_http_health(
            listen_base_url,
            bundle.container.lifecycle.healthcheck_path.as_deref(),
        )?;
        observed_root_slots.insert(
            fetch_hosted_http_text(listen_base_url, "/root-slot")?
                .trim()
                .to_owned(),
        );
    }
    assert_eq!(
        observed_root_slots,
        BTreeSet::from(["1".to_owned(), "2".to_owned()])
    );
    assert_eq!(manager.hosted_http_workers.lock().len(), 2);
    assert_eq!(
        fs::read_to_string(temp_dir.path().join(
            "service_data/web_portal/revisions/2026.02.0/volumes/shared/index_state/replica-1.txt"
        ))?,
        "1\n"
    );
    assert_eq!(
        fs::read_to_string(temp_dir.path().join(
            "service_data/web_portal/revisions/2026.02.0/volumes/shared/index_state/replica-2.txt"
        ))?,
        "2\n"
    );
    assert!(
        temp_dir
            .path()
            .join("service_data/web_portal/revisions/2026.02.0/volumes/per-replica/replica-0001/root_disk/rootfs.ext4")
            .exists()
    );
    assert!(
        temp_dir
            .path()
            .join("service_data/web_portal/revisions/2026.02.0/volumes/per-replica/replica-0002/root_disk/rootfs.ext4")
            .exists()
    );
    Ok(())
}

fn spawn_single_path_http_fixture(
    path: &'static str,
    body: &'static [u8],
) -> Result<(String, std::thread::JoinHandle<()>)> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let handle = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut request = [0_u8; 1024];
            let read = std::io::Read::read(&mut stream, &mut request).unwrap_or(0);
            let request = String::from_utf8_lossy(&request[..read]);
            let matched = request.starts_with(&format!("GET {path} HTTP/1.1"));
            let (status_line, body) = if matched {
                ("HTTP/1.1 200 OK\r\n", body)
            } else {
                ("HTTP/1.1 404 Not Found\r\n", b"".as_slice())
            };
            let response = format!(
                "{status_line}Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = std::io::Write::write_all(&mut stream, response.as_bytes());
            let _ = std::io::Write::write_all(&mut stream, body);
        }
    });
    Ok((format!("http://{address}"), handle))
}

#[test]
fn probe_hosted_http_health_accepts_paths_without_a_leading_slash() -> Result<()> {
    let (base_url, handle) = spawn_single_path_http_fixture("/healthz", b"ok\n")?;
    probe_hosted_http_health(&base_url, Some("healthz"))?;
    handle.join().expect("fixture thread should complete");
    Ok(())
}

#[test]
fn fetch_hosted_http_text_accepts_paths_without_a_leading_slash() -> Result<()> {
    let (base_url, handle) = spawn_single_path_http_fixture("/root-slot", b"replica-1\n")?;
    let body = fetch_hosted_http_text(&base_url, "root-slot")?;
    handle.join().expect("fixture thread should complete");
    assert_eq!(body, "replica-1\n");
    Ok(())
}

#[test]
fn ivm_host_egress_fetch_enforces_allowlist_rate_and_byte_limits() -> Result<()> {
    let mut bundle = load_deployment_bundle_fixture()?;
    let body = b"hello-egress".to_vec();
    let expected_hash = Hash::new(&body);
    let (url, server) = spawn_http_fixture(body.clone())?;
    let (allowed_host, allowed_port) =
        url_host_port(&url).expect("fixture URL should include a host and port");
    bundle.container.capabilities.network =
        SoraNetworkPolicyV1::Allowlist(vec![SoraNetworkAllowlistEntryV1::new(
            allowed_host,
            [allowed_port],
        )]);
    let temp_dir = tempfile::tempdir()?;
    let mut host = sample_loopback_egress_host(&bundle, &temp_dir, b"private".to_vec(), 1, 32);
    let response = host.egress_fetch(SoracloudEgressFetchRequestV1 {
        url: url.clone(),
        expected_hash: Some(expected_hash),
        max_bytes: 32,
    })?;
    server.join().expect("fixture server should complete");
    assert_eq!(response.status_code, 200);
    assert_eq!(response.body, body);
    assert_eq!(response.body_hash, expected_hash);

    let rate_limited = host
        .egress_fetch(SoracloudEgressFetchRequestV1 {
            url,
            expected_hash: Some(expected_hash),
            max_bytes: 32,
        })
        .expect_err("second request must exceed the per-minute rate limit");
    assert_eq!(rate_limited, VMError::PermissionDenied);

    let disallowed = host
        .egress_fetch(SoracloudEgressFetchRequestV1 {
            url: "http://example.com/blocked".to_owned(),
            expected_hash: Some(Hash::new(b"blocked")),
            max_bytes: 32,
        })
        .expect_err("disallowed hosts must be rejected before fetch");
    assert_eq!(disallowed, VMError::PermissionDenied);

    let (url, server) = spawn_http_fixture(b"too-large".to_vec())?;
    let (allowed_host, allowed_port) =
        url_host_port(&url).expect("fixture URL should include a host and port");
    bundle.container.capabilities.network =
        SoraNetworkPolicyV1::Allowlist(vec![SoraNetworkAllowlistEntryV1::new(
            allowed_host,
            [allowed_port],
        )]);
    let mut byte_limited_host =
        sample_loopback_egress_host(&bundle, &temp_dir, b"private-2".to_vec(), 5, 4);
    let byte_limited = byte_limited_host
        .egress_fetch(SoracloudEgressFetchRequestV1 {
            url,
            expected_hash: Some(Hash::new(b"too-large")),
            max_bytes: 16,
        })
        .expect_err("responses above the byte budget must be rejected");
    server.join().expect("fixture server should complete");
    assert_eq!(byte_limited, VMError::PermissionDenied);
    Ok(())
}

#[test]
fn ivm_host_egress_fetch_rejects_oversized_content_type() -> Result<()> {
    let mut bundle = load_deployment_bundle_fixture()?;
    let body = b"bounded-body".to_vec();
    let expected_hash = Hash::new(&body);
    let (url, server) = spawn_http_fixture_with_content_type(
        body,
        "x".repeat(SORACLOUD_EGRESS_CONTENT_TYPE_MAX_BYTES + 1),
    )?;
    let (allowed_host, allowed_port) =
        url_host_port(&url).expect("fixture URL should include a host and port");
    bundle.container.capabilities.network =
        SoraNetworkPolicyV1::Allowlist(vec![SoraNetworkAllowlistEntryV1::new(
            allowed_host,
            [allowed_port],
        )]);
    let temp_dir = tempfile::tempdir()?;
    let mut host = sample_loopback_egress_host(&bundle, &temp_dir, b"private".to_vec(), 1, 32);

    let error = host
        .egress_fetch(SoracloudEgressFetchRequestV1 {
            url,
            expected_hash: Some(expected_hash),
            max_bytes: 32,
        })
        .expect_err("oversized content type must fail before response materialization");
    server.join().expect("fixture server should complete");
    assert_eq!(error, VMError::PermissionDenied);
    assert_eq!(host.egress_requests, 0);
    assert_eq!(host.egress_bytes, 0);
    Ok(())
}

#[test]
fn ivm_host_egress_fetch_rejects_allowlisted_host_on_unlisted_port() -> Result<()> {
    let mut bundle = load_deployment_bundle_fixture()?;
    bundle.container.capabilities.network =
        SoraNetworkPolicyV1::Allowlist(vec![SoraNetworkAllowlistEntryV1::new("127.0.0.1", [443])]);
    let temp_dir = tempfile::tempdir()?;
    let mut host = sample_loopback_egress_host(&bundle, &temp_dir, b"private".to_vec(), 5, 32);

    let error = host
        .egress_fetch(SoracloudEgressFetchRequestV1 {
            url: "http://127.0.0.1:9/disallowed-port".to_owned(),
            expected_hash: Some(Hash::new(b"blocked")),
            max_bytes: 32,
        })
        .expect_err("requests on unlisted ports must be rejected before fetch");
    assert_eq!(error, VMError::PermissionDenied);
    Ok(())
}

#[test]
fn execute_ordered_mailbox_returns_deterministic_failure_for_missing_bundle_cache() -> Result<()> {
    let state = test_state()?;
    let mut bundle = load_deployment_bundle_fixture()?;
    let artifact_bytes = simple_soracloud_contract_artifact(&["apply_update"]);
    bundle.container.bundle_hash = Hash::new(&artifact_bytes);
    let temp_dir = tempfile::tempdir()?;

    let manager = test_runtime_manager(&temp_dir, &state);
    let handle = test_runtime_handle(&manager, Arc::clone(&state));
    let request = sample_ordered_request(&bundle, "update", b"missing-bundle".to_vec());

    let result = handle
        .execute_ordered_mailbox(request)
        .map_err(|error| eyre::eyre!("{error:?}"))?;

    assert!(result.state_mutations.is_empty());
    assert!(result.outbound_mailbox_messages.is_empty());
    assert_eq!(
        result.runtime_state.expect("runtime state").health_status,
        SoraServiceHealthStatusV1::Degraded
    );
    assert_eq!(result.runtime_receipt.journal_artifact_hash, None);
    assert_eq!(result.runtime_receipt.checkpoint_artifact_hash, None);
    Ok(())
}

#[test]
fn warmed_ordered_mailbox_invalidates_a_changed_bundle_file() -> Result<()> {
    let mut bundle = load_deployment_bundle_fixture()?;
    let artifact_bytes = simple_soracloud_contract_artifact(&["apply_update"]);
    bundle.container.bundle_hash = Hash::new(&artifact_bytes);
    let fixture =
        ivm_execution_fixture(bundle, &artifact_bytes, None, IvmAuthoritativeFixture::None)?;
    let bundle_path = fixture
        .temp_dir
        .path()
        .join("artifacts")
        .join(hash_cache_name(fixture.bundle.container.bundle_hash));
    let request = sample_ordered_request(&fixture.bundle, "update", b"validated".to_vec());
    let first = fixture
        .handle
        .execute_ordered_mailbox(request.clone())
        .map_err(|error| eyre::eyre!("{error:?}"))?;
    assert_eq!(
        first.runtime_state.expect("runtime state").health_status,
        SoraServiceHealthStatusV1::Healthy
    );

    fs::write(&bundle_path, b"tampered Soracloud bundle")?;
    let changed = fixture
        .handle
        .execute_ordered_mailbox(request)
        .map_err(|error| eyre::eyre!("{error:?}"))?;
    assert_eq!(
        changed
            .runtime_state
            .expect("changed runtime state")
            .health_status,
        SoraServiceHealthStatusV1::Degraded
    );
    let stats = fixture.handle.ivm_runtime_cache_stats();
    assert_eq!(stats.artifact_reads, 2);
    assert_eq!(stats.artifact_hashes, 2);
    assert_eq!(stats.contract_preparations, 1);
    assert_eq!(stats.runtime_allocations, 1);
    assert_eq!(stats.invalidations, 1);
    assert_eq!(stats.prepared_entries, 0);
    assert_eq!(stats.idle_runtimes, 0);
    Ok(())
}

#[test]
fn execute_local_read_fails_closed_when_runtime_snapshot_is_behind() -> Result<()> {
    let mut bundle = load_deployment_bundle_fixture()?;
    let bundle_bytes = b"ivm bundle bytes".to_vec();
    bundle.container.bundle_hash = Hash::new(&bundle_bytes);
    let fixture = ivm_execution_fixture(
        bundle,
        &bundle_bytes,
        None,
        IvmAuthoritativeFixture::Runtime,
    )?;
    fixture.handle.snapshot.write().observed_height = 99;

    let error = fixture
        .handle
        .execute_local_read(query_local_read_request(
            &fixture.bundle,
            Vec::new(),
            b"stale-query",
        ))
        .expect_err("stale runtime snapshots must fail closed");
    assert_eq!(error.kind, SoracloudRuntimeExecutionErrorKind::Unavailable);
    Ok(())
}

#[test]
fn execute_apartment_returns_authoritative_status_and_commitment() -> Result<()> {
    let mut state = test_state()?;
    let apartment = sample_agent_record()?;
    {
        let world = test_world(&mut state);
        world.soracloud_agent_apartments_mut_for_testing().insert(
            apartment.manifest.apartment_name.to_string(),
            apartment.clone(),
        );
    }
    let temp_dir = tempfile::tempdir()?;
    let manager = test_runtime_manager(&temp_dir, &state);
    manager.reconcile_once()?;
    let handle = test_runtime_handle(&manager, Arc::clone(&state));

    let result = handle
        .execute_apartment(SoracloudApartmentExecutionRequest {
            observed_height: 0,
            observed_block_hash: None,
            apartment_name: apartment.manifest.apartment_name.to_string(),
            process_generation: apartment.process_generation,
            operation: "checkpoint".to_owned(),
            request_commitment: Hash::new(b"checkpoint-request"),
        })
        .map_err(|error| eyre::eyre!("{error:?}"))?;

    assert_eq!(result.status, apartment.status);
    assert!(result.checkpoint_artifact_hash.is_none());
    assert!(result.journal_artifact_hash.is_none());
    assert_ne!(result.result_commitment, Hash::new(b"checkpoint-request"));
    Ok(())
}
