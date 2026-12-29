#[test]
fn app_local_dev_treats_interrupt_exit_as_successful_session_end() {
    if !bash_available() {
        return;
    }

    let dir = init_app_fixture("single_api_local_dev_interrupt", AppInitTemplate::SingleApi);

    let _local_dev_script = install_executable_test_script(
        &dir,
        "dev.sh",
        include_str!(
            "../test_assets/app_local_dev_treats_interrupt_exit_as_successful_session_end.sh"
        ),
    );

    let output = run_app_local_dev_fixture(&dir, false);

    assert_app_workspace_identity(&output, "single_api_local_dev_interrupt", "interrupted", 1);
    assert_eq!(output.exit_status, Some(130));
    assert!(text_items_contain(&output.notes, "interactive interrupt"));
}

#[test]
fn app_build_and_sync_split_app_dry_run_reports_manifest_adjacent_script() {
    let dir = init_app_fixture(
        "split_app_build_and_sync_dry_run",
        AppInitTemplate::SplitApp,
    );

    let output = run_app_build_and_sync_fixture(&dir, true);

    assert_app_workspace_identity(&output, "split_app_build_and_sync_dry_run", "dry_run", 2);
    assert!(output.manifest_path.ends_with("app_manifest.json"));
    assert_core_workspace_scripts(&output.workspace_scripts);
    assert!(output.has_mixed_planes);
    assert_eq!(output.hosted_http_service_count, 1);
    assert_eq!(output.deterministic_service_count, 1);
    assert_eq!(output.command, vec!["./build-and-sync.sh".to_owned()]);
    assert!(output.script_path.ends_with("build-and-sync.sh"));
    assert!(
        output
            .working_dir
            .contains("split_app_build_and_sync_dry_run")
    );
    assert!(output.routes.iter().any(
        |route| route.service_name == "travel-ops_vault" && route.path == "/api/auth/challenge"
    ));
}

#[test]
fn app_build_and_sync_executes_manifest_adjacent_script() {
    if !bash_available() {
        return;
    }

    let dir = init_app_fixture("single_api_build_and_sync_run", AppInitTemplate::SingleApi);

    let _build_and_sync_script = install_executable_test_script(
        &dir,
        "build-and-sync.sh",
        include_str!("../test_assets/app_build_and_sync_executes_manifest_adjacent_script.sh"),
    );

    let output = run_app_build_and_sync_fixture(&dir, false);

    assert_app_workspace_identity(&output, "single_api_build_and_sync_run", "completed", 1);
    assert!(optional_path_ends_with(
        &output.workspace_scripts.build_and_sync,
        "build-and-sync.sh"
    ));
    assert_eq!(output.exit_status, Some(0));
    assert_eq!(output.command, vec!["./build-and-sync.sh".to_owned()]);
    assert!(
        dir.join("build-and-sync-ran.txt").exists(),
        "build-and-sync command should run the manifest-adjacent script"
    );
    assert!(text_items_contain(
        &output.notes,
        "build-and-sync completed"
    ));
}

#[test]
fn app_doctor_workspace_split_app_dry_run_reports_manifest_adjacent_script() {
    let dir = init_app_fixture(
        "split_app_doctor_workspace_dry_run",
        AppInitTemplate::SplitApp,
    );

    let output = AppDoctorWorkspaceArgs {
        manifest: dir.join("app_manifest.json"),
        dry_run: true,
    }
    .run()
    .expect("app doctor dry-run should succeed");

    assert_app_workspace_identity(&output, "split_app_doctor_workspace_dry_run", "dry_run", 2);
    assert!(output.manifest_path.ends_with("app_manifest.json"));
    assert!(optional_path_ends_with(
        &output.workspace_scripts.doctor,
        "doctor.sh"
    ));
    assert!(optional_path_ends_with(
        &output.workspace_scripts.release,
        "release.sh"
    ));
    assert_eq!(output.script_name, "doctor.sh");
    assert_eq!(output.command, vec!["./doctor.sh".to_owned()]);
    assert!(output.script_path.ends_with("doctor.sh"));
    assert!(output.has_mixed_planes);
    assert_eq!(output.hosted_http_service_count, 1);
    assert_eq!(output.deterministic_service_count, 1);
    assert!(output.notes.iter().any(|note| note.contains("doctor")));
}

#[test]
fn app_release_workspace_executes_manifest_adjacent_script() {
    if !bash_available() {
        return;
    }

    let dir = init_app_fixture(
        "single_api_release_workspace_run",
        AppInitTemplate::SingleApi,
    );

    let _release_script = install_executable_test_script(
        &dir,
        "release.sh",
        include_str!("../test_assets/app_release_workspace_executes_manifest_adjacent_script.sh"),
    );

    let output = AppReleaseWorkspaceArgs {
        manifest: dir.join("app_manifest.json"),
        control: live_control("http://127.0.0.1:8080", Some("top-secret"), 29),
        dry_run: false,
    }
    .run()
    .expect("app release execution should succeed");

    assert_eq!(output.mode, "completed");
    assert_eq!(output.hostname, "travel-ops.sora");
    assert!(
        output
            .workspace_dir
            .contains("single_api_release_workspace_run")
    );
    assert!(optional_path_ends_with(
        &output.workspace_scripts.doctor,
        "doctor.sh"
    ));
    assert!(optional_path_ends_with(
        &output.workspace_scripts.release,
        "release.sh"
    ));
    assert_eq!(output.exit_status, Some(0));
    assert_eq!(output.script_name, "release.sh");
    assert_eq!(output.torii_url, "http://127.0.0.1:8080");
    assert!(output.uses_api_token);
    assert_eq!(output.services.len(), 1);
    assert_fixture_file_eq(&dir, "app-release-torii.txt", "http://127.0.0.1:8080");
    assert_fixture_file_eq(&dir, "app-release-token.txt", "top-secret");
    let args = fs::read_to_string(dir.join("app-release-args.txt")).expect("read app release args");
    assert_contains_all!(args => "--timeout-secs" "29");
    assert!(text_items_contain(&output.notes, "release completed"));
}

#[test]
fn app_deploy_workspace_split_app_dry_run_reports_manifest_adjacent_script() {
    let dir = init_app_fixture(
        "split_app_deploy_workspace_dry_run",
        AppInitTemplate::SplitApp,
    );

    let output = AppWorkspaceMutationArgs {
        manifest: dir.join("app_manifest.json"),
        control: live_control("http://127.0.0.1:8080", Some("token"), 41),
        dry_run: true,
    }
    .run(MutationMode::Deploy)
    .expect("app deploy dry-run should succeed");

    assert_eq!(output.mode, "dry_run");
    assert_eq!(output.hostname, "travel-ops.sora");
    assert!(output.manifest_path.ends_with("app_manifest.json"));
    assert!(
        output
            .workspace_dir
            .contains("split_app_deploy_workspace_dry_run")
    );
    assert_deploy_workspace_scripts(&output.workspace_scripts);
    assert_eq!(output.script_name, "deploy.sh");
    assert_eq!(output.torii_url, "http://127.0.0.1:8080");
    assert!(output.uses_api_token);
    assert!(output.has_mixed_planes);
    assert_eq!(output.hosted_http_service_count, 1);
    assert_eq!(output.deterministic_service_count, 1);
    assert_eq!(
        output.command,
        vec![
            "./deploy.sh".to_owned(),
            "--timeout-secs".to_owned(),
            "41".to_owned(),
        ]
    );
    assert!(output.script_path.ends_with("deploy.sh"));
    assert_eq!(output.services.len(), 2);
    assert!(
        output
            .services
            .iter()
            .any(|service| service.service_name == "travel-ops_vault"
                && service.workspace_dir.ends_with("services/vault"))
    );
    assert!(text_items_contain(&output.notes, "exporting TORII_URL"));
}

#[test]
fn app_upgrade_workspace_executes_manifest_adjacent_script() {
    if !bash_available() {
        return;
    }

    let dir = init_app_fixture(
        "single_api_upgrade_workspace_run",
        AppInitTemplate::SingleApi,
    );

    let _upgrade_script = install_executable_test_script(
        &dir,
        "upgrade.sh",
        include_str!("../test_assets/app_upgrade_workspace_executes_manifest_adjacent_script.sh"),
    );

    let output = AppWorkspaceMutationArgs {
        manifest: dir.join("app_manifest.json"),
        control: live_control("http://127.0.0.1:8080", Some("top-secret"), 23),
        dry_run: false,
    }
    .run(MutationMode::Upgrade)
    .expect("app upgrade execution should succeed");

    assert_eq!(output.mode, "completed");
    assert_eq!(output.hostname, "travel-ops.sora");
    assert!(
        output
            .workspace_dir
            .contains("single_api_upgrade_workspace_run")
    );
    assert_deploy_workspace_scripts(&output.workspace_scripts);
    assert_eq!(output.exit_status, Some(0));
    assert_eq!(output.script_name, "upgrade.sh");
    assert_eq!(output.torii_url, "http://127.0.0.1:8080");
    assert!(output.uses_api_token);
    assert_eq!(output.services.len(), 1);
    assert!(app_plan_has_route(
        &output.routes,
        "travel-ops_api",
        "/api/healthz"
    ));
    assert_fixture_file_eq(&dir, "app-upgrade-torii.txt", "http://127.0.0.1:8080");
    assert_fixture_file_eq(&dir, "app-upgrade-token.txt", "top-secret");
    let args = fs::read_to_string(dir.join("app-upgrade-args.txt")).expect("read app upgrade args");
    assert_contains_all!(args => "--timeout-secs" "23");
    assert!(text_items_contain(&output.notes, "upgrade completed"));
}

fn prepare_split_app_release_fixture(name: &str) -> PathBuf {
    let dir = init_app_fixture(name, AppInitTemplate::SplitApp);
    fs::create_dir_all(dir.join("frontend/dist")).expect("create frontend dist");
    fs::write(
        dir.join("frontend/dist/index.html"),
        "<!doctype html><title>Travel Ops</title>",
    )
    .expect("write frontend index");
    fs::create_dir_all(dir.join("services/live/build")).expect("create live build dir");
    fs::create_dir_all(dir.join("services/vault/build")).expect("create vault build dir");
    fs::write(
        dir.join("services/live/build/live-api.tgz"),
        b"doctor-live-bundle",
    )
    .expect("write live bundle");
    fs::write(
        dir.join("services/vault/build/vault-api.to"),
        b"doctor-vault-bundle",
    )
    .expect("write vault bundle");
    dir
}

#[test]
fn app_doctor_validates_split_app_release_contract() {
    let dir = prepare_split_app_release_fixture("split_app_doctor");

    let output = AppDoctorArgs {
        manifest: dir.join("app_manifest.json"),
    }
    .run()
    .expect("doctor should succeed");

    assert!(
        output.ok,
        "doctor should pass on the scaffolded split-app contract"
    );
    assert_eq!(output.hostname, "travel-ops.sora");
    assert!(output.has_mixed_planes);
    assert_eq!(output.hosted_http_service_count, 1);
    assert_eq!(output.deterministic_service_count, 1);
    assert!(
        output
            .checks
            .iter()
            .any(|check| check.name == "frontend_publish_mode" && check.status == "pass")
    );
    assert!(
        output
            .checks
            .iter()
            .any(|check| check.name == "live_storage_plane" && check.status == "pass")
    );
    assert!(
        output
            .checks
            .iter()
            .any(|check| check.name == "vault_surface" && check.status == "pass")
    );
    assert!(output.routes.iter().any(
        |route| route.service_name == "travel-ops_vault" && route.path == "/api/auth/challenge"
    ));
}

#[test]
fn app_doctor_rejects_any_hosted_live_route_outside_api_v1() {
    let dir = prepare_split_app_release_fixture("split_app_doctor_rejects_hosted_prefix");

    let admin_dir = dir.join("services/admin");
    fs::create_dir_all(&admin_dir).expect("create admin service dir");
    let admin_container_path = admin_dir.join("container_manifest.json");
    let admin_service_path = admin_dir.join("service_manifest.json");
    let artifact_dir = dir.join("artifacts");
    let admin_bundle_path = artifact_dir.join("admin-api.tgz");
    fs::create_dir_all(&artifact_dir).expect("create artifact dir");
    fs::write(&admin_bundle_path, b"doctor-admin-bundle").expect("write admin bundle");

    let admin_container: SoraContainerManifestV1 =
        load_json(&dir.join("services/live/container_manifest.json")).expect("live container");
    let mut admin_service: SoraServiceManifestV1 =
        load_json(&dir.join("services/live/service_manifest.json")).expect("live service");
    admin_service.service_name = "travel-ops_admin".parse().expect("admin service name");
    admin_service
        .route
        .as_mut()
        .expect("hosted service route")
        .path_prefix = "/admin".to_owned();
    write_json(&admin_container_path, &admin_container).expect("write admin container");
    write_json(&admin_service_path, &admin_service).expect("write admin service");

    let manifest_path = dir.join("app_manifest.json");
    let mut manifest: SoracloudAppManifestV1 = load_json(&manifest_path).expect("app manifest");
    manifest.services.push(SoracloudAppServiceRefV1 {
        service_name: "travel-ops_admin".to_owned(),
        container_manifest: relative_path_string(&manifest_path, &admin_container_path),
        service_manifest: relative_path_string(&manifest_path, &admin_service_path),
        bundle_file: Some(relative_path_string(&manifest_path, &admin_bundle_path)),
        initial_configs: None,
        initial_secrets: None,
    });
    write_json(&manifest_path, &manifest).expect("write app manifest");

    let output = AppDoctorArgs {
        manifest: manifest_path,
    }
    .run()
    .expect("doctor should produce a report");

    assert!(
        !output.ok,
        "doctor must fail when any hosted Inrou route leaves /api/v1"
    );
    let failing_checks = output
        .checks
        .iter()
        .filter(|check| check.status == "fail")
        .map(|check| check.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(failing_checks, vec!["live_route_prefix"]);
    let live_route_prefix = output
        .checks
        .iter()
        .find(|check| check.name == "live_route_prefix")
        .expect("live route prefix check");
    assert_eq!(live_route_prefix.status, "fail");
    assert!(live_route_prefix.detail.contains("travel-ops_live:/api/v1"));
    assert!(live_route_prefix.detail.contains("travel-ops_admin:/admin"));
}

#[test]
fn app_release_dry_run_reports_build_and_upsert_plan() {
    let dir = init_app_fixture("split_app_release_dry_run", AppInitTemplate::SplitApp);

    let (authority, key_pair) = soracloud_fixture_identity(0x40);
    let output = AppReleaseArgs {
        manifest: dir.join("app_manifest.json"),
        control: live_control("http://127.0.0.1:8080", Some("token"), 41),
        skip_build: false,
        dry_run: true,
    }
    .run(&authority, &key_pair)
    .expect("release dry-run should succeed");

    assert_eq!(output.mode, "dry_run");
    assert_eq!(output.release_mode, "deploy_or_upgrade_on_conflict");
    assert_eq!(output.torii_url, "http://127.0.0.1:8080");
    assert!(output.uses_api_token);
    assert!(!output.skip_build);
    assert!(output.release_response.is_none());
    assert_eq!(output.plan.hostname, "travel-ops.sora");
    assert!(output.plan.has_mixed_planes);
    assert!(
        output
            .build_and_sync
            .as_ref()
            .is_some_and(|build| build.mode == "dry_run")
    );
    assert!(text_items_contain(
        &output.notes,
        "deploy-then-upgrade-on-conflict"
    ));
}

#[test]
fn app_release_runs_build_and_then_deploys_split_app() {
    if !bash_available() {
        return;
    }

    let dir = init_app_fixture("split_app_release_run", AppInitTemplate::SplitApp);

    let _build_script = install_executable_test_script(
        &dir,
        "build-and-sync.sh",
        include_str!("../test_assets/app_release_runs_build_and_then_deploys_split_app.sh"),
    );

    let server = mock_deployment_server(
        MutationMode::Deploy,
        &["travel-ops_live", "travel-ops_vault"],
    );

    let (authority, key_pair) = install_mock_submission_identity(0x41);
    let output = AppReleaseArgs {
        manifest: dir.join("app_manifest.json"),
        control: mock_live_control(&server, None),
        skip_build: false,
        dry_run: false,
    }
    .run(&authority, &key_pair)
    .expect("release should succeed");

    assert_eq!(output.mode, "completed");
    assert_eq!(output.release_mode, "Deploy");
    assert_eq!(output.plan.hostname, "travel-ops.sora");
    assert!(
        output
            .build_and_sync
            .as_ref()
            .is_some_and(|build| build.mode == "completed")
    );
    let release_response = output
        .release_response
        .as_ref()
        .expect("release must include the mutation response");
    assert!(release_response.has_mixed_planes);
    assert_eq!(release_response.services.len(), 2);
    let live_service = release_response
        .services
        .iter()
        .find(|service| service.service_name == "travel-ops_live")
        .expect("live service output");
    assert!(live_service.published_bundle.is_some());
    assert_eq!(live_service.published_inrou_guest_images.len(), 2);
    let vault_service = release_response
        .services
        .iter()
        .find(|service| service.service_name == "travel-ops_vault")
        .expect("vault service output");
    assert!(vault_service.published_bundle.is_some());
    assert!(
        release_response
            .published_static_site
            .as_ref()
            .is_some_and(|publication| publication.manifest_id_hex.is_none())
    );
    let deploy_requests = server
        .requests()
        .into_iter()
        .filter(|request| request.method == "POST" && request.path == "/v1/soracloud/deploy")
        .count();
    assert_eq!(deploy_requests, 2);
}

#[test]
fn app_release_reuses_published_inrou_guest_image_artifacts() {
    if !bash_available() {
        return;
    }

    let dir = init_app_fixture(
        "split_app_release_reuse_guest_images",
        AppInitTemplate::SplitApp,
    );

    let _build_script = install_executable_test_script(
        &dir,
        "build-and-sync.sh",
        include_str!("../test_assets/app_release_reuses_published_inrou_guest_image_artifacts.sh"),
    );

    let live_container_path = dir.join("services/live/container_manifest.json");
    let mut live_container: SoraContainerManifestV1 =
        load_json(&live_container_path).expect("live container");
    let inrou = live_container.inrou.as_mut().expect("live inrou manifest");
    inrou
        .guest_images
        .get_mut(&iroha_data_model::soracloud::SoraInrouGuestIsaV1::X8664)
        .expect("x86_64 guest image")
        .published_artifact = Some(SoraPublishedInrouGuestImageArtifactV1 {
        manifest_digest_hex: "a".repeat(64),
        content_cid: encode_content_cid(&sorafs_manifest::canonical_manifest_root_cid([0xAA; 32])),
        manifest_id_hex: Some("a".repeat(64)),
        distribution: SoraArtifactDistributionPolicyV1::default(),
    });
    inrou
        .guest_images
        .get_mut(&iroha_data_model::soracloud::SoraInrouGuestIsaV1::Aarch64)
        .expect("aarch64 guest image")
        .published_artifact = Some(SoraPublishedInrouGuestImageArtifactV1 {
        manifest_digest_hex: "c".repeat(64),
        content_cid: encode_content_cid(&sorafs_manifest::canonical_manifest_root_cid([0xCC; 32])),
        manifest_id_hex: Some("c".repeat(64)),
        distribution: SoraArtifactDistributionPolicyV1::default(),
    });
    write_json(&live_container_path, &live_container).expect("write live container manifest");
    fs::create_dir_all(dir.join("services/live/build")).expect("create live build dir");
    fs::create_dir_all(dir.join("services/vault/build")).expect("create vault build dir");
    fs::write(
        dir.join("services/live/build/live-api.tgz"),
        b"release-live-bundle",
    )
    .expect("write live bundle");
    fs::write(
        dir.join("services/vault/build/vault-api.to"),
        b"release-vault-bundle",
    )
    .expect("write vault bundle");
    SyncManifestsArgs {
        app_manifest: Some(dir.join("app_manifest.json")),
        container: PathBuf::from(DEFAULT_CONTAINER_MANIFEST),
        service: PathBuf::from(DEFAULT_SERVICE_MANIFEST),
        bundle_file: None,
    }
    .run()
    .expect("sync app manifests after injecting published refs");
    fs::remove_dir_all(dir.join("services/live/inrou")).expect("remove local inrou staging");

    let server = mock_deployment_server(
        MutationMode::Deploy,
        &["travel-ops_live", "travel-ops_vault"],
    );

    let (authority, key_pair) = install_mock_submission_identity(0x42);
    let output = AppReleaseArgs {
        manifest: dir.join("app_manifest.json"),
        control: mock_live_control(&server, None),
        skip_build: false,
        dry_run: false,
    }
    .run(&authority, &key_pair)
    .expect("release should succeed with prepublished guest images");

    let release_response = output
        .release_response
        .as_ref()
        .expect("release must include the mutation response");
    let live_service = release_response
        .services
        .iter()
        .find(|service| service.service_name == "travel-ops_live")
        .expect("live service output");
    assert!(live_service.published_bundle.is_some());
    assert_eq!(live_service.published_inrou_guest_images.len(), 2);
    assert!(
        live_service
            .published_inrou_guest_images
            .iter()
            .all(|artifact| artifact
                .note
                .contains("reused a prepublished Inrou guest-image artifact"))
    );
}

#[test]
fn app_local_plan_rejects_app_service_name_mismatch() {
    let dir = init_app_fixture(
        "split_app_local_plan_service_name_mismatch",
        AppInitTemplate::SplitApp,
    );

    let manifest_path = dir.join("app_manifest.json");
    let mut manifest: SoracloudAppManifestV1 = load_json(&manifest_path).expect("app manifest");
    manifest.services[0].service_name = "wrong_live_name".to_owned();
    write_json(&manifest_path, &manifest).expect("write mismatched app manifest");

    let error = AppLocalPlanArgs {
        manifest: manifest_path,
    }
    .run()
    .expect_err("plan should fail on service name mismatch");
    assert!(error.to_string().contains("wrong_live_name"));
    assert!(
        error
            .to_string()
            .contains("referenced service manifest declares")
    );
}

#[test]
fn generated_split_app_live_server_smoke_serves_hayahi_routes() {
    let dir = init_app_fixture("split_app_live_smoke", AppInitTemplate::SplitApp);

    let server_path = dir.join("services/live/app/server.mjs");
    if !node_available() {
        let server = fs::read_to_string(&server_path).expect("read split live server");
        assert_contains_all!(server => "/search" "/airports/search" "/filters/metadata" "/luxury/catalog" "/links/resolve");
        return;
    }

    let harness_path = dir.join("split_app_live_smoke.mjs");
    let shared_cache_dir = dir.join("lease/shared-cache");
    let search_sessions_dir = dir.join("lease/search-sessions");
    let collector_state_dir = dir.join("lease/collector-state");
    let runtime_cache_dir = dir.join("lease/runtime-cache");
    let mut script = include_str!(
        "../test_assets/generated_split_app_live_server_smoke_serves_hayahi_routes.mjs"
    )
    .to_owned();
    script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
    script = script.replace(
        "__SHARED_CACHE_DIR__",
        &js_string_literal(&shared_cache_dir),
    );
    script = script.replace(
        "__SEARCH_SESSIONS_DIR__",
        &js_string_literal(&search_sessions_dir),
    );
    script = script.replace(
        "__COLLECTOR_STATE_DIR__",
        &js_string_literal(&collector_state_dir),
    );
    script = script.replace(
        "__RUNTIME_CACHE_DIR__",
        &js_string_literal(&runtime_cache_dir),
    );
    fs::write(&harness_path, script).expect("write split live smoke harness");
    run_node_harness(&harness_path);
}

#[test]
fn generated_split_app_vault_dev_server_smoke_serves_auth_and_user_state() {
    let dir = init_app_fixture("split_app_vault_dev_smoke", AppInitTemplate::SplitApp);

    let server_path = dir.join("services/vault/dev-server.mjs");
    if !node_available() {
        let server = fs::read_to_string(&server_path).expect("read split vault dev server");
        assert_contains_all!(server => "/auth/challenge" "/auth/me" "/v1/user/preferences" "/v1/user/saved-searches");
        return;
    }

    let harness_path = dir.join("split_app_vault_dev_smoke.mjs");
    let state_file = dir.join("services/vault/tmp/vault-dev-state.json");
    let mut script = include_str!(
        "../test_assets/generated_split_app_vault_dev_server_smoke_serves_auth_and_user_state.mjs"
    )
    .to_owned();
    script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
    script = script.replace("__STATE_FILE__", &js_string_literal(&state_file));
    fs::write(&harness_path, script).expect("write split vault dev smoke harness");
    run_node_harness(&harness_path);
}

#[test]
fn generated_split_app_frontend_build_guard_enforces_live_same_host_api() {
    let dir = init_app_fixture("split_app_frontend_guard", AppInitTemplate::SplitApp);

    let guard_path = dir.join("frontend/scripts/validate-production-env.mjs");
    if !node_available() {
        let guard = fs::read_to_string(&guard_path).expect("read build guard");
        assert_contains_all!(guard => "VITE_PUBLIC_API_BASE must be exactly '/api'" "VITE_DATA_MODE must be exactly 'live'");
        return;
    }

    let success = Command::new("node")
        .arg(&guard_path)
        .env("VITE_PUBLIC_API_BASE", "/api")
        .env("VITE_DATA_MODE", "live")
        .output()
        .expect("run build guard success case");
    assert!(
        success.status.success(),
        "expected build guard success\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&success.stdout),
        String::from_utf8_lossy(&success.stderr)
    );

    let missing_api = Command::new("node")
        .arg(&guard_path)
        .env_remove("VITE_PUBLIC_API_BASE")
        .env("VITE_DATA_MODE", "live")
        .output()
        .expect("run missing api guard case");
    assert!(!missing_api.status.success());
    assert!(
        String::from_utf8_lossy(&missing_api.stderr)
            .contains("VITE_PUBLIC_API_BASE must be exactly '/api'")
    );

    let absolute_api = Command::new("node")
        .arg(&guard_path)
        .env("VITE_PUBLIC_API_BASE", "https://example.com/api")
        .env("VITE_DATA_MODE", "live")
        .output()
        .expect("run absolute api guard case");
    assert!(!absolute_api.status.success());
    assert!(
        String::from_utf8_lossy(&absolute_api.stderr)
            .contains("VITE_PUBLIC_API_BASE must be exactly '/api'")
    );

    let missing_mode = Command::new("node")
        .arg(&guard_path)
        .env("VITE_PUBLIC_API_BASE", "/api")
        .env_remove("VITE_DATA_MODE")
        .output()
        .expect("run missing mode guard case");
    assert!(!missing_mode.status.success());
    assert!(
        String::from_utf8_lossy(&missing_mode.stderr)
            .contains("VITE_DATA_MODE must be exactly 'live'")
    );

    let demo_mode = Command::new("node")
        .arg(&guard_path)
        .env("VITE_PUBLIC_API_BASE", "/api")
        .env("VITE_DATA_MODE", "demo")
        .output()
        .expect("run demo mode guard case");
    assert!(!demo_mode.status.success());
    assert!(
        String::from_utf8_lossy(&demo_mode.stderr)
            .contains("VITE_DATA_MODE must be exactly 'live'")
    );
}

#[test]
fn app_manifest_static_site_publish_mode_defaults_to_root_binding() {
    let manifest = json::from_str::<SoracloudAppManifestV1>(include_str!(
        "../test_assets/app_manifest_static_site_publish_mode_defaults_to_root_binding.json"
    ))
    .expect("legacy manifest should parse");

    assert_eq!(
        manifest
            .static_site
            .as_ref()
            .map(|site| site.publish_mode.as_str()),
        Some(APP_STATIC_SITE_PUBLISH_MODE_ROOT_BINDING)
    );
}

fn static_site_binding_fixture(
    publish_mode: &str,
) -> (SoracloudAppStaticSiteV1, AppStaticSitePublishOutput) {
    (
        SoracloudAppStaticSiteV1 {
            dist_dir: "frontend/dist".to_owned(),
            mount_path: "/".to_owned(),
            publish_mode: publish_mode.to_owned(),
            api_base_path: Some("/api".to_owned()),
            publish_label: None,
        },
        AppStaticSitePublishOutput {
            hostname: "travel-ops.sora".to_owned(),
            public_url: "https://travel-ops.sora/".to_owned(),
            cid_gateway_url: "https://travel-ops.sora/sorafs/cid/bafytest".to_owned(),
            content_cid: "bafytest".to_owned(),
            manifest_digest_hex: "abcd".repeat(16),
            manifest_id_hex: None,
        },
    )
}

#[test]
fn app_static_site_root_binding_plan_targets_public_host_for_root_binding() {
    let (static_site, publication) =
        static_site_binding_fixture(APP_STATIC_SITE_PUBLISH_MODE_ROOT_BINDING);

    let plan = plan_app_static_site_root_binding(
        "travel_ops",
        "https://travel-ops.sora",
        Some(&static_site),
        Some(&publication),
    )
    .expect("root binding plan should build")
    .expect("root binding plan should exist");

    assert_eq!(plan.target_host, "travel-ops.sora");
}

#[test]
fn app_static_site_root_binding_plan_skips_cid_only_sites() {
    let (static_site, publication) =
        static_site_binding_fixture(APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY);

    let plan = plan_app_static_site_root_binding(
        "travel_ops",
        "https://travel-ops.sora",
        Some(&static_site),
        Some(&publication),
    )
    .expect("cid-only plan should build");

    assert!(
        plan.is_none(),
        "cid-only apps must not create root binding plans"
    );
}

#[test]
fn apply_app_static_site_root_binding_attaches_reserved_config_once() {
    let (static_site, publication) =
        static_site_binding_fixture(APP_STATIC_SITE_PUBLISH_MODE_ROOT_BINDING);
    let plan = plan_app_static_site_root_binding(
        "travel_ops",
        "https://travel-ops.sora",
        Some(&static_site),
        Some(&publication),
    )
    .expect("root binding plan should build")
    .expect("root binding plan should exist");

    let mut service = fixture_service();
    service.route = Some(SoraRouteTargetV1 {
        host: "travel-ops.sora".to_owned(),
        path_prefix: "/api".to_owned(),
        service_port: NonZeroU16::new(8787).expect("nonzero literal"),
        visibility: SoraRouteVisibilityV1::Public,
        tls_mode: SoraTlsModeV1::Required,
    });
    let mut initial_configs = BTreeMap::new();

    let attached = apply_app_static_site_root_binding(
        "travel_ops_live",
        &service,
        &mut initial_configs,
        Some(&plan),
        false,
    )
    .expect("binding attachment should succeed");
    assert!(
        attached,
        "matching public route should receive root binding"
    );
    assert!(initial_configs.contains_key(APP_STATIC_SITE_CONFIG_NAME));

    let mut second_service_configs = BTreeMap::new();
    let second_attach = apply_app_static_site_root_binding(
        "travel_ops_live",
        &service,
        &mut second_service_configs,
        Some(&plan),
        true,
    )
    .expect("second attachment should be skipped");
    assert!(!second_attach, "binding must only attach once");
}

#[test]
fn ensure_app_static_site_root_binding_attached_errors_when_required_route_is_missing() {
    let plan = AppStaticSiteRootBindingPlan {
        target_host: "travel-ops.sora".to_owned(),
        binding_value: Json::from(norito::json!({ "schema_version": 1 })),
    };

    let err = ensure_app_static_site_root_binding_attached(Some(&plan), false)
        .expect_err("missing matching route must fail");
    assert!(
        err.to_string().contains(
            "app static site host `travel-ops.sora` has no matching public service route"
        )
    );
}

#[test]
fn init_hayahi_app_template_scaffolds_real_ivm_api_project() {
    let dir = temp_dir("hayahi_app_template");
    let output = InitArgs {
        output_dir: dir.clone(),
        service_name: "hayahi_api".to_owned(),
        service_version: "1.0.0".to_owned(),
        template: InitTemplate::HayahiApp,
        overwrite: false,
    }
    .run()
    .expect("hayahi-app init should succeed");

    assert_eq!(output.template, "hayahi-app");
    assert_paths_exist!(dir => "hayahi-app/package.json" "hayahi-app/build.sh" "hayahi-app/contract/hayahi_api.ko");

    let readme = read_fixture_file(&dir, "hayahi-app/README.md");
    assert_contains_all!(readme => "build/hayahi-app-api.to" "sync-manifests" "/api/v1/user/preferences" "/api/v1/user/saved-searches" "/api/auth/challenge" "/api/v1/search");

    let contract = read_fixture_file(&dir, "hayahi-app/contract/hayahi_api.ko");
    assert_contains_all!(contract => "view fn serve_health" "view fn serve_state_overview" "view fn serve_collector_status" "view fn issue_auth_challenge" "view fn complete_auth_login" "view fn store_user_preferences" "view fn store_saved_search");
    assert!(
        !contract.contains("TODO"),
        "placeholder TODO markers must be removed from hayahi-app scaffold"
    );

    let service: SoraServiceManifestV1 =
        load_json(&dir.join("service_manifest.json")).expect("service manifest");
    assert_eq!(service_route_prefix(&service), Some("/api"));
    assert_state_bindings(
        &service,
        &[
            ("/state/hayahi/search/sessions", None, None),
            ("/state/hayahi/search/cache", None, None),
            ("/state/hayahi/collectors/jobs", None, None),
            (
                "/state/hayahi/users/saved_searches",
                Some("user_saved_searches"),
                Some(SoraStateEncryptionV1::FheCiphertext),
            ),
            (
                "/state/hayahi/users/preferences",
                Some("user_preferences"),
                Some(SoraStateEncryptionV1::FheCiphertext),
            ),
        ],
    );
    assert_eq!(service.handlers.len(), 12);
    assert_handler_classes(
        &service,
        &[
            (0, SoraServiceHandlerClassV1::Query),
            (6, SoraServiceHandlerClassV1::Update),
            (8, SoraServiceHandlerClassV1::PrivateUpdate),
        ],
    );
    assert_handler_routes(&service, &[(0, "/v1/health"), (8, "/auth/login")]);
    assert_handler_mailboxes(&service, &[(6, "auth_updates")]);
    assert_eq!(service.artifacts.len(), 2);
    assert_eq!(service.artifacts[0].kind, SoraArtifactKindV1::Journal);
    assert_eq!(service.artifacts[1].kind, SoraArtifactKindV1::Checkpoint);
}

#[test]
fn generated_webapp_auth_module_contains_replay_and_signature_guards() {
    let dir = temp_dir("webapp_auth_markers");
    init_service_template(&dir, "agent_console", InitTemplate::Webapp);

    let api = read_fixture_file(&dir, "webapp/api/server.mjs");
    assert_contains_all!(api => "AUTH_CHALLENGE_REPLAYED" "AUTH_CHALLENGE_EXPIRED" "AUTH_CHALLENGE_NOT_FOUND" "AUTH_SIGNATURE_INVALID" "AUTH_MESSAGE_VERSION" "AUTH_REQUIRE_EXTERNAL_SHARED_STATE" "__soracloudSharedStateAdapter" "putIfAbsent" "/state/auth/challenges" "/state/auth/sessions" "AUTH_CHALLENGE_EXPIRED_PREFIX" "AUTH_CHALLENGE_CONSUME_LOCK_PREFIX" "withAuthStateFileLock" "sendInternalError" "server.address()");
}

#[test]
fn generated_pii_app_auth_module_contains_replay_and_signature_guards() {
    let dir = temp_dir("pii_auth_markers");
    init_service_template(&dir, "clinic_console", InitTemplate::PiiApp);

    let api = read_fixture_file(&dir, "pii-app/api/server.mjs");
    assert_contains_all!(api => "AUTH_CHALLENGE_REPLAYED" "AUTH_CHALLENGE_EXPIRED" "AUTH_CHALLENGE_NOT_FOUND" "AUTH_SIGNATURE_INVALID" "AUTH_MESSAGE_VERSION" "AUTH_REQUIRE_EXTERNAL_SHARED_STATE" "__soracloudSharedStateAdapter" "putIfAbsent" "/state/auth/challenges" "/state/auth/sessions" "AUTH_CHALLENGE_EXPIRED_PREFIX" "AUTH_CHALLENGE_CONSUME_LOCK_PREFIX" "withAuthStateFileLock" "sendInternalError" "server.address()");
}

#[test]
fn generated_hayahi_app_contract_contains_real_route_entrypoints() {
    let dir = temp_dir("hayahi_auth_markers");
    init_service_template(&dir, "hayahi_api", InitTemplate::HayahiApp);

    let contract = read_fixture_file(&dir, "hayahi-app/contract/hayahi_api.ko");
    assert_contains_all!(contract => "route: \"/api/v1/health\"" "route: \"/api/v1/state/overview\"" "route: \"/api/v1/collector/status\"" "route: \"/api/auth/challenge\"" "route: \"/api/auth/login\"" "route: \"/api/auth/logout\"" "route: \"/api/v1/user/preferences\"" "route: \"/api/v1/user/saved-searches\"");
}

#[test]
fn sync_manifests_updates_bundle_and_container_hashes() {
    let dir = temp_dir("sync_manifests");
    let mut container = fixture_container();
    container.env.insert(
        "PUBLIC_BASE_URL".to_owned(),
        "https://taira.sora.org".to_owned(),
    );
    let mut service = fixture_service();
    service.container.manifest_hash = Hash::prehashed([0x11; Hash::LENGTH]);
    let container_path = dir.join("container_manifest.json");
    let service_path = dir.join("service_manifest.json");
    let bundle_path = dir.join("hayahi-app-api.to");
    write_json(&container_path, &container).expect("write container");
    write_json(&service_path, &service).expect("write service");
    fs::write(&bundle_path, b"hayahi-ivm-bundle").expect("write bundle");

    let output = SyncManifestsArgs {
        app_manifest: None,
        container: container_path.clone(),
        service: service_path.clone(),
        bundle_file: Some(bundle_path.clone()),
    }
    .run()
    .expect("sync manifests should succeed");

    let synced_container: SoraContainerManifestV1 =
        load_json(&container_path).expect("synced container");
    let synced_service: SoraServiceManifestV1 = load_json(&service_path).expect("synced service");
    assert_eq!(
        synced_container.bundle_hash,
        Hash::new(b"hayahi-ivm-bundle")
    );
    assert_eq!(
        synced_service.container.manifest_hash,
        Hash::new(Encode::encode(&synced_container))
    );
    assert_eq!(
        synced_service.container.expected_schema_version,
        synced_container.schema_version
    );
    assert_eq!(output.bundle_hash, Some(synced_container.bundle_hash));
    assert_eq!(
        output.container_manifest_hash,
        Some(Hash::new(Encode::encode(&synced_container)))
    );
}

fn sync_app_manifests(dir: &Path, manifest_path: &Path) -> SyncManifestsOutput {
    SyncManifestsArgs {
        app_manifest: Some(manifest_path.to_path_buf()),
        container: dir.join("unused-container.json"),
        service: dir.join("unused-service.json"),
        bundle_file: None,
    }
    .run()
    .expect("app sync should succeed")
}

fn assert_sync_app_output(
    output: &SyncManifestsOutput,
    manifest_path: &Path,
    expected_bundles: &[&[u8]],
) {
    assert_eq!(
        output.app_manifest_path.as_deref(),
        Some(manifest_path.to_string_lossy().as_ref())
    );
    assert_eq!(output.services.len(), expected_bundles.len());
    for bundle in expected_bundles {
        let expected_hash = Hash::new(*bundle);
        assert!(
            output
                .services
                .iter()
                .any(|service| service.bundle_hash == expected_hash),
            "missing synchronized bundle {expected_hash}"
        );
    }
}

fn assert_synced_service_pair(dir: &Path, service_dir: &str, bundle: &[u8]) {
    let service_dir = dir.join(service_dir);
    let container: SoraContainerManifestV1 =
        load_json(&service_dir.join("container_manifest.json")).expect("container");
    let service: SoraServiceManifestV1 =
        load_json(&service_dir.join("service_manifest.json")).expect("service");
    assert_eq!(container.bundle_hash, Hash::new(bundle));
    assert_eq!(
        service.container.manifest_hash,
        Hash::new(Encode::encode(&container))
    );
}

fn assert_split_app_routes(routes: &[AppLocalRoutePlanOutput]) {
    assert!(routes.iter().any(|route| {
        route.service_name == "travel-ops_live"
            && route.route_kind == "hosted_http_prefix"
            && route.path == "/api/v1"
    }));
    assert!(routes.iter().any(|route| {
        route.service_name == "travel-ops_vault"
            && route.route_kind == "handler"
            && route.handler_name.as_deref() == Some("auth_me")
            && route.path == "/api/auth/me"
    }));
}

fn assert_frontend_plan(
    frontend: Option<&AppLocalFrontendPlanOutput>,
    publish_mode: &str,
    cid_gateway_url_template: Option<&str>,
    root_binding_url: Option<&str>,
) {
    let frontend = frontend.expect("app output should include its frontend plan");
    assert_eq!(frontend.publish_mode, publish_mode);
    assert_eq!(
        frontend.cid_gateway_url_template.as_deref(),
        cid_gateway_url_template
    );
    assert_eq!(frontend.root_binding_url.as_deref(), root_binding_url);
}

#[test]
fn sync_manifests_app_manifest_refreshes_every_service_pair() {
    let dir = temp_dir("sync_manifests_app");
    let manifest_path = dir.join("app_manifest.json");

    let live_bundle = build_split_app_live_service_bundle("travel_ops", "travel-ops.sora", "1.0.0")
        .expect("build live bundle");
    let vault_bundle =
        build_split_app_vault_service_bundle("travel_ops", "travel-ops.sora", "1.0.0")
            .expect("build vault bundle");

    let live_dir = dir.join("services/live");
    let vault_dir = dir.join("services/vault");
    fs::create_dir_all(live_dir.join("build")).expect("create live build dir");
    fs::create_dir_all(vault_dir.join("build")).expect("create vault build dir");
    write_json(
        &live_dir.join("container_manifest.json"),
        &live_bundle.container,
    )
    .expect("write live container");
    write_json(
        &live_dir.join("service_manifest.json"),
        &live_bundle.service,
    )
    .expect("write live service");
    write_json(
        &vault_dir.join("container_manifest.json"),
        &vault_bundle.container,
    )
    .expect("write vault container");
    write_json(
        &vault_dir.join("service_manifest.json"),
        &vault_bundle.service,
    )
    .expect("write vault service");
    fs::write(live_dir.join("build/live-api.tgz"), b"live-api-bundle").expect("write live bundle");
    fs::write(vault_dir.join("build/vault-api.to"), b"vault-api-bundle")
        .expect("write vault bundle");

    let manifest = SoracloudAppManifestV1 {
        schema_version: SORACLOUD_APP_MANIFEST_VERSION_V1,
        app_name: "travel_ops".to_owned(),
        app_version: Some("1.0.0".to_owned()),
        public_url: "https://travel-ops.sora".to_owned(),
        static_site: Some(SoracloudAppStaticSiteV1 {
            dist_dir: "frontend/dist".to_owned(),
            mount_path: "/".to_owned(),
            publish_mode: APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY.to_owned(),
            api_base_path: Some("/api".to_owned()),
            publish_label: None,
        }),
        services: vec![
            SoracloudAppServiceRefV1 {
                service_name: live_bundle.service.service_name.to_string(),
                container_manifest: "services/live/container_manifest.json".to_owned(),
                service_manifest: "services/live/service_manifest.json".to_owned(),
                bundle_file: Some("services/live/build/live-api.tgz".to_owned()),
                initial_configs: None,
                initial_secrets: None,
            },
            SoracloudAppServiceRefV1 {
                service_name: vault_bundle.service.service_name.to_string(),
                container_manifest: "services/vault/container_manifest.json".to_owned(),
                service_manifest: "services/vault/service_manifest.json".to_owned(),
                bundle_file: Some("services/vault/build/vault-api.to".to_owned()),
                initial_configs: None,
                initial_secrets: None,
            },
        ],
    };
    write_json(&manifest_path, &manifest).expect("write app manifest");

    let output = sync_app_manifests(&dir, &manifest_path);
    assert_sync_app_output(
        &output,
        &manifest_path,
        &[b"live-api-bundle", b"vault-api-bundle"],
    );
}

#[test]
fn sync_manifests_generated_split_app_scaffold_refreshes_service_refs() {
    let dir = init_app_fixture(
        "sync_manifests_generated_split_app",
        AppInitTemplate::SplitApp,
    );

    fs::create_dir_all(dir.join("services/live/build")).expect("create live build dir");
    fs::create_dir_all(dir.join("services/vault/build")).expect("create vault build dir");
    fs::write(
        dir.join("services/live/build/live-api.tgz"),
        b"scaffold-live-bundle",
    )
    .expect("write live bundle");
    fs::write(
        dir.join("services/vault/build/vault-api.to"),
        b"scaffold-vault-bundle",
    )
    .expect("write vault bundle");

    let manifest_path = dir.join("app_manifest.json");
    let output = sync_app_manifests(&dir, &manifest_path);
    assert_sync_app_output(
        &output,
        &manifest_path,
        &[b"scaffold-live-bundle", b"scaffold-vault-bundle"],
    );
    assert_synced_service_pair(&dir, "services/live", b"scaffold-live-bundle");
    assert_synced_service_pair(&dir, "services/vault", b"scaffold-vault-bundle");
}

#[test]
fn sync_manifests_generated_single_api_scaffold_refreshes_service_refs() {
    let dir = init_app_fixture(
        "sync_manifests_generated_single_api",
        AppInitTemplate::SingleApi,
    );

    fs::create_dir_all(dir.join("services/api/build")).expect("create api build dir");
    fs::write(
        dir.join("services/api/build/api-service.to"),
        b"scaffold-api-bundle",
    )
    .expect("write api bundle");

    let manifest_path = dir.join("app_manifest.json");
    let output = sync_app_manifests(&dir, &manifest_path);
    assert_sync_app_output(&output, &manifest_path, &[b"scaffold-api-bundle"]);
    assert_synced_service_pair(&dir, "services/api", b"scaffold-api-bundle");
}

#[test]
fn app_status_filters_control_plane_status_to_split_app_services() {
    let dir = init_app_fixture("split_app_status", AppInitTemplate::SplitApp);

    let payload = norito::json!({
        "schema_version": 1,
        "control_plane": {
            "service_count": 3,
            "services": [
                {
                    "service_name": "travel-ops_live",
                    "current_version": "1.0.0",
                    "execution_plane": "HttpService"
                },
                {
                    "service_name": "travel-ops_vault",
                    "current_version": "1.0.0",
                    "execution_plane": "DeterministicService"
                },
                {
                    "service_name": "unrelated_service",
                    "current_version": "9.9.9",
                    "execution_plane": "HttpService"
                }
            ]
        }
    });
    let server = mock_json_route("/v1/soracloud/status", payload);

    let output = run_app_status_fixture(&dir, &server);

    assert_eq!(output.app_name, "travel_ops");
    assert_eq!(output.hostname, "travel-ops.sora");
    assert_eq!(output.public_url, "https://travel-ops.sora");
    assert!(output.manifest_path.ends_with("app_manifest.json"));
    assert!(output.workspace_dir.contains("split_app_status"));
    assert_core_workspace_scripts(&output.workspace_scripts);
    assert_eq!(
        output
            .static_site
            .as_ref()
            .map(|site| site.publish_mode.as_str()),
        Some(APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY)
    );
    assert_frontend_plan(
        output.frontend.as_ref(),
        APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY,
        Some("https://travel-ops.sora/sorafs/cid/<cid>"),
        None,
    );
    assert!(output.has_mixed_planes);
    assert_eq!(output.hosted_http_service_count, 1);
    assert_eq!(output.deterministic_service_count, 1);
    assert_eq!(output.services.len(), 2);
    assert_split_app_routes(&output.routes);
    assert_app_status_service(&output, LIVE_APP_SERVICE, "1.0.0");
    assert_app_status_service(&output, VAULT_APP_SERVICE, "1.0.0");
}

#[test]
fn app_status_keeps_missing_manifest_services_visible() {
    let dir = init_app_fixture(
        "split_app_status_missing_service",
        AppInitTemplate::SplitApp,
    );

    let payload = norito::json!({
        "schema_version": 1,
        "control_plane": {
            "service_count": 1,
            "services": [
                {
                    "service_name": "travel-ops_live",
                    "current_version": "1.0.0",
                    "execution_plane": "HttpService"
                }
            ]
        }
    });
    let server = mock_json_route("/v1/soracloud/status", payload);

    let output = run_app_status_fixture(&dir, &server);

    assert!(output.manifest_path.ends_with("app_manifest.json"));
    assert_eq!(output.hostname, "travel-ops.sora");
    assert!(
        output
            .workspace_dir
            .contains("split_app_status_missing_service")
    );
    assert_deploy_workspace_scripts(&output.workspace_scripts);
    assert_eq!(output.services.len(), 2);
    let live = output
        .services
        .iter()
        .find(|service| service.service_name == "travel-ops_live")
        .expect("live service should remain present");
    assert!(live.present_in_control_plane);
    assert!(live.status.is_some());

    let vault = output
        .services
        .iter()
        .find(|service| service.service_name == "travel-ops_vault")
        .expect("vault service should remain visible even when absent");
    assert!(!vault.present_in_control_plane);
    assert!(vault.status.is_none());
    assert_split_app_routes(&output.routes);
    assert!(text_items_contain(
        &vault.notes,
        "no matching Torii control-plane entry was returned"
    ));
}

#[test]
fn app_status_projects_single_api_frontend_root_binding_url() {
    let dir = init_app_fixture("single_api_status_root_binding", AppInitTemplate::SingleApi);

    let payload = norito::json!({
        "schema_version": 1,
        "control_plane": {
            "service_count": 1,
            "services": [
                {
                    "service_name": "travel-ops_api",
                    "current_version": "1.0.0",
                    "execution_plane": "DeterministicService"
                }
            ]
        }
    });
    let server = mock_json_route("/v1/soracloud/status", payload);

    let output = run_app_status_fixture(&dir, &server);

    assert!(output.manifest_path.ends_with("app_manifest.json"));
    assert_eq!(output.hostname, "travel-ops.sora");
    assert!(
        output
            .workspace_dir
            .contains("single_api_status_root_binding")
    );
    assert_deploy_workspace_scripts(&output.workspace_scripts);
    assert!(!output.has_mixed_planes);
    assert_eq!(output.hosted_http_service_count, 0);
    assert_eq!(output.deterministic_service_count, 1);
    assert_frontend_plan(
        output.frontend.as_ref(),
        APP_STATIC_SITE_PUBLISH_MODE_ROOT_BINDING,
        None,
        Some("https://travel-ops.sora/"),
    );
    assert!(app_plan_has_route(
        &output.routes,
        "travel-ops_api",
        "/api/healthz"
    ));
}

#[test]
fn app_deploy_single_api_root_binding_injects_reserved_static_site_config() {
    let dir = init_app_fixture("single_api_root_binding_deploy", AppInitTemplate::SingleApi);

    fs::create_dir_all(dir.join("web/dist")).expect("create web dist dir");
    fs::write(
        dir.join("web/dist/index.html"),
        "<!doctype html><title>Travel Ops</title>",
    )
    .expect("write web index");
    fs::create_dir_all(dir.join("services/api/build")).expect("create api build dir");
    fs::write(
        dir.join("services/api/build/api-service.to"),
        b"deploy-single-api-bundle",
    )
    .expect("write api bundle");

    let (output, server) = run_app_mutation(&dir, MutationMode::Deploy, 0x43, &["travel-ops_api"]);

    assert_eq!(output.hostname, "travel-ops.sora");
    assert!(output.manifest_path.ends_with("app_manifest.json"));
    assert!(
        output
            .workspace_dir
            .contains("single_api_root_binding_deploy")
    );
    assert_deploy_workspace_scripts(&output.workspace_scripts);
    assert!(!output.has_mixed_planes);
    assert_eq!(output.hosted_http_service_count, 0);
    assert_eq!(output.deterministic_service_count, 1);
    assert_eq!(output.services.len(), 1);
    assert!(app_plan_has_route(
        &output.routes,
        "travel-ops_api",
        "/api/healthz"
    ));
    assert_frontend_plan(
        output.frontend.as_ref(),
        APP_STATIC_SITE_PUBLISH_MODE_ROOT_BINDING,
        None,
        Some("https://travel-ops.sora/"),
    );
    assert_app_mutation_service(&output, API_APP_SERVICE, "deterministic IVM");
    let publication = output
        .published_static_site
        .as_ref()
        .expect("root-binding app should publish a static site");
    assert_eq!(publication.public_url, "https://travel-ops.sora/");
    assert_eq!(publication.manifest_id_hex, None);
    assert!(publication.content_cid.starts_with('b'));
    assert_eq!(
        publication.cid_gateway_url,
        format!(
            "https://travel-ops.sora/sorafs/cid/{}",
            publication.content_cid
        )
    );
    assert!(
        server.requests().iter().any(|request| {
            request.method == "POST" && request.path == "/v1/sorafs/pin/register"
        })
    );
    let deploy_request = server
        .requests()
        .into_iter()
        .find(|request| request.method == "POST" && request.path == "/v1/soracloud/deploy")
        .expect("deploy request should be captured");
    let deploy_body: norito::json::Value =
        json::from_slice(&deploy_request.body).expect("decode deploy request");
    let initial_configs = deploy_body
        .get("initial_service_configs")
        .and_then(norito::json::Value::as_object)
        .expect("deploy request must include initial service configs");
    let binding = initial_configs
        .get(APP_STATIC_SITE_CONFIG_NAME)
        .expect("root-binding deploy must attach reserved static-site config");
    assert_json_string(binding, "hostname", "travel-ops.sora");
    assert_json_string(binding, "mount_path", "/");
    assert_json_string(binding, "api_base_path", "/api");
}

#[test]
fn app_deploy_rejects_app_service_name_mismatch_before_network_mutation() {
    let dir = init_app_fixture(
        "app_deploy_service_name_mismatch",
        AppInitTemplate::SplitApp,
    );

    let manifest_path = dir.join("app_manifest.json");
    let mut manifest: SoracloudAppManifestV1 = load_json(&manifest_path).expect("app manifest");
    manifest.services[0].service_name = "wrong_live_name".to_owned();
    write_json(&manifest_path, &manifest).expect("write mismatched app manifest");

    let server = MockHttpServer::start(BTreeMap::new());
    let (authority, key_pair) = install_mock_submission_identity(0x44);
    let error = AppDeployArgs {
        manifest: manifest_path,
        control: mock_live_control(&server, None),
    }
    .run(MutationMode::Deploy, &authority, &key_pair)
    .expect_err("app deploy should fail on mismatched service name");

    assert!(error.to_string().contains("wrong_live_name"));
    assert!(
        server.requests().is_empty(),
        "preflight mismatch should fail before any Soracloud or Sorafs network mutation"
    );
}

#[test]
fn app_deploy_uses_app_level_infra_endpoint_when_available() {
    let dir = init_app_fixture("app_deploy_app_infra_endpoint", AppInitTemplate::SingleApi);

    let manifest_path = dir.join("app_manifest.json");
    let mut manifest: SoracloudAppManifestV1 = load_json(&manifest_path).expect("app manifest");
    manifest.static_site = None;
    write_json(&manifest_path, &manifest).expect("write app manifest without static site");
    fs::create_dir_all(dir.join("services/api/build")).expect("create api build dir");
    fs::write(
        dir.join("services/api/build/api-service.to"),
        b"app-infra-deploy-bundle",
    )
    .expect("write api bundle");

    let draft_response = norito::json!({ "tx_instructions": [] });
    let server = MockHttpServer::start(BTreeMap::from([
        (
            "/v1/sorafs/pin/register".to_owned(),
            mock_json_response(&norito::json!({ "ok": true })),
        ),
        (
            "/v1/soracloud/apps/deploy".to_owned(),
            mock_json_response(&draft_response),
        ),
    ]));

    let (authority, key_pair) = install_mock_submission_identity(0x45);
    let output = AppDeployArgs {
        manifest: manifest_path,
        control: mock_live_control(&server, None),
    }
    .run(MutationMode::Deploy, &authority, &key_pair)
    .expect("app deploy should use app infra endpoint");

    assert!(output.app_infra_manifest_hash.is_some());
    assert!(output.app_infra_response.is_some());
    assert!(text_items_contain(
        &output.notes,
        "canonical app-level Soracloud infra request"
    ));
    let requests = server.requests();
    assert!(requests.iter().any(|request| {
        request.method == "POST" && request.path == "/v1/soracloud/apps/deploy"
    }));
    assert!(
        !requests
            .iter()
            .any(|request| { request.method == "POST" && request.path == "/v1/soracloud/deploy" })
    );
    let app_request = requests
        .iter()
        .find(|request| request.path == "/v1/soracloud/apps/deploy")
        .expect("app infra deploy request should be captured");
    let body: norito::json::Value =
        json::from_slice(&app_request.body).expect("decode app deploy request");
    assert_eq!(
        body.get("deploy_services")
            .and_then(norito::json::Value::as_array)
            .map(Vec::len),
        Some(1)
    );
    assert_eq!(
        body.get("manifest")
            .and_then(|manifest| manifest.get("app_version"))
            .and_then(norito::json::Value::as_str),
        Some("1.0.0")
    );
}

#[test]
fn app_deploy_split_app_cid_only_skips_reserved_static_site_config() {
    let dir = init_app_fixture("split_app_cid_only_deploy", AppInitTemplate::SplitApp);
    write_split_app_build_outputs(&dir, "deploy");
    let (output, server) = run_app_mutation(
        &dir,
        MutationMode::Deploy,
        0x46,
        &["travel-ops_live", "travel-ops_vault"],
    );

    assert_eq!(output.hostname, "travel-ops.sora");
    assert!(output.manifest_path.ends_with("app_manifest.json"));
    assert!(output.workspace_dir.contains("split_app_cid_only_deploy"));
    assert_deploy_workspace_scripts(&output.workspace_scripts);
    assert!(output.has_mixed_planes);
    assert_eq!(output.hosted_http_service_count, 1);
    assert_eq!(output.deterministic_service_count, 1);
    assert_eq!(output.services.len(), 2);
    assert_split_app_routes(&output.routes);
    assert_eq!(
        output
            .static_site
            .as_ref()
            .map(|site| site.publish_mode.as_str()),
        Some(APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY)
    );
    assert_frontend_plan(
        output.frontend.as_ref(),
        APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY,
        Some("https://travel-ops.sora/sorafs/cid/<cid>"),
        None,
    );
    assert_app_mutation_service(&output, LIVE_APP_SERVICE, "hosted HttpService + Inrou");
    let vault = output
        .services
        .iter()
        .find(|service| service.service_name == "travel-ops_vault")
        .expect("split-app deploy should retain the vault service entry");
    assert_eq!(vault.execution_plane, "DeterministicService");
    assert_eq!(vault.runtime, "Ivm");
    assert_eq!(vault.route_path_prefix.as_deref(), Some("/api"));
    assert!(vault.workspace_dir.ends_with("services/vault"));
    assert!(optional_path_ends_with(
        &vault.workspace_scripts.verify_build,
        "services/vault/verify-build.sh"
    ));
    let publication = output
        .published_static_site
        .as_ref()
        .expect("cid-only app should publish a static site");
    assert_eq!(publication.public_url, "https://travel-ops.sora/");
    assert_eq!(publication.manifest_id_hex, None);
    assert!(publication.content_cid.starts_with('b'));
    assert_eq!(
        publication.cid_gateway_url,
        format!(
            "https://travel-ops.sora/sorafs/cid/{}",
            publication.content_cid
        )
    );
    assert_ne!(
        publication.cid_gateway_url, publication.public_url,
        "cid-only apps must publish the frontend under the CID gateway path instead of the host root"
    );

    let deploy_requests = server
        .requests()
        .into_iter()
        .filter(|request| request.method == "POST" && request.path == "/v1/soracloud/deploy")
        .collect::<Vec<_>>();
    assert_eq!(deploy_requests.len(), 2);
    for request in deploy_requests {
        let deploy_body: norito::json::Value =
            json::from_slice(&request.body).expect("decode deploy request");
        let initial_configs = deploy_body
            .get("initial_service_configs")
            .and_then(norito::json::Value::as_object)
            .expect("deploy request must include initial service configs");
        assert!(
            !initial_configs.contains_key(APP_STATIC_SITE_CONFIG_NAME),
            "cid-only app deploy must not inject the reserved static-site config"
        );
    }
}

#[test]
fn app_upgrade_split_app_cid_only_keeps_route_projection() {
    let dir = init_app_fixture("split_app_cid_only_upgrade", AppInitTemplate::SplitApp);
    write_split_app_build_outputs(&dir, "upgrade");
    let (output, server) = run_app_mutation(
        &dir,
        MutationMode::Upgrade,
        0x47,
        &["travel-ops_live", "travel-ops_vault"],
    );

    assert_eq!(output.hostname, "travel-ops.sora");
    assert!(output.manifest_path.ends_with("app_manifest.json"));
    assert!(output.workspace_dir.contains("split_app_cid_only_upgrade"));
    assert_deploy_workspace_scripts(&output.workspace_scripts);
    assert_eq!(output.mode, "upgrade");
    assert!(output.has_mixed_planes);
    assert_eq!(output.hosted_http_service_count, 1);
    assert_eq!(output.deterministic_service_count, 1);
    assert_eq!(output.services.len(), 2);
    assert_split_app_routes(&output.routes);
    assert_frontend_plan(
        output.frontend.as_ref(),
        APP_STATIC_SITE_PUBLISH_MODE_CID_ONLY,
        Some("https://travel-ops.sora/sorafs/cid/<cid>"),
        None,
    );
    let publication = output
        .published_static_site
        .as_ref()
        .expect("cid-only app should publish a static site");
    assert_eq!(publication.manifest_id_hex, None);
    assert!(publication.content_cid.starts_with('b'));

    let upgrade_requests = server
        .requests()
        .into_iter()
        .filter(|request| request.method == "POST" && request.path == "/v1/soracloud/upgrade")
        .collect::<Vec<_>>();
    assert_eq!(upgrade_requests.len(), 2);
    for request in upgrade_requests {
        let upgrade_body: norito::json::Value =
            json::from_slice(&request.body).expect("decode upgrade request");
        let initial_configs = upgrade_body
            .get("initial_service_configs")
            .and_then(norito::json::Value::as_object)
            .expect("upgrade request must include initial service configs");
        assert!(
            !initial_configs.contains_key(APP_STATIC_SITE_CONFIG_NAME),
            "cid-only app upgrade must not inject the reserved static-site config"
        );
    }
}

#[derive(Clone, Copy)]
enum GeneratedAuthStartupTarget {
    Webapp,
    PiiApp,
}

fn assert_generated_auth_startup_failure_case(
    target: GeneratedAuthStartupTarget,
    scenario: &str,
    harness: &str,
    environment: &[(&str, &str)],
    unset_environment: &[&str],
    adapter_setup: &str,
    expected_error: &str,
    source_markers: &[&str],
) {
    match target {
        GeneratedAuthStartupTarget::Webapp => assert_generated_app_startup_import_fails(
            scenario,
            harness,
            "agent_console",
            InitTemplate::Webapp,
            "webapp/api/server.mjs",
            "{}",
            environment,
            unset_environment,
            adapter_setup,
            expected_error,
            source_markers,
        ),
        GeneratedAuthStartupTarget::PiiApp => assert_generated_pii_app_startup_import_fails(
            scenario,
            harness,
            environment,
            unset_environment,
            adapter_setup,
            expected_error,
            source_markers,
        ),
    }
}

/// Maps former individual test names to the labeled consolidated rows.
const GENERATED_AUTH_STARTUP_FAILURE_CASE_MAP: &[(&str, &str)] = &[
    (
        "generated_webapp_auth_startup_fails_on_weak_session_key_in_strict_mode",
        "webapp weak session key",
    ),
    (
        "generated_webapp_auth_startup_fails_on_invalid_auth_mode",
        "webapp invalid auth mode",
    ),
    (
        "generated_pii_app_auth_startup_fails_on_weak_session_key_in_strict_mode",
        "pii weak session key",
    ),
    (
        "generated_pii_app_auth_startup_fails_on_invalid_auth_mode",
        "pii invalid auth mode",
    ),
    (
        "generated_webapp_auth_startup_fails_when_external_state_is_required_without_adapter",
        "webapp explicit external state",
    ),
    (
        "generated_webapp_auth_startup_fails_when_external_state_is_defaulted_without_adapter",
        "webapp defaulted external state",
    ),
    (
        "generated_webapp_auth_startup_fails_when_production_disables_external_state_requirement",
        "webapp disabled production external state",
    ),
    (
        "generated_webapp_auth_startup_fails_with_invalid_external_state_adapter_shape",
        "webapp invalid external adapter",
    ),
    (
        "generated_pii_app_auth_startup_fails_when_external_state_is_required_without_adapter",
        "pii explicit external state",
    ),
    (
        "generated_pii_app_auth_startup_fails_when_external_state_is_defaulted_without_adapter",
        "pii defaulted external state",
    ),
    (
        "generated_pii_app_auth_startup_fails_when_production_disables_external_state_requirement",
        "pii disabled production external state",
    ),
    (
        "generated_pii_app_auth_startup_fails_with_invalid_external_state_adapter_shape",
        "pii invalid external adapter",
    ),
    (
        "generated_pii_app_auth_startup_fails_without_capability_map",
        "pii missing capability map",
    ),
    (
        "generated_pii_app_auth_startup_fails_on_invalid_capability_map_json",
        "pii malformed capability map",
    ),
    (
        "generated_pii_app_auth_startup_fails_on_empty_capability_map_object",
        "pii empty capability map",
    ),
    (
        "generated_pii_app_auth_startup_fails_on_non_object_capability_map",
        "pii non-object capability map",
    ),
    (
        "generated_pii_app_auth_startup_fails_on_invalid_capability_map_principal",
        "pii invalid capability principal",
    ),
    (
        "generated_pii_app_auth_startup_fails_on_empty_capability_array",
        "pii empty capability list",
    ),
    (
        "generated_pii_app_auth_startup_fails_on_non_array_capability_value",
        "pii non-array capability value",
    ),
    (
        "generated_pii_app_auth_startup_fails_on_non_string_capability",
        "pii non-string capability",
    ),
    (
        "generated_pii_app_auth_startup_fails_on_blank_capability",
        "pii blank capability",
    ),
    (
        "generated_pii_app_auth_startup_fails_on_invalid_public_base_url",
        "pii invalid public base URL",
    ),
    (
        "generated_pii_app_auth_startup_fails_on_invalid_session_ttl",
        "pii short session TTL",
    ),
    (
        "generated_pii_app_auth_startup_fails_on_non_numeric_session_ttl",
        "pii non-numeric session TTL",
    ),
    (
        "generated_pii_app_auth_startup_fails_on_invalid_challenge_ttl",
        "pii short challenge TTL",
    ),
    (
        "generated_pii_app_auth_startup_fails_on_challenge_ttl_above_max",
        "pii long challenge TTL",
    ),
    (
        "generated_pii_app_auth_startup_fails_on_invalid_external_state_boolean",
        "pii invalid external state boolean",
    ),
];

macro_rules! assert_generated_auth_startup_failure_case {
    ($old:literal => $label:literal; $target:ident, $scenario:literal, $harness:literal, $environment:expr, $unset:expr, $adapter:expr, $expected:literal, $markers:expr) => {{
        assert!(
            GENERATED_AUTH_STARTUP_FAILURE_CASE_MAP
                .iter()
                .any(|(old, label)| old == &$old && label == &$label),
            "unmapped generated-auth startup row: {}",
            $old,
        );
        assert_generated_auth_startup_failure_case(
            GeneratedAuthStartupTarget::$target,
            $scenario,
            $harness,
            $environment,
            $unset,
            $adapter,
            $expected,
            $markers,
        );
    }};
}

#[test]
fn generated_auth_startup_failure_cases() {
    assert_generated_auth_startup_failure_case!(
        "generated_webapp_auth_startup_fails_on_weak_session_key_in_strict_mode" => "webapp weak session key";
        Webapp, "webapp_auth_strict_key", "webapp_auth_strict_key_fail.mjs", &[("SESSION_HMAC_KEY", "too-short")], &[], "",
        "SESSION_HMAC_KEY must be set to at least 32 characters in strict/production mode", &["SESSION_HMAC_KEY must be set to at least 32 characters", "resolveSessionHmacKey"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_webapp_auth_startup_fails_on_invalid_auth_mode" => "webapp invalid auth mode";
        Webapp, "webapp_auth_invalid_mode", "webapp_auth_invalid_mode_fail.mjs", &[("AUTH_MODE", "permissive")], &[], "",
        "AUTH_MODE must be strict or dev, got: permissive", &["normalizeAuthMode", "AUTH_MODE must be strict or dev"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_pii_app_auth_startup_fails_on_weak_session_key_in_strict_mode" => "pii weak session key";
        PiiApp, "pii_auth_strict_key", "pii_auth_strict_key_fail.mjs", &[("SESSION_HMAC_KEY", "too-short")], &[], "",
        "SESSION_HMAC_KEY must be set to at least 32 characters in strict/production mode", &["SESSION_HMAC_KEY must be set to at least 32 characters", "resolveSessionHmacKey"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_pii_app_auth_startup_fails_on_invalid_auth_mode" => "pii invalid auth mode";
        PiiApp, "pii_auth_invalid_mode", "pii_auth_invalid_mode_fail.mjs", &[("AUTH_MODE", "permissive")], &[], "",
        "AUTH_MODE must be strict or dev, got: permissive", &["normalizeAuthMode", "AUTH_MODE must be strict or dev"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_webapp_auth_startup_fails_when_external_state_is_required_without_adapter" => "webapp explicit external state";
        Webapp, "webapp_auth_missing_external_adapter", "webapp_auth_external_state_required_fail.mjs", &[("NODE_ENV", "production"), ("AUTH_REQUIRE_EXTERNAL_SHARED_STATE", "1")], &[], "",
        "AUTH_REQUIRE_EXTERNAL_SHARED_STATE is enabled but globalThis.__soracloudSharedStateAdapter is not configured", &["AUTH_REQUIRE_EXTERNAL_SHARED_STATE", "__soracloudSharedStateAdapter", "AUTH_REQUIRE_EXTERNAL_SHARED_STATE is enabled"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_webapp_auth_startup_fails_when_external_state_is_defaulted_without_adapter" => "webapp defaulted external state";
        Webapp, "webapp_auth_default_external_adapter_required", "webapp_auth_external_state_default_required_fail.mjs", &[("NODE_ENV", "production")], &["AUTH_REQUIRE_EXTERNAL_SHARED_STATE"], "",
        "AUTH_REQUIRE_EXTERNAL_SHARED_STATE is enabled but globalThis.__soracloudSharedStateAdapter is not configured", &["AUTH_MODE === \"strict\" || IS_PRODUCTION", "AUTH_REQUIRE_EXTERNAL_SHARED_STATE is enabled"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_webapp_auth_startup_fails_when_production_disables_external_state_requirement" => "webapp disabled production external state";
        Webapp, "webapp_auth_production_disables_external_state", "webapp_auth_external_state_production_disable_fail.mjs", &[("NODE_ENV", "production")], &[], "",
        "AUTH_REQUIRE_EXTERNAL_SHARED_STATE cannot be disabled in production mode", &["AUTH_REQUIRE_EXTERNAL_SHARED_STATE cannot be disabled"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_webapp_auth_startup_fails_with_invalid_external_state_adapter_shape" => "webapp invalid external adapter";
        Webapp, "webapp_auth_invalid_external_adapter_shape", "webapp_auth_invalid_external_adapter_shape_fail.mjs", &[("NODE_ENV", "production"), ("AUTH_REQUIRE_EXTERNAL_SHARED_STATE", "1")], &[], include_str!("../test_assets/generated_webapp_auth_startup_fails_with_invalid_external_state_adapter_shape.txt"),
        "globalThis.__soracloudSharedStateAdapter.putIfAbsent must be a function", &["__soracloudSharedStateAdapter", "must be a function"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_pii_app_auth_startup_fails_when_external_state_is_required_without_adapter" => "pii explicit external state";
        PiiApp, "pii_auth_missing_external_adapter", "pii_auth_external_state_required_fail.mjs", &[("NODE_ENV", "production"), ("AUTH_REQUIRE_EXTERNAL_SHARED_STATE", "1")], &[], "",
        "AUTH_REQUIRE_EXTERNAL_SHARED_STATE is enabled but globalThis.__soracloudSharedStateAdapter is not configured", &["AUTH_REQUIRE_EXTERNAL_SHARED_STATE", "__soracloudSharedStateAdapter", "AUTH_REQUIRE_EXTERNAL_SHARED_STATE is enabled"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_pii_app_auth_startup_fails_when_external_state_is_defaulted_without_adapter" => "pii defaulted external state";
        PiiApp, "pii_auth_default_external_adapter_required", "pii_auth_external_state_default_required_fail.mjs", &[("NODE_ENV", "production")], &["AUTH_REQUIRE_EXTERNAL_SHARED_STATE"], "",
        "AUTH_REQUIRE_EXTERNAL_SHARED_STATE is enabled but globalThis.__soracloudSharedStateAdapter is not configured", &["AUTH_MODE === \"strict\" || IS_PRODUCTION", "AUTH_REQUIRE_EXTERNAL_SHARED_STATE is enabled"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_pii_app_auth_startup_fails_when_production_disables_external_state_requirement" => "pii disabled production external state";
        PiiApp, "pii_auth_production_disables_external_state", "pii_auth_external_state_production_disable_fail.mjs", &[("NODE_ENV", "production")], &[], "",
        "AUTH_REQUIRE_EXTERNAL_SHARED_STATE cannot be disabled in production mode", &["AUTH_REQUIRE_EXTERNAL_SHARED_STATE cannot be disabled"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_pii_app_auth_startup_fails_with_invalid_external_state_adapter_shape" => "pii invalid external adapter";
        PiiApp, "pii_auth_invalid_external_adapter_shape", "pii_auth_invalid_external_adapter_shape_fail.mjs", &[("NODE_ENV", "production"), ("AUTH_REQUIRE_EXTERNAL_SHARED_STATE", "1")], &[], include_str!("../test_assets/generated_pii_app_auth_startup_fails_with_invalid_external_state_adapter_shape.txt"),
        "globalThis.__soracloudSharedStateAdapter.putIfAbsent must be a function", &["__soracloudSharedStateAdapter", "must be a function"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_pii_app_auth_startup_fails_without_capability_map" => "pii missing capability map";
        PiiApp, "pii_auth_missing_capability_map", "pii_auth_missing_capability_map_fail.mjs", &[("AUTH_CAPABILITY_MAP_JSON", "")], &[], "",
        "AUTH_CAPABILITY_MAP_JSON must be provided for private endpoints", &["AUTH_CAPABILITY_MAP_JSON must be provided for private endpoints", r#"parseCapabilityMap(process.env.AUTH_CAPABILITY_MAP_JSON ?? "", true)"#]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_pii_app_auth_startup_fails_on_invalid_capability_map_json" => "pii malformed capability map";
        PiiApp, "pii_auth_invalid_capability_map", "pii_auth_invalid_capability_map_fail.mjs", &[("AUTH_CAPABILITY_MAP_JSON", "{not-json")], &[], "",
        "AUTH_CAPABILITY_MAP_JSON is invalid JSON", &["AUTH_CAPABILITY_MAP_JSON is invalid JSON"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_pii_app_auth_startup_fails_on_empty_capability_map_object" => "pii empty capability map";
        PiiApp, "pii_auth_empty_capability_map_object", "pii_auth_empty_capability_map_object_fail.mjs", &[("AUTH_CAPABILITY_MAP_JSON", "{}")], &[], "",
        "AUTH_CAPABILITY_MAP_JSON must define at least one principal", &["AUTH_CAPABILITY_MAP_JSON must define at least one principal"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_pii_app_auth_startup_fails_on_non_object_capability_map" => "pii non-object capability map";
        PiiApp, "pii_auth_non_object_capability_map", "pii_auth_non_object_capability_map_fail.mjs", &[("AUTH_CAPABILITY_MAP_JSON", "[]")], &[], "",
        "AUTH_CAPABILITY_MAP_JSON must be an object", &["AUTH_CAPABILITY_MAP_JSON must be an object"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_pii_app_auth_startup_fails_on_invalid_capability_map_principal" => "pii invalid capability principal";
        PiiApp, "pii_auth_invalid_capability_map_principal", "pii_auth_invalid_capability_map_principal_fail.mjs", &[("AUTH_CAPABILITY_MAP_JSON", r#"{"not-a-public-key":["pii.records.read"]}"#)], &[], "",
        "AUTH_CAPABILITY_MAP_JSON principal must be 32 bytes of hex", &["AUTH_CAPABILITY_MAP_JSON principal"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_pii_app_auth_startup_fails_on_empty_capability_array" => "pii empty capability list";
        PiiApp, "pii_auth_empty_capability_array", "pii_auth_empty_capability_array_fail.mjs", &[("AUTH_CAPABILITY_MAP_JSON", r#"{"1111111111111111111111111111111111111111111111111111111111111111":[]}"#)], &[], "",
        "AUTH_CAPABILITY_MAP_JSON values must be non-empty string arrays", &["AUTH_CAPABILITY_MAP_JSON values must be non-empty string arrays"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_pii_app_auth_startup_fails_on_non_array_capability_value" => "pii non-array capability value";
        PiiApp, "pii_auth_non_array_capability_value", "pii_auth_non_array_capability_value_fail.mjs", &[("AUTH_CAPABILITY_MAP_JSON", r#"{"1111111111111111111111111111111111111111111111111111111111111111":"pii.records.read"}"#)], &[], "",
        "AUTH_CAPABILITY_MAP_JSON values must be non-empty string arrays", &["AUTH_CAPABILITY_MAP_JSON values must be non-empty string arrays"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_pii_app_auth_startup_fails_on_non_string_capability" => "pii non-string capability";
        PiiApp, "pii_auth_non_string_capability", "pii_auth_non_string_capability_fail.mjs", &[("AUTH_CAPABILITY_MAP_JSON", r#"{"1111111111111111111111111111111111111111111111111111111111111111":[42]}"#)], &[], "",
        "AUTH_CAPABILITY_MAP_JSON capability must be a string", &["AUTH_CAPABILITY_MAP_JSON capability"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_pii_app_auth_startup_fails_on_blank_capability" => "pii blank capability";
        PiiApp, "pii_auth_blank_capability", "pii_auth_blank_capability_fail.mjs", &[("AUTH_CAPABILITY_MAP_JSON", r#"{"1111111111111111111111111111111111111111111111111111111111111111":[" "]}"#)], &[], "",
        "AUTH_CAPABILITY_MAP_JSON capability must not be empty", &["AUTH_CAPABILITY_MAP_JSON capability"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_pii_app_auth_startup_fails_on_invalid_public_base_url" => "pii invalid public base URL";
        PiiApp, "pii_auth_invalid_public_base_url", "pii_auth_invalid_public_base_url_fail.mjs", &[("PUBLIC_BASE_URL", "http://")], &[], "",
        "PUBLIC_BASE_URL is invalid", &["PUBLIC_BASE_URL is invalid"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_pii_app_auth_startup_fails_on_invalid_session_ttl" => "pii short session TTL";
        PiiApp, "pii_auth_invalid_session_ttl", "pii_auth_invalid_session_ttl_fail.mjs", &[("AUTH_SESSION_TTL_SECS", "59")], &[], "",
        "AUTH_SESSION_TTL_SECS must be an integer in [60, 86400]", &["AUTH_SESSION_TTL_SECS"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_pii_app_auth_startup_fails_on_non_numeric_session_ttl" => "pii non-numeric session TTL";
        PiiApp, "pii_auth_non_numeric_session_ttl", "pii_auth_non_numeric_session_ttl_fail.mjs", &[("AUTH_SESSION_TTL_SECS", "not-a-number")], &[], "",
        "AUTH_SESSION_TTL_SECS must be an integer in [60, 86400]", &["AUTH_SESSION_TTL_SECS"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_pii_app_auth_startup_fails_on_invalid_challenge_ttl" => "pii short challenge TTL";
        PiiApp, "pii_auth_invalid_challenge_ttl", "pii_auth_invalid_challenge_ttl_fail.mjs", &[("AUTH_CHALLENGE_TTL_SECS", "4")], &[], "",
        "AUTH_CHALLENGE_TTL_SECS must be an integer in [5, 900]", &["AUTH_CHALLENGE_TTL_SECS"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_pii_app_auth_startup_fails_on_challenge_ttl_above_max" => "pii long challenge TTL";
        PiiApp, "pii_auth_challenge_ttl_above_max", "pii_auth_challenge_ttl_above_max_fail.mjs", &[("AUTH_CHALLENGE_TTL_SECS", "901")], &[], "",
        "AUTH_CHALLENGE_TTL_SECS must be an integer in [5, 900]", &["AUTH_CHALLENGE_TTL_SECS"]
    );
    assert_generated_auth_startup_failure_case!(
        "generated_pii_app_auth_startup_fails_on_invalid_external_state_boolean" => "pii invalid external state boolean";
        PiiApp, "pii_auth_invalid_external_state_boolean", "pii_auth_invalid_external_state_boolean_fail.mjs", &[("AUTH_REQUIRE_EXTERNAL_SHARED_STATE", "maybe")], &[], "",
        "AUTH_REQUIRE_EXTERNAL_SHARED_STATE must be boolean (true/false/1/0)", &["AUTH_REQUIRE_EXTERNAL_SHARED_STATE", "must be boolean"]
    );
}

#[test]
fn generated_auth_external_state_adapters_mint_sessions_without_file_fallback() {
    assert_generated_auth_external_adapter(
        "webapp_auth_external_adapter",
        "agent_console",
        InitTemplate::Webapp,
        "webapp/api/server.mjs",
        "webapp_auth_external_adapter_smoke.mjs",
        "/api",
        "webapp.session.read",
        "/api/private/state",
        "private state should be readable with adapter-backed session",
    );
    assert_generated_auth_external_adapter(
        "pii_auth_external_adapter",
        "clinic_console",
        InitTemplate::PiiApp,
        "pii-app/api/server.mjs",
        "pii_auth_external_adapter_smoke.mjs",
        "/pii/api",
        "pii.records.read",
        "/pii/api/consent/state",
        "pii.records.read route should succeed with adapter-backed session",
    );
}

#[test]
fn generated_auth_startup_failure_case_map_is_complete() {
    assert_eq!(GENERATED_AUTH_STARTUP_FAILURE_CASE_MAP.len(), 27);
    assert_eq!(
        GENERATED_AUTH_STARTUP_FAILURE_CASE_MAP
            .iter()
            .map(|(_, label)| *label)
            .collect::<BTreeSet<_>>()
            .len(),
        GENERATED_AUTH_STARTUP_FAILURE_CASE_MAP.len(),
    );
}
#[test]
fn generated_webapp_private_route_requires_non_empty_capability_map() {
    let dir = temp_dir("webapp_auth_capability_map_required");
    init_service_template(&dir, "agent_console", InitTemplate::Webapp);

    let server_path = dir.join("webapp/api/server.mjs");
    if !node_available() {
        eprintln!(
            "node unavailable; validating static capability-map-required markers in webapp scaffold"
        );
        let api = fs::read_to_string(&server_path).expect("read webapp api");
        assert_contains_all!(api => "AUTH_CAPABILITY_MAP_REQUIRED" "capability map is required");
        return;
    }

    let harness_path = dir.join("webapp_auth_capability_map_required.mjs");
    let mut script = include_str!(
        "../test_assets/generated_webapp_private_route_requires_non_empty_capability_map.mjs"
    )
    .to_owned();
    script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
    fs::write(&harness_path, script).expect("write node harness");
    run_node_harness(&harness_path);
}

#[test]
fn generated_webapp_auth_smoke_rejects_replay_and_supports_shared_sessions() {
    let dir = temp_dir("webapp_auth_smoke");
    init_service_template(&dir, "agent_console", InitTemplate::Webapp);

    let server_path = dir.join("webapp/api/server.mjs");
    if !node_available() {
        eprintln!("node unavailable; validating static webapp replay/session markers in scaffold");
        let api = fs::read_to_string(&server_path).expect("read webapp api");
        assert_contains_all!(api => "AUTH_CHALLENGE_REPLAYED" "AUTH_CHALLENGE_EXPIRED" "AUTH_CHALLENGE_NOT_FOUND" "AUTH_CHALLENGE_PRINCIPAL_MISMATCH" "AUTH_SIGNATURE_INVALID" "SameSite=Strict" "/api/private/state");
        return;
    }

    let state_file = dir.join(".shared_auth_state.json");
    let harness_path = dir.join("webapp_auth_smoke.mjs");
    let mut script = include_str!(
        "../test_assets/generated_webapp_auth_smoke_rejects_replay_and_supports_shared_sessions.mjs"
    )
    .to_owned();
    script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
    script = script.replace("__STATE_FILE__", &js_string_literal(&state_file));
    fs::write(&harness_path, script).expect("write node harness");
    run_node_harness(&harness_path);
}

#[test]
fn generated_auth_replay_lock_contention_is_fail_closed() {
    assert_generated_auth_replay_lock_contention(
        "webapp_auth_replay_lock_contention",
        "agent_console",
        InitTemplate::Webapp,
        "webapp/api/server.mjs",
        "webapp_auth_replay_lock_contention.mjs",
        "/api/auth",
        "webapp.session.read",
    );
    assert_generated_auth_replay_lock_contention(
        "pii_auth_replay_lock_contention",
        "clinic_console",
        InitTemplate::PiiApp,
        "pii-app/api/server.mjs",
        "pii_auth_replay_lock_contention.mjs",
        "/pii/api/auth",
        "pii.records.read",
    );
}

fn assert_generated_auth_origin_mismatch(
    fixture: &str,
    service: &str,
    template: InitTemplate,
    server_relative_path: &str,
    harness_name: &str,
) {
    let dir = temp_dir(fixture);
    init_service_template(&dir, service, template);

    let server_path = dir.join(server_relative_path);
    if !node_available() {
        eprintln!("node unavailable; validating static origin-mismatch markers in scaffold");
        let api = fs::read_to_string(&server_path).expect("read generated api");
        assert_contains_all!(api => "AUTH_ORIGIN_MISMATCH" "requestOrigin(req)" "shouldUseSecureCookie");
        return;
    }

    let harness_path = dir.join(harness_name);
    let mut script =
        include_str!("../test_assets/generated_webapp_auth_smoke_rejects_origin_mismatch.mjs")
            .to_owned();
    script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
    fs::write(&harness_path, script).expect("write node harness");
    run_node_harness(&harness_path);
}

#[test]
fn generated_auth_smoke_rejects_origin_mismatch() {
    assert_generated_auth_origin_mismatch(
        "webapp_auth_origin_mismatch",
        "agent_console",
        InitTemplate::Webapp,
        "webapp/api/server.mjs",
        "webapp_auth_origin_mismatch.mjs",
    );
    assert_generated_auth_origin_mismatch(
        "pii_auth_origin_mismatch",
        "clinic_console",
        InitTemplate::PiiApp,
        "pii-app/api/server.mjs",
        "pii_auth_origin_mismatch.mjs",
    );
}

#[test]
fn generated_pii_app_auth_smoke_enforces_capability_authorization() {
    let dir = temp_dir("pii_auth_smoke");
    init_service_template(&dir, "clinic_console", InitTemplate::PiiApp);

    let server_path = dir.join("pii-app/api/server.mjs");
    if !node_available() {
        eprintln!("node unavailable; validating static pii-app capability markers in scaffold");
        let api = fs::read_to_string(&server_path).expect("read pii api");
        assert_contains_all!(api => "AUTH_FORBIDDEN" "required_capability" "pii.consent.grant" "pii.consent.revoke" "pii.records.retention.sweep" "pii.records.delete" "pii.records.read");
        return;
    }

    let state_file = dir.join(".shared_auth_state.json");
    let harness_path = dir.join("pii_auth_smoke.mjs");
    let mut script = include_str!(
        "../test_assets/generated_pii_app_auth_smoke_enforces_capability_authorization.mjs"
    )
    .to_owned();
    script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
    script = script.replace("__STATE_FILE__", &js_string_literal(&state_file));
    fs::write(&harness_path, script).expect("write node harness");
    run_node_harness(&harness_path);
}

#[test]
fn generated_pii_app_auth_core_normalizes_capabilities_and_parses_success_values() {
    run_generated_pii_app_auth_core_harness(
        "pii_auth_core_success_values",
        "pii_auth_core_success_values.mjs",
        &[
            ("AUTH_CHALLENGE_TTL_SECS", "5"),
            ("AUTH_REQUIRE_EXTERNAL_SHARED_STATE", "off"),
            ("AUTH_SESSION_TTL_SECS", "86400"),
            ("PUBLIC_BASE_URL", ""),
        ],
        &[
            "normalizedCapabilities.sort()",
            "Array.from(new Set(normalizedCapabilities))",
            "parseBooleanEnv",
            "parsePositiveIntEnv",
            "parsePublicOrigin",
        ],
        include_str!(
            "../test_assets/generated_pii_app_auth_core_normalizes_capabilities_and_parses_success_values.mjs"
        ),
    );
}

#[test]
fn generated_pii_app_auth_core_persists_file_state_canonically() {
    run_generated_pii_app_auth_core_harness(
        "pii_auth_core_file_state",
        "pii_auth_core_file_state.mjs",
        &[],
        &[
            "stableJsonStringify",
            "readAuthStateSnapshot",
            "statePutIfAbsent",
            "stateEntries",
        ],
        include_str!(
            "../test_assets/generated_pii_app_auth_core_persists_file_state_canonically.txt"
        ),
    );
}

#[test]
fn generated_pii_app_auth_core_uses_and_validates_shared_state_adapter() {
    run_generated_pii_app_auth_core_harness_with_setup(
        "pii_auth_core_shared_adapter",
        "pii_auth_core_shared_adapter.mjs",
        &[("AUTH_REQUIRE_EXTERNAL_SHARED_STATE", "1")],
        &[
            "SHARED_STATE_ADAPTER",
            "shared state adapter putIfAbsent(key, value) must return boolean",
            "shared state adapter entries(prefix) must return [key, value][]",
        ],
        include_str!(
            "../test_assets/generated_pii_app_auth_core_uses_and_validates_shared_state_adapter.txt"
        ),
        include_str!(
            "../test_assets/generated_pii_app_auth_core_uses_and_validates_shared_state_adapter_2.txt"
        ),
    );
}

#[test]
fn generated_pii_app_auth_core_handles_session_tokens_cookies_and_origins() {
    run_generated_pii_app_auth_core_harness(
        "pii_auth_core_session_cookie",
        "pii_auth_core_session_cookie.mjs",
        &[("PUBLIC_BASE_URL", "")],
        &[
            "parseCookies",
            "requestOrigin",
            "buildSetCookieHeader",
            "getSessionFromRequest",
        ],
        include_str!(
            "../test_assets/generated_pii_app_auth_core_handles_session_tokens_cookies_and_origins.mjs"
        ),
    );
}

#[test]
fn generated_pii_app_auth_core_cleans_expired_records_and_manages_consume_locks() {
    run_generated_pii_app_auth_core_harness(
        "pii_auth_core_cleanup_locks",
        "pii_auth_core_cleanup_locks.mjs",
        &[],
        &[
            "cleanupExpiredAuthRecords",
            "acquireChallengeConsumeLock",
            "releaseChallengeConsumeLock",
            "challengeExpiredStateKey",
        ],
        include_str!(
            "../test_assets/generated_pii_app_auth_core_cleans_expired_records_and_manages_consume_locks.mjs"
        ),
    );
}

#[test]
fn generated_pii_app_auth_core_handlers_reject_login_auth_failures() {
    run_generated_pii_app_auth_core_harness(
        "pii_auth_core_login_failures",
        "pii_auth_core_login_failures.mjs",
        &[("PUBLIC_BASE_URL", "")],
        &[
            "AUTH_CHALLENGE_EXPIRED",
            "AUTH_CHALLENGE_NOT_FOUND",
            "AUTH_CHALLENGE_PRINCIPAL_MISMATCH",
            "AUTH_ORIGIN_MISMATCH",
            "AUTH_SIGNATURE_INVALID",
        ],
        include_str!(
            "../test_assets/generated_pii_app_auth_core_handlers_reject_login_auth_failures.mjs"
        ),
    );
}

#[test]
fn generated_pii_app_auth_core_handlers_complete_login_me_and_logout() {
    run_generated_pii_app_auth_core_harness(
        "pii_auth_core_handlers_success",
        "pii_auth_core_handlers_success.mjs",
        &[("PUBLIC_BASE_URL", "")],
        &[
            "handleAuthChallenge",
            "handleAuthLogin",
            "handleAuthMe",
            "handleAuthLogout",
        ],
        include_str!(
            "../test_assets/generated_pii_app_auth_core_handlers_complete_login_me_and_logout.mjs"
        ),
    );
}

#[test]
fn generated_pii_app_auth_core_handlers_reject_bad_request_bodies() {
    run_generated_pii_app_auth_core_harness(
        "pii_auth_core_handlers_bad_requests",
        "pii_auth_core_handlers_bad_requests.mjs",
        &[],
        &["readJson", "sendAuthError", "INVALID_REQUEST"],
        include_str!(
            "../test_assets/generated_pii_app_auth_core_handlers_reject_bad_request_bodies.mjs"
        ),
    );
}

#[test]
fn generated_pii_app_auth_smoke_supports_shared_sessions_and_cross_replica_logout_invalidation() {
    let dir = temp_dir("pii_auth_shared_session_smoke");
    init_service_template(&dir, "clinic_console", InitTemplate::PiiApp);

    let server_path = dir.join("pii-app/api/server.mjs");
    if !node_available() {
        eprintln!("node unavailable; validating static pii replay/session markers in scaffold");
        let api = fs::read_to_string(&server_path).expect("read pii api");
        assert_contains_all!(api => "AUTH_CHALLENGE_REPLAYED" "AUTH_CHALLENGE_EXPIRED" "AUTH_CHALLENGE_NOT_FOUND" "AUTH_CHALLENGE_PRINCIPAL_MISMATCH" "AUTH_SIGNATURE_INVALID" "AUTH_SESSION_PREFIX" "SameSite=Strict" "/pii/api/consent/state");
        return;
    }

    let state_file = dir.join(".shared_auth_state.json");
    let harness_path = dir.join("pii_auth_shared_session_smoke.mjs");
    let mut script = include_str!("../test_assets/generated_pii_app_auth_smoke_supports_shared_sessions_and_cross_replica_logout_invalidation.mjs")
        .to_owned();
    script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
    script = script.replace("__STATE_FILE__", &js_string_literal(&state_file));
    fs::write(&harness_path, script).expect("write node harness");
    run_node_harness(&harness_path);
}

#[test]
fn legacy_health_app_template_selector_is_rejected() {
    use clap::ValueEnum;

    let parsed =
        <InitTemplate as ValueEnum>::from_str("health-app", true).expect_err("must reject");
    assert!(
        parsed.contains("health-app"),
        "error message should mention rejected selector: {parsed}"
    );
    let parsed_new =
        <InitTemplate as ValueEnum>::from_str("pii-app", true).expect("pii-app must parse");
    assert_eq!(parsed_new, InitTemplate::PiiApp);
    let parsed_hayahi =
        <InitTemplate as ValueEnum>::from_str("hayahi-app", true).expect("hayahi-app must parse");
    assert_eq!(parsed_hayahi, InitTemplate::HayahiApp);
    let parsed_http_service = <InitTemplate as ValueEnum>::from_str("http-service", true)
        .expect("http-service must parse");
    assert_eq!(parsed_http_service, InitTemplate::HttpService);
    let parsed_split_app =
        <AppInitTemplate as ValueEnum>::from_str("split-app", true).expect("split-app must parse");
    assert_eq!(parsed_split_app, AppInitTemplate::SplitApp);
}
fn assert_generated_auth_replay_lock_contention(
    dir_name: &str,
    service_name: &str,
    template: InitTemplate,
    server_relative_path: &str,
    harness_name: &str,
    auth_prefix: &str,
    capability: &str,
) {
    let dir = temp_dir(dir_name);
    init_service_template(&dir, service_name, template);
    let server_path = dir.join(server_relative_path);
    if !node_available() {
        let api = fs::read_to_string(&server_path).expect("read generated auth api");
        for marker in [
            "acquireChallengeConsumeLock",
            "statePutIfAbsent",
            "AUTH_CHALLENGE_REPLAYED",
        ] {
            assert!(
                api.contains(marker),
                "{dir_name} missing replay marker {marker}"
            );
        }
        return;
    }

    let harness_path = dir.join(harness_name);
    let mut script =
        include_str!("../test_assets/assert_generated_auth_replay_lock_contention.mjs").to_owned();
    script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
    let api_prefix = auth_prefix
        .strip_suffix("/auth")
        .expect("auth prefix must end with /auth");
    script = script.replace("__HEALTH_ROUTE__", &format!("{api_prefix}/healthz"));
    script = script.replace("__AUTH_PREFIX__", auth_prefix);
    script = script.replace("__CAPABILITY__", capability);
    fs::write(&harness_path, script).expect("write replay-lock node harness");
    run_node_harness(&harness_path);
}
fn assert_generated_auth_external_adapter(
    dir_name: &str,
    service_name: &str,
    template: InitTemplate,
    server_relative_path: &str,
    harness_name: &str,
    auth_prefix: &str,
    capability: &str,
    state_route: &str,
    read_description: &str,
) {
    let dir = temp_dir(dir_name);
    init_service_template(&dir, service_name, template);
    let server_path = dir.join(server_relative_path);
    if !node_available() {
        let api = fs::read_to_string(&server_path).expect("read generated auth api");
        for marker in [
            "__soracloudSharedStateAdapter",
            "AUTH_REQUIRE_EXTERNAL_SHARED_STATE",
            "shared state adapter entries(prefix) must return [key, value][]",
        ] {
            assert!(
                api.contains(marker),
                "{dir_name} missing adapter marker {marker}"
            );
        }
        return;
    }

    let harness_path = dir.join(harness_name);
    let mut script =
        include_str!("../test_assets/assert_generated_auth_external_adapter.mjs").to_owned();
    script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
    script = script.replace("__AUTH_PREFIX__", auth_prefix);
    script = script.replace("__CAPABILITY__", capability);
    script = script.replace("__STATE_ROUTE__", state_route);
    script = script.replace("__READ_DESCRIPTION__", read_description);
    fs::write(&harness_path, script).expect("write external-adapter node harness");
    run_node_harness(&harness_path);
}
