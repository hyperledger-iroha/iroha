//! Drive publishing commands from their real arguments through the command entry point.
use super::*;
use crate::RunContext;
use clap::Parser as _;
use iroha_i18n::{Bundle, Language, Localizer};

#[derive(clap::Parser)]
struct SoracloudParser {
    #[command(subcommand)]
    command: crate::soracloud::Command,
}

/// The parts of the root command line that a Soracloud publisher depends on.
pub(super) struct PublisherContext {
    config: ClientConfig,
    has_client_config: bool,
    fee_payment: Option<FeePaymentIntent>,
    pub(super) printed: Vec<Value>,
    i18n: Localizer,
}
impl PublisherContext {
    pub(super) fn new(key: &KeyPair, fee_payment: Option<FeePaymentIntent>) -> Self {
        let mut config = crate::fallback_config();
        config.account = AccountId::new(key.public_key().clone());
        config.key_pair = key.clone();
        Self {
            config,
            has_client_config: true,
            fee_payment,
            printed: Vec::new(),
            i18n: Localizer::new(Bundle::Cli, Language::English),
        }
    }
}
impl RunContext for PublisherContext {
    fn config(&self) -> &ClientConfig {
        &self.config
    }
    fn has_client_config(&self) -> bool {
        self.has_client_config
    }
    fn transaction_metadata(&self) -> Option<&Metadata> {
        None
    }
    fn transaction_fee_payment(&self) -> Result<FeePaymentIntent> {
        self.fee_payment
            .clone()
            .ok_or_else(|| eyre!("select --fee-payer"))
    }
    fn input_instructions(&self) -> bool {
        false
    }
    fn output_instructions(&self) -> bool {
        false
    }
    fn i18n(&self) -> &Localizer {
        &self.i18n
    }
    fn print_data<T>(&mut self, data: &T) -> Result<()>
    where
        T: JsonSerialize + ?Sized,
    {
        self.printed.push(json::to_value(data)?);
        Ok(())
    }
    fn println(&mut self, _: impl std::fmt::Display) -> Result<()> {
        Ok(())
    }
}

pub(super) fn parse(args: &[&str]) -> crate::soracloud::Command {
    SoracloudParser::try_parse_from(["soracloud"].iter().chain(args))
        .unwrap_or_else(|error| panic!("{args:?}: {error}"))
        .command
}

fn workspace_files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn visit(directory: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                visit(&path, files);
            } else {
                files.insert(path.clone(), fs::read(&path).unwrap());
            }
        }
    }
    let mut files = BTreeMap::new();
    visit(root, &mut files);
    files
}

pub(super) fn sponsor() -> FeePaymentIntent {
    let owner = soracloud_fixture_key_pair(0x5A);
    FeePaymentIntent::sponsor(
        iroha::data_model::nexus::FeeSponsorProgramId::new(
            AccountId::new(owner.public_key().clone()),
            "releases".parse().unwrap(),
        ),
        3,
        Vec::new(),
        None,
    )
}

/// A build script that leaves a trace, so a build that runs too early is visible.
fn install_build_script(root: &Path, script: &str) {
    let path = root.join("build-and-sync.sh");
    fs::write(&path, script).unwrap();
    mark_template_file_executable(&path).unwrap();
}

#[test]
fn publishers_stop_before_any_request_or_file_change_without_a_config_or_fee_payer() {
    let (service_dir, _) = service_fixture("publisher_gate_service", InitTemplate::HttpService);
    install_build_script(&service_dir, STATIC_ASSETS_V1[2]);
    let (app_dir, _) = split_app_fixture("publisher_gate_app");
    install_build_script(&app_dir, STATIC_ASSETS_V1[5]);
    let server = MockHttpServer::start(BTreeMap::new());
    let path = |root: &Path, name: &str| root.join(name).to_string_lossy().into_owned();
    let container = path(&service_dir, "container_manifest.json");
    let service = path(&service_dir, "service_manifest.json");
    let bundle = path(&service_dir, "http-service/build/http-service.tgz");
    let app = path(&app_dir, "app_manifest.json");
    let torii = server.base_url.as_str();
    let mut commands = Vec::new();
    for name in ["deploy", "upgrade", "deploy-workspace", "upgrade-workspace"] {
        commands.push(vec![
            "service",
            name,
            "--container",
            &container,
            "--service",
            &service,
            "--bundle-file",
            &bundle,
            "--sorafs-retention-epoch",
            "2000000000",
            "--torii-url",
            torii,
        ]);
    }
    for name in ["release", "upgrade"] {
        commands.push(vec![
            "app",
            name,
            "--manifest",
            &app,
            "--sorafs-retention-epoch",
            "2000000000",
            "--torii-url",
            torii,
        ]);
    }
    commands.push(vec![
        "service",
        "config-set",
        "--service-name",
        "echo_console",
        "--config-name",
        "setting",
        "--value-json",
        "true",
        "--torii-url",
        torii,
    ]);
    commands.push(vec![
        "service",
        "rollback",
        "--service-name",
        "echo_console",
        "--target-version",
        "0.9.0",
        "--torii-url",
        torii,
    ]);
    let before = (workspace_files(&service_dir), workspace_files(&app_dir));
    let key = soracloud_fixture_key_pair(0x5B);
    for args in &commands {
        let mut offline = PublisherContext::new(&key, Some(sponsor()));
        offline.has_client_config = false;
        let error = format!("{:#}", parse(args).run(&mut offline).unwrap_err());
        assert!(error.contains("iroha --config"), "{args:?}: {error}");
        assert!(error.contains("nothing was built"), "{args:?}: {error}");

        let mut unpaid = PublisherContext::new(&key, None);
        let error = format!("{:#}", parse(args).run(&mut unpaid).unwrap_err());
        assert!(error.contains("--fee-payer"), "{args:?}: {error}");
        assert!(error.contains("nothing was built"), "{args:?}: {error}");
        assert!(offline.printed.is_empty() && unpaid.printed.is_empty());
    }
    assert!(server.requests().is_empty());
    assert!(before == (workspace_files(&service_dir), workspace_files(&app_dir)));
}

#[test]
fn workspace_dry_run_needs_no_publisher_and_changes_nothing() {
    let (dir, _) = service_fixture("publisher_dry_run", InitTemplate::HttpService);
    install_build_script(&dir, STATIC_ASSETS_V1[2]);
    let container = dir.join("container_manifest.json");
    let service = dir.join("service_manifest.json");
    let bundle = dir.join("http-service/build/http-service.tgz");
    let before = workspace_files(&dir);
    for (name, mode) in [
        ("deploy-workspace", "deploy"),
        ("upgrade-workspace", "upgrade"),
    ] {
        let args = [
            "service",
            name,
            "--container",
            container.to_str().unwrap(),
            "--service",
            service.to_str().unwrap(),
            "--bundle-file",
            bundle.to_str().unwrap(),
            "--sorafs-retention-epoch",
            "2000000000",
            "--torii-url",
            "http://127.0.0.1:9",
            "--dry-run",
        ];
        let command = parse(&args);
        assert!(command.allows_fallback_config());
        let mut context = PublisherContext::new(&soracloud_fixture_key_pair(0x5B), None);
        context.has_client_config = false;
        command.run(&mut context).unwrap();
        let [output] = context.printed.as_slice() else {
            panic!("one result expected")
        };
        assert_eq!(output["mode"], Value::from("dry_run"));
        assert_eq!(output["release_mode"], Value::from(mode));
        assert_eq!(output["release"], Value::Null);
        assert!(!parse(&args[..args.len() - 1]).allows_fallback_config());
    }
    assert!(before == workspace_files(&dir));
}

#[test]
fn workspace_release_keeps_the_callers_account_and_sponsor_for_every_transaction() {
    if !bash_available() {
        return;
    }
    for (name, route) in [
        ("deploy-workspace", "/v1/soracloud/deploy"),
        ("upgrade-workspace", "/v1/soracloud/upgrade"),
    ] {
        let (dir, _) = service_fixture(&format!("publisher_{name}"), InitTemplate::HttpService);
        install_build_script(&dir, STATIC_ASSETS_V1[2]);
        let bundle_file = prepare_http_service_bundle(&dir, name);
        let key = soracloud_fixture_key_pair(0x5C);
        let authority = AccountId::new(key.public_key().clone());
        let server = mock_bundle_mutation_server(
            &dir,
            Some(&key),
            route,
            &mock_soracloud_draft_response(route, &authority, &key),
            &mock_control_plane_status_payload(&["echo_console"]),
            "encode pin response",
            "encode draft response",
        );
        install_mock_submission_config(&authority, &key);
        let receipt =
            qualify_test_inrou_service(&dir, &bundle_file, &key, name, Some(&server.base_url));
        let mut context = PublisherContext::new(&key, Some(sponsor()));
        parse(&[
            "service",
            name,
            "--container",
            dir.join("container_manifest.json").to_str().unwrap(),
            "--service",
            dir.join("service_manifest.json").to_str().unwrap(),
            "--bundle-file",
            bundle_file.to_str().unwrap(),
            "--sorafs-retention-epoch",
            "2000000000",
            "--inrou-preseed-receipt",
            receipt.to_str().unwrap(),
            "--torii-url",
            &server.base_url,
        ])
        .run(&mut context)
        .unwrap();
        assert!(dir.join("http-service-build-and-sync-ran.txt").exists());
        assert_eq!(context.printed[0]["mode"], Value::from("submitted"));
        // The status still reports `null` readiness, so the release is not confirmed yet.
        assert_eq!(
            context.printed[0]["release"]["response"]["deployment_status"],
            Value::from("revision_unconfirmed")
        );
        let requests = server.requests();
        let pins = requests
            .iter()
            .filter(|request| request.path == "/v1/sorafs/pin/register")
            .map(|request| SignedTransaction::decode_all_versioned(&request.body).unwrap())
            .collect::<Vec<_>>();
        assert!(!pins.is_empty());
        for pin in &pins {
            assert_eq!(pin.authority(), &authority);
            assert!(sponsor().has_same_payer_and_gas_bound(pin.fee_payment_intent()));
        }
        let quotes = requests
            .iter()
            .filter(|request| request.path == iroha_torii_shared::route_catalog::fees::QUOTE_PATH)
            .map(|request| json::from_slice::<FeeQuoteWireRequest>(&request.body).unwrap())
            .collect::<Vec<_>>();
        assert!(!quotes.is_empty());
        for quote in &quotes {
            assert_eq!(quote.payload.authority, authority);
            assert_eq!(quote.payload.fee_payment, sponsor());
        }
        let mutation = requests
            .iter()
            .find(|request| request.path == route)
            .expect("the release reaches Torii in this process");
        let mutation: SignedBundleRequest = json::from_slice(&mutation.body).unwrap();
        assert_eq!(mutation.provenance.signer, *key.public_key());
    }
}

#[test]
fn app_upgrade_is_reachable_from_the_command_line_with_a_waitable_receipt() {
    if !bash_available() {
        return;
    }
    let (dir, _) = split_app_fixture("publisher_app_upgrade");
    install_build_script(&dir, STATIC_ASSETS_V1[6]);
    AppBuildAndSyncArgs {
        manifest: dir.join("app_manifest.json"),
        dry_run: false,
    }
    .run()
    .unwrap();
    // An upgrade keeps the deployed route, so the host is set before its status is recorded.
    point_split_app_live_route_at_mock_server(&dir, "http://127.0.0.1");
    let mut status = mock_prior_service_status(
        &dir,
        &mock_control_plane_status_payload(&["travel-ops_live", "travel-ops_vault"]),
    );
    for index in 0..2 {
        let service = format!("/control_plane/services/{index}");
        for generation in ["latest_revision", "inrou_readiness"] {
            if let Some(object) = status
                .pointer_mut(&format!("{service}/{generation}"))
                .and_then(Value::as_object_mut)
            {
                object.insert("process_generation".to_owned(), Value::from(2_u64));
            }
        }
    }
    let key = soracloud_fixture_key_pair(0x5D);
    let authority = AccountId::new(key.public_key().clone());
    let server = mock_bundle_mutation_server(
        &dir,
        Some(&key),
        "/v1/soracloud/apps/upgrade",
        &mock_soracloud_draft_response("/v1/soracloud/apps/upgrade", &authority, &key),
        &status,
        "encode pin response",
        "encode draft response",
    );
    point_split_app_live_route_at_mock_server(&dir, &server.base_url);
    install_mock_submission_config(&authority, &key);
    let preseed = qualify_test_inrou_app(&dir, &key, "upgrade", Some(&server.base_url));
    let receipt = wait_tests::receipt_path(&dir);
    let mut context = PublisherContext::new(&key, Some(sponsor()));
    parse(&[
        "app",
        "upgrade",
        "--manifest",
        dir.join("app_manifest.json").to_str().unwrap(),
        "--sorafs-retention-epoch",
        "2000000000",
        "--inrou-preseed-receipt",
        preseed.to_str().unwrap(),
        "--receipt-out",
        receipt.to_str().unwrap(),
        "--torii-url",
        &server.base_url,
        "--timeout-secs",
        "5",
    ])
    .run(&mut context)
    .unwrap();
    let output = &context.printed[0];
    assert_eq!(output["mode"], Value::from("completed"));
    assert_eq!(output["release_mode"], Value::from("upgrade"));
    let requests = server.requests();
    let posted = requests
        .iter()
        .filter(|request| request.method == "POST" && request.path.contains("/soracloud/"))
        .collect::<Vec<_>>();
    let [upgrade] = posted.as_slice() else {
        panic!("expected one application mutation, got {}", posted.len());
    };
    assert_eq!(upgrade.path, "/v1/soracloud/apps/upgrade");
    let upgrade: SignedAppInfraRequest = json::from_slice(&upgrade.body).unwrap();
    assert!(upgrade.deploy_services.is_empty());
    assert_eq!(upgrade.upgrade_services.len(), 2);
    for service in &upgrade.upgrade_services {
        assert!(matches!(
            service.precondition,
            SoraServiceMutationPreconditionV1::ExactCurrentRevision(ref current)
                if current.process_generation == 1
        ));
    }
    let observed = wait_tests::observe_release(&server, &receipt, true);
    assert_eq!(observed["app_revision_confirmed"], Value::from(true));
    assert_eq!(
        observed
            .pointer("/release/services/0/process_generation")
            .and_then(Value::as_u64),
        Some(2)
    );
}

#[test]
fn service_and_agent_commands_require_explicit_manifest_paths() {
    use clap::error::ErrorKind;
    for args in [
        &["service", "plan"][..],
        &["service", "dev"],
        &["service", "build"],
        &["service", "sync-manifests"],
        &["agent", "deploy"],
        &[
            "service",
            "deploy",
            "--bundle-file",
            "service.tgz",
            "--sorafs-retention-epoch",
            "2000000000",
        ],
    ] {
        let error = SoracloudParser::try_parse_from(["soracloud"].iter().chain(args))
            .err()
            .unwrap_or_else(|| panic!("{args:?} must name its manifests"));
        assert_eq!(
            error.kind(),
            ErrorKind::MissingRequiredArgument,
            "{args:?}: {error}"
        );
    }
    let conflict = SoracloudParser::try_parse_from([
        "soracloud",
        "service",
        "sync-manifests",
        "--app-manifest",
        "app.json",
        "--container",
        "container.json",
        "--service",
        "service.json",
    ])
    .err()
    .expect("an app manifest already names its service manifests");
    assert_eq!(conflict.kind(), ErrorKind::ArgumentConflict);
}

/// A stand-in for the qualified CLI. It records every argument on its own line.
#[cfg(unix)]
fn recording_iroha(root: &Path) -> (PathBuf, PathBuf, String) {
    use sha2::{Digest as _, Sha256};
    let binary = fs::canonicalize(root).unwrap().join("recording-iroha.sh");
    let log = root.join("iroha-arguments.txt");
    let script = format!(
        "#!/usr/bin/env bash\nprintf '%s\\n' \"$@\" -- >> \"{}\"\n",
        log.display()
    );
    fs::write(&binary, &script).unwrap();
    mark_template_file_executable(&binary).unwrap();
    (binary, log, hex::encode(Sha256::digest(script)))
}

#[cfg(unix)]
#[test]
fn generated_publishing_scripts_pass_the_selected_signer_and_fee_payer() {
    if !bash_available() {
        return;
    }
    let sponsor_id = {
        let (program, _) = sponsor()
            .sponsor_program()
            .map(|(program, revision)| (program.clone(), revision))
            .unwrap();
        program.to_string()
    };
    let (service_dir, _) = service_fixture("publisher_scripts", InitTemplate::HttpService);
    let (split_dir, _) = split_app_fixture("publisher_split_scripts");
    let (single_dir, _) = single_api_fixture("publisher_single_scripts");
    for (root, script, subcommand) in [
        (&service_dir, "deploy.sh", "service deploy-workspace"),
        (&service_dir, "upgrade.sh", "service upgrade-workspace"),
        (&service_dir, "release.sh", "service deploy"),
        (&split_dir, "release.sh", "app release"),
        (&single_dir, "release.sh", "app release"),
    ] {
        let (binary, log, digest) = recording_iroha(root);
        let config = binary.with_file_name("client.toml");
        let token = binary.with_file_name("api-token");
        fs::write(&config, "").unwrap();
        fs::write(&token, "secret-token").unwrap();
        let run = |settings: &[(&str, &str)]| {
            let _ = fs::remove_file(&log);
            let mut command = Command::new(root.join(script));
            for name in ["IROHA_CONFIG", "IROHA_FEE_PAYER", "API_TOKEN_FILE"] {
                command.env_remove(name);
            }
            command
                .env("IROHA_BIN", &binary)
                .env("IROHA_BIN_SHA256", &digest)
                .env("TORII_URL", "http://127.0.0.1:9")
                .env("SORAFS_RETENTION_EPOCH", "2000000000")
                .envs(settings.iter().copied())
                .args(["--timeout-secs", "77"]);
            let output = command.output().unwrap();
            let calls = fs::read_to_string(&log).unwrap_or_default();
            (output, calls)
        };
        let config_text = config.to_str().unwrap();
        for (settings, message) in [
            (vec![], "IROHA_CONFIG"),
            (vec![("IROHA_CONFIG", config_text)], "IROHA_FEE_PAYER"),
            (
                vec![
                    ("IROHA_CONFIG", "client.toml"),
                    ("IROHA_FEE_PAYER", "authority"),
                ],
                "absolute path",
            ),
            (
                vec![
                    ("IROHA_CONFIG", config_text),
                    ("IROHA_FEE_PAYER", "sponsor"),
                ],
                "IROHA_FEE_PROGRAM",
            ),
            (
                vec![("IROHA_CONFIG", config_text), ("IROHA_FEE_PAYER", "nobody")],
                "authority or sponsor",
            ),
        ] {
            let (output, calls) = run(&settings);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(!output.status.success(), "{script} {settings:?}");
            assert!(stderr.contains(message), "{script} {settings:?}: {stderr}");
            assert!(calls.is_empty(), "{script} ran before its checks: {calls}");
        }
        for settings in [
            vec![
                ("IROHA_CONFIG", config_text),
                ("IROHA_FEE_PAYER", "authority"),
            ],
            vec![
                ("IROHA_CONFIG", config_text),
                ("IROHA_FEE_PAYER", "sponsor"),
                ("IROHA_FEE_PROGRAM", sponsor_id.as_str()),
                ("IROHA_FEE_PROGRAM_REVISION", "3"),
                ("API_TOKEN_FILE", token.to_str().unwrap()),
            ],
        ] {
            let (output, calls) = run(&settings);
            assert!(
                output.status.success(),
                "{script}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(!calls.contains("secret-token"));
            let last = calls
                .strip_suffix("--\n")
                .unwrap()
                .rsplit("\n--\n")
                .next()
                .unwrap();
            let arguments = last.lines().collect::<Vec<_>>();
            // The recorded command must be one that the real CLI accepts.
            let parsed =
                crate::Args::try_parse_from(std::iter::once("iroha").chain(arguments.clone()))
                    .unwrap_or_else(|error| panic!("{script}: {error}"));
            assert_eq!(parsed.config.as_deref(), Some(config.as_path()));
            let selection = parsed.fee_payment.selection().unwrap();
            if settings.len() == 2 {
                assert_eq!(selection, FeePaymentIntent::authority(Vec::new(), None));
            } else {
                assert_eq!(selection, sponsor());
                assert!(arguments.contains(&"--api-token-file"));
            }
            assert!(
                arguments.join(" ").contains(subcommand),
                "{script}: {arguments:?}"
            );
            assert!(arguments.ends_with(&["--timeout-secs", "77"]));
        }
    }
}

/// Read `/health` from a local server that may still be starting.
#[cfg(unix)]
fn local_health(port: u16, child: &mut std::process::Child) -> Value {
    use std::io::{Read as _, Write as _};
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            let mut stderr = String::new();
            child
                .stderr
                .take()
                .unwrap()
                .read_to_string(&mut stderr)
                .unwrap();
            panic!("dev server exited with {status}: {stderr}");
        }
        if let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) {
            stream
                .set_read_timeout(Some(Duration::from_secs(30)))
                .unwrap();
            stream
                .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            assert!(response.starts_with("HTTP/1.1 200"), "{response}");
            let body = &response[response.find('{').unwrap()..=response.rfind('}').unwrap()];
            return json::from_str(body).unwrap();
        }
        assert!(Instant::now() < deadline, "dev server never listened");
        thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(unix)]
#[test]
fn generated_dev_scripts_run_unmodified_with_the_manifest_version() {
    if !bash_available() || !node_available() {
        return;
    }
    let (dir, _) = service_fixture("publisher_dev_script", InitTemplate::HttpService);
    let manifest = dir.join("service_manifest.json");
    let mut service: SoraServiceManifestV1 = load_json(&manifest).unwrap();
    service.service_version = "4.2.7".to_owned();
    write_json(&manifest, &service).unwrap();
    for script in [dir.join("dev.sh"), dir.join("http-service/dev.sh")] {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut child = Command::new(&script)
            .env_remove("SORACLOUD_SERVICE_VERSION")
            .env_remove("SORACLOUD_HTTP_PORT")
            .env("PORT", port.to_string())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let health = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            local_health(port, &mut child)
        }));
        // Every script replaces itself with the server, so this stops the server.
        let _ = child.kill();
        child.wait().unwrap();
        let health = health.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        assert_eq!(health["service_version"], Value::from("4.2.7"));
        assert_eq!(health["service"], Value::from("echo_console"));
    }
}

#[test]
fn every_service_template_uses_a_route_that_torii_mounts() {
    let mount = iroha::data_model::soracloud::SORA_PUBLIC_ROUTE_MOUNT_PATH_V1;
    for template in [
        InitTemplate::Baseline,
        InitTemplate::Site,
        InitTemplate::Webapp,
        InitTemplate::PiiApp,
        InitTemplate::HayahiApp,
        InitTemplate::HttpService,
    ] {
        let (dir, _) = service_fixture("publisher_routes", template);
        let service: SoraServiceManifestV1 = load_json(&dir.join("service_manifest.json")).unwrap();
        let prefix = service
            .route
            .expect("every template has a route")
            .path_prefix;
        assert!(
            prefix == mount || prefix.starts_with(&format!("{mount}/")),
            "{template:?} uses {prefix}"
        );
    }
}
