use super::*;
use iroha::data_model::soracloud::{
    SECRET_ENVELOPE_VERSION_V1, SecretEnvelopeEncryptionV1, SoraInrouGuestImageV1,
    SoraInrouGuestIsaV1, SoraServiceExecutionPlaneV1,
};
use iroha::data_model::{
    isi::sorafs::RegisterPinManifest,
    nexus::{DataSpaceId, FeeDebitSource},
    transaction::SignedTransaction,
};
use iroha_crypto::Algorithm;
use iroha_torii_shared::{
    FeeQuoteDecision, FeeQuoteObservation, FeeQuoteRequest, FeeQuoteResponse,
};
use iroha_version::codec::DecodeVersioned as _;
use norito::json::Value;
use rand::rand_core::{TryCryptoRng, TryRngCore};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    net::{TcpListener, TcpStream},
    path::Path,
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

macro_rules! assert_contains_all {
    ($haystack:ident => $($needle:literal)*) => {
        assert_text_contains_all(&$haystack, &[$($needle),*]);
    };
}

macro_rules! assert_contains_none {
    ($haystack:ident => $($needle:literal)*) => {
        assert_text_contains_none(&$haystack, &[$($needle),*]);
    };
}

struct FailingSoracloudSignatureNonceRng;

#[derive(Debug)]
struct FailingSoracloudSignatureNonceRngError;

#[test]
fn scaffold_template_renderer_replaces_markers_without_reprocessing_values() {
    const FIRST: &str = "__SORACLOUD_TEMPLATE_FIRST_DISPLAY__";
    const SECOND: &str = "__SORACLOUD_TEMPLATE_SECOND_DISPLAY__";
    let rendered = render_soracloud_template(
        "__SORACLOUD_TEMPLATE_FIRST_DISPLAY__/__SORACLOUD_TEMPLATE_SECOND_DISPLAY__/__SORACLOUD_TEMPLATE_FIRST_DISPLAY__",
        &[(FIRST, SECOND), (SECOND, "tail")],
    );

    assert_eq!(rendered, format!("{SECOND}/tail/{SECOND}"));
}

impl fmt::Display for FailingSoracloudSignatureNonceRngError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("failing Soracloud signature nonce RNG")
    }
}

impl TryRngCore for FailingSoracloudSignatureNonceRng {
    type Error = FailingSoracloudSignatureNonceRngError;

    fn try_next_u32(&mut self) -> std::result::Result<u32, Self::Error> {
        Err(FailingSoracloudSignatureNonceRngError)
    }

    fn try_next_u64(&mut self) -> std::result::Result<u64, Self::Error> {
        Err(FailingSoracloudSignatureNonceRngError)
    }

    fn try_fill_bytes(&mut self, _dst: &mut [u8]) -> std::result::Result<(), Self::Error> {
        Err(FailingSoracloudSignatureNonceRngError)
    }
}

impl TryCryptoRng for FailingSoracloudSignatureNonceRng {}

fn temp_dir(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("time")
        .as_nanos();
    let path = std::env::temp_dir().join(format!("iroha_soracloud_cli_{name}_{nanos}"));
    fs::create_dir_all(&path).expect("create temp dir");
    path
}

fn init_service_template(dir: &Path, service_name: &str, template: InitTemplate) -> InitOutput {
    InitArgs {
        output_dir: dir.to_owned(),
        service_name: service_name.to_owned(),
        service_version: "1.0.0".to_owned(),
        template,
        overwrite: false,
    }
    .run()
    .unwrap_or_else(|error| panic!("{service_name} template init should succeed: {error:?}"))
}

fn init_http_service_fixture(name: &str) -> PathBuf {
    let dir = temp_dir(name);
    init_service_template(&dir, "echo_console", InitTemplate::HttpService);
    dir
}

fn init_app_template(dir: &Path, template: AppInitTemplate) -> AppInitOutput {
    AppInitArgs {
        output_dir: dir.to_owned(),
        app_name: "travel_ops".to_owned(),
        app_version: "1.0.0".to_owned(),
        template,
        existing_repo: false,
        public_host: None,
        static_site_dist_dir: None,
        overwrite: false,
    }
    .run()
    .unwrap_or_else(|error| panic!("travel_ops app template init should succeed: {error:?}"))
}

fn init_app_fixture(name: &str, template: AppInitTemplate) -> PathBuf {
    let dir = temp_dir(name);
    init_app_template(&dir, template);
    dir
}

fn run_service_local_dev_fixture(dir: &Path, dry_run: bool) -> ServiceWorkspaceScriptOutput {
    LocalDevArgs {
        container: dir.join("container_manifest.json"),
        service: dir.join("service_manifest.json"),
        dry_run,
    }
    .run()
    .expect("service dev should succeed")
}

fn run_app_local_dev_fixture(dir: &Path, dry_run: bool) -> AppLocalDevOutput {
    AppLocalDevArgs {
        manifest: dir.join("app_manifest.json"),
        dry_run,
    }
    .run()
    .expect("app dev should succeed")
}

fn run_app_build_and_sync_fixture(dir: &Path, dry_run: bool) -> AppBuildAndSyncOutput {
    AppBuildAndSyncArgs {
        manifest: dir.join("app_manifest.json"),
        dry_run,
    }
    .run()
    .expect("app build-and-sync should succeed")
}

fn run_app_status_fixture(dir: &Path, server: &MockHttpServer) -> AppStatusOutput {
    AppStatusArgs {
        manifest: dir.join("app_manifest.json"),
        control: mock_live_control(server, None),
    }
    .run()
    .expect("app status should succeed")
}

fn write_split_app_build_outputs(dir: &Path, label: &str) {
    fs::create_dir_all(dir.join("frontend/dist")).expect("create frontend dist dir");
    fs::write(
        dir.join("frontend/dist/index.html"),
        "<!doctype html><title>Travel Ops Split</title>",
    )
    .expect("write frontend index");
    fs::create_dir_all(dir.join("services/live/build")).expect("create live build dir");
    fs::create_dir_all(dir.join("services/vault/build")).expect("create vault build dir");
    write_test_inrou_guest_images(&dir.join("services/live/inrou"), label);
    fs::write(
        dir.join("services/live/build/live-api.tgz"),
        format!("{label}-live-bundle"),
    )
    .expect("write live bundle");
    fs::write(
        dir.join("services/vault/build/vault-api.to"),
        format!("{label}-vault-bundle"),
    )
    .expect("write vault bundle");
}

fn install_executable_test_script(dir: &Path, name: &str, source: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, source).unwrap_or_else(|error| panic!("write {name}: {error}"));
    mark_template_file_executable(&path)
        .unwrap_or_else(|error| panic!("mark {name} executable: {error}"));
    path
}

fn read_fixture_file(root: &Path, relative_path: &str) -> String {
    fs::read_to_string(root.join(relative_path))
        .unwrap_or_else(|error| panic!("read {relative_path}: {error}"))
}

fn assert_fixture_file_eq(root: &Path, relative_path: &str, expected: &str) {
    assert_eq!(read_fixture_file(root, relative_path), expected);
}

fn assert_json_string(value: &norito::json::Value, field: &str, expected: &str) {
    assert_eq!(
        value.get(field).and_then(norito::json::Value::as_str),
        Some(expected)
    );
}

fn service_route_prefix(service: &SoraServiceManifestV1) -> Option<&str> {
    service
        .route
        .as_ref()
        .map(|route| route.path_prefix.as_str())
}

fn service_has_state_binding(service: &SoraServiceManifestV1, key_prefix: &str) -> bool {
    service
        .state_bindings
        .iter()
        .any(|binding| binding.key_prefix == key_prefix)
}

fn service_has_handler_route(service: &SoraServiceManifestV1, route_path: &str) -> bool {
    service
        .handlers
        .iter()
        .any(|handler| handler.route_path.as_deref() == Some(route_path))
}

fn assert_state_bindings(
    service: &SoraServiceManifestV1,
    cases: &[(&str, Option<&str>, Option<SoraStateEncryptionV1>)],
) {
    for &(key_prefix, binding_name, encryption) in cases {
        assert!(service.state_bindings.iter().any(|binding| {
            binding.key_prefix == key_prefix
                && binding_name
                    .map(|name| binding.binding_name.as_ref() == name)
                    .unwrap_or(true)
                && encryption
                    .map(|policy| binding.encryption == policy)
                    .unwrap_or(true)
        }));
    }
}

fn assert_handler_classes(
    service: &SoraServiceManifestV1,
    cases: &[(usize, SoraServiceHandlerClassV1)],
) {
    for &(index, class) in cases {
        assert_eq!(service.handlers[index].class, class);
    }
}

fn assert_handler_routes(service: &SoraServiceManifestV1, cases: &[(usize, &str)]) {
    for &(index, route_path) in cases {
        assert_eq!(
            service.handlers[index].route_path.as_deref(),
            Some(route_path)
        );
    }
}

fn assert_handler_mailboxes(service: &SoraServiceManifestV1, cases: &[(usize, &str)]) {
    for &(index, queue_name) in cases {
        assert_eq!(
            service.handlers[index]
                .mailbox
                .as_ref()
                .map(|mailbox| mailbox.queue_name.as_ref()),
            Some(queue_name)
        );
    }
}

fn inrou_guest_image(
    inrou: &SoraInrouManifestV1,
    isa: SoraInrouGuestIsaV1,
) -> &SoraInrouGuestImageV1 {
    inrou.guest_images.get(&isa).expect("guest image")
}

fn text_items_contain(items: &[String], needle: &str) -> bool {
    items.iter().any(|item| item.contains(needle))
}

fn optional_path_ends_with(path: &Option<String>, suffix: &str) -> bool {
    path.as_deref().is_some_and(|path| path.ends_with(suffix))
}

fn service_plan_has_route(routes: &[ServiceLocalRouteOutput], kind: &str, path: &str) -> bool {
    routes
        .iter()
        .any(|route| route.route_kind == kind && route.path == path)
}

fn app_plan_has_route(routes: &[AppLocalRoutePlanOutput], service_name: &str, path: &str) -> bool {
    routes
        .iter()
        .any(|route| route.service_name == service_name && route.path == path)
}

fn assert_app_service_scripts(
    scripts: &AppLocalServiceWorkspaceScriptsOutput,
    expected: [Option<&str>; 3],
) {
    for (path, suffix) in [
        (&scripts.dev, expected[0]),
        (&scripts.build, expected[1]),
        (&scripts.verify_build, expected[2]),
    ] {
        match suffix {
            Some(suffix) => assert!(optional_path_ends_with(path, suffix)),
            None => assert!(path.is_none()),
        }
    }
}

#[derive(Clone, Copy)]
struct AppServicePlanCase {
    service_name: &'static str,
    service_dir: &'static str,
    scripts: [Option<&'static str>; 3],
    execution_plane: &'static str,
    runtime: &'static str,
    route_prefix: &'static str,
}

const LIVE_APP_SERVICE: AppServicePlanCase = AppServicePlanCase {
    service_name: "travel-ops_live",
    service_dir: "services/live",
    scripts: [
        Some("services/live/dev.sh"),
        Some("services/live/build.sh"),
        None,
    ],
    execution_plane: "HttpService",
    runtime: "Inrou",
    route_prefix: "/api/v1",
};

const VAULT_APP_SERVICE: AppServicePlanCase = AppServicePlanCase {
    service_name: "travel-ops_vault",
    service_dir: "services/vault",
    scripts: [
        Some("services/vault/dev.sh"),
        Some("services/vault/build.sh"),
        Some("services/vault/verify-build.sh"),
    ],
    execution_plane: "DeterministicService",
    runtime: "Ivm",
    route_prefix: "/api",
};

const API_APP_SERVICE: AppServicePlanCase = AppServicePlanCase {
    service_name: "travel-ops_api",
    service_dir: "services/api",
    scripts: [
        Some("services/api/dev.sh"),
        Some("services/api/build.sh"),
        Some("services/api/verify-build.sh"),
    ],
    execution_plane: "DeterministicService",
    runtime: "Ivm",
    route_prefix: "/api",
};

fn assert_app_service_workspace(
    container_manifest_path: &str,
    service_manifest_path: &str,
    workspace_dir: &str,
    scripts: &AppLocalServiceWorkspaceScriptsOutput,
    case: AppServicePlanCase,
) {
    assert!(
        container_manifest_path.ends_with(&format!("{}/container_manifest.json", case.service_dir))
    );
    assert!(
        service_manifest_path.ends_with(&format!("{}/service_manifest.json", case.service_dir))
    );
    assert!(workspace_dir.ends_with(case.service_dir));
    assert_app_service_scripts(scripts, case.scripts);
}

fn assert_app_service_plans(services: &[AppLocalServicePlanOutput], cases: &[AppServicePlanCase]) {
    for case in cases {
        let service = services
            .iter()
            .find(|service| service.service_name == case.service_name)
            .unwrap_or_else(|| panic!("missing app service `{}`", case.service_name));
        assert_app_service_workspace(
            &service.container_manifest_path,
            &service.service_manifest_path,
            &service.workspace_dir,
            &service.workspace_scripts,
            *case,
        );
        assert_eq!(service.execution_plane, case.execution_plane);
        assert_eq!(service.runtime, case.runtime);
        assert_eq!(
            service.route_path_prefix.as_deref(),
            Some(case.route_prefix)
        );
    }
}

fn assert_app_workspace_identity(
    output: &AppLocalDevOutput,
    fixture_name: &str,
    mode: &str,
    service_count: usize,
) {
    assert_eq!(output.mode, mode);
    assert_eq!(output.hostname, "travel-ops.sora");
    assert!(output.workspace_dir.contains(fixture_name));
    assert_eq!(output.services.len(), service_count);
}

fn assert_app_status_service(
    output: &AppStatusOutput,
    case: AppServicePlanCase,
    current_version: &str,
) {
    let service = output
        .services
        .iter()
        .find(|service| service.service_name == case.service_name)
        .unwrap_or_else(|| panic!("missing app status service `{}`", case.service_name));
    assert!(service.present_in_control_plane);
    assert_eq!(service.execution_plane, case.execution_plane);
    assert_eq!(service.runtime, case.runtime);
    assert_eq!(
        service.route_path_prefix.as_deref(),
        Some(case.route_prefix)
    );
    assert_app_service_workspace(
        &service.container_manifest_path,
        &service.service_manifest_path,
        &service.workspace_dir,
        &service.workspace_scripts,
        case,
    );
    assert_json_string(
        service.status.as_ref().expect("service status"),
        "current_version",
        current_version,
    );
}

fn assert_app_mutation_service(
    output: &AppMutationOutput,
    case: AppServicePlanCase,
    expected_note: &str,
) {
    let service = output
        .services
        .iter()
        .find(|service| service.service_name == case.service_name)
        .unwrap_or_else(|| panic!("missing app mutation service `{}`", case.service_name));
    assert_eq!(service.execution_plane, case.execution_plane);
    assert_eq!(service.runtime, case.runtime);
    assert_eq!(
        service.route_path_prefix.as_deref(),
        Some(case.route_prefix)
    );
    assert!(service.workspace_dir.ends_with(case.service_dir));
    assert_app_service_scripts(&service.workspace_scripts, case.scripts);
    assert!(text_items_contain(&service.notes, expected_note));
}

#[cfg(unix)]
fn assert_executable_paths(root: &Path, relative_paths: &[&str]) {
    use std::os::unix::fs::PermissionsExt as _;

    for relative_path in relative_paths {
        let mode = fs::metadata(root.join(relative_path))
            .unwrap_or_else(|error| panic!("read {relative_path} metadata: {error}"))
            .permissions()
            .mode();
        assert_eq!(
            mode & 0o111,
            0o111,
            "generated script {relative_path} must be executable"
        );
    }
}

trait WorkspaceScriptPaths {
    fn core_paths(&self) -> [(&Option<String>, &'static str); 4];
}

macro_rules! impl_workspace_script_paths {
    ($type:ty) => {
        impl WorkspaceScriptPaths for $type {
            fn core_paths(&self) -> [(&Option<String>, &'static str); 4] {
                [
                    (&self.local_dev, "dev.sh"),
                    (&self.build_and_sync, "build-and-sync.sh"),
                    (&self.deploy, "deploy.sh"),
                    (&self.upgrade, "upgrade.sh"),
                ]
            }
        }
    };
}

impl_workspace_script_paths!(ServiceWorkspaceScriptsOutput);

fn assert_core_workspace_scripts(scripts: &impl WorkspaceScriptPaths) {
    for (path, expected_suffix) in scripts.core_paths() {
        assert!(
            optional_path_ends_with(path, expected_suffix),
            "missing workspace script ending in {expected_suffix}"
        );
    }
}

fn assert_deploy_workspace_scripts(scripts: &impl WorkspaceScriptPaths) {
    for (path, expected_suffix) in scripts.core_paths().into_iter().skip(2) {
        assert!(
            optional_path_ends_with(path, expected_suffix),
            "missing workspace script ending in {expected_suffix}"
        );
    }
}

fn assert_request_has_no_inline_signing_fields(request: &dyn JsonSerialize) {
    let Value::Object(body) = norito::json::to_value(request).expect("serialize Soracloud request")
    else {
        panic!("Soracloud request must serialize as a JSON object");
    };
    for field in ["authority", "private_key"] {
        assert!(
            !body.contains_key(field),
            "Soracloud request serialized retired field `{field}`"
        );
    }
}

#[test]
fn bundle_pack_writes_deterministic_canonical_archive_and_reports_exact_bytes() {
    let dir = temp_dir("bundle_pack_canonical");
    let source = dir.join("server.mjs");
    let output = dir.join("build/service.tgz");
    let source_payload = b"#!/usr/bin/env node\nconsole.log('ready');\n";
    fs::write(&source, source_payload).expect("write bundle source");
    fs::create_dir_all(output.parent().expect("output parent")).expect("create output parent");
    fs::write(&output, b"stale archive").expect("write stale output");

    let first = BundlePackArgs {
        source: source.clone(),
        archive_path: "app/server.mjs".to_owned(),
        output: output.clone(),
        executable: true,
    }
    .run()
    .expect("pack canonical Inrou bundle");
    let expected = write_gzip_ustar(
        Vec::new(),
        &[BundleArchiveFile::new(
            "app/server.mjs",
            0o755,
            source_payload,
        )],
    )
    .expect("encode expected canonical archive");
    let installed = fs::read(&output).expect("read installed bundle");

    assert_eq!(installed, expected);
    assert_eq!(first.source_file, source.to_string_lossy().into_owned());
    assert_eq!(
        first.source_size_bytes,
        u64::try_from(source_payload.len()).expect("source length")
    );
    assert_eq!(first.archive_member_path, "app/server.mjs");
    assert_eq!(first.archive_member_mode, 0o755);
    assert_eq!(first.bundle_file, output.to_string_lossy().into_owned());
    assert_eq!(
        first.bundle_size_bytes,
        u64::try_from(expected.len()).expect("archive length")
    );
    assert_eq!(first.bundle_hash, Hash::new(&expected));

    let second = BundlePackArgs {
        source,
        archive_path: "app/server.mjs".to_owned(),
        output: output.clone(),
        executable: true,
    }
    .run()
    .expect("replace bundle with identical canonical bytes");
    assert_eq!(second.bundle_hash, first.bundle_hash);
    assert_eq!(fs::read(&output).expect("read replaced bundle"), expected);
    assert!(
        fs::read_dir(output.parent().expect("output parent"))
            .expect("list output parent")
            .all(|entry| {
                !entry
                    .expect("directory entry")
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".inrou-bundle-pack-")
            }),
        "successful packing must not leave staging files"
    );
}

#[test]
fn bundle_pack_preserves_existing_output_when_archive_member_is_invalid() {
    let dir = temp_dir("bundle_pack_invalid_member");
    let source = dir.join("server.mjs");
    let output = dir.join("service.tgz");
    fs::write(&source, b"source").expect("write source");
    fs::write(&output, b"previous").expect("write previous output");

    let error = BundlePackArgs {
        source,
        archive_path: "../escape".to_owned(),
        output: output.clone(),
        executable: false,
    }
    .run()
    .expect_err("parent-traversing archive path must fail");

    assert!(format!("{error:?}").contains("failed to encode canonical Inrou bundle member"));
    assert_eq!(
        fs::read(&output).expect("read preserved output"),
        b"previous"
    );
    assert!(
        fs::read_dir(&dir)
            .expect("list test directory")
            .all(|entry| {
                !entry
                    .expect("directory entry")
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".inrou-bundle-pack-")
            }),
        "failed packing must clean only its owned staging file"
    );
}

#[test]
fn bundle_pack_rejects_source_as_output_without_changing_it() {
    let dir = temp_dir("bundle_pack_source_output_alias");
    let source = dir.join("server.mjs");
    fs::write(&source, b"source must survive").expect("write source");

    let error = BundlePackArgs {
        source: source.clone(),
        archive_path: "app/server.mjs".to_owned(),
        output: source.clone(),
        executable: true,
    }
    .run()
    .expect_err("source and output must not be the same path");

    assert!(format!("{error:?}").contains("must not replace its source file"));
    assert_eq!(
        fs::read(&source).expect("read preserved source"),
        b"source must survive"
    );
}

#[test]
fn bundle_pack_non_executable_member_uses_canonical_0644_mode() {
    let dir = temp_dir("bundle_pack_non_executable");
    let source = dir.join("config.txt");
    let output = dir.join("config.tgz");
    fs::write(&source, b"configuration\n").expect("write source");

    let report = BundlePackArgs {
        source,
        archive_path: "app/config.txt".to_owned(),
        output: output.clone(),
        executable: false,
    }
    .run()
    .expect("pack non-executable member");
    let expected = write_gzip_ustar(
        Vec::new(),
        &[BundleArchiveFile::new(
            "app/config.txt",
            0o644,
            b"configuration\n",
        )],
    )
    .expect("encode expected non-executable archive");

    assert_eq!(report.archive_member_mode, 0o644);
    assert_eq!(fs::read(output).expect("read archive"), expected);
}

#[cfg(unix)]
#[test]
fn bundle_pack_rejects_symbolic_and_hard_link_sources() {
    use std::os::unix::fs::symlink;

    let dir = temp_dir("bundle_pack_indirect_source");
    let source = dir.join("server.mjs");
    let symbolic = dir.join("symbolic.mjs");
    let hard = dir.join("hard.mjs");
    fs::write(&source, b"source").expect("write source");
    symlink(&source, &symbolic).expect("create symbolic link");

    let symbolic_error = BundlePackArgs {
        source: symbolic,
        archive_path: "app/server.mjs".to_owned(),
        output: dir.join("symbolic.tgz"),
        executable: true,
    }
    .run()
    .expect_err("symbolic-link source must fail");
    assert!(format!("{symbolic_error:?}").contains("stable single-link identity"));

    fs::hard_link(&source, &hard).expect("create hard link");
    let hard_error = BundlePackArgs {
        source,
        archive_path: "app/server.mjs".to_owned(),
        output: dir.join("hard.tgz"),
        executable: true,
    }
    .run()
    .expect_err("hard-linked source must fail");
    assert!(format!("{hard_error:?}").contains("stable single-link identity"));
}

#[cfg(unix)]
#[test]
fn bundle_pack_replaces_output_symlink_without_touching_its_target() {
    use std::os::unix::fs::symlink;

    let dir = temp_dir("bundle_pack_output_symlink");
    let source = dir.join("server.mjs");
    let target = dir.join("target.tgz");
    let output = dir.join("service.tgz");
    fs::write(&source, b"service").expect("write source");
    fs::write(&target, b"target must survive").expect("write symlink target");
    symlink(&target, &output).expect("create output symlink");

    let report = BundlePackArgs {
        source,
        archive_path: "app/server.mjs".to_owned(),
        output: output.clone(),
        executable: true,
    }
    .run()
    .expect("replace output symlink");

    assert_eq!(
        fs::read(&target).expect("read untouched target"),
        b"target must survive"
    );
    assert!(
        fs::symlink_metadata(&output)
            .expect("inspect replaced output")
            .is_file()
    );
    let output_bytes = fs::read(&output).expect("read installed archive");
    assert_eq!(report.bundle_hash, Hash::new(&output_bytes));
}

#[test]
fn bundle_pack_archive_size_limit_accepts_boundary_and_rejects_overflow() {
    ensure_bundle_pack_archive_size_within_limit(INROU_BUNDLE_PACK_MAX_ARCHIVE_BYTES)
        .expect("archive size at limit");
    let error =
        ensure_bundle_pack_archive_size_within_limit(INROU_BUNDLE_PACK_MAX_ARCHIVE_BYTES + 1)
            .expect_err("archive size above limit must fail");
    assert!(format!("{error:?}").contains("exceeds the"));
}

#[test]
fn bundle_pack_archive_writer_stops_before_emitting_bytes_over_its_limit() {
    let dir = temp_dir("bundle_pack_archive_writer_limit");
    let path = dir.join("staged.tgz");
    let mut file = fs::File::create(&path).expect("create staged archive");
    {
        let mut writer = BundlePackArchiveWriter::new(&mut file, 4);
        writer.write_all(b"four").expect("write exact boundary");
        let error = writer
            .write_all(b"overflow")
            .expect_err("write beyond archive boundary must fail");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(writer.written_bytes(), 4);
    }
    assert_eq!(fs::metadata(path).expect("inspect staged archive").len(), 4);
}

#[cfg(windows)]
#[test]
fn windows_bundle_pack_snapshots_handles_and_atomically_replaces_existing_output() {
    let dir = temp_dir("bundle_pack_windows_replace");
    let staged = dir.join("staged.tgz");
    let output = dir.join("output.tgz");
    fs::write(&staged, b"new archive").expect("write staged archive");
    fs::write(&output, b"old archive").expect("write old archive");

    let staged_handle = open_direct_bundle_pack_file(&staged).expect("open staged archive");
    let staged_snapshot =
        snapshot_bundle_pack_handle(&staged_handle).expect("snapshot staged archive");
    assert!(staged_snapshot.is_regular_single_file());
    assert_eq!(
        staged_snapshot.size(),
        u64::try_from(b"new archive".len()).expect("test payload length")
    );

    atomic_replace_bundle_pack_file(&staged, &output).expect("atomically replace existing output");
    let output_handle = open_direct_bundle_pack_file(&output).expect("open replaced output");
    let output_snapshot =
        snapshot_bundle_pack_handle(&output_handle).expect("snapshot replaced output");
    assert!(staged_snapshot.same_identity(output_snapshot));
    assert_eq!(
        fs::read(output).expect("read replaced output"),
        b"new archive"
    );
}

#[test]
fn generated_http_service_build_uses_offline_canonical_bundle_packer() {
    let script = http_service_build_sh("service.tgz");

    assert_contains_all!(script => "IROHA_CARGO=(cargo)" "IROHA_BIN" "IROHA_MANIFEST_PATH" "\"${IROHA_CMD[@]}\" soracloud service bundle-pack" "--source \"$SCRIPT_DIR/app/server.mjs\"" "--archive-path \"app/server.mjs\"" "--output \"$BUNDLE_PATH\"" "--executable");
    assert_contains_none!(script => "tar -czf" "STAGING_DIR" "rm -rf");
}

#[test]
fn bundle_pack_parses_as_offline_service_command() {
    use clap::Parser as _;

    #[derive(clap::Parser)]
    struct ServiceParser {
        #[command(subcommand)]
        command: ServiceCommand,
    }

    let parsed = ServiceParser::try_parse_from([
        "service",
        "bundle-pack",
        "--source",
        "server.mjs",
        "--archive-path",
        "app/server.mjs",
        "--output",
        "service.tgz",
        "--executable",
    ])
    .expect("parse bundle-pack command");
    let ServiceCommand::BundlePack(args) = &parsed.command else {
        panic!("expected bundle-pack service command");
    };
    assert_eq!(args.source, PathBuf::from("server.mjs"));
    assert_eq!(args.archive_path, "app/server.mjs");
    assert_eq!(args.output, PathBuf::from("service.tgz"));
    assert!(args.executable);
    assert!(parsed.command.allows_fallback_config());
}

#[test]
fn positive_quantity_parser_accepts_exact_sub_nano_and_wide_values() {
    for canonical in [
        "0.0000000000000000000000000001",
        "340282366920938463463374607431768211456.0000000001",
    ] {
        let quantity = parse_positive_quantity(canonical).expect("canonical quantity");
        assert_eq!(quantity.to_string(), canonical);
    }
}

#[test]
fn positive_quantity_parser_rejects_zero_and_noncanonical_values() {
    for invalid in [
        "",
        " 1",
        "1 ",
        "+1",
        "01",
        "1.0",
        ".5",
        "1.",
        "-1",
        "0",
        "0.00000000000000000000000000001",
    ] {
        assert!(
            parse_positive_quantity(invalid).is_err(),
            "invalid quantity must be rejected: {invalid:?}"
        );
    }
}

#[test]
fn generated_kotodama_contract_fixtures_compile_with_canonical_v1_surface() {
    for (name, source) in [
        ("single-api", single_api_contract_ko("travel_ops")),
        ("hayahi-app", hayahi_app_contract_ko("hayahi_api")),
        ("split-app-vault", split_app_vault_contract_ko("travel_ops")),
    ] {
        ivm::KotodamaCompiler::new()
            .compile_source_with_manifest(&source)
            .unwrap_or_else(|error| panic!("{name} Kotodama fixture must compile: {error:?}"));
    }
}

#[test]
fn soracloud_temp_dir_reports_suffix_rng_failure() {
    let mut rng = FailingSoracloudSignatureNonceRng;

    let error = match SoracloudTempDir::new_with_rng("iroha-soracloud-temp", &mut rng) {
        Ok(tempdir) => panic!(
            "temporary directory suffix RNG unexpectedly succeeded at `{}`",
            tempdir.path().display()
        ),
        Err(error) => error,
    };
    let message = format!("{error:?}");

    assert_contains_all!(message => "Soracloud temporary directory suffix OS RNG failed" "failing Soracloud signature nonce RNG");
}

fn assert_manifest_pair_service_plan(output: &norito::json::Value) {
    assert_eq!(
        output
            .get("service_plan")
            .and_then(norito::json::Value::as_object)
            .and_then(|plan| plan.get("route_path_prefix"))
            .and_then(norito::json::Value::as_str),
        Some("/api/v1")
    );
    assert!(
        output
            .get("service_plan")
            .and_then(norito::json::Value::as_object)
            .and_then(|plan| plan.get("workspace_scripts"))
            .and_then(norito::json::Value::as_object)
            .and_then(|scripts| scripts.get("local_dev"))
            .and_then(norito::json::Value::as_str)
            .is_some_and(|path| path.ends_with("dev.sh"))
    );
}

fn assert_manifest_pair_workspace_script(output: &norito::json::Value, script: &str, suffix: &str) {
    assert!(
        output
            .get("service_plan")
            .and_then(norito::json::Value::as_object)
            .and_then(|plan| plan.get("workspace_scripts"))
            .and_then(norito::json::Value::as_object)
            .and_then(|scripts| scripts.get(script))
            .and_then(norito::json::Value::as_str)
            .is_some_and(|path| path.ends_with(suffix)),
        "missing manifest-pair workspace script `{script}` ending in `{suffix}`"
    );
}

fn assert_manifest_pair_service_name(output: &norito::json::Value) {
    assert_json_string(output, "service_name", "echo_console");
}

fn manifest_service_context(dir: &Path) -> ServiceCommandContextArgs {
    manifest_service_context_with_name(dir, None)
}

fn manifest_service_context_with_name(
    dir: &Path,
    service_name: Option<&str>,
) -> ServiceCommandContextArgs {
    ServiceCommandContextArgs {
        service_name: service_name.map(ToOwned::to_owned),
        container: Some(dir.join("container_manifest.json")),
        service: Some(dir.join("service_manifest.json")),
    }
}

fn manifest_service_plan(dir: &Path) -> ServicePlanArgs {
    ServicePlanArgs {
        container: Some(dir.join("container_manifest.json")),
        service: Some(dir.join("service_manifest.json")),
    }
}

fn mock_live_control(server: &MockHttpServer, api_token: Option<&str>) -> LiveControlPlaneArgs {
    live_control(&server.base_url, api_token, 5)
}

fn live_control(
    torii_url: &str,
    api_token: Option<&str>,
    timeout_secs: u64,
) -> LiveControlPlaneArgs {
    LiveControlPlaneArgs {
        torii_url: Some(torii_url.to_owned()),
        api_token: api_token.map(ToOwned::to_owned),
        timeout_secs,
    }
}

fn manifest_pair_post_body(
    output: &norito::json::Value,
    server: &MockHttpServer,
    path: &str,
) -> norito::json::Value {
    assert_manifest_pair_service_plan(output);
    let request = server
        .requests()
        .into_iter()
        .find(|request| request.method == "POST" && request.path == path)
        .unwrap_or_else(|| panic!("missing manifest-pair POST request for {path}"));
    let body: norito::json::Value =
        json::from_slice(&request.body).expect("decode manifest-pair request");
    assert_eq!(
        body.get("payload")
            .and_then(norito::json::Value::as_object)
            .and_then(|payload| payload.get("service_name"))
            .and_then(norito::json::Value::as_str),
        Some("echo_console")
    );
    body
}

fn assert_manifest_pair_get(output: &norito::json::Value, server: &MockHttpServer, path: &str) {
    assert_manifest_pair_service_name(output);
    assert_manifest_pair_service_plan(output);
    assert!(
        server
            .requests()
            .iter()
            .any(|request| request.method == "GET" && request.path == path),
        "missing manifest-pair GET request for {path}"
    );
}

fn fixture_container() -> SoraContainerManifestV1 {
    load_json(&workspace_fixture(DEFAULT_CONTAINER_MANIFEST)).expect("container fixture")
}

fn fixture_service() -> SoraServiceManifestV1 {
    load_json(&workspace_fixture(DEFAULT_SERVICE_MANIFEST)).expect("service fixture")
}

fn fixture_bundle() -> SoraDeploymentBundleV1 {
    let container = fixture_container();
    let mut service = fixture_service();
    service.container.manifest_hash = Hash::new(Encode::encode(&container));
    SoraDeploymentBundleV1 {
        schema_version: SORA_DEPLOYMENT_BUNDLE_VERSION_V1,
        container,
        service,
    }
}

fn fixture_agent_apartment() -> AgentApartmentManifestV1 {
    load_json(&workspace_fixture(DEFAULT_AGENT_APARTMENT_MANIFEST))
        .expect("agent apartment fixture")
}

fn soracloud_fixture_key_pair(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
        .expect("fixture seed must derive a valid Soracloud keypair")
}

fn soracloud_fixture_identity(seed: u8) -> (AccountId, KeyPair) {
    let key_pair = soracloud_fixture_key_pair(seed);
    (AccountId::new(key_pair.public_key().clone()), key_pair)
}

fn install_mock_submission_identity(seed: u8) -> (AccountId, KeyPair) {
    let (authority, key_pair) = soracloud_fixture_identity(seed);
    install_mock_submission_config(&authority, &key_pair);
    (authority, key_pair)
}

fn mock_json_response(payload: &impl JsonSerialize) -> MockHttpResponse {
    MockHttpResponse {
        content_type: "application/json",
        body: json::to_vec(payload).expect("encode mock JSON response"),
    }
}

fn mock_json_routes(
    routes: impl IntoIterator<Item = (String, norito::json::Value)>,
) -> MockHttpServer {
    MockHttpServer::start(
        routes
            .into_iter()
            .map(|(path, payload)| (path, mock_json_response(&payload)))
            .collect(),
    )
}

fn mock_json_route(path: impl Into<String>, payload: norito::json::Value) -> MockHttpServer {
    mock_json_routes([(path.into(), payload)])
}

fn mock_empty_mutation_route(path: &str) -> MockHttpServer {
    mock_json_route(path, norito::json!({ "tx_instructions": [] }))
}

fn assert_provenance_signature(provenance: &ManifestProvenance, payload: &[u8]) {
    provenance
        .signature
        .verify(&provenance.signer, payload)
        .expect("signature should verify");
}

struct SignedRequestCheck<'a> {
    provenance: &'a ManifestProvenance,
    request: &'a dyn JsonSerialize,
}

impl<'a> SignedRequestCheck<'a> {
    fn new(provenance: &'a ManifestProvenance, request: &'a dyn JsonSerialize) -> Self {
        Self {
            provenance,
            request,
        }
    }

    fn verify(self, encoded: Result<Vec<u8>>) {
        assert_provenance_signature(self.provenance, &encoded.expect("encode payload"));
        assert_request_has_no_inline_signing_fields(self.request);
    }
}

struct CanonicalSignatureCheck {
    encoded: Result<Vec<u8>>,
}

impl CanonicalSignatureCheck {
    fn new(encoded: Result<Vec<u8>>) -> Self {
        Self { encoded }
    }

    fn matches(self, expected: std::result::Result<Vec<u8>, norito::Error>) {
        assert_eq!(
            self.encoded.expect("encode signature payload"),
            expected.expect("encode canonical tuple"),
        );
    }
}

fn assert_invalid_torii_url<T, E: fmt::Display>(result: std::result::Result<T, E>, needle: &str) {
    let error = match result {
        Err(error) => error,
        Ok(_) => panic!("invalid URL must fail"),
    };
    assert!(error.to_string().contains(needle));
}

fn assert_text_contains_all(haystack: &str, needles: &[&str]) {
    for needle in needles {
        assert!(
            haystack.contains(*needle),
            "missing expected text `{needle}`"
        );
    }
}

fn assert_text_contains_none(haystack: &str, needles: &[&str]) {
    for needle in needles {
        assert!(
            !haystack.contains(*needle),
            "found unexpected text `{needle}`"
        );
    }
}

fn assert_path_states(root: &Path, paths: &[&str], expected: bool) {
    for path in paths {
        assert_eq!(
            root.join(*path).exists(),
            expected,
            "unexpected existence state for `{path}`"
        );
    }
}

macro_rules! assert_paths_exist {
    ($root:ident => $($path:literal)*) => {
        assert_path_states(&$root, &[$($path),*], true);
    };
}

macro_rules! assert_paths_absent {
    ($root:ident => $($path:literal)*) => {
        assert_path_states(&$root, &[$($path),*], false);
    };
}

fn assert_signed_request_builders_omit_inline_signing_material() {
    let (authority, key_pair) = soracloud_fixture_identity(0x12);
    let config_name = "feature_flags";
    let config_value = norito::json!({ "enabled": true });
    let secret = SecretEnvelopeV1 {
        schema_version: SECRET_ENVELOPE_VERSION_V1,
        encryption: SecretEnvelopeEncryptionV1::ClientCiphertext,
        key_id: "test-kms-key".to_owned(),
        key_version: NonZeroU32::new(1).expect("non-zero key version"),
        nonce: vec![0x01; 12],
        ciphertext: vec![0x02; 32],
        commitment: Hash::new(b"test ciphertext"),
        aad_digest: None,
    };
    let app_manifest = SoraAppInfraManifestV1 {
        schema_version: SORA_APP_INFRA_MANIFEST_VERSION_V1,
        app_name: "web_portal".parse().expect("valid app name"),
        app_version: "1.0.0".to_owned(),
        public_url: "https://web-portal.example".to_owned(),
        static_site: None,
        services: Vec::new(),
    };

    let config_set = signed_service_config_set_request(
        "web_portal",
        config_name,
        config_value,
        &authority,
        &key_pair,
    )
    .expect("signed service config set request");
    assert_request_has_no_inline_signing_fields(&config_set);

    let config_delete =
        signed_service_config_delete_request("web_portal", config_name, &authority, &key_pair)
            .expect("signed service config delete request");
    assert_request_has_no_inline_signing_fields(&config_delete);

    let secret_set =
        signed_service_secret_set_request("web_portal", "api_token", secret, &authority, &key_pair)
            .expect("signed service secret set request");
    assert_request_has_no_inline_signing_fields(&secret_set);

    let secret_delete =
        signed_service_secret_delete_request("web_portal", "api_token", &authority, &key_pair)
            .expect("signed service secret delete request");
    assert_request_has_no_inline_signing_fields(&secret_delete);

    let app_infra =
        signed_app_infra_request(MutationMode::Deploy, app_manifest, Vec::new(), &key_pair)
            .expect("signed app infra request");
    assert_request_has_no_inline_signing_fields(&app_infra);

    let heartbeat = signed_model_host_heartbeat_request(1, &authority, &key_pair)
        .expect("signed model host heartbeat request");
    assert_request_has_no_inline_signing_fields(&heartbeat);

    let withdraw = signed_model_host_withdraw_request(&authority, &key_pair)
        .expect("signed model host withdraw request");
    assert_request_has_no_inline_signing_fields(&withdraw);
}

#[test]
fn signed_soracloud_mutation_requests_omit_inline_signing_material() {
    assert_signed_request_builders_omit_inline_signing_material();
}

#[test]
fn soracloud_fixture_key_pair_uses_checked_seed_derivation() {
    assert_eq!(
        soracloud_fixture_key_pair(0x11).algorithm(),
        Algorithm::Ed25519
    );
    assert!(
        KeyPair::try_from_seed(vec![0; 32], Algorithm::Ed25519).is_err(),
        "checked Ed25519 seed derivation must reject weak all-zero fixture seeds"
    );
}

fn hf_shared_lease_asset_definition() -> AssetDefinitionId {
    AssetDefinitionId::new(
        iroha_data_model::domain::DomainId::try_new("wonderland", "universal").expect("domain"),
        "lease".parse().expect("name"),
    )
}

fn sample_uploaded_model_encryption_recipient() -> SoraUploadedModelEncryptionRecipientV1 {
    let public_key_bytes = vec![7_u8; 32];
    SoraUploadedModelEncryptionRecipientV1 {
        schema_version: SORA_UPLOADED_MODEL_ENCRYPTION_RECIPIENT_VERSION_V1,
        key_id: "soracloud-upload-x25519:test".to_owned(),
        key_version: NonZeroU32::new(1).expect("non-zero key version"),
        kem: SoraUploadedModelKeyEncapsulationV1::X25519HkdfSha256,
        aead: SoraUploadedModelKeyWrapAeadV1::Aes256Gcm,
        public_key_bytes: public_key_bytes.clone(),
        public_key_fingerprint: Hash::new(public_key_bytes),
    }
}

fn sample_uploaded_model_wrapped_key() -> SoraUploadedModelWrappedKeyV1 {
    let wrapped_key_ciphertext = vec![8_u8; 48];
    SoraUploadedModelWrappedKeyV1 {
        schema_version: SORA_UPLOADED_MODEL_WRAPPED_KEY_VERSION_V1,
        recipient_key_id: "soracloud-upload-x25519:test".to_owned(),
        recipient_key_version: NonZeroU32::new(1).expect("non-zero key version"),
        kem: SoraUploadedModelKeyEncapsulationV1::X25519HkdfSha256,
        aead: SoraUploadedModelKeyWrapAeadV1::Aes256Gcm,
        ephemeral_public_key: vec![9_u8; 32],
        nonce: vec![5_u8; 12],
        ciphertext_hash: Hash::new(wrapped_key_ciphertext.as_slice()),
        wrapped_key_ciphertext,
        aad_digest: Hash::new([0xAA_u8]),
    }
}

fn sample_uploaded_model_bundle() -> SoraUploadedModelBundleV1 {
    SoraUploadedModelBundleV1 {
        schema_version: SORA_UPLOADED_MODEL_BUNDLE_VERSION_V1,
        service_name: "private_models".parse().expect("service name"),
        model_id: "upload-1".to_owned(),
        weight_version: "1.0.0".to_owned(),
        family: "hf-transformers".to_owned(),
        modalities: vec!["text".to_owned()],
        plaintext_root: Hash::new(b"plaintext-root"),
        runtime_format: SoraUploadedModelRuntimeFormatV1::HuggingFaceSafetensors,
        bundle_root: Hash::new(b"bundle-root"),
        sorafs_manifest_digest: iroha::data_model::sorafs::pin_registry::ManifestDigest::new(
            [0xA5; 32],
        ),
        chunk_count: 1,
        plaintext_bytes: 48,
        ciphertext_bytes: 64,
        chunk_manifest_root: Hash::new(b"sorafs-chunk-manifest"),
        upload_recipient: sample_uploaded_model_encryption_recipient(),
        wrapped_bundle_key: sample_uploaded_model_wrapped_key(),
        pricing_policy: Default::default(),
        decryption_policy_ref: "policy://release/default".to_owned(),
    }
}

fn sample_uploaded_model_finalize_payload() -> UploadedModelFinalizePayload {
    let bundle = sample_uploaded_model_bundle();
    UploadedModelFinalizePayload {
        service_name: bundle.service_name.to_string(),
        model_name: "vision-model".to_owned(),
        model_id: bundle.model_id,
        artifact_id: "artifact-1".to_owned(),
        weight_version: bundle.weight_version,
        bundle_root: bundle.bundle_root,
        weight_artifact_hash: Hash::new(b"artifact-hash"),
        dataset_ref: "dataset://synthetic/v1".to_owned(),
        training_config_hash: Hash::new(b"train-config"),
        reproducibility_hash: Hash::new(b"repro"),
        provenance_attestation_hash: Hash::new(b"attestation"),
    }
}

fn uploaded_model_register_validation_error(
    bundle: SoraUploadedModelBundleV1,
    finalize: UploadedModelFinalizePayload,
) -> String {
    let (authority, key_pair) = soracloud_fixture_identity(0x12);
    signed_uploaded_model_register_request(bundle, finalize, &authority, &key_pair)
        .expect_err("uploaded-model register request must be rejected")
        .to_string()
}

#[test]
fn decode_soracloud_tx_instructions_accepts_framed_payloads() {
    use iroha::data_model::{
        domain::Domain,
        isi::{Instruction, Register, frame_instruction_payload},
    };

    let instruction = InstructionBox::from(Register::domain(Domain::new(
        iroha_data_model::domain::DomainId::try_new("wonderland", "universal").expect("domain id"),
    )));
    let wire_id = Instruction::id(&*instruction);
    let payload = Instruction::dyn_encode(&*instruction);
    let framed = frame_instruction_payload(wire_id, &payload).expect("frame soracloud instruction");
    let response = json::from_str(&format!(
        r#"{{"tx_instructions":[{{"wire_id":"{wire_id}","payload_hex":"{}"}}]}}"#,
        hex::encode(framed)
    ))
    .expect("build draft response");

    let decoded = decode_soracloud_tx_instructions(&response).expect("decode framed instructions");
    let decoded_instruction = decoded.first().expect("single instruction");

    assert_eq!(decoded.len(), 1);
    assert_eq!(Instruction::id(&**decoded_instruction), wire_id);
    assert_eq!(
        norito::to_bytes(decoded_instruction).expect("encode decoded"),
        norito::to_bytes(&instruction).expect("encode expected"),
    );
}

#[test]
fn decode_soracloud_tx_instructions_rejects_raw_wire_payloads() {
    let wire_id = "soracloud::UpgradeSoracloudService";
    let framed = norito::core::frame_bare_with_header_flags::<
        iroha::data_model::isi::soracloud::UpgradeSoracloudService,
    >(&[1_u8, 2, 3], norito::core::default_encode_flags())
    .expect("frame opaque payload");
    let response = json::from_str(&format!(
        r#"{{"tx_instructions":[{{"wire_id":"{wire_id}","payload_hex":"{}"}}]}}"#,
        hex::encode(&framed)
    ))
    .expect("build draft response");

    let error = decode_soracloud_tx_instructions(&response).expect_err("raw draft rejected");

    assert!(
        error
            .to_string()
            .contains("failed to decode Soracloud instruction skeleton")
    );
}

#[test]
fn publish_app_static_site_queues_finalized_registry_ingest_and_keeps_cid_gateway_url() {
    let dir = temp_dir("publish_static_site_already_stored");
    let dist_dir = dir.join("frontend/dist");
    fs::create_dir_all(&dist_dir).expect("create dist dir");
    fs::write(
        dist_dir.join("index.html"),
        "<!doctype html><title>Travel Ops</title>",
    )
    .expect("write index");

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
        services: Vec::new(),
    };
    let static_site = manifest
        .static_site
        .as_ref()
        .expect("static site should exist");

    let server = MockHttpServer::start(BTreeMap::from([(
        "/v1/sorafs/pin/register".to_owned(),
        mock_json_response(&norito::json!({ "ok": true })),
    )]));

    let (authority, key_pair) = install_mock_submission_identity(0x13);
    let publication = publish_app_static_site(
        &manifest,
        &dir,
        static_site,
        &server.base_url,
        &authority,
        &key_pair,
        5,
    )
    .expect("publish should register finalized provider ingest");

    assert_eq!(publication.hostname, "travel-ops.sora");
    assert_eq!(publication.public_url, "https://travel-ops.sora/");
    assert!(publication.content_cid.starts_with('b'));
    assert_eq!(
        publication.cid_gateway_url,
        format!(
            "https://travel-ops.sora/sorafs/cid/{}",
            publication.content_cid
        )
    );
    assert_eq!(publication.manifest_id_hex, None);

    let register_request = server
        .requests()
        .into_iter()
        .find(|request| request.method == "POST" && request.path == "/v1/sorafs/pin/register")
        .expect("captured pin registration");
    let published_manifest = mock_sorafs_pin_register_manifest(&register_request)
        .expect("decode signed pin registration manifest");

    let descriptor = chunker_registry::default_descriptor();
    let (plan, payload) = CarBuildPlan::from_directory_with_profile(&dist_dir, descriptor.profile)
        .expect("rebuild published static-site plan");
    let mut car_bytes = Vec::new();
    let car_stats = CarWriter::new(&plan, &payload)
        .expect("prepare published static-site CAR")
        .write_to(&mut car_bytes)
        .expect("write published static-site CAR");
    let archive_digest = *blake3::hash(&car_bytes).as_bytes();

    assert_eq!(
        published_manifest.car_digest, archive_digest,
        "published manifest must bind every byte of the canonical CARv2 archive"
    );
    assert_eq!(
        published_manifest.car_digest,
        *car_stats.car_archive_digest.as_bytes()
    );
    assert_ne!(
        published_manifest.car_digest,
        *car_stats.car_payload_digest.as_bytes(),
        "CARv1 payload-section digest must not be published as ManifestV1.car_digest"
    );
}

fn write_test_inrou_guest_images(inrou_dir: &Path, label: &str) {
    for isa in ["x86_64", "aarch64"] {
        let isa_dir = inrou_dir.join(isa);
        fs::create_dir_all(&isa_dir).expect("create test inrou isa dir");
        fs::write(
            isa_dir.join("vmlinux"),
            format!("{label}-{isa}-kernel").as_bytes(),
        )
        .expect("write test inrou kernel");
        fs::write(
            isa_dir.join("rootfs.ext4"),
            format!("{label}-{isa}-rootfs").as_bytes(),
        )
        .expect("write test inrou rootfs");
    }
}

#[derive(Clone)]
struct MockHttpResponse {
    content_type: &'static str,
    body: Vec<u8>,
}

#[derive(Clone, Debug)]
struct CapturedHttpRequest {
    method: String,
    path: String,
    body: Vec<u8>,
}

struct MockHttpServer {
    base_url: String,
    address: String,
    stop: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<CapturedHttpRequest>>>,
    handle: Option<thread::JoinHandle<()>>,
}

impl MockHttpServer {
    fn start(routes: BTreeMap<String, MockHttpResponse>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock HTTP server");
        listener
            .set_nonblocking(true)
            .expect("set mock listener nonblocking");
        let address = listener
            .local_addr()
            .expect("mock listener address")
            .to_string();
        let base_url = format!("http://{address}");
        let stop = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop_flag = Arc::clone(&stop);
        let captured_requests = Arc::clone(&requests);
        let handle = thread::spawn(move || {
            let mut registered_pin_manifests = BTreeSet::<String>::new();
            while !stop_flag.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let request = read_mock_http_request(&mut stream);
                        if request.path.is_empty() {
                            continue;
                        }
                        let path = request.path.clone();
                        let registered_manifest_digest = mock_sorafs_pin_register_digest(&request);
                        let fee_quote_response = mock_fee_quote_response(&request);
                        captured_requests
                            .lock()
                            .expect("lock captured requests")
                            .push(request);
                        let routed_response = routes.get(&path).cloned();
                        let pin_registry_response = if routed_response.is_none() {
                            mock_sorafs_pin_registry_response(&path, &registered_pin_manifests)
                        } else {
                            None
                        };
                        let request_matched = routed_response.is_some()
                            || fee_quote_response.is_some()
                            || pin_registry_response.is_some();
                        let response = routed_response
                            .or(fee_quote_response)
                            .or(pin_registry_response)
                            .unwrap_or(MockHttpResponse {
                                content_type: "text/plain",
                                body: b"not found".to_vec(),
                            });
                        let status = if request_matched {
                            if path == "/v1/sorafs/pin/register" {
                                "202 Accepted"
                            } else {
                                "200 OK"
                            }
                        } else {
                            "404 Not Found"
                        };
                        if request_matched {
                            if let Some(digest) = registered_manifest_digest {
                                registered_pin_manifests.insert(digest);
                            }
                        }
                        if let Err(error) = write!(
                            stream,
                            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nContent-Type: {}\r\nConnection: close\r\n\r\n",
                            response.body.len(),
                            response.content_type
                        ) {
                            if mock_http_connection_closed(&error) {
                                continue;
                            }
                            panic!("write mock HTTP headers failed: {error}");
                        }
                        if let Err(error) = stream.write_all(&response.body) {
                            if mock_http_connection_closed(&error) {
                                continue;
                            }
                            panic!("write mock HTTP body failed: {error}");
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("mock HTTP server accept failed: {error}"),
                }
            }
        });
        Self {
            base_url,
            address,
            stop,
            requests,
            handle: Some(handle),
        }
    }

    fn requests(&self) -> Vec<CapturedHttpRequest> {
        self.requests
            .lock()
            .expect("lock captured requests")
            .clone()
    }
}

fn mock_sorafs_pin_register_digest(request: &CapturedHttpRequest) -> Option<String> {
    let manifest = mock_sorafs_pin_register_manifest(request)?;
    let digest = manifest.digest().ok()?;
    Some(hex::encode(digest.as_bytes()))
}

fn mock_sorafs_pin_register_manifest(
    request: &CapturedHttpRequest,
) -> Option<sorafs_manifest::ManifestV1> {
    if request.method != "POST" || request.path != "/v1/sorafs/pin/register" {
        return None;
    }
    if let Ok(transaction) = SignedTransaction::decode_all_versioned(&request.body)
        && let Executable::Instructions(instructions) = transaction.instructions()
        && let Some(register) = instructions
            .iter()
            .find_map(|instruction| instruction.as_any().downcast_ref::<RegisterPinManifest>())
    {
        return sorafs_manifest::decode_manifest_v1_canonical(&register.manifest_payload).ok();
    }

    // Keep the legacy fixture form readable so this helper's isolated parser test can
    // exercise manifest-digest tracking without constructing a signed transaction.
    let body: Value = json::from_slice(&request.body).ok()?;
    let manifest_payload = body.get("manifest_payload")?.as_str()?;
    let manifest_bytes = base64::engine::general_purpose::STANDARD
        .decode(manifest_payload)
        .ok()?;
    if base64::engine::general_purpose::STANDARD.encode(&manifest_bytes) != manifest_payload {
        return None;
    }
    sorafs_manifest::decode_manifest_v1_canonical(&manifest_bytes).ok()
}

fn mock_fee_quote_response(request: &CapturedHttpRequest) -> Option<MockHttpResponse> {
    if request.method != "POST" || request.path != "/v1/fees/quote" {
        return None;
    }
    let request: FeeQuoteRequest = json::from_slice(&request.body).ok()?;
    let response = FeeQuoteResponse {
        intent: request.payload.fee_payment,
        observation: FeeQuoteObservation {
            ledger_time_ms: 1,
            next_block_height: 1,
            route_dataspace_id: DataSpaceId::UNIVERSAL,
        },
        components: Vec::new(),
        capacities: Vec::new(),
        decision: FeeQuoteDecision::Accepted {
            debit_source: FeeDebitSource::Account(request.payload.authority),
            program_revision: None,
        },
    };
    Some(mock_json_response(&response))
}

fn mock_sorafs_pin_registry_response(
    path: &str,
    registered_pin_manifests: &BTreeSet<String>,
) -> Option<MockHttpResponse> {
    let digest = mock_sorafs_pin_registry_path_is_registered(path, registered_pin_manifests)?;
    Some(MockHttpResponse {
        content_type: "application/json",
        body: json::to_vec(&norito::json!({ "manifest_digest_hex": digest }))
            .expect("encode mock SoraFS pin registry response"),
    })
}

fn mock_sorafs_pin_registry_path_is_registered<'a>(
    path: &'a str,
    registered_pin_manifests: &'a BTreeSet<String>,
) -> Option<&'a str> {
    let digest = path.strip_prefix("/v1/sorafs/pin/")?;
    if digest.contains('/') || digest.contains('?') {
        return None;
    }
    registered_pin_manifests
        .get(&digest.to_ascii_lowercase())
        .map(String::as_str)
}

#[test]
fn mock_http_server_helpers_track_sorafs_pin_registration_digest() {
    let manifest = ManifestBuilder::new()
        .root_cid(sorafs_manifest::canonical_manifest_root_cid([0xA1; 32]))
        .dag_codec(DagCodecId(0x71))
        .chunking_profile(ChunkingProfileV1::from_descriptor(
            chunker_registry::default_descriptor(),
        ))
        .chunk_digest_sha3_256([0xB2; 32])
        .por_root([0xC3; 32])
        .content_length(1)
        .car_digest([0xD4; 32])
        .car_size(1)
        .pin_policy(PinPolicy::default())
        .build()
        .expect("build mock pin registration manifest");
    let manifest_bytes = manifest.encode().expect("encode mock pin manifest");
    let digest = hex::encode(
        manifest
            .digest()
            .expect("digest mock pin manifest")
            .as_bytes(),
    );
    let manifest_payload = base64::engine::general_purpose::STANDARD.encode(&manifest_bytes);
    let request = CapturedHttpRequest {
        method: "POST".to_owned(),
        path: "/v1/sorafs/pin/register".to_owned(),
        body: json::to_vec(&norito::json!({
            "manifest_payload": manifest_payload,
        }))
        .expect("encode mock register body"),
    };

    assert_eq!(
        mock_sorafs_pin_register_digest(&request).as_deref(),
        Some(digest.as_str())
    );

    let mut registered_pin_manifests = BTreeSet::new();
    let path = format!("/v1/sorafs/pin/{digest}");
    assert!(
        mock_sorafs_pin_registry_response(&path, &registered_pin_manifests).is_none(),
        "unregistered mock pin records should return 404"
    );

    registered_pin_manifests.insert(digest.clone());
    assert_eq!(
        mock_sorafs_pin_registry_path_is_registered(&path, &registered_pin_manifests),
        Some(digest.as_str())
    );
    assert!(
        mock_sorafs_pin_registry_response(&path, &registered_pin_manifests).is_some(),
        "registered mock pin records should be visible to polling GETs"
    );
}

impl Drop for MockHttpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(&self.address);
        if let Some(handle) = self.handle.take() {
            handle.join().expect("join mock HTTP server");
        }
    }
}

fn mock_http_connection_closed(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::BrokenPipe
            | std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::NotConnected
            | std::io::ErrorKind::UnexpectedEof
    )
}

fn read_mock_http_request(stream: &mut TcpStream) -> CapturedHttpRequest {
    const READ_IDLE_TIMEOUT: Duration = Duration::from_secs(2);
    let mut request = Vec::new();
    let mut buffer = [0_u8; 1024];
    let mut header_end = None;
    let mut header_deadline = Instant::now() + READ_IDLE_TIMEOUT;
    loop {
        match std::io::Read::read(stream, &mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                request.extend_from_slice(&buffer[..read]);
                header_deadline = Instant::now() + READ_IDLE_TIMEOUT;
                if let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                    header_end = Some(end + 4);
                    break;
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                if Instant::now() >= header_deadline {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            Err(error) if mock_http_connection_closed(&error) => {
                break;
            }
            Err(error) => panic!("read mock HTTP request failed: {error}"),
        }
    }

    let header_end = header_end.unwrap_or(request.len());
    let header_text = String::from_utf8_lossy(&request[..header_end]);
    let mut lines = header_text.lines();
    let request_line = lines.next().unwrap_or_default();
    let mut request_parts = request_line.split_whitespace();
    let method = request_parts.next().unwrap_or_default().to_owned();
    let path = request_parts.next().unwrap_or_default().to_owned();
    let mut headers = BTreeMap::new();
    for line in lines {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }

    let content_length = headers
        .get("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = request[header_end..].to_vec();
    let mut body_deadline = Instant::now() + READ_IDLE_TIMEOUT;
    while body.len() < content_length {
        match std::io::Read::read(stream, &mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                body.extend_from_slice(&buffer[..read]);
                body_deadline = Instant::now() + READ_IDLE_TIMEOUT;
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                if Instant::now() >= body_deadline {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            Err(error) if mock_http_connection_closed(&error) => {
                break;
            }
            Err(error) => panic!("read mock HTTP request body failed: {error}"),
        }
    }
    body.truncate(content_length);

    CapturedHttpRequest { method, path, body }
}

fn node_available() -> bool {
    match Command::new("node").arg("--version").output() {
        Ok(output) => output.status.success(),
        Err(_) => false,
    }
}

fn bash_available() -> bool {
    match Command::new("bash").arg("--version").output() {
        Ok(output) => output.status.success(),
        Err(_) => false,
    }
}

fn js_string_literal(path: &Path) -> String {
    format!("{:?}", path.to_string_lossy())
}

fn run_bash_syntax_check(script_path: &Path) {
    let output = Command::new("bash")
        .arg("-n")
        .arg(script_path)
        .output()
        .expect("run bash syntax check");
    assert!(
        output.status.success(),
        "bash syntax check failed: {}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn run_bash_syntax_checks(root: &Path, paths: &[&str]) {
    for path in paths {
        run_bash_syntax_check(&root.join(path));
    }
}

macro_rules! bash_syntax_checks {
    ($root:ident => $($path:literal)*) => {
        run_bash_syntax_checks(&$root, &[$($path),*]);
    };
}

static NODE_HARNESS_LOCK: Mutex<()> = Mutex::new(());

fn expand_node_harness_snippets(mut source: String) -> String {
    const SNIPPETS: &[&str] = &[
        include_str!("../test_assets/expand_node_harness_snippets.mjs"),
        include_str!("../test_assets/expand_node_harness_snippets_2.mjs"),
        include_str!("../test_assets/expand_node_harness_snippets_3.mjs"),
        include_str!("../test_assets/expand_node_harness_snippets_4.mjs"),
        include_str!("../test_assets/expand_node_harness_snippets_5.mjs"),
        include_str!("../test_assets/expand_node_harness_snippets_6.mjs"),
        include_str!("../test_assets/expand_node_harness_snippets_7.mjs"),
        include_str!("../test_assets/expand_node_harness_snippets_8.mjs"),
        include_str!("../test_assets/expand_node_harness_snippets_9.mjs"),
        include_str!("../test_assets/expand_node_harness_snippets_10.mjs"),
        include_str!("../test_assets/expand_node_harness_snippets_11.mjs"),
        include_str!("../test_assets/expand_node_harness_snippets_12.mjs"),
        include_str!("../test_assets/expand_node_harness_snippets_13.mjs"),
        include_str!("../test_assets/expand_node_harness_snippets_14.mjs"),
        include_str!("../test_assets/expand_node_harness_snippets_15.mjs"),
        include_str!("../test_assets/expand_node_harness_snippets_16.mjs"),
        include_str!("../test_assets/expand_node_harness_snippets_17.mjs"),
        include_str!("../test_assets/expand_node_harness_snippets_18.mjs"),
        include_str!("../test_assets/expand_node_harness_snippets_19.mjs"),
    ];

    for (index, snippet) in SNIPPETS.iter().enumerate() {
        source = source.replace(
            &format!("__NODE_SNIPPET_{index}__"),
            snippet.trim_end_matches('\n'),
        );
    }
    source
}

fn run_node_harness(script_path: &Path) {
    let source = fs::read_to_string(script_path).expect("read node harness");
    let expanded = expand_node_harness_snippets(source);
    fs::write(script_path, expanded).expect("expand node harness snippets");
    let _guard = NODE_HARNESS_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let output = Command::new("node")
        .arg(script_path)
        .output()
        .expect("run node harness");
    assert!(
        output.status.success(),
        "node harness failed: {}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn assert_generated_app_startup_import_fails(
    dir_name: &str,
    harness_name: &str,
    service_name: &str,
    template: InitTemplate,
    server_relative_path: &str,
    capability_map: &str,
    env_overrides: &[(&str, &str)],
    env_removals: &[&str],
    setup_before_import: &str,
    expected_error: &str,
    static_markers: &[&str],
) {
    let dir = temp_dir(dir_name);
    init_service_template(&dir, service_name, template);

    let server_path = dir.join(server_relative_path);
    if !node_available() {
        eprintln!("node unavailable; validating static startup-failure markers in scaffold");
        let api = fs::read_to_string(&server_path).expect("read generated api");
        for marker in static_markers {
            assert!(
                api.contains(marker),
                "generated api missing startup-failure marker for {dir_name}: {marker}"
            );
        }
        return;
    }

    let mut env_values = BTreeMap::from([
        ("AUTH_MODE".to_owned(), "strict".to_owned()),
        (
            "AUTH_CAPABILITY_MAP_JSON".to_owned(),
            capability_map.to_owned(),
        ),
        ("AUTH_CHALLENGE_TTL_SECS".to_owned(), "120".to_owned()),
        (
            "AUTH_REQUIRE_EXTERNAL_SHARED_STATE".to_owned(),
            "0".to_owned(),
        ),
        ("AUTH_SESSION_TTL_SECS".to_owned(), "900".to_owned()),
        (
            "SESSION_HMAC_KEY".to_owned(),
            "0123456789abcdef0123456789abcdef0123456789abcdef".to_owned(),
        ),
        ("NODE_ENV".to_owned(), "development".to_owned()),
        ("PUBLIC_BASE_URL".to_owned(), "http://127.0.0.1".to_owned()),
    ]);
    for (name, value) in env_overrides {
        env_values.insert((*name).to_owned(), (*value).to_owned());
    }
    for name in env_removals {
        env_values.remove(*name);
    }
    let mut env_assignments = env_values
        .iter()
        .map(|(name, value)| format!("process.env.{name} = {value:?};"))
        .collect::<Vec<_>>()
        .join("\n");
    for name in env_removals {
        env_assignments.push_str(&format!("\ndelete process.env.{name};"));
    }

    let harness_path = dir.join(harness_name);
    let scenario = harness_name.trim_end_matches(".mjs");
    let mut script =
        include_str!("../test_assets/assert_generated_app_startup_import_fails.mjs").to_owned();
    script = script.replace("__SERVER_PATH__", &js_string_literal(&server_path));
    script = script.replace("__EXPECTED_ERROR__", &format!("{expected_error:?}"));
    script = script.replace("__ENV_ASSIGNMENTS__", &env_assignments);
    script = script.replace("__SETUP_BEFORE_IMPORT__", setup_before_import);
    script = script.replace("__SCENARIO__", scenario);
    fs::write(&harness_path, script).expect("write node harness");
    run_node_harness(&harness_path);
}

fn assert_generated_pii_app_startup_import_fails(
    dir_name: &str,
    harness_name: &str,
    env_overrides: &[(&str, &str)],
    env_removals: &[&str],
    setup_before_import: &str,
    expected_error: &str,
    static_markers: &[&str],
) {
    assert_generated_app_startup_import_fails(
        dir_name,
        harness_name,
        "clinic_console",
        InitTemplate::PiiApp,
        "pii-app/api/server.mjs",
        r#"{"1111111111111111111111111111111111111111111111111111111111111111":["pii.records.read"]}"#,
        env_overrides,
        env_removals,
        setup_before_import,
        expected_error,
        static_markers,
    );
}

fn run_generated_pii_app_auth_core_harness(
    dir_name: &str,
    harness_name: &str,
    env_overrides: &[(&str, &str)],
    static_markers: &[&str],
    test_body: &str,
) {
    run_generated_pii_app_auth_core_harness_with_setup(
        dir_name,
        harness_name,
        env_overrides,
        static_markers,
        "",
        test_body,
    );
}

fn run_generated_pii_app_auth_core_harness_with_setup(
    dir_name: &str,
    harness_name: &str,
    env_overrides: &[(&str, &str)],
    static_markers: &[&str],
    setup_before_import: &str,
    test_body: &str,
) {
    let dir = temp_dir(dir_name);
    init_service_template(&dir, "clinic_console", InitTemplate::PiiApp);

    let server_path = dir.join("pii-app/api/server.mjs");
    let api = fs::read_to_string(&server_path).expect("read pii api");
    for marker in static_markers {
        assert!(
            api.contains(marker),
            "generated pii api missing auth-core marker: {marker}"
        );
    }
    if !node_available() {
        eprintln!("node unavailable; static auth-core markers validated in scaffold");
        return;
    }

    let (auth_core, _) = api
        .split_once("\nimport http from \"node:http\";")
        .expect("generated pii api must include auth core before http server");
    let core_module_path = dir.join(format!("{harness_name}.generated.mjs"));
    fs::write(
        &core_module_path,
        expand_node_harness_snippets(format!("{auth_core}\n{test_body}")),
    )
    .expect("write auth core harness module");

    let state_file = dir.join(format!("{harness_name}.state.json"));
    let mut env_values = BTreeMap::from([
        ("AUTH_MODE".to_owned(), "strict".to_owned()),
        ("AUTH_CAPABILITY_MAP_JSON".to_owned(), "{}".to_owned()),
        ("AUTH_CHALLENGE_TTL_SECS".to_owned(), "120".to_owned()),
        (
            "AUTH_REQUIRE_EXTERNAL_SHARED_STATE".to_owned(),
            "0".to_owned(),
        ),
        ("AUTH_SESSION_TTL_SECS".to_owned(), "900".to_owned()),
        (
            "SESSION_HMAC_KEY".to_owned(),
            "0123456789abcdef0123456789abcdef0123456789abcdef".to_owned(),
        ),
        ("NODE_ENV".to_owned(), "development".to_owned()),
        ("PUBLIC_BASE_URL".to_owned(), "http://127.0.0.1".to_owned()),
        (
            "SORACLOUD_SHARED_STATE_FILE".to_owned(),
            state_file.to_string_lossy().into_owned(),
        ),
    ]);
    for (name, value) in env_overrides {
        env_values.insert((*name).to_owned(), (*value).to_owned());
    }
    let env_assignments = env_values
        .iter()
        .map(|(name, value)| format!("process.env.{name} = {value:?};"))
        .collect::<Vec<_>>()
        .join("\n");

    let harness_path = dir.join(harness_name);
    let scenario = harness_name.trim_end_matches(".mjs");
    let mut script =
        include_str!("../test_assets/run_generated_pii_app_auth_core_harness_with_setup.mjs")
            .to_owned();
    script = script.replace(
        "__CORE_MODULE_PATH__",
        &js_string_literal(&core_module_path),
    );
    script = script.replace("__ENV_ASSIGNMENTS__", &env_assignments);
    script = script.replace("__SETUP_BEFORE_IMPORT__", setup_before_import);
    script = script.replace("__SCENARIO__", scenario);
    fs::write(&harness_path, script).expect("write node harness");
    run_node_harness(&harness_path);
}

fn install_mock_submission_config(authority: &AccountId, key_pair: &KeyPair) {
    let mut config = crate::fallback_config();
    config.account = authority.clone();
    config.key_pair = key_pair.clone();
    SORACLOUD_SUBMISSION_CONFIG.with(|slot| {
        *slot.borrow_mut() = Some(config);
    });
    SORACLOUD_FEE_PAYMENT.with(|slot| {
        *slot.borrow_mut() = Some(Ok(FeePaymentIntent::authority(Vec::new(), None)));
    });
}

fn mock_control_plane_status_payload(service_names: &[&str]) -> norito::json::Value {
    norito::json!({
        "schema_version": 1,
        "control_plane": {
            "service_count": (service_names.len()),
            "services": (service_names
                .iter()
                .map(|service_name| {
                    norito::json!({
                        "service_name": (*service_name),
                        "current_version": "1.0.0",
                        "revision_count": 1
                    })
                })
                .collect::<Vec<_>>()),
            "recent_audit_events": []
        }
    })
}

fn mock_deployment_server(mode: MutationMode, service_names: &[&str]) -> MockHttpServer {
    mock_json_routes([
        (
            "/v1/sorafs/pin/register".to_owned(),
            norito::json!({ "ok": true }),
        ),
        (
            format!("/v1/soracloud/{}", mode.label_lowercase()),
            norito::json!({ "tx_instructions": [] }),
        ),
        (
            "/v1/soracloud/status".to_owned(),
            mock_control_plane_status_payload(service_names),
        ),
    ])
}

fn run_app_mutation(
    dir: &Path,
    mode: MutationMode,
    seed: u8,
    service_names: &[&str],
) -> (AppMutationOutput, MockHttpServer) {
    let server = mock_deployment_server(mode, service_names);
    let (authority, key_pair) = install_mock_submission_identity(seed);
    let output = AppDeployArgs {
        manifest: dir.join("app_manifest.json"),
        control: mock_live_control(&server, None),
    }
    .run(mode, &authority, &key_pair)
    .unwrap_or_else(|error| panic!("app {} should succeed: {error:?}", mode.label_lowercase()));
    (output, server)
}

#[test]
fn direct_service_mutation_output_hoists_authoritative_status_fields() {
    let response = norito::json!({
        "service_name": "echo_console",
        "current_version": "1.1.0",
        "rollout_handle": "echo_console:rollout:2",
        "rollout_stage": { "stage": "Canary" },
        "stage": { "stage": "Canary" },
        "traffic_percent": 25
    });
    let output = build_direct_service_mutation_output(
        Path::new("container_manifest.json"),
        Path::new("service_manifest.json"),
        ServiceWorkspacePlan {
            service_name: "echo_console".to_owned(),
            execution_plane: "HttpService".to_owned(),
            runtime: "Inrou".to_owned(),
            route_host: Some("example.test".to_owned()),
            route_path_prefix: Some("/api/v1".to_owned()),
            route_visibility: Some("Public".to_owned()),
            replica_count: 2,
            state_binding_count: 1,
            lease_volume_count: 0,
            handler_count: 0,
            routes: Vec::new(),
            workspace_dir: ".".to_owned(),
            workspace_scripts: ServiceWorkspaceScriptsOutput {
                local_dev: None,
                build_and_sync: None,
                doctor: None,
                release: None,
                deploy: None,
                upgrade: None,
            },
            notes: Vec::new(),
        },
        MutationMode::Upgrade,
        "http://127.0.0.1:8080",
        false,
        None,
        response,
    );

    assert_eq!(output.current_version.as_deref(), Some("1.1.0"));
    assert_eq!(
        output.rollout_handle.as_deref(),
        Some("echo_console:rollout:2")
    );
    assert_eq!(output.traffic_percent, Some(25));
    assert_eq!(
        output
            .rollout_stage
            .as_ref()
            .and_then(|stage| stage.get("stage"))
            .and_then(norito::json::Value::as_str),
        Some("Canary")
    );
    assert_eq!(
        output
            .stage
            .as_ref()
            .and_then(|stage| stage.get("stage"))
            .and_then(norito::json::Value::as_str),
        Some("Canary")
    );
}

fn mock_hf_status_path(
    base_url: &str,
    repo_id: &str,
    revision: Option<&str>,
    storage_class: StorageClass,
    lease_term_ms: u64,
    account_id: Option<&str>,
) -> String {
    let mut endpoint = reqwest::Url::parse(base_url)
        .expect("mock base URL")
        .join("v1/soracloud/hf/status")
        .expect("hf status endpoint");
    {
        let mut query = endpoint.query_pairs_mut();
        query
            .append_pair("repo_id", repo_id)
            .append_pair("storage_class", storage_class_query_label(storage_class))
            .append_pair("lease_term_ms", &lease_term_ms.to_string());
        if let Some(revision) = revision {
            query.append_pair("revision", revision);
        }
        if let Some(account_id) = account_id {
            query.append_pair("account_id", account_id);
        }
    }
    let query = endpoint.query().unwrap_or_default();
    format!("{}?{query}", endpoint.path())
}

fn mock_hf_manifest_server(
    mutation: Option<(&str, &str)>,
    account_id: Option<&str>,
) -> MockHttpServer {
    let status_payload = match mutation {
        Some((_, action)) => norito::json!({
            "repo_id": "openai/gpt-oss",
            "storage_class": "Warm",
            "lease_term_ms": 604_800_000,
            "members": [],
            "latest_audit_event": { "action": action }
        }),
        None => norito::json!({
            "repo_id": "openai/gpt-oss",
            "storage_class": "Warm",
            "lease_term_ms": 604_800_000,
            "members": []
        }),
    };
    let status_path = mock_hf_status_path(
        "http://127.0.0.1:1",
        "openai/gpt-oss",
        None,
        StorageClass::Warm,
        604_800_000,
        account_id,
    )
    .replace("http://127.0.0.1:1", "");
    let mut routes = vec![(status_path, status_payload)];
    if let Some((path, _)) = mutation {
        routes.push((path.to_owned(), norito::json!({ "tx_instructions": [] })));
    }
    mock_json_routes(routes)
}
