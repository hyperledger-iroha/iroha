//! Bounds that keep every admitted service revision and host record processable by its host.
use super::*;

fn material(len: usize) -> String {
    "n".repeat(len)
}

#[test]
fn material_names_map_to_one_bounded_file_below_their_root() {
    let longest_segment = material(SORA_SERVICE_MATERIAL_NAME_SEGMENT_MAX_BYTES_V1);
    let longest_name = format!(
        "{longest_segment}/{}",
        material(SORA_SERVICE_MATERIAL_NAME_MAX_BYTES_V1 - longest_segment.len() - 1)
    );
    for name in [
        "ui",
        "ui/theme",
        "a/b/c/d",
        "a..b",
        ".env",
        "設定/色",
        &longest_name,
    ] {
        check_sora_service_material_name_v1(name)
            .unwrap_or_else(|reason| panic!("`{name}` must be accepted: {reason}"));
    }
    let long_segment = material(SORA_SERVICE_MATERIAL_NAME_SEGMENT_MAX_BYTES_V1 + 1);
    let long_name = format!("{longest_name}n");
    for name in [
        "",
        "  ",
        " ui",
        "ui ",
        "/ui",
        "ui/",
        "ui//theme",
        ".",
        "..",
        "ui/./theme",
        "ui/../theme",
        "ui\ntheme",
        "a/b/c/d/e",
        &long_segment,
        &long_name,
    ] {
        assert!(
            check_sora_service_material_name_v1(name).is_err(),
            "`{}` must be refused",
            name.escape_debug()
        );
    }
}

#[test]
fn material_names_may_not_be_files_and_directories_at_once() {
    for (names, conflict) in [
        (vec!["ui", "ui/theme"], Some(("ui", "ui/theme"))),
        (vec!["ui/theme", "ui"], Some(("ui", "ui/theme"))),
        (vec!["ui", "ui-kit", "ui/a/b"], Some(("ui", "ui/a/b"))),
        (vec!["ui/theme", "ui/theme-dark", "uitheme"], None),
        (vec!["ui/theme", "ui/theme"], None),
        (vec![], None),
    ] {
        assert_eq!(find_sora_service_material_conflict_v1(names), conflict);
    }
}

#[test]
fn container_validate_applies_the_material_rule_to_every_declared_name() {
    let mut container = sample_container();
    container.required_config_names = vec!["ui".to_owned(), "ui/theme".to_owned()];
    assert_soracloud_invalid_field(
        container.validate().expect_err("conflicting config names"),
        "required_config_names",
    );
    container.required_config_names = vec!["a/b/c/d/e".to_owned()];
    assert_soracloud_invalid_field(
        container.validate().expect_err("too deep config name"),
        "required_config_names",
    );
    container.required_config_names = Vec::new();
    container.required_secret_names = vec!["db".to_owned(), "db/password".to_owned()];
    assert_soracloud_invalid_field(
        container.validate().expect_err("conflicting secret names"),
        "required_secret_names",
    );
    container.required_secret_names = Vec::new();
    container.required_config_names = vec!["theme".to_owned()];
    container.config_exports = ["ui", "ui/theme.json"]
        .map(|path| SoraConfigExportV1 {
            config_name: "theme".to_owned(),
            target: SoraConfigExportTargetV1::File(path.to_owned()),
        })
        .to_vec();
    assert_soracloud_invalid_field(
        container.validate().expect_err("conflicting export files"),
        "config_exports",
    );
}

#[test]
fn config_export_files_keep_a_portable_spelling() {
    for path in ["runtime/theme.json", "a..b", "A-1_b/c.json"] {
        check_sora_config_export_file_path_v1(path)
            .unwrap_or_else(|reason| panic!("`{path}` must be accepted: {reason}"));
    }
    for path in ["設定.json", "a b", "a:b", "../a", "/a", "a/b/c/d/e"] {
        assert!(
            check_sora_config_export_file_path_v1(path).is_err(),
            "`{path}` must be refused"
        );
    }
}

#[test]
fn deployed_materials_may_not_shadow_each_other() {
    let (_, mut deployment) = sample_hosted_active_bundle_and_deployment();
    let config = |name: &str| {
        let value_json = Json::from(norito::json!(true));
        SoraServiceConfigEntryV1 {
            schema_version: SORA_SERVICE_CONFIG_ENTRY_VERSION_V1,
            config_name: name.to_owned(),
            value_hash: Hash::new(
                canonical_service_config_json_payload(&value_json).expect("canonical payload"),
            ),
            value_json,
            last_update_sequence: 1,
        }
    };
    deployment.config_generation = 1;
    deployment.service_configs =
        BTreeMap::from(["ui", "ui-kit"].map(|name| (name.to_owned(), config(name))));
    deployment.validate().expect("separate files");
    deployment
        .service_configs
        .insert("ui/theme".to_owned(), config("ui/theme"));
    assert_soracloud_invalid_field(
        deployment
            .validate()
            .expect_err("one name may not be a parent of another"),
        "service_configs",
    );
}

#[test]
fn artifact_and_bundle_paths_fit_the_host_bound() {
    let longest = format!("/{}", material(SORA_ARTIFACT_PATH_MAX_BYTES_V1 - 1));
    let mut container = sample_container();
    container.bundle_path.clone_from(&longest);
    container.validate().expect("longest bundle path");
    container.bundle_path.push('n');
    assert_soracloud_invalid_field(
        container
            .validate()
            .expect_err("bundle path above the bound"),
        "bundle_path",
    );
    let mut service = sample_service(Vec::new());
    service.artifacts[0].artifact_path.clone_from(&longest);
    service.validate().expect("longest artifact path");
    service.artifacts[0].artifact_path.push('n');
    service
        .validate()
        .expect_err("artifact path above the bound");
}

#[test]
fn healthcheck_paths_are_bounded_unescaped_url_paths() {
    let mut container = sample_container();
    let longest = format!("/{}", material(SORA_HTTP_PATH_MAX_BYTES_V1 - 1));
    for path in ["/", "/healthz", "/a..b/~c;v=1", &longest] {
        container.lifecycle.healthcheck_path = Some(path.to_owned());
        container
            .validate()
            .unwrap_or_else(|error| panic!("`{path}` must be accepted: {error}"));
    }
    let too_long = format!("{longest}n");
    for path in [
        "healthz",
        "/healthz/",
        "/a//b",
        "/a/../b",
        "/a%2fb",
        "/a?b",
        "/a b",
        "/\u{e9}",
        "/a\"b",
        "/a|b",
        &too_long,
    ] {
        container.lifecycle.healthcheck_path = Some(path.to_owned());
        assert_soracloud_invalid_field(
            container
                .validate()
                .expect_err("a host cannot probe this path"),
            "lifecycle.healthcheck_path",
        );
    }
}

#[test]
fn public_routes_stay_below_the_torii_gateway_mount() {
    let mut service = sample_service(Vec::new());
    let mut check = |prefix: &str, visibility| {
        let route = service.route.as_mut().expect("sample route");
        route.path_prefix = prefix.to_owned();
        route.visibility = visibility;
        service.validate()
    };
    for prefix in ["/api", "/api/v1", "/api/v1/orders"] {
        check(prefix, SoraRouteVisibilityV1::Public)
            .unwrap_or_else(|error| panic!("`{prefix}` must be accepted: {error}"));
    }
    for prefix in [
        "/",
        "/app",
        "/apiary",
        "/pii/api",
        "/API",
        "/api/",
        "/api//v1",
        "/api/./v1",
        "/api/../v1",
        "/api/%76",
        "api",
    ] {
        assert_soracloud_invalid_field(
            check(prefix, SoraRouteVisibilityV1::Public)
                .expect_err("Torii cannot serve this public prefix"),
            "route.path_prefix",
        );
    }
    assert!(matches!(
        check("", SoraRouteVisibilityV1::Public),
        Err(SoracloudManifestError::EmptyField {
            field: "route.path_prefix",
            ..
        })
    ));
    check("/internal", SoraRouteVisibilityV1::Internal)
        .expect("an internal route does not use the public gateway");
}

#[test]
fn route_prefix_is_required_for_public_and_internal_routes() {
    let mut service = sample_service(Vec::new());
    for visibility in [
        SoraRouteVisibilityV1::Public,
        SoraRouteVisibilityV1::Internal,
    ] {
        for prefix in ["", " \t"] {
            let route = service.route.as_mut().expect("sample route");
            route.visibility = visibility;
            route.path_prefix = prefix.to_owned();
            assert_eq!(
                service.validate(),
                Err(SoracloudManifestError::EmptyField {
                    manifest: "sora service manifest",
                    field: "route.path_prefix",
                })
            );
        }
    }
}

#[test]
fn inrou_containers_may_not_require_undelivered_materials() {
    let mut container = sample_container();
    container.runtime = SoraContainerRuntimeV1::Inrou;
    container.entrypoint = "/app/bin/service".to_owned();
    container.inrou = Some(sample_inrou_manifest());
    container.capabilities.network = SoraNetworkPolicyV1::Isolated;
    container.required_config_names = vec!["theme".to_owned()];
    let export = |target| {
        vec![SoraConfigExportV1 {
            config_name: "theme".to_owned(),
            target,
        }]
    };
    container.config_exports = export(SoraConfigExportTargetV1::Env("THEME_JSON".to_owned()));
    container
        .validate()
        .expect("the guest receives environment exports");

    container.config_exports = export(SoraConfigExportTargetV1::File("theme.json".to_owned()));
    assert_soracloud_invalid_field(
        container
            .validate()
            .expect_err("the guest receives no exported files"),
        "config_exports",
    );
    container.config_exports.clear();
    container.required_secret_names = vec!["db/password".to_owned()];
    assert_soracloud_invalid_field(
        container
            .validate()
            .expect_err("the guest receives no secrets"),
        "required_secret_names",
    );
    container.runtime = SoraContainerRuntimeV1::Ivm;
    container.inrou = None;
    container
        .validate()
        .expect("an IVM service reads its secrets through the host");
}

#[test]
fn host_adverts_have_a_bounded_lifetime_and_keep_their_watermark() {
    let mut advert = sample_inrou_host_capability_record();
    let signed_at = advert.advertised_at_ms;
    let max = SORA_INROU_HOST_ADVERT_MAX_LIFETIME_MS_V1;
    advert.heartbeat_expires_at_ms = signed_at + max;
    advert.validate().expect("longest advert");
    assert!(advert.is_active_at(signed_at + max - 1));
    assert!(advert.can_host_replicas_at(signed_at + max - 1));
    assert!(!advert.is_active_at(signed_at + max));

    for expires_at_ms in [signed_at + max + 1, u64::MAX, signed_at - 1] {
        advert.heartbeat_expires_at_ms = expires_at_ms;
        assert_soracloud_invalid_field(
            advert.validate().expect_err("lifetime outside its bound"),
            "heartbeat_expires_at_ms",
        );
        assert!(!advert.can_host_replicas_at(signed_at));
    }

    advert.heartbeat_expires_at_ms = signed_at + max;
    assert!(!advert.is_withdrawn());
    advert.withdraw();
    advert.validate().expect("a withdrawn advert stays valid");
    assert!(advert.is_withdrawn());
    assert_eq!(advert.advertised_at_ms, signed_at);
    // A block time before the signing time must not revive the advert.
    for now_ms in [0, signed_at - 1, signed_at, signed_at + 1] {
        assert!(!advert.is_active_at(now_ms));
        assert!(!advert.can_host_replicas_at(now_ms));
    }
    assert!(!advert.watermark_lapsed_at(signed_at + max - 1));
    assert!(advert.watermark_lapsed_at(signed_at + max));
}

#[test]
fn replica_observations_name_a_real_process_generation() {
    let mut observation = sample_inrou_replica_runtime_state();
    observation.config_generation = 0;
    observation
        .validate()
        .expect("a service without configs has generation zero");
    observation.process_generation = 0;
    assert_soracloud_invalid_field(
        observation
            .validate()
            .expect_err("no process has generation zero"),
        "process_generation",
    );
}

#[test]
fn shared_lease_members_may_be_refunded_more_than_they_paid() {
    let mut member = sample_hf_shared_lease_member();
    member.total_refunded = member
        .total_paid
        .checked_add(&member.total_paid)
        .expect("twice the payment");
    member
        .validate()
        .expect("later joiners pay the refunds, so no member's payment limits them");
}

#[test]
fn rollout_failures_add_up_only_inside_the_health_window() {
    let rollout = SoraServiceRolloutStateV1 {
        schema_version: SORA_SERVICE_ROLLOUT_STATE_VERSION_V1,
        rollout_handle: "portal:rollout:1".to_owned(),
        baseline_version: "1.0.0".to_owned(),
        candidate_version: "1.1.0".to_owned(),
        canary_percent: 10,
        traffic_percent: 10,
        stage: SoraRolloutStageV1::Canary,
        health_failures: 1,
        max_health_failures: 2,
        health_window_secs: 30,
        created_sequence: 1,
        updated_sequence: 2,
    };
    assert_eq!(rollout.health_failures_after(1_000, 1_000), 2);
    assert_eq!(rollout.health_failures_after(1_000, 31_000), 2);
    assert_eq!(rollout.health_failures_after(1_000, 31_001), 1);
    // Block time never runs backwards; an equal or earlier time stays inside the window.
    assert_eq!(rollout.health_failures_after(1_000, 0), 2);
}
