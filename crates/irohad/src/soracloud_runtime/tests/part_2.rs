#[test]
fn remote_hydration_sources_exclude_noncompleted_orders_and_prefer_newest() -> Result<()> {
    let state = test_state()?;
    let fixtures = vec![
        build_remote_manifest_fixture(b"pending-order", [0x41; 32], 41)?,
        build_remote_manifest_fixture(b"expired-order", [0x42; 32], 42)?,
        build_remote_manifest_fixture(b"older-completed-order", [0x43; 32], 43)?,
        build_remote_manifest_fixture(b"newest-completed-order", [0x44; 32], 44)?,
        build_remote_manifest_fixture(b"unfinalized-completed-order", [0x45; 32], 45)?,
    ];
    approve_remote_hydration_sources_with_status_and_finalization(
        &state,
        &fixtures,
        |fixture| match fixture.issued_epoch {
            41 => ReplicationOrderStatus::Pending,
            42 => ReplicationOrderStatus::Expired(43),
            issued_epoch => ReplicationOrderStatus::Completed(issued_epoch + 1),
        },
        |fixture| fixture.issued_epoch != 45,
    )?;

    let view = state.view();
    let sources = collect_remote_hydration_sources(&view, &state);
    assert_eq!(sources.len(), 2);
    assert_eq!(
        sources[0].manifest_digest_hex,
        hex::encode(fixtures[3].manifest_digest.as_bytes())
    );
    assert_eq!(
        sources[1].manifest_digest_hex,
        hex::encode(fixtures[2].manifest_digest.as_bytes())
    );
    Ok(())
}

#[test]
fn published_inrou_guest_image_does_not_trust_preexisting_local_files() -> Result<()> {
    let mut bundle = sample_inrou_test_bundle()?;
    let guest_isa = SoraInrouGuestIsaV1::X8664;
    let image = bundle
        .container
        .inrou
        .as_mut()
        .expect("Inrou fixture manifest")
        .guest_images
        .get_mut(&guest_isa)
        .expect("x86_64 guest-image fixture");
    let manifest_digest_hex = "11".repeat(32);
    image.published_artifact = Some(SoraPublishedInrouGuestImageArtifactV1 {
        manifest_digest_hex: manifest_digest_hex.clone(),
        content_cid: encode_content_cid(&sorafs_manifest::canonical_manifest_root_cid([0x22; 32])),
        manifest_id_hex: Some(manifest_digest_hex.clone()),
        distribution: Default::default(),
    });
    let required_paths = [
        image.kernel_image_path.clone(),
        image.rootfs_image_path.clone(),
        image
            .initrd_image_path
            .clone()
            .expect("Inrou fixture initrd"),
    ];

    let temp_dir = tempfile::tempdir()?;
    for path in &required_paths {
        let target = temp_dir.path().join(
            path.strip_prefix('/')
                .expect("fixture guest-image path is absolute"),
        );
        fs::create_dir_all(target.parent().expect("guest-image path parent"))?;
        fs::write(target, b"unverified-local-image")?;
    }
    let state = test_state()?;
    let manager = SoracloudRuntimeManager::new(
        test_runtime_manager_config(temp_dir.path().join("runtime-state")),
        state,
    );
    let plan = sample_inrou_runtime_plan(&bundle, guest_isa);

    assert_report_contains(
        manager
            .hydrate_published_inrou_guest_image_artifact(temp_dir.path(), &bundle, &plan)
            .expect_err("preexisting local guest images must not bypass SoraFS verification"),
        "is not available in local or remote SoraFS storage",
    );
    for path in required_paths {
        assert_eq!(
            fs::read(
                temp_dir.path().join(
                    path.strip_prefix('/')
                        .expect("fixture guest-image path is absolute"),
                )
            )?,
            b"unverified-local-image"
        );
    }
    Ok(())
}

#[test]
fn published_inrou_guest_image_requires_exact_authenticated_members() -> Result<()> {
    let bundle = sample_inrou_test_bundle()?;
    let plan = sample_inrou_runtime_plan(&bundle, SoraInrouGuestIsaV1::X8664);
    let expected = vec![
        hydrated_file(&["x86_64", "vmlinux"], 0, 1),
        hydrated_file(&["x86_64", "rootfs.ext4"], 1, 1),
        hydrated_file(&["x86_64", "initrd.img"], 2, 1),
    ];
    validate_published_inrou_guest_image_files(&plan, &expected)?;

    let mut unrelated = expected.clone();
    unrelated[0].path = vec!["x86_64".to_owned(), "unrelated.bin".to_owned()];
    assert_report_contains(
        validate_published_inrou_guest_image_files(&plan, &unrelated)
            .expect_err("an unrelated authenticated file must not satisfy the image contract"),
        "must contain exactly",
    );

    let mut extra = expected;
    extra.push(hydrated_file(&["metadata.json"], 3, 1));
    assert_report_contains(
        validate_published_inrou_guest_image_files(&plan, &extra)
            .expect_err("extra authenticated files must fail the exact image contract"),
        "must contain exactly",
    );

    let mut noncanonical_plan = plan;
    noncanonical_plan.kernel_image_path = "/inrou//x86_64/vmlinux".to_owned();
    assert_report_contains(
        validate_published_inrou_guest_image_files(&noncanonical_plan, &[])
            .expect_err("noncanonical selected image paths must fail closed"),
        "nonportable path component",
    );
    Ok(())
}

#[test]
fn sorafs_materialization_preserves_unrelated_existing_files() -> Result<()> {
    let temp_dir = tempfile::tempdir()?;
    let target_root = temp_dir.path().join("dataset");
    fs::create_dir(&target_root)?;
    fs::write(target_root.join("keep.txt"), b"unrelated")?;
    let payload = b"fresh payload";
    let files = vec![hydrated_file(
        &["nested", "artifact.bin"],
        0,
        u64::try_from(payload.len())?,
    )];

    materialize_sorafs_payload_files(payload, &files, &target_root, 8, 1_024, 1_024)?;

    assert_eq!(fs::read(target_root.join("keep.txt"))?, b"unrelated");
    assert_eq!(
        fs::read(target_root.join("nested").join("artifact.bin"))?,
        payload
    );
    Ok(())
}

#[test]
fn sorafs_materialization_rejects_unsafe_duplicate_and_noncontiguous_layouts_without_mutation()
-> Result<()> {
    let temp_dir = tempfile::tempdir()?;
    let target_root = temp_dir.path().join("live");
    fs::create_dir(&target_root)?;
    fs::write(target_root.join("marker"), b"live-state")?;
    let payload = b"abcd";

    let cases = [
        (vec![hydrated_file(&["..", "escaped"], 0, 4)], true),
        (
            vec![
                hydrated_file(&["duplicate"], 0, 2),
                hydrated_file(&["duplicate"], 2, 2),
            ],
            false,
        ),
        (vec![hydrated_file(&["gap"], 1, 3)], false),
    ];
    for (files, check_escape) in cases {
        assert!(
            materialize_sorafs_payload_files(payload, &files, &target_root, 8, 1_024, 1_024)
                .is_err()
        );
        if check_escape {
            assert!(!temp_dir.path().join("escaped").exists());
        }
        assert_eq!(fs::read(target_root.join("marker"))?, b"live-state");
    }
    assert_eq!(fs::read_dir(&target_root)?.count(), 1);
    Ok(())
}

#[cfg(unix)]
#[test]
fn sorafs_materialization_rejects_existing_symlink_without_mutation() -> Result<()> {
    let temp_dir = tempfile::tempdir()?;
    let target_root = temp_dir.path().join("live");
    fs::create_dir(&target_root)?;
    fs::write(target_root.join("marker"), b"live-state")?;
    let external = temp_dir.path().join("external");
    fs::write(&external, b"external-state")?;
    std::os::unix::fs::symlink(&external, target_root.join("forbidden-link"))?;
    let payload = b"fresh";
    let files = vec![hydrated_file(&["artifact"], 0, 5)];

    let _error = materialize_sorafs_payload_files(payload, &files, &target_root, 8, 1_024, 1_024)
        .expect_err("existing symlink must abort materialization");

    assert_eq!(fs::read(target_root.join("marker"))?, b"live-state");
    assert_eq!(fs::read(&external)?, b"external-state");
    assert!(
        fs::symlink_metadata(target_root.join("forbidden-link"))?
            .file_type()
            .is_symlink()
    );
    let payload_digest_hex = hex::encode(blake3::hash(payload).as_bytes());
    let transaction_suffix = &payload_digest_hex[..16];
    assert!(
        !temp_dir
            .path()
            .join(format!(".live.sorafs-stage-{transaction_suffix}"))
            .exists()
    );
    Ok(())
}

#[test]
fn sorafs_materialization_recovers_interrupted_backup_before_commit() -> Result<()> {
    let temp_dir = tempfile::tempdir()?;
    let target_root = temp_dir.path().join("dataset");
    let payload = b"recovered-payload";
    let payload_digest_hex = hex::encode(blake3::hash(payload).as_bytes());
    let transaction_suffix = &payload_digest_hex[..16];
    let backup_root = temp_dir
        .path()
        .join(format!(".dataset.sorafs-backup-{transaction_suffix}"));
    fs::create_dir(&backup_root)?;
    fs::write(backup_root.join("keep.txt"), b"backup-state")?;
    let files = vec![hydrated_file(
        &["artifact.bin"],
        0,
        u64::try_from(payload.len())?,
    )];

    materialize_sorafs_payload_files(payload, &files, &target_root, 8, 1_024, 1_024)?;

    assert_eq!(fs::read(target_root.join("keep.txt"))?, b"backup-state");
    assert_eq!(fs::read(target_root.join("artifact.bin"))?, payload);
    assert!(!backup_root.exists());
    Ok(())
}

fn read_http_request(stream: &mut std::net::TcpStream) -> Result<(String, String)> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                buffer.extend_from_slice(&chunk[..read]);
                if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                break;
            }
            Err(error) => return Err(error.into()),
        }
    }
    let request = String::from_utf8_lossy(&buffer);
    let request_line = request.lines().next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    Ok((
        parts.next().unwrap_or_default().to_owned(),
        parts.next().unwrap_or_default().to_owned(),
    ))
}

fn write_http_response(
    stream: &mut std::net::TcpStream,
    response: &HttpFixtureResponse,
) -> Result<()> {
    let reason = match response.status_code {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "Response",
    };
    let content_length = response
        .content_length_override
        .unwrap_or_else(|| u64::try_from(response.body.len()).unwrap_or(u64::MAX));
    let mut headers = format!(
        "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nContent-Type: {}\r\nConnection: close\r\n",
        response.status_code, reason, content_length, response.content_type,
    );
    for (key, value) in &response.extra_headers {
        headers.push_str(key);
        headers.push_str(": ");
        headers.push_str(value);
        headers.push_str("\r\n");
    }
    headers.push_str("\r\n");
    stream.write_all(headers.as_bytes())?;
    stream.write_all(&response.body)?;
    Ok(())
}

fn parse_http_request(buffer: &[u8]) -> Result<CapturedHttpRequest> {
    let Some(header_end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") else {
        return Err(eyre::eyre!(
            "HTTP fixture request missing header terminator"
        ));
    };
    let header_bytes = &buffer[..header_end];
    let request = String::from_utf8_lossy(header_bytes);
    let mut lines = request.lines();
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let path = parts.next().unwrap_or_default().to_owned();
    let mut headers = BTreeMap::new();
    let mut content_length = 0_usize;
    for line in lines {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim().to_owned();
        if key == "content-length" {
            content_length = value.parse::<usize>().unwrap_or(0);
        }
        headers.insert(key, value);
    }
    let body_start = header_end + 4;
    if buffer.len() < body_start.saturating_add(content_length) {
        return Err(eyre::eyre!(
            "HTTP fixture request body shorter than declared Content-Length"
        ));
    }
    Ok(CapturedHttpRequest {
        method,
        path,
        headers,
        body: buffer[body_start..body_start + content_length].to_vec(),
    })
}

fn read_http_request_full(stream: &mut std::net::TcpStream) -> Result<CapturedHttpRequest> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 1024];
    let mut expected_total_len = None;
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                buffer.extend_from_slice(&chunk[..read]);
                if expected_total_len.is_none()
                    && let Some(header_end) =
                        buffer.windows(4).position(|window| window == b"\r\n\r\n")
                {
                    let header_text = String::from_utf8_lossy(&buffer[..header_end]);
                    let content_length = header_text
                        .lines()
                        .skip(1)
                        .find_map(|line| {
                            let (key, value) = line.split_once(':')?;
                            key.trim()
                                .eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    expected_total_len = Some(header_end + 4 + content_length);
                }
                if expected_total_len.is_some_and(|expected| buffer.len() >= expected) {
                    break;
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                break;
            }
            Err(error) => return Err(error.into()),
        }
    }
    parse_http_request(&buffer)
}

fn spawn_recording_http_route_fixture(
    routes: BTreeMap<(String, String), HttpFixtureResponse>,
) -> Result<(HttpRouteFixture, Arc<Mutex<Vec<CapturedHttpRequest>>>)> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let base_url = format!("http://{}", listener.local_addr()?);
    let captured = Arc::new(Mutex::new(Vec::new()));
    let captured_requests = Arc::clone(&captured);
    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let handle = thread::spawn(move || {
        loop {
            if stop_rx.try_recv().is_ok() {
                break;
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let response = match read_http_request_full(&mut stream) {
                        Ok(request) => {
                            let key = (request.method.clone(), request.path.clone());
                            captured_requests
                                .lock()
                                .expect("fixture capture mutex")
                                .push(request);
                            routes
                                .get(&key)
                                .cloned()
                                .unwrap_or_else(HttpFixtureResponse::not_found)
                        }
                        Err(_) => HttpFixtureResponse::not_found(),
                    };
                    let _ = write_http_response(&mut stream, &response);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    Ok((
        HttpRouteFixture {
            base_url,
            stop_tx,
            handle: Some(handle),
        },
        captured,
    ))
}

fn spawn_gpt2_model_info_failure_fixture()
-> Result<(HttpRouteFixture, Arc<Mutex<Vec<CapturedHttpRequest>>>)> {
    let mut routes = BTreeMap::new();
    routes.insert(
        (
            "GET".to_owned(),
            "/api/models/openai-community/gpt2/revision/main".to_owned(),
        ),
        HttpFixtureResponse::text(500, "boom"),
    );
    spawn_recording_http_route_fixture(routes)
}

fn gpt2_config_import_routes(
    resolved_commit: &str,
    config_json: &[u8],
) -> Result<BTreeMap<(String, String), HttpFixtureResponse>> {
    let model_info = norito::json!({
        "sha": resolved_commit,
        "pipeline_tag": "text-generation",
        "library_name": "transformers",
        "tags": ["text-generation"],
        "siblings": [{"rfilename": "config.json"}]
    });
    Ok(BTreeMap::from([
        (
            (
                "GET".to_owned(),
                "/api/models/openai-community/gpt2/revision/main".to_owned(),
            ),
            HttpFixtureResponse::json(norito::json::to_vec(&model_info)?),
        ),
        (
            (
                "HEAD".to_owned(),
                "/openai-community/gpt2/resolve/main/config.json".to_owned(),
            ),
            HttpFixtureResponse::head_ok(
                "application/json",
                u64::try_from(config_json.len()).expect("fixture length fits in u64"),
            ),
        ),
        (
            (
                "GET".to_owned(),
                "/openai-community/gpt2/resolve/main/config.json".to_owned(),
            ),
            HttpFixtureResponse::json(config_json.to_vec()),
        ),
    ]))
}

fn hf_runtime_config(
    temp_dir: &tempfile::TempDir,
    server: &HttpRouteFixture,
) -> SoracloudRuntimeManagerConfig {
    let mut config = test_runtime_manager_config(temp_dir.path().to_path_buf());
    config.hf.hub_base_url = server.base_url.clone();
    config.hf.api_base_url = format!("{}/api", server.base_url);
    config
}

fn gpt2_import_runtime_config(
    temp_dir: &tempfile::TempDir,
    server: &HttpRouteFixture,
) -> SoracloudRuntimeManagerConfig {
    let mut config = hf_runtime_config(temp_dir, server);
    config.hf.import_file_allowlist = vec!["config.json".to_owned()];
    config
}

fn gpt2_local_runtime_manager(
    temp_dir: &tempfile::TempDir,
    server: &HttpRouteFixture,
    state: &Arc<State>,
    local_peer_id: &str,
) -> SoracloudRuntimeManager {
    let mut config = gpt2_import_runtime_config(temp_dir, server);
    config.hf.allow_inference_bridge_fallback = false;
    let config = config.with_local_host_identity(ALICE_ID.clone(), local_peer_id);
    SoracloudRuntimeManager::new(config, Arc::clone(state))
}

fn write_hf_import_manifest_fixture(
    temp_dir: &tempfile::TempDir,
    source_id: Hash,
    model_name: &str,
) -> Result<()> {
    let source_root = temp_dir
        .path()
        .join("hf_sources")
        .join(sanitize_path_component(&source_id.to_string()));
    fs::create_dir_all(source_root.join("files"))?;
    write_json_atomic(
        &source_root.join("import_manifest.json"),
        &HfLocalImportManifestV1 {
            schema_version: HF_LOCAL_IMPORT_SCHEMA_VERSION_V1,
            source_id: source_id.to_string(),
            repo_id: "openai/gpt-oss".to_owned(),
            requested_revision: "main".to_owned(),
            resolved_commit: Some("fixture-commit".to_owned()),
            model_name: model_name.to_owned(),
            adapter_id: "hf.shared.v1".to_owned(),
            pipeline_tag: Some("text-generation".to_owned()),
            library_name: Some("transformers".to_owned()),
            tags: vec!["text-generation".to_owned()],
            imported_at_ms: 20,
            imported_files: Vec::new(),
            skipped_files: Vec::new(),
            raw_model_info_path: None,
            import_error: None,
        },
    )
}

const TEST_HF_CREDENTIAL_PROVIDER_HANDLE: &str = "kms://soracloud/hf-inference-fixture";
const TEST_HF_CREDENTIAL_PROVIDER_REVISION: u64 = 7;
const TEST_HF_CREDENTIAL_PROVIDER_POLICY_DIGEST: [u8; 32] = [0xA7; 32];

fn test_hf_credential_provider_binding()
-> iroha_config::parameters::actual::SoracloudRuntimeHfCredentialProviderBinding {
    iroha_config::parameters::actual::SoracloudRuntimeHfCredentialProviderBinding {
        handle: TEST_HF_CREDENTIAL_PROVIDER_HANDLE.to_owned(),
        revision: TEST_HF_CREDENTIAL_PROVIDER_REVISION,
        policy_digest: TEST_HF_CREDENTIAL_PROVIDER_POLICY_DIGEST,
    }
}

struct TestHfCredentialProvider {
    bearer_token: String,
}

impl fmt::Debug for TestHfCredentialProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("TestHfCredentialProvider")
            .finish_non_exhaustive()
    }
}

impl crate::soracloud_hf_credential::SoracloudHfInferenceCredentialProviderV1
    for TestHfCredentialProvider
{
    fn handle(&self) -> &str {
        TEST_HF_CREDENTIAL_PROVIDER_HANDLE
    }

    fn qualification(
        &self,
    ) -> Result<
        crate::soracloud_hf_credential::SoracloudHfCredentialProviderQualificationV1,
        crate::soracloud_hf_credential::SoracloudHfCredentialProviderProbeErrorV1,
    > {
        Ok(
            crate::soracloud_hf_credential::SoracloudHfCredentialProviderQualificationV1::new(
                TEST_HF_CREDENTIAL_PROVIDER_REVISION,
                TEST_HF_CREDENTIAL_PROVIDER_POLICY_DIGEST,
                true,
                false,
            ),
        )
    }

    fn check_readiness(
        &self,
    ) -> Result<(), crate::soracloud_hf_credential::SoracloudHfCredentialProviderProbeErrorV1> {
        Ok(())
    }

    fn execute_authenticated(
        &self,
        request: &crate::soracloud_hf_credential::SoracloudHfAuthenticatedInferenceRequestV1,
    ) -> Result<
        crate::soracloud_hf_credential::SoracloudHfAuthenticatedInferenceResponseV1,
        crate::soracloud_hf_credential::SoracloudHfCredentialProviderOperationErrorV1,
    > {
        use crate::soracloud_hf_credential::SoracloudHfCredentialProviderOperationErrorV1 as Error;

        let client = reqwest::blocking::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| Error::Unavailable)?;
        let mut send = client
            .post(request.url())
            .bearer_auth(&self.bearer_token)
            .header(reqwest::header::CONTENT_TYPE, request.content_type())
            .body(request.body().to_vec());
        if let Some(accept) = request.accept() {
            send = send.header(reqwest::header::ACCEPT, accept);
        }
        let response = send.send().map_err(|_| Error::Unavailable)?;
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(ToOwned::to_owned);
        let content_encoding = response
            .headers()
            .get(reqwest::header::CONTENT_ENCODING)
            .and_then(|value| value.to_str().ok())
            .map(ToOwned::to_owned);
        let body = read_soracloud_http_response_bounded(
            response,
            request.maximum_response_bytes(),
            "test authenticated HF inference",
        )
        .map_err(|_| Error::InvalidResponse)?;
        crate::soracloud_hf_credential::SoracloudHfAuthenticatedInferenceResponseV1::try_new(
            status,
            content_type,
            content_encoding,
            body,
            request.maximum_response_bytes(),
        )
    }
}

fn test_hf_credential_provider(
    token: &str,
) -> Arc<dyn crate::soracloud_hf_credential::SoracloudHfInferenceCredentialProviderV1> {
    let provider: Arc<
        dyn crate::soracloud_hf_credential::SoracloudHfInferenceCredentialProviderV1,
    > = Arc::new(TestHfCredentialProvider {
        bearer_token: token.to_owned(),
    });
    let binding =
        crate::soracloud_hf_credential::SoracloudHfCredentialProviderBindingV1::try_from_config(
            &test_hf_credential_provider_binding(),
        )
        .expect("test credential-provider binding must be valid");
    crate::soracloud_hf_credential::qualify_soracloud_hf_inference_credential_provider_v1(
        binding, provider,
    )
    .expect("test credential provider must qualify")
}

fn spawn_remote_hydration_fixture(fixtures: &[RemoteManifestFixture]) -> Result<HttpRouteFixture> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let base_url = format!("http://{}", listener.local_addr()?);
    let mut routes = BTreeMap::<(String, String), HttpFixtureResponse>::new();
    let mut token_response = norito::json::native::Map::new();
    token_response.insert(
        "token_base64".into(),
        norito::json::Value::from("fixture-stream-token"),
    );
    routes.insert(
        ("POST".to_owned(), "/v1/sorafs/storage/token".to_owned()),
        HttpFixtureResponse::json(norito::json::to_vec(&norito::json::Value::Object(
            token_response,
        ))?),
    );
    for fixture in fixtures {
        routes.insert(
            (
                "GET".to_owned(),
                format!(
                    "/v1/sorafs/storage/manifest/{}?limit=1",
                    fixture.manifest_id_hex
                ),
            ),
            HttpFixtureResponse::json(fixture.manifest_response_body.clone()),
        );
        routes.insert(
            (
                "GET".to_owned(),
                format!(
                    "/v1/sorafs/storage/plan/{}?limit={SORACLOUD_REMOTE_HYDRATION_PAGE_LIMIT}&offset=0",
                    fixture.manifest_id_hex
                ),
            ),
            HttpFixtureResponse::json(fixture.plan_response_body.clone()),
        );
        routes.insert(
            ("GET".to_owned(), fixture.chunk_path.clone()),
            HttpFixtureResponse::binary(fixture.payload.clone()),
        );
    }

    let (stop_tx, stop_rx) = mpsc::channel::<()>();
    let handle = thread::spawn(move || {
        loop {
            if stop_rx.try_recv().is_ok() {
                break;
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let response = match read_http_request(&mut stream) {
                        Ok((method, path)) => routes
                            .get(&(method, path))
                            .cloned()
                            .unwrap_or_else(HttpFixtureResponse::not_found),
                        Err(_) => HttpFixtureResponse::not_found(),
                    };
                    let _ = write_http_response(&mut stream, &response);
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });

    Ok(HttpRouteFixture {
        base_url,
        stop_tx,
        handle: Some(handle),
    })
}

fn test_provider_cache(
    base_url: &str,
    provider_id: [u8; 32],
) -> Result<Arc<AsyncRwLock<ProviderAdvertCache>>> {
    let advert_key = PrivateKey::from_bytes(Algorithm::Ed25519, &[0xA5; 32])?;
    let advert_public = PublicKey::from(advert_key.clone());
    let advert_public_payload = ed25519_public_key_payload(&advert_public)?;
    let council_key = PrivateKey::from_bytes(Algorithm::Ed25519, &[0x42; 32])?;
    let council_public = PublicKey::from(council_key.clone());
    let council_public_payload = ed25519_public_key_payload(&council_public)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let issued_at = now.saturating_sub(60);
    let expires_at = issued_at + 600;

    let capabilities = vec![
        CapabilityTlv {
            cap_type: CapabilityType::ToriiGateway,
            payload: Vec::new(),
        },
        CapabilityTlv {
            cap_type: CapabilityType::ChunkRangeFetch,
            payload: ProviderCapabilityRangeV1 {
                max_chunk_span: 32,
                min_granularity: 8,
                supports_sparse_offsets: true,
                requires_alignment: false,
                supports_merkle_proof: true,
            }
            .to_bytes()?,
        },
    ];
    let stream_budget = Some(StreamBudgetV1 {
        max_in_flight: 8,
        max_bytes_per_sec: 8_388_608,
        burst_bytes: Some(1_048_576),
    });
    let transport_hints = Some(vec![TransportHintV1 {
        protocol: TransportProtocol::ToriiHttpRange,
        priority: 0,
    }]);
    let endpoint = AdvertEndpoint {
        kind: EndpointKind::Torii,
        host_pattern: base_url.to_owned(),
        metadata: vec![EndpointMetadata {
            key: EndpointMetadataKey::Region,
            value: b"global".to_vec(),
        }],
    };
    let body = ProviderAdvertBodyV1 {
        provider_id,
        profile_id: "sorafs.sf1@1.0.0".to_owned(),
        profile_aliases: Some(vec!["sorafs.sf1@1.0.0".to_owned(), "sorafs-sf1".to_owned()]),
        stake: StakePointer {
            pool_id: [0x21; 32],
            stake_amount: XorQuantity::try_from_micro(1_000)
                .expect("fixture stake is representable"),
        },
        qos: QosHints {
            availability: AvailabilityTier::Hot,
            max_retrieval_latency_ms: 1_000,
            max_concurrent_streams: 8,
        },
        capabilities: capabilities.clone(),
        endpoints: vec![endpoint.clone()],
        rendezvous_topics: vec![RendezvousTopic {
            topic: "sorafs.sf1.primary".to_owned(),
            region: "global".to_owned(),
        }],
        path_policy: PathDiversityPolicy {
            min_guard_weight: 5,
            max_same_asn_per_path: 1,
            max_same_pool_per_path: 1,
        },
        notes: None,
        stream_budget: stream_budget.clone(),
        transport_hints: transport_hints.clone(),
    };
    let mut advert = ProviderAdvertV1 {
        version: PROVIDER_ADVERT_VERSION_V1,
        issued_at,
        expires_at,
        body: body.clone(),
        signature: sorafs_manifest::AdvertSignature {
            algorithm: SignatureAlgorithm::Ed25519,
            public_key: advert_public_payload.to_vec(),
            signature: vec![0; 64],
        },
        signature_strict: true,
        allow_unknown_capabilities: false,
    };
    let advert_signature_payload = advert
        .signature_payload_bytes()
        .wrap_err("encode Soracloud provider advert signature envelope")?;
    advert.signature.signature = Signature::try_new(&advert_key, &advert_signature_payload)
        .wrap_err("sign Soracloud provider advert fixture")?
        .payload()
        .to_vec();
    advert
        .verify_signature()
        .wrap_err("verify Soracloud provider advert fixture signature")?;
    let (vrf_public, vrf_private) = BlsNormal::keypair(KeyGenOption::UseSeed(provider_id.to_vec()))
        .wrap_err("derive Soracloud provider VRF fixture key")?;
    let vrf_pair: KeyPair = (vrf_public, vrf_private).into();
    let proposal = ProviderAdmissionProposalV1 {
        version: PROVIDER_ADMISSION_PROPOSAL_VERSION_V1,
        provider_id,
        profile_id: body.profile_id.clone(),
        profile_aliases: body.profile_aliases.clone(),
        stake: body.stake.clone(),
        capabilities: body.capabilities.clone(),
        endpoints: vec![EndpointAdmissionV1 {
            endpoint,
            attestation: EndpointAttestationV1 {
                version: sorafs_manifest::ENDPOINT_ATTESTATION_VERSION_V1,
                kind: EndpointAttestationKind::Mtls,
                attested_at: issued_at.saturating_sub(10),
                expires_at: expires_at + 60,
                leaf_certificate: vec![0xAA],
                intermediate_certificates: Vec::new(),
                alpn_ids: vec!["h2".to_owned()],
                report: Vec::new(),
            },
        }],
        advert_key: advert_public_payload,
        por_vrf_key: ProviderVrfPublicKeyV1::BlsNormal(
            vrf_pair
                .public_key()
                .to_bytes()
                .1
                .try_into()
                .expect("Normal BLS public key is 48 bytes"),
        ),
        jurisdiction_code: "US".to_owned(),
        contact_uri: Some("mailto:ops@example.test".to_owned()),
        stream_budget,
        transport_hints,
    };
    let proposal_digest = compute_proposal_digest(&proposal)?;
    let mut envelope = ProviderAdmissionEnvelopeV1 {
        version: PROVIDER_ADMISSION_ENVELOPE_VERSION_V1,
        proposal,
        proposal_digest,
        advert_body: body.clone(),
        advert_body_digest: compute_advert_body_digest(&body)?,
        issued_at,
        retention_epoch: expires_at + 600,
        council_signatures: Vec::new(),
        notes: None,
    };
    let authorization_digest = compute_envelope_authorization_digest(&envelope)?;
    envelope.council_signatures.push(CouncilSignature {
        signer: council_public_payload,
        signature: Signature::try_new(&council_key, &authorization_digest)
            .wrap_err("sign Soracloud provider admission fixture")?
            .payload()
            .to_vec(),
    });
    let policy = ProviderAdmissionCouncilPolicy::new([council_public_payload], 1)?;
    let admission = AdmissionRegistry::from_envelopes(policy, [envelope])?;
    let mut cache = ProviderAdvertCache::new(
        vec![
            CapabilityType::ToriiGateway,
            CapabilityType::ChunkRangeFetch,
        ],
        Arc::new(admission),
    );
    cache
        .ingest(advert, issued_at.saturating_add(1))
        .map_err(|error| eyre::eyre!(error.to_string()))?;
    Ok(Arc::new(AsyncRwLock::new(cache)))
}

#[test]
fn remote_provider_advert_must_be_fresh_and_signature_valid() -> Result<()> {
    let provider_id = [0x91; 32];
    let cache = test_provider_cache("https://provider.example/", provider_id)?;
    let guard = cache
        .try_read()
        .expect("provider advert fixture cache is uncontended");
    let advert = guard
        .record_by_provider(&provider_id)
        .expect("provider advert fixture record")
        .advert();

    assert!(provider_advert_is_fresh(advert, advert.issued_at));
    assert!(provider_advert_is_fresh(
        advert,
        advert.expires_at.saturating_sub(1)
    ));
    assert!(!provider_advert_is_fresh(advert, advert.expires_at));

    let mut substituted = advert.clone();
    substituted.body.provider_id[0] ^= 0x01;
    assert!(!provider_advert_is_fresh(
        &substituted,
        substituted.issued_at
    ));
    Ok(())
}

fn ed25519_public_key_payload(public_key: &PublicKey) -> Result<[u8; 32]> {
    let (algorithm, payload) = public_key
        .try_to_bytes()
        .wrap_err("extract Soracloud provider Ed25519 public-key payload")?;
    if algorithm != Algorithm::Ed25519 {
        eyre::bail!("expected Ed25519 public key, got {algorithm}");
    }
    payload.try_into().wrap_err_with(|| {
        format!(
            "expected 32-byte Soracloud provider Ed25519 public key, got {} bytes",
            payload.len()
        )
    })
}

#[test]
fn ed25519_public_key_payload_rejects_non_ed25519_key() -> Result<()> {
    let private_key = PrivateKey::from_bytes(Algorithm::Secp256k1, &[0x13; 32])?;
    let public_key = PublicKey::from(private_key);

    let error = ed25519_public_key_payload(&public_key)
        .expect_err("secp256k1 provider key must be rejected");

    assert!(
        error
            .to_string()
            .contains("expected Ed25519 public key, got secp256k1")
    );
    Ok(())
}

fn approve_remote_hydration_sources(
    state: &Arc<State>,
    fixtures: &[RemoteManifestFixture],
) -> Result<()> {
    approve_remote_hydration_sources_with_status_and_finalization(
        state,
        fixtures,
        |fixture| ReplicationOrderStatus::Completed(fixture.issued_epoch + 1),
        |_| true,
    )
}

fn approve_remote_hydration_sources_with_status_and_finalization(
    state: &Arc<State>,
    fixtures: &[RemoteManifestFixture],
    status_for: impl Fn(&RemoteManifestFixture) -> ReplicationOrderStatus,
    finalized_for: impl Fn(&RemoteManifestFixture) -> bool,
) -> Result<()> {
    let view = state.view();
    let pricing = view.world().sorafs_pricing().clone();
    let next_height = NonZeroU64::new(
        u64::try_from(view.height())
            .unwrap_or(u64::MAX.saturating_sub(1))
            .saturating_add(1),
    )
    .expect("nonzero block height");
    let header = BlockHeader::new(next_height, view.latest_block_hash(), None, None, 0, 0);
    drop(view);

    let mut block = state.block(header);
    {
        let mut pin_manifests = block.world.pin_manifests_mut_for_testing().transaction();
        for fixture in fixtures {
            let policy = PinPolicy::default();
            let content_length = fixture.payload.len() as u64;
            let amount = pricing
                .public_pin_fee(
                    policy.storage_class,
                    content_length,
                    policy.min_replicas,
                    fixture.issued_epoch,
                    policy.retention_epoch,
                )
                .wrap_err("compute remote hydration fixture pin fee")?;
            let mut record = PinManifestRecord::new(
                fixture.manifest_digest,
                fixture.manifest_root_cid.clone(),
                fixed_chunker_handle(),
                fixture.chunk_digest_sha3_256,
                fixture.por_root,
                content_length,
                policy,
                (*ALICE_ID).clone(),
                fixture.issued_epoch,
                None,
                None,
                Metadata::default(),
            );
            record.record_pin_fee_payment(PinFeePayment {
                paid_by: (*ALICE_ID).clone(),
                fee_asset_id: state.gov.sorafs_pin_fee_asset_id.clone(),
                treasury_account_id: state.gov.sorafs_pin_fee_treasury_account.clone(),
                amount,
            });
            record.approve(fixture.issued_epoch, None);
            pin_manifests.insert(fixture.manifest_digest, record);
        }
        pin_manifests.apply();
    }
    {
        let mut replication_orders = block
            .world
            .replication_orders_mut_for_testing()
            .transaction();
        for fixture in fixtures {
            replication_orders.insert(
                fixture.order_id,
                ReplicationOrderRecord {
                    order_id: fixture.order_id,
                    manifest_digest: fixture.manifest_digest,
                    manifest_root_cid: fixture.manifest_root_cid.clone(),
                    issued_by: (*ALICE_ID).clone(),
                    issued_epoch: fixture.issued_epoch,
                    deadline_epoch: fixture.issued_epoch + 600,
                    canonical_order: fixture.canonical_order.clone(),
                    assignment_revision: 1,
                    provider_completions: vec![
                        iroha_data_model::sorafs::pin_registry::ReplicationOrderCompletionRecord {
                            provider_id:
                                iroha_data_model::sorafs::capacity::ProviderId::new(
                                    fixture.provider_id,
                            ),
                            completed_by: (*ALICE_ID).clone(),
                            completion_epoch: fixture.issued_epoch + 1,
                            assignment_revision: 1,
                            completion_authority: iroha_data_model::sorafs::pin_registry::ProviderIngestCompletionAuthorityV1::new(
                                (*ALICE_ID).clone(),
                                iroha_data_model::sorafs::pin_registry::ProviderIngestCompletionSignerPolicyV1 {
                                    policy_id: [0xA1; 32],
                                    revision: 1,
                                    predecessor_digest: None,
                                    policy_digest: [0xA2; 32],
                                },
                            ),
                            finalized_anchor: if finalized_for(fixture) {
                                iroha_data_model::sorafs::pin_registry::ProviderIngestFinalizedAnchorV1 {
                                    height: fixture.issued_epoch,
                                    block_hash: [0xA3; 32],
                                }
                            } else {
                                iroha_data_model::sorafs::pin_registry::ProviderIngestFinalizedAnchorV1 {
                                    height: 0,
                                    block_hash: [0; 32],
                                }
                            },
                        },
                    ],
                    status: status_for(fixture),
                },
            );
        }
        replication_orders.apply();
    }
    block.commit()?;
    Ok(())
}

fn test_runtime_manager_config(state_dir: PathBuf) -> SoracloudRuntimeManagerConfig {
    let mut runtime = iroha_config::parameters::actual::SoracloudRuntime {
        state_dir,
        ..Default::default()
    };
    runtime.inrou.enabled = true;
    SoracloudRuntimeManagerConfig::from_runtime_config(&runtime)
}

fn test_ivm_host(
    request: SoracloudOrderedMailboxExecutionRequest,
    temp_dir: &tempfile::TempDir,
) -> SoracloudIvmHost {
    let state_dir = temp_dir.path().to_path_buf();
    let egress = test_runtime_manager_config(state_dir.clone()).egress;
    SoracloudIvmHost::new(request, state_dir, egress, BTreeMap::new())
}

fn sample_ivm_host(
    bundle: &SoraDeploymentBundleV1,
    temp_dir: &tempfile::TempDir,
    handler_name: &str,
    payload_bytes: Vec<u8>,
) -> SoracloudIvmHost {
    test_ivm_host(
        sample_ordered_request(bundle, handler_name, payload_bytes),
        temp_dir,
    )
}

fn loopback_egress_test_ivm_host(
    request: SoracloudOrderedMailboxExecutionRequest,
    temp_dir: &tempfile::TempDir,
    rate_per_minute: u32,
    max_bytes_per_minute: u64,
) -> SoracloudIvmHost {
    let egress = iroha_config::parameters::actual::SoracloudRuntimeEgress {
        default_allow: false,
        allowed_hosts: vec!["127.0.0.1".to_owned()],
        rate_per_minute: std::num::NonZeroU32::new(rate_per_minute),
        max_bytes_per_minute: std::num::NonZeroU64::new(max_bytes_per_minute),
    };
    let state_dir = temp_dir.path().to_path_buf();
    SoracloudIvmHost::new(request, state_dir, egress, BTreeMap::new())
}

fn sample_loopback_egress_host(
    bundle: &SoraDeploymentBundleV1,
    temp_dir: &tempfile::TempDir,
    payload_bytes: Vec<u8>,
    rate_per_minute: u32,
    max_bytes_per_minute: u64,
) -> SoracloudIvmHost {
    loopback_egress_test_ivm_host(
        sample_ordered_request(bundle, "private_update", payload_bytes),
        temp_dir,
        rate_per_minute,
        max_bytes_per_minute,
    )
}

fn test_secret_envelope(ciphertext: &[u8], nonce: [u8; 4]) -> SecretEnvelopeV1 {
    SecretEnvelopeV1 {
        schema_version: SECRET_ENVELOPE_VERSION_V1,
        encryption: SecretEnvelopeEncryptionV1::ClientCiphertext,
        key_id: "kms/runtime/test".to_owned(),
        key_version: std::num::NonZeroU32::new(1).expect("non-zero"),
        nonce: nonce.to_vec(),
        ciphertext: ciphertext.to_vec(),
        commitment: Hash::new(ciphertext),
        aad_digest: None,
    }
}

fn test_service_secret_entry(
    ciphertext: &[u8],
    nonce: [u8; 4],
    last_update_sequence: u64,
) -> SoraServiceSecretEntryV1 {
    SoraServiceSecretEntryV1 {
        schema_version: iroha_data_model::soracloud::SORA_SERVICE_SECRET_ENTRY_VERSION_V1,
        secret_name: "db/password".to_owned(),
        envelope: test_secret_envelope(ciphertext, nonce),
        last_update_sequence,
    }
}

fn test_service_config_entry(
    config_name: &str,
    value_json: Json,
    last_update_sequence: u64,
) -> SoraServiceConfigEntryV1 {
    SoraServiceConfigEntryV1 {
        schema_version: iroha_data_model::soracloud::SORA_SERVICE_CONFIG_ENTRY_VERSION_V1,
        config_name: config_name.to_owned(),
        value_hash: Hash::new(value_json.get().as_bytes()),
        value_json,
        last_update_sequence,
    }
}

fn test_runtime_manager(
    temp_dir: &tempfile::TempDir,
    state: &Arc<State>,
) -> SoracloudRuntimeManager {
    let config = test_runtime_manager_config(temp_dir.path().to_path_buf());
    SoracloudRuntimeManager::new(config, Arc::clone(state))
}

fn test_local_runtime_manager(
    temp_dir: &tempfile::TempDir,
    state: &Arc<State>,
    local_peer_id: &str,
) -> SoracloudRuntimeManager {
    let config = test_runtime_manager_config(temp_dir.path().to_path_buf())
        .with_local_host_identity(ALICE_ID.clone(), local_peer_id);
    SoracloudRuntimeManager::new(config, Arc::clone(state))
}

fn test_runtime_handle(
    manager: &SoracloudRuntimeManager,
    state: Arc<State>,
) -> SoracloudRuntimeManagerHandle {
    SoracloudRuntimeManagerHandle {
        snapshot: Arc::clone(&manager.snapshot),
        config: Arc::new(manager.config.clone()),
        state_dir: Arc::new(manager.config.state_dir.clone()),
        state,
        hf_local_workers: Arc::clone(&manager.hf_local_workers),
        host_violation_reporter: Arc::clone(&manager.host_violation_reporter),
        mutation_sink: manager.mutation_sink.as_ref().map(Arc::clone),
        hf_inference_credential_provider: manager
            .hf_inference_credential_provider
            .as_ref()
            .map(Arc::clone),
        generated_hf_reconcile_attempts_ms: Arc::new(parking_lot::Mutex::new(BTreeMap::new())),
        ivm_runtime_cache: Arc::new(SoracloudPreparedRuntimeCache::from_config(&manager.config)),
    }
}

#[derive(Clone, Copy)]
enum IvmAuthoritativeFixture {
    None,
    Runtime,
    RuntimeWithSession,
}

struct IvmExecutionFixture {
    bundle: SoraDeploymentBundleV1,
    temp_dir: tempfile::TempDir,
    handle: SoracloudRuntimeManagerHandle,
}

fn ivm_execution_fixture(
    bundle: SoraDeploymentBundleV1,
    bundle_bytes: &[u8],
    first_artifact_payload: Option<&[u8]>,
    authoritative: IvmAuthoritativeFixture,
) -> Result<IvmExecutionFixture> {
    let mut state = test_state()?;
    let temp_dir = tempfile::tempdir()?;
    let artifacts_root = seed_bundle_cache(&temp_dir, &bundle, bundle_bytes)?;
    if let Some(payload) = first_artifact_payload {
        let artifact = &bundle.service.artifacts[0];
        fs::write(
            artifacts_root.join(hash_cache_name(artifact.artifact_hash)),
            payload,
        )?;
    }
    if !matches!(authoritative, IvmAuthoritativeFixture::None) {
        let world = test_world(&mut state);
        insert_service_runtime_fixture(world, &bundle);
        if matches!(authoritative, IvmAuthoritativeFixture::RuntimeWithSession) {
            world
                .soracloud_service_state_entries_mut_for_testing()
                .insert(
                    (
                        bundle.service.service_name.to_string(),
                        "session_store".to_owned(),
                        "/state/session/alice".to_owned(),
                    ),
                    sample_session_state_entry(&bundle),
                );
        }
    }
    let manager = test_runtime_manager(&temp_dir, &state);
    if !matches!(authoritative, IvmAuthoritativeFixture::None) {
        manager.reconcile_once()?;
    }
    let handle = test_runtime_handle(&manager, state);
    Ok(IvmExecutionFixture {
        bundle,
        temp_dir,
        handle,
    })
}

fn assert_cold_ivm_runtime_cache(stats: &SoracloudPreparedRuntimeStats) {
    assert_eq!(
        [
            stats.artifact_reads,
            stats.artifact_hashes,
            stats.contract_preparations,
            stats.runtime_allocations,
            stats.prepared_loads,
            stats.template_builds,
            stats.runtime_reuses,
        ],
        [1, 1, 1, 1, 1, 1, 0]
    );
    assert_eq!(stats.idle_runtimes, 1);
}

fn assert_warm_ivm_runtime_cache(
    warm: &SoracloudPreparedRuntimeStats,
    cold: &SoracloudPreparedRuntimeStats,
) {
    assert_eq!(
        [
            warm.artifact_reads,
            warm.artifact_hashes,
            warm.contract_preparations,
            warm.runtime_allocations,
            warm.prepared_loads,
            warm.template_builds,
        ],
        [
            cold.artifact_reads,
            cold.artifact_hashes,
            cold.contract_preparations,
            cold.runtime_allocations,
            cold.prepared_loads,
            cold.template_builds,
        ]
    );
    assert_eq!(
        [warm.runtime_reuses, warm.dirty_resets, warm.runtime_returns],
        [1, 2, 2]
    );
    assert_eq!(warm.idle_runtimes, 1);
}

fn assert_json_str(value: &norito::json::Value, key: &str, expected: &str) {
    let actual = value.get(key).and_then(norito::json::Value::as_str);
    assert_eq!(actual, Some(expected));
}

fn assert_json_u64(value: &norito::json::Value, key: &str, expected: u64) {
    let actual = value.get(key).and_then(norito::json::Value::as_u64);
    assert_eq!(actual, Some(expected));
}

fn assert_json_bool(value: &norito::json::Value, key: &str, expected: bool) {
    let actual = value.get(key).and_then(norito::json::Value::as_bool);
    assert_eq!(actual, Some(expected));
}

fn assert_json_map_str(map: &norito::json::Map, key: &str, expected: &str) {
    let actual = map.get(key).and_then(norito::json::Value::as_str);
    assert_eq!(actual, Some(expected));
}

fn assert_json_map_u64(map: &norito::json::Map, key: &str, expected: u64) {
    let actual = map.get(key).and_then(norito::json::Value::as_u64);
    assert_eq!(actual, Some(expected));
}

fn web_portal_plan<'a>(
    snapshot: &'a SoracloudRuntimeSnapshot,
    service_version: &str,
    missing: &str,
) -> &'a SoracloudRuntimeServicePlan {
    snapshot
        .services
        .get("web_portal")
        .and_then(|versions| versions.get(service_version))
        .expect(missing)
}

#[derive(Default)]
struct RecordingRuntimeMutationSink {
    instructions: parking_lot::Mutex<Vec<InstructionBox>>,
}

impl RecordingRuntimeMutationSink {
    fn submitted<T: Clone + 'static>(&self) -> Vec<T> {
        self.instructions
            .lock()
            .iter()
            .filter_map(|instruction| {
                iroha_data_model::isi::Instruction::as_any(instruction)
                    .downcast_ref::<T>()
                    .cloned()
            })
            .collect()
    }

    fn submitted_count<T: 'static>(&self) -> usize {
        self.instructions
            .lock()
            .iter()
            .filter(|instruction| {
                iroha_data_model::isi::Instruction::as_any(*instruction)
                    .downcast_ref::<T>()
                    .is_some()
            })
            .count()
    }

    #[allow(dead_code)]
    fn submitted_inrou_host_capabilities(
        &self,
    ) -> Vec<iroha_data_model::isi::soracloud::AdvertiseSoracloudInrouHost> {
        self.submitted()
    }

    fn submitted_inrou_replica_runtime_states(
        &self,
    ) -> Vec<iroha_data_model::isi::soracloud::SetSoracloudInrouReplicaRuntimeState> {
        self.submitted()
    }

    fn submitted_service_lease_usage(
        &self,
    ) -> Vec<iroha_data_model::isi::soracloud::ReportSoracloudServiceLeaseUsage> {
        self.submitted()
    }

    fn submitted_violation_reports(
        &self,
    ) -> Vec<iroha_data_model::isi::soracloud::ReportSoracloudModelHostViolation> {
        self.submitted()
    }

    fn submitted_model_host_heartbeats(
        &self,
    ) -> Vec<iroha_data_model::isi::soracloud::HeartbeatSoracloudModelHost> {
        self.submitted()
    }

    fn submitted_model_host_reconciles(&self) -> usize {
        self.submitted_count::<iroha_data_model::isi::soracloud::ReconcileSoracloudModelHosts>()
    }

    #[allow(dead_code)]
    fn submitted_inrou_placement_reconciles(&self) -> usize {
        self.submitted_count::<iroha_data_model::isi::soracloud::ReconcileSoracloudInrouPlacements>(
        )
    }
}

impl SoracloudRuntimeMutationSink for RecordingRuntimeMutationSink {
    fn submit_instruction(
        &self,
        instruction: InstructionBox,
        _endpoint: &'static str,
    ) -> eyre::Result<()> {
        self.instructions.lock().push(instruction);
        Ok(())
    }

    fn submit_model_host_heartbeat(
        &self,
        validator_account_id: &AccountId,
        heartbeat_expires_at_ms: u64,
    ) -> eyre::Result<()> {
        let payload = encode_model_host_heartbeat_provenance_payload(
            validator_account_id,
            heartbeat_expires_at_ms,
        )?;
        self.instructions.lock().push(InstructionBox::from(
            iroha_data_model::isi::soracloud::HeartbeatSoracloudModelHost {
                validator_account_id: validator_account_id.clone(),
                heartbeat_expires_at_ms,
                provenance: ManifestProvenance {
                    signer: ALICE_KEYPAIR.public_key().clone(),
                    signature: sign_soracloud_runtime_provenance(
                        &ALICE_KEYPAIR,
                        &payload,
                        "sign test model host heartbeat provenance",
                    )?,
                },
            },
        ));
        Ok(())
    }

    fn submit_inrou_host_capability(
        &self,
        capability: &SoraInrouHostCapabilityRecordV1,
    ) -> eyre::Result<()> {
        let payload = encode_inrou_host_advertise_provenance_payload(capability)?;
        self.instructions.lock().push(InstructionBox::from(
            iroha_data_model::isi::soracloud::AdvertiseSoracloudInrouHost {
                capability: capability.clone(),
                provenance: ManifestProvenance {
                    signer: ALICE_KEYPAIR.public_key().clone(),
                    signature: sign_soracloud_runtime_provenance(
                        &ALICE_KEYPAIR,
                        &payload,
                        "sign test Inrou host advert provenance",
                    )?,
                },
            },
        ));
        Ok(())
    }
}

fn mutation_test_manager(
    state: &Arc<State>,
    local_peer_id: &str,
) -> (Arc<RecordingRuntimeMutationSink>, SoracloudRuntimeManager) {
    let mutation_sink = Arc::new(RecordingRuntimeMutationSink::default());
    let manager = SoracloudRuntimeManager::new(
        test_runtime_manager_config(PathBuf::from("/tmp/test-soracloud-runtime"))
            .with_local_host_identity(ALICE_ID.clone(), local_peer_id),
        Arc::clone(state),
    )
    .with_mutation_sink(mutation_sink.clone());
    (mutation_sink, manager)
}

fn proxy_only_refresh_test_manager(
    local_peer_id: &str,
) -> (
    Arc<State>,
    Arc<RecordingRuntimeMutationSink>,
    SoracloudRuntimeManager,
) {
    let mut config = test_runtime_manager_config(PathBuf::from("/tmp/test-soracloud-runtime"));
    config.inrou.proxy_only = true;
    let state = test_state().expect("test state");
    let mutation_sink = Arc::new(RecordingRuntimeMutationSink::default());
    let manager = SoracloudRuntimeManager::new(
        config.with_local_host_identity(ALICE_ID.clone(), local_peer_id),
        Arc::clone(&state),
    )
    .with_mutation_sink(mutation_sink.clone());
    (state, mutation_sink, manager)
}

#[derive(Clone)]
struct GeneratedHfServiceFixture {
    source_id: Hash,
    pool_id: Hash,
    bundle: SoraDeploymentBundleV1,
}

struct HfLeaseFixture<'a> {
    source_id: Hash,
    pool_id: Hash,
    repo_id: &'a str,
    resolved_revision: &'a str,
    model_name: &'a str,
    normalized_runtime_hash: Hash,
    lease_asset_definition_id: AssetDefinitionId,
    apartment_bindings: BTreeSet<String>,
}

const HF_PRIMARY: SoraHfPlacementHostRoleV1 = SoraHfPlacementHostRoleV1::Primary;
const HF_REPLICA: SoraHfPlacementHostRoleV1 = SoraHfPlacementHostRoleV1::Replica;
const HF_WARM: SoraHfPlacementHostStatusV1 = SoraHfPlacementHostStatusV1::Warm;
const HF_WARMING: SoraHfPlacementHostStatusV1 = SoraHfPlacementHostStatusV1::Warming;

fn insert_hf_lease_fixture(
    world: &mut World,
    bundle: &SoraDeploymentBundleV1,
    fixture: HfLeaseFixture<'_>,
) {
    let HfLeaseFixture {
        source_id,
        pool_id,
        repo_id,
        resolved_revision,
        model_name,
        normalized_runtime_hash,
        lease_asset_definition_id,
        apartment_bindings,
    } = fixture;
    world.soracloud_hf_sources_mut_for_testing().insert(
        source_id,
        SoraHfSourceRecordV1 {
            schema_version: SORA_HF_SOURCE_RECORD_VERSION_V1,
            source_id,
            repo_id: repo_id.to_owned(),
            resolved_revision: resolved_revision.to_owned(),
            model_name: model_name.to_owned(),
            adapter_id: "hf.shared.v1".to_owned(),
            normalized_runtime_hash,
            resource_profile: Some(sample_hf_resource_profile_for_tests()),
            status: SoraHfSourceStatusV1::PendingImport,
            created_at_ms: 10,
            updated_at_ms: 20,
            last_error: None,
        },
    );
    world
        .soracloud_hf_shared_lease_pools_mut_for_testing()
        .insert(
            pool_id,
            SoraHfSharedLeasePoolV1 {
                schema_version: SORA_HF_SHARED_LEASE_POOL_VERSION_V1,
                pool_id,
                source_id,
                storage_class: iroha_data_model::sorafs::pin_registry::StorageClass::Warm,
                lease_asset_definition_id,
                base_fee: "0.00001".parse().expect("base fee"),
                lease_term_ms: 60_000,
                window_started_at_ms: 10,
                window_expires_at_ms: 60_010,
                active_member_count: 1,
                status: SoraHfSharedLeaseStatusV1::Active,
                queued_next_window: None,
            },
        );
    world
        .soracloud_hf_shared_lease_members_mut_for_testing()
        .insert(
            (pool_id.to_string(), ALICE_ID.to_string()),
            SoraHfSharedLeaseMemberV1 {
                schema_version: SORA_HF_SHARED_LEASE_MEMBER_VERSION_V1,
                pool_id,
                source_id,
                account_id: ALICE_ID.clone(),
                status: SoraHfSharedLeaseMemberStatusV1::Active,
                joined_at_ms: 10,
                updated_at_ms: 20,
                total_paid: "0.00001".parse().expect("total paid"),
                total_refunded: Quantity::zero(),
                last_charge: "0.00001".parse().expect("last charge"),
                total_compute_paid: Quantity::zero(),
                total_compute_refunded: Quantity::zero(),
                last_compute_charge: Quantity::zero(),
                service_bindings: BTreeSet::from([bundle.service.service_name.to_string()]),
                apartment_bindings,
            },
        );
}

impl GeneratedHfServiceFixture {
    fn gpt2(state: &mut Arc<State>, service_name: &str) -> Result<Self> {
        let source_id = Hash::new(format!("generated-hf-source:{service_name}").as_bytes());
        let pool_id = Hash::new(format!("generated-hf-pool:{service_name}").as_bytes());
        let lease_asset_definition_id = AssetDefinitionId::from_uuid_bytes([
            0x55, 0x0e, 0x84, 0x00, 0xe2, 0x9b, 0x41, 0xd4, 0xa7, 0x16, 0x44, 0x66, 0x55, 0x44,
            0x00, 0x09,
        ])
        .expect("fixture asset definition");
        let bundle = iroha_core::soracloud_runtime::build_soracloud_hf_generated_service_bundle(
            service_name.parse().expect("valid generated service name"),
            &source_id.to_string(),
            "openai-community/gpt2",
            "main",
            "gpt2",
        );
        let world = &mut Arc::get_mut(state).expect("unique test state").world;
        insert_service_deployment_fixture(world, &bundle);
        insert_hf_lease_fixture(
            world,
            &bundle,
            HfLeaseFixture {
                source_id,
                pool_id,
                repo_id: "openai-community/gpt2",
                resolved_revision: "main",
                model_name: "gpt2",
                normalized_runtime_hash: Hash::new(
                    format!("generated-hf-runtime:{service_name}").as_bytes(),
                ),
                lease_asset_definition_id,
                apartment_bindings: BTreeSet::new(),
            },
        );
        Ok(Self {
            source_id,
            pool_id,
            bundle,
        })
    }

    fn make_public(&self, state: &mut Arc<State>) {
        let key = (
            self.bundle.service.service_name.to_string(),
            self.bundle.service.service_version.clone(),
        );
        let revisions = Arc::get_mut(state)
            .expect("unique test state")
            .world
            .soracloud_service_revisions_mut_for_testing();
        let mut bundle = revisions
            .view()
            .get(&key)
            .cloned()
            .expect("generated HF fixture bundle should exist");
        bundle
            .service
            .route
            .as_mut()
            .expect("generated HF fixture route")
            .visibility = SoraRouteVisibilityV1::Public;
        revisions.insert(key, bundle);
    }

    fn place(
        &self,
        state: &mut Arc<State>,
        role: SoraHfPlacementHostRoleV1,
        status: SoraHfPlacementHostStatusV1,
        local_peer_id: &str,
    ) -> Hash {
        let placement_id = Hash::new(
            format!(
                "generated-hf-placement:{}",
                self.bundle.service.service_name
            )
            .as_bytes(),
        );
        let mut assigned_hosts = Vec::new();
        if role == HF_REPLICA {
            assigned_hosts.push(SoraHfPlacementHostAssignmentV1 {
                validator_account_id: BOB_ID.clone(),
                peer_id: "12D3KooWGeneratedHfFixturePrimary".to_owned(),
                role: HF_PRIMARY,
                status: HF_WARM,
                host_class: "cpu.large".to_owned(),
            });
        }
        assigned_hosts.push(SoraHfPlacementHostAssignmentV1 {
            validator_account_id: ALICE_ID.clone(),
            peer_id: local_peer_id.to_owned(),
            role,
            status,
            host_class: "cpu.large".to_owned(),
        });
        if role == HF_PRIMARY {
            assigned_hosts.push(SoraHfPlacementHostAssignmentV1 {
                validator_account_id: BOB_ID.clone(),
                peer_id: "12D3KooWGeneratedHfFixtureReplica".to_owned(),
                role: HF_REPLICA,
                status: HF_WARM,
                host_class: "cpu.large".to_owned(),
            });
        }
        Arc::get_mut(state)
            .expect("unique test state")
            .world
            .soracloud_hf_placements_mut_for_testing()
            .insert(
                self.pool_id,
                SoraHfPlacementRecordV1 {
                    schema_version: SORA_HF_PLACEMENT_RECORD_VERSION_V1,
                    placement_id,
                    source_id: self.source_id,
                    pool_id: self.pool_id,
                    status: if role == HF_PRIMARY && status == HF_WARM {
                        SoraHfPlacementStatusV1::Ready
                    } else {
                        SoraHfPlacementStatusV1::Degraded
                    },
                    selection_seed_hash: Hash::new(
                        format!(
                            "generated-hf-placement-seed:{}",
                            self.bundle.service.service_name
                        )
                        .as_bytes(),
                    ),
                    resource_profile: sample_hf_resource_profile_for_tests(),
                    eligible_validator_count: u32::try_from(assigned_hosts.len())
                        .expect("assigned host count fits in u32"),
                    adaptive_target_host_count: u16::try_from(assigned_hosts.len())
                        .expect("assigned host count fits in u16"),
                    assigned_hosts,
                    total_reservation_fee: "0.00002".parse().expect("total reservation fee"),
                    last_rebalance_at_ms: 20,
                    last_error: None,
                },
            );
        placement_id
    }
}

fn generated_hf_infer_request(
    fixture: &GeneratedHfServiceFixture,
    request_body: Vec<u8>,
    commitment_preimage: &[u8],
) -> SoracloudLocalReadRequest {
    SoracloudLocalReadRequest {
        observed_height: 0,
        observed_block_hash: None,
        service_name: fixture.bundle.service.service_name.to_string(),
        service_version: fixture.bundle.service.service_version.clone(),
        handler_name: "infer".to_owned(),
        handler_class: iroha_core::soracloud_runtime::SoracloudLocalReadKind::Query,
        request_method: "POST".to_owned(),
        request_path: "/infer".to_owned(),
        handler_path: "/infer".to_owned(),
        request_query: None,
        request_headers: BTreeMap::new(),
        request_body,
        request_commitment: Hash::new(commitment_preimage),
    }
}

fn generated_hf_json_infer_request(
    fixture: &GeneratedHfServiceFixture,
    request_body: Vec<u8>,
    commitment_preimage: &[u8],
) -> SoracloudLocalReadRequest {
    let mut request = generated_hf_infer_request(fixture, request_body, commitment_preimage);
    request.request_headers =
        BTreeMap::from([("content-type".to_owned(), "application/json".to_owned())]);
    request
}

fn assign_fixture_artifact_hashes(
    bundle: &mut SoraDeploymentBundleV1,
    bundle_bytes: &[u8],
    label: &str,
) -> Vec<Vec<u8>> {
    let service_name = bundle.service.service_name.to_string();
    bundle.container.bundle_hash = Hash::new(bundle_bytes);
    let mut payloads = Vec::with_capacity(bundle.service.artifacts.len());
    for (index, artifact) in bundle.service.artifacts.iter_mut().enumerate() {
        let payload =
            format!("{label}:{service_name}:{index}:{}", artifact.artifact_path).into_bytes();
        artifact.artifact_hash = Hash::new(&payload);
        payloads.push(payload);
    }
    payloads
}

fn set_generated_hf_primary_assignment_status(
    state: &mut Arc<State>,
    fixture: &GeneratedHfServiceFixture,
    primary_status: SoraHfPlacementHostStatusV1,
) {
    let placements = Arc::get_mut(state)
        .expect("unique test state")
        .world
        .soracloud_hf_placements_mut_for_testing();
    let mut placement = placements
        .view()
        .get(&fixture.pool_id)
        .cloned()
        .expect("generated HF placement fixture");
    for assignment in &mut placement.assigned_hosts {
        if assignment.role == SoraHfPlacementHostRoleV1::Primary {
            assignment.status = primary_status;
        }
    }
    placement.status = if primary_status == SoraHfPlacementHostStatusV1::Warm {
        SoraHfPlacementStatusV1::Ready
    } else {
        SoraHfPlacementStatusV1::Degraded
    };
    placements.insert(fixture.pool_id, placement);
}

fn insert_local_model_host_capability_fixture(
    state: &mut Arc<State>,
    validator_account_id: &AccountId,
    peer_id: &str,
    heartbeat_expires_at_ms: u64,
) {
    Arc::get_mut(state)
        .expect("unique test state")
        .world
        .soracloud_model_host_capabilities_mut_for_testing()
        .insert(
            validator_account_id.clone(),
            SoraModelHostCapabilityRecordV1 {
                schema_version: SORA_MODEL_HOST_CAPABILITY_RECORD_VERSION_V1,
                validator_account_id: validator_account_id.clone(),
                peer_id: peer_id.to_owned(),
                supported_backends: BTreeSet::from([SoraHfBackendFamilyV1::Transformers]),
                supported_formats: BTreeSet::from([SoraHfModelFormatV1::Safetensors]),
                max_model_bytes: 8 * 1024 * 1024 * 1024,
                max_disk_cache_bytes: 32 * 1024 * 1024 * 1024,
                max_ram_bytes: 32 * 1024 * 1024 * 1024,
                max_vram_bytes: 0,
                max_concurrent_resident_models: 2,
                host_class: "cpu.large".to_owned(),
                advertised_at_ms: 10,
                heartbeat_expires_at_ms,
            },
        );
}

fn seed_bundle_cache(
    temp_dir: &tempfile::TempDir,
    bundle: &SoraDeploymentBundleV1,
    bundle_bytes: &[u8],
) -> Result<PathBuf> {
    let artifacts_root = temp_dir.path().join("artifacts");
    fs::create_dir_all(&artifacts_root)?;
    fs::write(
        artifacts_root.join(hash_cache_name(bundle.container.bundle_hash)),
        bundle_bytes,
    )?;
    Ok(artifacts_root)
}

fn seed_fixture_artifact_cache(
    temp_dir: &tempfile::TempDir,
    bundle: &SoraDeploymentBundleV1,
    bundle_bytes: &[u8],
    artifact_payloads: &[Vec<u8>],
) -> Result<PathBuf> {
    let artifacts_root = seed_bundle_cache(temp_dir, bundle, bundle_bytes)?;
    for (artifact, payload) in bundle.service.artifacts.iter().zip(artifact_payloads) {
        fs::write(
            artifacts_root.join(hash_cache_name(artifact.artifact_hash)),
            payload,
        )?;
    }
    Ok(artifacts_root)
}

fn test_sorafs_node(temp_dir: &tempfile::TempDir) -> NodeHandle {
    NodeHandle::new(
        StorageConfig::builder()
            .enabled(true)
            .data_dir(temp_dir.path().join("sorafs-storage"))
            .build(),
    )
}

fn build_sorafs_manifest(payload: &[u8]) -> Result<(CarBuildPlan, sorafs_manifest::ManifestV1)> {
    let plan = CarBuildPlan::single_file(payload)?;
    let manifest = build_sorafs_manifest_from_plan(&plan, payload)?;
    Ok((plan, manifest))
}

fn build_sorafs_manifest_from_plan(
    plan: &CarBuildPlan,
    payload: &[u8],
) -> Result<sorafs_manifest::ManifestV1> {
    let stats = CarWriter::new(plan, payload)?.write_to(io::sink())?;
    let por_root = sorafs_car::compute_por_root(payload, plan)?;
    Ok(ManifestBuilder::new()
        .root_cid(
            stats
                .root_cids
                .first()
                .cloned()
                .ok_or_else(|| eyre::eyre!("fixture CAR writer produced no root CID"))?,
        )
        .dag_codec(DagCodecId(stats.dag_codec))
        .chunking_from_profile(plan.chunk_profile, BLAKE3_256_MULTIHASH_CODE)
        .chunk_digest_sha3_256(compute_chunk_plan_digest_sha3(&plan.chunks))
        .por_root(por_root)
        .content_length(plan.content_length)
        .car_digest(*stats.car_archive_digest.as_bytes())
        .car_size(stats.car_size)
        .pin_policy(ManifestPinPolicy {
            min_replicas: 1,
            storage_class: sorafs_manifest::StorageClass::Warm,
            retention_epoch: u64::MAX,
        })
        .build()?)
}

fn ingest_sorafs_payload(node: &NodeHandle, payload: &[u8]) -> Result<StoredManifest> {
    let (plan, manifest) = build_sorafs_manifest(payload)?;
    let mut reader = payload;
    let manifest_id = node.ingest_manifest(&manifest, &plan, &mut reader)?;
    node.manifest_metadata(&manifest_id).map_err(Into::into)
}

fn approve_sorafs_manifests(state: &Arc<State>, manifests: &[StoredManifest]) -> Result<()> {
    let view = state.view();
    let pricing = view.world().sorafs_pricing().clone();
    let next_height = NonZeroU64::new(
        u64::try_from(view.height())
            .unwrap_or(u64::MAX.saturating_sub(1))
            .saturating_add(1),
    )
    .expect("nonzero block height");
    let header = BlockHeader::new(next_height, view.latest_block_hash(), None, None, 0, 0);
    drop(view);

    let mut block = state.block(header);
    let mut pin_manifests = block.world.pin_manifests_mut_for_testing().transaction();
    for manifest in manifests {
        let canonical_manifest = manifest.load_manifest()?;
        let digest = ManifestDigest::new(*manifest.manifest_digest());
        let policy = PinPolicy::default();
        let submitted_epoch = 1;
        let content_length = canonical_manifest.content_length;
        let amount = pricing
            .public_pin_fee(
                policy.storage_class,
                content_length,
                policy.min_replicas,
                submitted_epoch,
                policy.retention_epoch,
            )
            .wrap_err("compute SoraFS fixture pin fee")?;
        let mut record = PinManifestRecord::new(
            ManifestDigest::new(*manifest.manifest_digest()),
            ManifestRootCid::try_from_slice(manifest.manifest_cid())?,
            ChunkerProfileHandle {
                profile_id: 1,
                namespace: "sorafs".to_owned(),
                name: "sf1".to_owned(),
                semver: "1.0.0".to_owned(),
                multihash_code: BLAKE3_256_MULTIHASH_CODE,
            },
            canonical_manifest.chunk_digest_sha3_256,
            canonical_manifest.por_root,
            content_length,
            policy,
            (*ALICE_ID).clone(),
            submitted_epoch,
            None,
            None,
            Metadata::default(),
        );
        record.record_pin_fee_payment(PinFeePayment {
            paid_by: (*ALICE_ID).clone(),
            fee_asset_id: state.gov.sorafs_pin_fee_asset_id.clone(),
            treasury_account_id: state.gov.sorafs_pin_fee_treasury_account.clone(),
            amount,
        });
        record.approve(submitted_epoch, None);
        pin_manifests.insert(digest, record);
    }
    pin_manifests.apply();
    block.commit()?;
    Ok(())
}

#[test]
fn manager_config_uses_explicit_soracloud_runtime_settings() {
    let runtime = iroha_config::parameters::actual::SoracloudRuntime {
        production_mode: true,
        state_dir: PathBuf::from("/tmp/iroha-soracloud-runtime-config"),
        reconcile_interval: Duration::from_secs(17),
        hydration_concurrency: std::num::NonZeroUsize::new(9)
            .expect("nonzero hydration concurrency"),
        cache_budgets: iroha_config::parameters::actual::SoracloudRuntimeCacheBudgets {
            bundle_bytes: std::num::NonZeroU64::new(1_024).expect("nonzero"),
            static_asset_bytes: std::num::NonZeroU64::new(2_048).expect("nonzero"),
            journal_bytes: std::num::NonZeroU64::new(3_072).expect("nonzero"),
            checkpoint_bytes: std::num::NonZeroU64::new(4_096).expect("nonzero"),
            model_artifact_bytes: std::num::NonZeroU64::new(5_120).expect("nonzero"),
            model_weight_bytes: std::num::NonZeroU64::new(6_144).expect("nonzero"),
        },
        inrou: iroha_config::parameters::actual::SoracloudRuntimeInrou {
            max_concurrent_vms: std::num::NonZeroUsize::new(2).expect("nonzero concurrent vms"),
            enabled: true,
            bundle_archive_max_compressed_bytes: std::num::NonZeroU64::new(8_192)
                .expect("nonzero compressed archive bound"),
            bundle_archive_max_decoded_bytes: std::num::NonZeroU64::new(32_768)
                .expect("nonzero decoded archive bound"),
            bundle_archive_max_entries: std::num::NonZeroU32::new(17)
                .expect("nonzero archive entry bound"),
            bundle_archive_max_file_bytes: std::num::NonZeroU64::new(16_384)
                .expect("nonzero archive file bound"),
            bundle_archive_max_total_file_bytes: std::num::NonZeroU64::new(24_576)
                .expect("nonzero archive total-file bound"),
            start_grace: Duration::from_secs(11),
            stop_grace: Duration::from_secs(13),
            proxy_only: false,
        },
        submission: iroha_config::parameters::actual::SoracloudRuntimeSubmission {
            fee_payer: iroha_config::parameters::actual::SoracloudRuntimeFeePayer::Authority,
            signer: Some(
                iroha_config::parameters::actual::SoracloudRuntimeMutationSignerBinding {
                    handle: "hsm://soracloud/runtime-primary".to_owned(),
                    authority: AccountId::new(ALICE_KEYPAIR.public_key().clone()),
                    algorithm: iroha_crypto::Algorithm::Ed25519,
                    public_key: ALICE_KEYPAIR.public_key().clone(),
                    revision: 7,
                    policy_digest: [0xA7; 32],
                },
            ),
        },
        egress: iroha_config::parameters::actual::SoracloudRuntimeEgress {
            default_allow: false,
            allowed_hosts: vec!["cdn.sora.test".to_string()],
            rate_per_minute: std::num::NonZeroU32::new(120),
            max_bytes_per_minute: std::num::NonZeroU64::new(262_144),
        },
        hf: iroha_config::parameters::actual::SoracloudRuntimeHuggingFace {
            hub_base_url: "https://models.sora.test".to_owned(),
            api_base_url: "https://models.sora.test/api".to_owned(),
            inference_base_url: "https://inference.sora.test/models".to_owned(),
            request_timeout: Duration::from_secs(9),
            local_execution_enabled: false,
            local_runner_program: "python3.12".to_owned(),
            local_runner_timeout: Duration::from_secs(45),
            model_host_heartbeat_ttl: Duration::from_secs(30),
            allow_inference_bridge_fallback: false,
            import_max_files: 12,
            import_max_file_bytes: 32 * 1024 * 1024,
            import_max_total_bytes: 256 * 1024 * 1024,
            model_info_max_response_bytes: 4 * 1024 * 1024,
            inference_max_response_bytes: 16 * 1024 * 1024,
            import_file_allowlist: vec!["config.json".to_owned(), "*.safetensors".to_owned()],
            inference_credential_provider: Some(test_hf_credential_provider_binding()),
        },
    };

    let manager = SoracloudRuntimeManagerConfig::from_runtime_config(&runtime);
    assert_eq!(manager.state_dir, runtime.state_dir);
    assert_eq!(manager.production_mode, runtime.production_mode);
    assert_eq!(manager.reconcile_interval, runtime.reconcile_interval);
    assert_eq!(manager.hydration_concurrency, runtime.hydration_concurrency);
    assert_eq!(manager.cache_budgets, runtime.cache_budgets);
    assert_eq!(manager.inrou, runtime.inrou);
    assert_eq!(manager.submission, runtime.submission);
    assert_eq!(manager.egress, runtime.egress);
    assert_eq!(manager.hf, runtime.hf);
}

#[test]
#[should_panic(expected = "egress.default_allow = false")]
fn manager_config_rejects_unsafe_direct_actual_production_posture() {
    let mut runtime = iroha_config::parameters::actual::SoracloudRuntime {
        production_mode: true,
        ..Default::default()
    };
    runtime.inrou.enabled = true;
    runtime.egress.default_allow = true;
    runtime.egress.rate_per_minute = std::num::NonZeroU32::new(60);
    runtime.egress.max_bytes_per_minute = std::num::NonZeroU64::new(1_048_576);

    let _ = SoracloudRuntimeManagerConfig::from_runtime_config(&runtime);
}

#[test]
#[should_panic(expected = "bundle_archive_max_compressed_bytes exceeds its hard ceiling")]
fn manager_config_rejects_direct_actual_archive_limit_above_hard_ceiling() {
    let mut runtime = iroha_config::parameters::actual::SoracloudRuntime::default();
    runtime.production_mode = true;
    runtime.inrou.bundle_archive_max_compressed_bytes = std::num::NonZeroU64::new(
        iroha_config::parameters::defaults::soracloud_runtime::INROU_BUNDLE_ARCHIVE_MAX_COMPRESSED_BYTES_LIMIT
            + 1,
    )
    .expect("hard ceiling plus one is nonzero");

    let _ = SoracloudRuntimeManagerConfig::from_runtime_config(&runtime);
}

#[test]
fn inrou_archive_protocol_ceilings_match_config_hard_ceilings() {
    use iroha_config::parameters::defaults::soracloud_runtime as config_limits;
    use sorafs_car::bundle_archive::{
        BUNDLE_ARCHIVE_PROTOCOL_MAX_COMPRESSED_BYTES, BUNDLE_ARCHIVE_PROTOCOL_MAX_DECODED_BYTES,
        BUNDLE_ARCHIVE_PROTOCOL_MAX_ENTRIES, BUNDLE_ARCHIVE_PROTOCOL_MAX_FILE_BYTES,
        BUNDLE_ARCHIVE_PROTOCOL_MAX_TOTAL_FILE_BYTES,
    };

    assert_eq!(
        config_limits::INROU_BUNDLE_ARCHIVE_MAX_COMPRESSED_BYTES_LIMIT,
        BUNDLE_ARCHIVE_PROTOCOL_MAX_COMPRESSED_BYTES
    );
    assert_eq!(
        config_limits::INROU_BUNDLE_ARCHIVE_MAX_DECODED_BYTES_LIMIT,
        BUNDLE_ARCHIVE_PROTOCOL_MAX_DECODED_BYTES
    );
    assert_eq!(
        config_limits::INROU_BUNDLE_ARCHIVE_MAX_ENTRIES_LIMIT,
        BUNDLE_ARCHIVE_PROTOCOL_MAX_ENTRIES
    );
    assert_eq!(
        config_limits::INROU_BUNDLE_ARCHIVE_MAX_FILE_BYTES_LIMIT,
        BUNDLE_ARCHIVE_PROTOCOL_MAX_FILE_BYTES
    );
    assert_eq!(
        config_limits::INROU_BUNDLE_ARCHIVE_MAX_TOTAL_FILE_BYTES_LIMIT,
        BUNDLE_ARCHIVE_PROTOCOL_MAX_TOTAL_FILE_BYTES
    );
}

#[test]
fn inrou_archive_limits_use_the_tighter_bundle_cache_bound() {
    let mut config = iroha_config::parameters::actual::SoracloudRuntimeInrou::default();
    config.bundle_archive_max_compressed_bytes =
        std::num::NonZeroU64::new(8_192).expect("nonzero archive bound");

    assert_eq!(
        inrou_bundle_archive_limits(&config, 4_096).max_compressed_bytes,
        4_096
    );
    assert_eq!(
        inrou_bundle_archive_limits(&config, 16_384).max_compressed_bytes,
        8_192
    );
}

#[test]
fn hosted_http_concurrency_limit_uses_inrou_vm_budget() {
    let mut config =
        test_runtime_manager_config(PathBuf::from("/tmp/test-soracloud-runtime-limit"));
    config.inrou.max_concurrent_vms =
        std::num::NonZeroUsize::new(2).expect("nonzero inrou vm limit");
    let manager = SoracloudRuntimeManager::new(config, test_state().expect("test state"));

    assert_eq!(manager.hosted_http_concurrency_limit(), 2);
}

#[test]
fn proxy_only_inrou_host_advertises_zero_capacity() {
    let mut config =
        test_runtime_manager_config(PathBuf::from("/tmp/test-soracloud-runtime-proxy-only"));
    config.inrou.proxy_only = true;
    config.inrou.max_concurrent_vms =
        std::num::NonZeroUsize::new(7).expect("nonzero inrou vm limit");
    config =
        config.with_local_host_identity(ALICE_ID.clone(), "12D3KooWProxyOnlyRuntimeHostAdvert");
    let manager = SoracloudRuntimeManager::new(config, test_state().expect("test state"));

    assert_eq!(manager.hosted_http_concurrency_limit(), 0);
    let (capability, auto_proxy_only) = manager
        .build_local_inrou_host_capability_record(123)
        .expect("host identity configured");
    assert!(!auto_proxy_only);
    assert!(capability.proxy_only);
    assert_eq!(capability.max_hosted_replica_capacity, 0);
    assert_eq!(capability.max_cpu_millis, 0);
    assert_eq!(capability.max_memory_bytes, 0);
    assert_eq!(capability.max_storage_bytes, 0);
}

#[test]
fn disabled_inrou_host_does_not_advertise_or_host() {
    let mut config =
        test_runtime_manager_config(PathBuf::from("/tmp/test-soracloud-runtime-disabled"));
    config.inrou.enabled = false;
    config = config.with_local_host_identity(ALICE_ID.clone(), "12D3KooWDisabledRuntimeHostAdvert");
    let state = test_state().expect("test state");
    let manager = SoracloudRuntimeManager::new(config, Arc::clone(&state));

    assert_eq!(manager.hosted_http_concurrency_limit(), 0);
    assert!(
        manager
            .build_local_inrou_host_capability_record(123)
            .is_none()
    );
    let view = state.view();
    assert!(
        manager
            .local_inrou_host_capability_refresh_candidate(&view)
            .is_none()
    );
}

#[test]
fn inrou_host_heartbeat_ttl_tolerates_public_taira_queue_lag() {
    let config = test_runtime_manager_config(PathBuf::from(
        "/tmp/test-soracloud-runtime-inrou-heartbeat-ttl",
    ));
    let now_ms = 1_000;

    assert_eq!(
        desired_inrou_host_heartbeat_expiry_ms(now_ms, &config),
        now_ms + INROU_HOST_HEARTBEAT_TTL_FLOOR_MS
    );
}

#[test]
fn inrou_host_capability_refresh_waits_until_heartbeat_margin() {
    let config = test_runtime_manager_config(PathBuf::from(
        "/tmp/test-soracloud-runtime-inrou-refresh-margin",
    ))
    .with_local_host_identity(ALICE_ID.clone(), "12D3KooWInrouRefreshMarginHost");
    let manager = SoracloudRuntimeManager::new(config.clone(), test_state().expect("test state"));
    let now_ms = 1_000_000;
    let (desired, _) = manager
        .build_local_inrou_host_capability_record(now_ms)
        .expect("host identity configured");
    let ttl_ms = inrou_host_heartbeat_ttl_ms(&config);
    let margin_ms = inrou_host_heartbeat_refresh_margin_ms(&config);
    assert!(ttl_ms > margin_ms.saturating_add(5_000));

    let mut existing = desired.clone();
    existing.advertised_at_ms = now_ms.saturating_sub(5_000);
    existing.heartbeat_expires_at_ms = desired.heartbeat_expires_at_ms.saturating_sub(5_000);
    assert!(existing.heartbeat_expires_at_ms < desired.heartbeat_expires_at_ms);
    assert!(!inrou_host_capability_refresh_needed(
        Some(&existing),
        &desired,
        now_ms,
        &config
    ));

    existing.heartbeat_expires_at_ms = now_ms.saturating_add(margin_ms);
    assert!(inrou_host_capability_refresh_needed(
        Some(&existing),
        &desired,
        now_ms,
        &config
    ));

    existing.heartbeat_expires_at_ms = now_ms.saturating_add(ttl_ms);
    existing.supported_guest_isas.clear();
    assert!(inrou_host_capability_refresh_needed(
        Some(&existing),
        &desired,
        now_ms,
        &config
    ));
}

#[test]
fn inrou_host_capability_refresh_candidate_respects_authoritative_state() -> Result<()> {
    let mut state = test_state()?;
    let config = test_runtime_manager_config(PathBuf::from(
        "/tmp/test-soracloud-runtime-host-refresh-candidate",
    ))
    .with_local_host_identity(ALICE_ID.clone(), "12D3KooWRuntimeHostRefreshCandidate");
    let (mut capability, _auto_proxy_only) = {
        let manager = SoracloudRuntimeManager::new(config.clone(), Arc::clone(&state));
        manager
            .build_local_inrou_host_capability_record(123)
            .expect("host identity configured")
    };
    capability.heartbeat_expires_at_ms = u64::MAX;
    {
        let world = test_world(&mut state);
        world
            .soracloud_inrou_host_capabilities_mut_for_testing()
            .insert(ALICE_ID.clone(), capability);
    }

    let manager = SoracloudRuntimeManager::new(config, Arc::clone(&state));
    *manager.pending_inrou_host_capability_advert.lock() = Some(
        manager
            .build_local_inrou_host_capability_record(456)
            .expect("host identity configured")
            .0,
    );
    let view = state.view();

    assert!(
        manager
            .local_inrou_host_capability_refresh_candidate(&view)
            .is_none()
    );
    assert!(
        manager
            .pending_inrou_host_capability_advert
            .lock()
            .is_none()
    );
    Ok(())
}

#[test]
fn refresh_local_inrou_host_capability_submits_candidate() {
    let (state, mutation_sink, manager) =
        proxy_only_refresh_test_manager("12D3KooWRuntimeHostRefreshSubmit");
    let candidate = {
        let view = state.view();
        manager.local_inrou_host_capability_refresh_candidate(&view)
    };

    manager.refresh_local_inrou_host_capability_if_needed(candidate);

    let capabilities = mutation_sink.submitted_inrou_host_capabilities();
    assert_eq!(capabilities.len(), 1);
    assert!(capabilities[0].capability.proxy_only);
}

#[test]
fn refresh_local_inrou_host_capability_suppresses_pending_duplicate() {
    let (state, mutation_sink, manager) =
        proxy_only_refresh_test_manager("12D3KooWRuntimeHostRefreshPending");
    let first_candidate = {
        let view = state.view();
        manager.local_inrou_host_capability_refresh_candidate(&view)
    };

    manager.refresh_local_inrou_host_capability_if_needed(first_candidate);
    let first_capability = mutation_sink.submitted_inrou_host_capabilities()[0]
        .capability
        .clone();
    *manager.last_inrou_host_advert_attempt_ms.lock() = Some(
        soracloud_runtime_observed_at_ms()
            .saturating_sub(INROU_HOST_ADVERT_ATTEMPT_COOLDOWN_MS + 1),
    );
    let second_candidate = manager
        .build_local_inrou_host_capability_record(
            first_capability
                .advertised_at_ms
                .saturating_add(INROU_HOST_ADVERT_ATTEMPT_COOLDOWN_MS + 1),
        )
        .expect("host identity configured");
    assert_ne!(
        first_capability.heartbeat_expires_at_ms,
        second_candidate.0.heartbeat_expires_at_ms
    );

    manager.refresh_local_inrou_host_capability_if_needed(Some(second_candidate));

    assert_eq!(mutation_sink.submitted_inrou_host_capabilities().len(), 1);
}

#[test]
fn refresh_local_inrou_host_capability_allows_pending_refresh_near_expiry() {
    let (_state, mutation_sink, manager) =
        proxy_only_refresh_test_manager("12D3KooWRuntimeHostRefreshExpiry");
    let now_ms = soracloud_runtime_observed_at_ms();
    let (mut pending_capability, _) = manager
        .build_local_inrou_host_capability_record(now_ms)
        .expect("host identity configured");
    pending_capability.heartbeat_expires_at_ms =
        now_ms.saturating_add(inrou_host_heartbeat_refresh_margin_ms(&manager.config));
    *manager.pending_inrou_host_capability_advert.lock() = Some(pending_capability);
    *manager.last_inrou_host_advert_attempt_ms.lock() =
        Some(now_ms.saturating_sub(INROU_HOST_ADVERT_ATTEMPT_COOLDOWN_MS + 1));
    let candidate = manager
        .build_local_inrou_host_capability_record(now_ms)
        .expect("host identity configured");

    manager.refresh_local_inrou_host_capability_if_needed(Some(candidate));

    assert_eq!(mutation_sink.submitted_inrou_host_capabilities().len(), 1);
}

#[test]
fn inrou_placement_reconcile_request_obeys_needed_flag_and_cooldown() {
    let config = test_runtime_manager_config(PathBuf::from(
        "/tmp/test-soracloud-runtime-placement-reconcile",
    ));
    let state = test_state().expect("test state");
    let mutation_sink = Arc::new(RecordingRuntimeMutationSink::default());
    let manager =
        SoracloudRuntimeManager::new(config, state).with_mutation_sink(mutation_sink.clone());

    manager.request_inrou_placement_reconcile_if_needed(false);
    assert_eq!(mutation_sink.submitted_inrou_placement_reconciles(), 0);

    manager.request_inrou_placement_reconcile_if_needed(true);
    manager.request_inrou_placement_reconcile_if_needed(true);
    assert_eq!(mutation_sink.submitted_inrou_placement_reconciles(), 1);
}

#[test]
fn auto_proxy_only_inrou_host_advert_is_suppressed() {
    assert!(!should_submit_local_inrou_host_capability(true));
    assert!(should_submit_local_inrou_host_capability(false));
}

#[test]
fn derive_hf_runtime_status_distinguishes_pending_deployment_and_ready() {
    let cases = [
        (
            "pending import",
            SoraHfSourceStatusV1::PendingImport,
            false,
            false,
            [1, 0, 0, 0, 0, 0, 0],
            SoracloudRuntimeHfSourceStatus::PendingImport,
        ),
        (
            "ready",
            SoraHfSourceStatusV1::PendingImport,
            true,
            false,
            [1, 1, 0, 0, 0, 0, 0],
            SoracloudRuntimeHfSourceStatus::Ready,
        ),
        (
            "pending deployment",
            SoraHfSourceStatusV1::PendingImport,
            true,
            false,
            [1, 0, 0, 0, 0, 0, 0],
            SoracloudRuntimeHfSourceStatus::PendingDeployment,
        ),
        (
            "authoritative failure",
            SoraHfSourceStatusV1::Failed,
            true,
            false,
            [1, 1, 0, 0, 0, 0, 0],
            SoracloudRuntimeHfSourceStatus::Failed,
        ),
        (
            "import failure",
            SoraHfSourceStatusV1::Ready,
            true,
            true,
            [1, 1, 0, 0, 0, 0, 0],
            SoracloudRuntimeHfSourceStatus::Failed,
        ),
    ];
    for (label, status, imported, failed, counts, expected) in cases {
        let [
            bound_services,
            services,
            hydrating,
            bound_apartments,
            apartments,
            bundles,
            artifacts,
        ] = counts;
        assert_eq!(
            derive_hf_runtime_status(
                status,
                imported,
                failed,
                bound_services,
                services,
                hydrating,
                bound_apartments,
                apartments,
                bundles,
                artifacts,
            ),
            expected,
            "{label}"
        );
    }
}

#[test]
fn reconcile_once_persists_active_service_and_apartment_materializations() -> Result<()> {
    let mut state = test_state()?;
    let mut bundle = load_deployment_bundle_fixture()?;
    bundle.container.required_config_names = vec!["ui/settings".to_string()];
    bundle.container.config_exports = vec![
        iroha_data_model::soracloud::SoraConfigExportV1 {
            config_name: "ui/settings".to_string(),
            target: SoraConfigExportTargetV1::Env("UI_SETTINGS_JSON".to_string()),
        },
        iroha_data_model::soracloud::SoraConfigExportV1 {
            config_name: "ui/settings".to_string(),
            target: SoraConfigExportTargetV1::File("runtime/ui_settings.json".to_string()),
        },
    ];
    bundle.service.container.manifest_hash = bundle.container_manifest_hash();
    let bundle_bytes = simple_soracloud_contract_artifact(&["update", "private_update"]);
    let artifact_payloads =
        assign_fixture_artifact_hashes(&mut bundle, &bundle_bytes, "persist-materialization");
    let config_value = Json::new("https://api.example.test");
    let service_secret_ciphertext = b"authoritative-db-password".to_vec();
    let mut deployment = sample_deployment_state(&bundle);
    deployment.config_generation = 4;
    deployment.secret_generation = 3;
    deployment.service_configs.insert(
        "ui/settings".to_string(),
        test_service_config_entry("ui/settings", config_value.clone(), 12),
    );
    deployment.service_secrets.insert(
        "db/password".to_string(),
        test_service_secret_entry(&service_secret_ciphertext, [7, 8, 9, 10], 13),
    );
    let runtime = sample_runtime_state(&bundle);
    let apartment = sample_agent_record()?;
    {
        let world = test_world(&mut state);
        insert_service_revision_fixture(world, &bundle);
        world
            .soracloud_service_deployments_mut_for_testing()
            .insert(bundle.service.service_name.clone(), deployment);
        world
            .soracloud_service_runtime_mut_for_testing()
            .insert(bundle.service.service_name.clone(), runtime);
        world
            .soracloud_agent_apartments_mut_for_testing()
            .insert(apartment.manifest.apartment_name.to_string(), apartment);
    }

    let temp_dir = tempfile::tempdir()?;
    let manager = test_runtime_manager(&temp_dir, &state);
    seed_fixture_artifact_cache(&temp_dir, &bundle, &bundle_bytes, &artifact_payloads)?;
    manager.reconcile_once()?;

    let snapshot = manager.snapshot.read().clone();
    let service_versions = snapshot
        .services
        .get("web_portal")
        .expect("service snapshot present");
    let plan = service_versions
        .get("2026.02.0")
        .expect("service version snapshot present");
    assert_eq!(plan.runtime, SoraContainerRuntimeV1::Ivm);
    assert_eq!(plan.health_status, SoraServiceHealthStatusV1::Healthy);
    assert_eq!(plan.authoritative_pending_mailbox_messages, 0);
    assert_eq!(plan.config_generation, 4);
    assert_eq!(plan.secret_generation, 3);
    assert_eq!(plan.config_entry_count, 1);
    assert_eq!(plan.secret_entry_count, 1);
    assert_eq!(plan.config_exports.len(), 2);
    assert_eq!(
        plan.effective_env
            .get("UI_SETTINGS_JSON")
            .expect("exported env var"),
        config_value.get()
    );
    assert_eq!(
        snapshot
            .apartments
            .get("ops_agent")
            .expect("apartment snapshot present")
            .process_generation,
        7
    );
    assert!(temp_dir.path().join("runtime_snapshot.json").exists());
    assert!(
        temp_dir
            .path()
            .join("services/web_portal/2026.02.0/runtime_plan.json")
            .exists()
    );
    assert!(
        temp_dir
            .path()
            .join("services/web_portal/2026.02.0/deployment_bundle.json")
            .exists()
    );
    assert_eq!(
        fs::read_to_string(
            temp_dir
                .path()
                .join("services/web_portal/2026.02.0/configs/ui/settings"),
        )?,
        config_value.get().clone(),
    );
    let effective_env: BTreeMap<String, String> = read_json_optional(
        &temp_dir
            .path()
            .join("services/web_portal/2026.02.0/effective_env.json"),
    )?
    .expect("effective env should exist");
    assert_eq!(
        effective_env
            .get("UI_SETTINGS_JSON")
            .expect("exported env var"),
        config_value.get()
    );
    assert_eq!(
        fs::read_to_string(
            temp_dir
                .path()
                .join("services/web_portal/2026.02.0/config_exports/runtime/ui_settings.json"),
        )?,
        config_value.get().clone(),
    );
    let materialized_secret_entry: SoraServiceSecretEntryV1 = read_json_optional(
        &temp_dir
            .path()
            .join("services/web_portal/2026.02.0/secret_envelopes/db/password"),
    )?
    .expect("materialized secret envelope should exist");
    assert_eq!(materialized_secret_entry.secret_name, "db/password");
    assert_eq!(
        fs::read(
            temp_dir
                .path()
                .join("secrets/web_portal/2026.02.0/db/password"),
        )?,
        service_secret_ciphertext
    );
    assert!(temp_dir.path().join("journals").exists());
    assert!(temp_dir.path().join("checkpoints").exists());
    assert!(temp_dir.path().join("secrets").exists());
    assert!(
        temp_dir
            .path()
            .join("apartments/ops_agent/runtime_plan.json")
            .exists()
    );
    assert!(
        temp_dir
            .path()
            .join("apartments/ops_agent/apartment_manifest.json")
            .exists()
    );
    Ok(())
}

#[test]
fn reconcile_once_prunes_stale_authoritative_service_materializations() -> Result<()> {
    let mut state = test_state()?;
    let mut bundle = load_deployment_bundle_fixture()?;
    let bundle_bytes = simple_soracloud_contract_artifact(&["update", "private_update"]);
    let artifact_payloads =
        assign_fixture_artifact_hashes(&mut bundle, &bundle_bytes, "prune-materialization");
    let config_value = Json::new(true);
    let mut deployment = sample_deployment_state(&bundle);
    deployment.config_generation = 1;
    deployment.secret_generation = 1;
    deployment.service_configs.insert(
        "runtime/feature_flag".to_string(),
        test_service_config_entry("runtime/feature_flag", config_value.clone(), 3),
    );
    deployment.service_secrets.insert(
        "db/password".to_string(),
        test_service_secret_entry(b"prune-me", [1, 2, 3, 4], 4),
    );
    let runtime = sample_runtime_state(&bundle);
    {
        let world = test_world(&mut state);
        insert_service_revision_fixture(world, &bundle);
        world
            .soracloud_service_deployments_mut_for_testing()
            .insert(bundle.service.service_name.clone(), deployment);
        world
            .soracloud_service_runtime_mut_for_testing()
            .insert(bundle.service.service_name.clone(), runtime);
    }

    let temp_dir = tempfile::tempdir()?;
    let manager = test_runtime_manager(&temp_dir, &state);
    seed_fixture_artifact_cache(&temp_dir, &bundle, &bundle_bytes, &artifact_payloads)?;
    manager.reconcile_once()?;

    let config_path = temp_dir
        .path()
        .join("services/web_portal/2026.02.0/configs/runtime/feature_flag");
    let secret_envelope_path = temp_dir
        .path()
        .join("services/web_portal/2026.02.0/secret_envelopes/db/password");
    let secret_payload_path = temp_dir
        .path()
        .join("secrets/web_portal/2026.02.0/db/password");
    assert!(config_path.exists());
    assert!(secret_envelope_path.exists());
    assert!(secret_payload_path.exists());

    drop(manager);
    {
        let world = test_world(&mut state);
        let deployments = world.soracloud_service_deployments_mut_for_testing();
        let mut deployment = deployments
            .view()
            .get(&bundle.service.service_name)
            .cloned()
            .expect("deployment state should remain present");
        deployment.config_generation = 2;
        deployment.secret_generation = 2;
        deployment.service_configs.clear();
        deployment.service_secrets.clear();
        deployments.insert(bundle.service.service_name.clone(), deployment);
    }

    let manager = test_runtime_manager(&temp_dir, &state);
    manager.reconcile_once()?;

    let snapshot = manager.snapshot.read().clone();
    let plan = web_portal_plan(&snapshot, "2026.02.0", "service version snapshot present");
    assert_eq!(plan.config_entry_count, 0);
    assert_eq!(plan.secret_entry_count, 0);
    assert_eq!(plan.config_generation, 2);
    assert_eq!(plan.secret_generation, 2);
    assert!(!config_path.exists());
    assert!(!secret_envelope_path.exists());
    assert!(!secret_payload_path.exists());
    Ok(())
}

#[test]
fn reconcile_once_projects_hf_source_runtime_readiness_from_bound_services() -> Result<()> {
    let mut state = test_state()?;
    let mut bundle = load_deployment_bundle_fixture()?;
    let bundle_bytes = simple_soracloud_contract_artifact(&["update", "query"]);
    let artifact_payloads =
        assign_fixture_artifact_hashes(&mut bundle, &bundle_bytes, "hf-runtime-ready");
    let source_id = Hash::new(b"hf-source");
    let pool_id = Hash::new(b"hf-pool");
    let lease_asset_definition_id = AssetDefinitionId::from_uuid_bytes([
        0x55, 0x0e, 0x84, 0x00, 0xe2, 0x9b, 0x41, 0xd4, 0xa7, 0x16, 0x44, 0x66, 0x55, 0x44, 0x00,
        0x00,
    ])
    .expect("asset definition");
    {
        let world = test_world(&mut state);
        insert_service_runtime_fixture(world, &bundle);
        insert_hf_lease_fixture(
            world,
            &bundle,
            HfLeaseFixture {
                source_id,
                pool_id,
                repo_id: "openai/gpt-oss",
                resolved_revision: "main",
                model_name: "gpt_oss_20b",
                normalized_runtime_hash: Hash::new(b"hf-runtime"),
                lease_asset_definition_id,
                apartment_bindings: BTreeSet::new(),
            },
        );
    }

    let temp_dir = tempfile::tempdir()?;
    seed_fixture_artifact_cache(&temp_dir, &bundle, &bundle_bytes, &artifact_payloads)?;
    write_hf_import_manifest_fixture(&temp_dir, source_id, "gpt_oss_20b")?;
    let manager = test_runtime_manager(&temp_dir, &state);
    manager.reconcile_once()?;

    let projection = manager
        .snapshot
        .read()
        .hf_sources
        .get(&source_id.to_string())
        .cloned()
        .expect("hf runtime projection");
    assert_eq!(
        projection.runtime_status,
        SoracloudRuntimeHfSourceStatus::Ready
    );
    assert_eq!(
        projection.bound_service_names,
        vec!["web_portal".to_owned()]
    );
    assert_eq!(
        projection.materialized_service_names,
        vec!["web_portal".to_owned()]
    );
    assert_eq!(projection.bundle_cache_miss_count, 0);
    assert_eq!(projection.artifact_cache_miss_count, 0);
    Ok(())
}
