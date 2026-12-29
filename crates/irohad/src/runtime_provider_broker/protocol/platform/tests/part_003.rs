fn start_server(bindings: Bindings, backends: Backends, label: &'static str) -> RunningTestBroker {
    let directory = tempfile::tempdir().expect(label);
    fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).expect(label);
    let path = directory.path().join("runtime-provider-broker-v1.sock");
    let policy = EndpointPolicy::for_test(path);
    let server_policy = policy.clone();
    let shutdown = Arc::new(RuntimeProviderBrokerLifecycleV1::new());
    let server_shutdown = Arc::clone(&shutdown);
    let (ready_sender, ready_receiver) = mpsc::sync_channel(1);
    let server = thread::spawn(move || {
        serve_with_policy_and_lifecycle(
            &bindings,
            backends,
            &server_policy,
            server_shutdown,
            move || {
                ready_sender.send(()).expect(label);
            },
        )
    });
    ready_receiver
        .recv_timeout(Duration::from_secs(2))
        .expect(label);
    endpoint_identity(&policy).expect(label);
    RunningTestBroker {
        _directory: directory,
        policy,
        shutdown,
        server,
    }
}

fn start_test_server() -> RunningTestBroker {
    start_server(signer_catalog(), signer_backends(), "governance signer")
}

fn start_request_auth_test_server() -> RunningTestBroker {
    start_server(
        request_auth_catalog(),
        request_auth_backends(),
        "request-auth",
    )
}

fn start_native_signer_server(bindings: Bindings, backends: Backends) -> RunningTestBroker {
    start_server(bindings, backends, "native signer")
}

fn start_native_signer_test_server() -> RunningTestBroker {
    start_native_signer_server(native_catalog(), native_backends())
}

fn start_source_test_server(source: ProviderSource, bindings: Bindings) -> RunningTestBroker {
    start_server(
        bindings,
        Backends::new().with_provider_ingest_authenticated_source(Arc::new(source)),
        "source",
    )
}

fn connect_source(
    policy: &EndpointPolicy,
    bindings: &Bindings,
) -> Arc<ProviderIngestBrokerAuthenticatedSource> {
    let requested_catalog = bindings
        .iter()
        .map(Binding::try_from_binding)
        .collect::<Result<Vec<_>, _>>()
        .expect("project source test catalog");
    let (session, observations) =
        BrokerSession::connect(policy, bindings.chain_id(), requested_catalog.clone())
            .expect("connect source broker session");
    let binding = requested_catalog
        .iter()
        .find(|binding| binding.slot == Slot::ProviderIngestAuthenticatedSource.wire_id())
        .expect("source binding")
        .clone();
    let observation = observations
        .iter()
        .find(|observation| observation.binding == binding)
        .expect("source observation");
    Arc::new(ProviderIngestBrokerAuthenticatedSource {
        session,
        endpoint: policy.clone(),
        chain_id: bindings.chain_id().to_owned(),
        requested_catalog,
        binding,
        metadata_digest: observation.metadata_digest,
        source_provider_ids: observation.provider_ingest_source_provider_ids.clone(),
    })
}

fn connect_signer_session(policy: &EndpointPolicy) -> Arc<BrokerSession> {
    let binding = server_signer_binding();
    let (session, _) = BrokerSession::connect(policy, "server-test-chain", vec![binding])
        .expect("connect authenticated broker server session");
    session
}

fn connect_fake_signer(policy: &EndpointPolicy) -> GovernanceDagBrokerProvider {
    let binding = signer_binding();
    let (session, observations) =
        BrokerSession::connect(policy, "test-chain", vec![binding.clone()])
            .expect("connect broker session");
    let observation = &observations[0];
    let metadata = observation
        .signer_metadata
        .as_ref()
        .expect("signer metadata");
    GovernanceDagBrokerProvider {
        client: BoundBrokerClientV1::new(&session, observation),
        publisher_peer_id: metadata.publisher_peer_id.clone(),
        public_key: Some(metadata.public_key),
    }
}

fn server_signer_binding() -> Binding {
    provider_binding(
        Slot::GovernanceDagSigner,
        TEST_SIGNER_HANDLE,
        7,
        TEST_POLICY_DIGEST,
    )
}

#[test]
fn production_unary_binding_caps_accept_defaults_and_reject_cap_plus_one() {
    let checkpoint_public_key =
        iroha_crypto::PublicKey::from_bytes(iroha_crypto::Algorithm::Ed25519, &TEST_SIGNER_KEY)
            .expect("construct checkpoint Ed25519 public key");
    let mut appeal = plain_runtime_binding(
        Slot::AppealFinanceCheckpoint,
        "hsm://sorafs/appeal-finance/checkpoint-primary",
    );
    appeal.appeal_finance_checkpoint_binding = Some(AppealFinanceCheckpointBindingWireV1 {
        public_key: checkpoint_public_key,
    });
    appeal.appeal_finance_checkpoint_max_bytes =
        Some(MAX_BROKER_APPEAL_FINANCE_CHECKPOINT_BYTES_V1 as u64);
    accept_binding(&appeal);
    let mut appeal_too_large = appeal;
    appeal_too_large.appeal_finance_checkpoint_max_bytes =
        Some(MAX_BROKER_APPEAL_FINANCE_CHECKPOINT_BYTES_V1 as u64 + 1);
    binding_err((validate_wire_binding(&appeal_too_large)).err());

    let mut provider_checkpoint = plain_runtime_binding(
        Slot::ProviderIngestCheckpointStore,
        "sealed://sorafs/provider-ingest/checkpoint-primary",
    );
    provider_checkpoint.provider_ingest_checkpoint_max_bytes =
        Some(provider_ingest_outbox_defaults::CHECKPOINT_MAX_BYTES.0);
    accept_binding(&provider_checkpoint);
    provider_checkpoint.provider_ingest_checkpoint_max_bytes =
        Some(provider_ingest_outbox_defaults::CHECKPOINT_MAX_BYTES_LIMIT);
    accept_binding(&provider_checkpoint);
    provider_checkpoint.provider_ingest_checkpoint_max_bytes =
        Some(provider_ingest_outbox_defaults::CHECKPOINT_MAX_BYTES_LIMIT + 1);
    binding_err((validate_wire_binding(&provider_checkpoint)).err());

    let signer_details = provider_ingest_signer_binding();
    let mut provider_signer = plain_runtime_binding(
        Slot::ProviderIngestCompletionSigner,
        &signer_details.runtime_handle,
    );
    provider_signer.revision = Some(signer_details.adapter_revision);
    provider_signer.policy_digest = Some(signer_details.signer_policy_digest);
    provider_signer.provider_ingest_signer_binding = Some(signer_details);
    provider_signer.provider_ingest_max_signed_transaction_bytes =
        Some(provider_ingest_outbox_defaults::MAX_SIGNED_TRANSACTION_BYTES_LIMIT);
    accept_binding(&provider_signer);
    provider_signer.provider_ingest_max_signed_transaction_bytes =
        Some(provider_ingest_outbox_defaults::MAX_SIGNED_TRANSACTION_BYTES_LIMIT + 1);
    binding_err((validate_wire_binding(&provider_signer)).err());

    let mut evidence_checkpoint = evidence_viewer_binding(Slot::EvidenceViewerCheckpointStore);
    accept_binding(&evidence_checkpoint);
    evidence_checkpoint.evidence_viewer_checkpoint_max_bytes =
        Some(MAX_EVIDENCE_VIEWER_CHECKPOINT_BYTES_V1 as u64 + 1);
    binding_err((validate_wire_binding(&evidence_checkpoint)).err());
    let mut evidence_archive = evidence_viewer_binding(Slot::EvidenceViewerCompactionArchive);
    accept_binding(&evidence_archive);
    evidence_archive.evidence_viewer_archive_max_bytes =
        Some(MAX_BROKER_EVIDENCE_VIEWER_BULK_BYTES_V1 as u64 + 1);
    binding_err((validate_wire_binding(&evidence_archive)).err());
    let mut evidence_publisher = evidence_viewer_binding(Slot::EvidenceViewerTransparencyPublisher);
    accept_binding(&evidence_publisher);
    evidence_publisher.evidence_viewer_transparency_publisher_public_key = None;
    binding_err((validate_wire_binding(&evidence_publisher)).err());

    validate_provider_ingest_account_canonical_bytes(&vec![
        0xA5;
        MAX_PROVIDER_INGEST_ACCOUNT_BYTES_V1
    ])
    .expect("accept exact provider-ingest account bound");
    rejected(
        (validate_provider_ingest_account_canonical_bytes(&vec![
            0xA5;
            MAX_PROVIDER_INGEST_ACCOUNT_BYTES_V1
                + 1
        ]))
        .err(),
    );
}

#[test]
fn broker_server_rejects_existing_socket_without_unlinking_it() {
    let (_directory, path, policy, listener) = bind_fake_broker();
    let before = endpoint_identity(&policy).expect("capture existing socket identity");
    let bindings = Bindings::empty_for_test("server-test-chain");
    let lifecycle = Arc::new(RuntimeProviderBrokerLifecycleV1::new());
    server_case(
        serve_with_policy(&bindings, Backends::new(), &policy, Arc::clone(&lifecycle)).err(),
        ServerError::EndpointUnavailable,
    );
    assert!(
        lifecycle.shutdown_requested(),
        "every startup failure moves the lifecycle to stopping"
    );
    assert_eq!(
        endpoint_identity(&policy).expect("existing socket remains"),
        before
    );
    assert!(path.exists());
    drop(listener);
}

#[test]
fn broker_server_readiness_follows_qualification_and_secure_bind() {
    let (directory, path, policy) = broker_server_endpoint();
    let (lifecycle, ready_receiver, result_receiver, server) = spawn_empty_broker(&policy);
    let ready_identity = ready_receiver
        .recv_timeout(Duration::from_secs(2))
        .expect("broker publishes readiness after secure bind")
        .expect("ready callback observes hardened endpoint");
    assert_eq!(
        endpoint_identity(&policy).expect("inspect ready endpoint"),
        ready_identity
    );
    lifecycle.request_shutdown();
    result_receiver
        .recv_timeout(Duration::from_secs(2))
        .expect("ready broker reports shutdown result")
        .expect("ready broker server exits cleanly");
    server.join().expect("join ready broker server");
    assert!(!path.exists(), "orderly shutdown removes the bound socket");

    let rejected_path = directory.path().join("rejected-runtime-provider.sock");
    let rejected_policy = EndpointPolicy::for_test(rejected_path.clone());
    let rejected_lifecycle = Arc::new(RuntimeProviderBrokerLifecycleV1::new());
    let rejected_ready = AtomicBool::new(false);
    server_case(
        serve_with_policy_and_lifecycle(
            &signer_catalog(),
            Backends::new(),
            &rejected_policy,
            rejected_lifecycle,
            || rejected_ready.store(true, Ordering::Release),
        )
        .err(),
        ServerError::BackendSetMismatch,
    );
    assert!(
        !rejected_ready.load(Ordering::Acquire),
        "incomplete backend qualification must fail before readiness"
    );
    assert!(
        !rejected_path.exists(),
        "qualification failure must precede endpoint creation"
    );
}

#[test]
fn broker_server_graceful_cleanup_allows_exact_endpoint_rebind() {
    let (_directory, path, policy) = broker_server_endpoint();

    for attempt in 0..2 {
        let (lifecycle, ready_receiver, result_receiver, server) = spawn_empty_broker(&policy);
        ready_receiver
            .recv_timeout(Duration::from_secs(2))
            .expect("broker rebind reaches readiness")
            .expect("broker rebind endpoint is secure");
        assert!(
            endpoint_identity(&policy).is_ok(),
            "rebind attempt {attempt} owns the hardened endpoint"
        );
        lifecycle.request_shutdown();
        result_receiver
            .recv_timeout(Duration::from_secs(2))
            .expect("broker rebind exits")
            .expect("broker rebind succeeds");
        server.join().expect("join rebound broker server");
        assert!(
            !path.exists(),
            "rebind attempt {attempt} cleans its pinned socket"
        );
    }
}

#[test]
fn broker_server_never_signals_ready_for_existing_endpoint() {
    let (_directory, path, policy, listener) = bind_fake_broker();
    let original_identity = endpoint_identity(&policy).expect("capture existing socket identity");
    let lifecycle = Arc::new(RuntimeProviderBrokerLifecycleV1::new());
    let existing_ready = AtomicBool::new(false);
    let bindings = Bindings::empty_for_test("server-test-chain");
    server_case(
        serve_with_policy_and_lifecycle(&bindings, Backends::new(), &policy, lifecycle, || {
            existing_ready.store(true, Ordering::Release)
        })
        .err(),
        ServerError::EndpointUnavailable,
    );
    assert!(
        !existing_ready.load(Ordering::Acquire),
        "an existing endpoint must fail before readiness"
    );
    assert_eq!(
        endpoint_identity(&policy).expect("existing endpoint remains pinned"),
        original_identity
    );
    assert!(path.exists());
    drop(listener);
}

#[test]
fn broker_server_never_signals_ready_for_endpoint_substituted_during_requalification() {
    let (_directory, path, policy) = broker_server_endpoint();
    let server_policy = policy.clone();
    let second_probe_entered = Arc::new(std::sync::Barrier::new(2));
    let release_second_probe = Arc::new(std::sync::Barrier::new(2));
    let ready = Arc::new(AtomicBool::new(false));
    let server_ready = Arc::clone(&ready);
    let (result_sender, result_receiver) = mpsc::sync_channel(1);
    let server = thread::spawn({
        let second_probe_entered = Arc::clone(&second_probe_entered);
        let release_second_probe = Arc::clone(&release_second_probe);
        move || {
            let result = serve_with_policy_and_lifecycle(
                &signer_catalog(),
                Backends::new().with_governance_dag_signer(Arc::new(ScriptedReadySigner::new(
                    ReadyProbe::Block {
                        entered: second_probe_entered,
                        release: release_second_probe,
                        error: None,
                    },
                ))),
                &server_policy,
                Arc::new(RuntimeProviderBrokerLifecycleV1::new()),
                move || server_ready.store(true, Ordering::Release),
            );
            result_sender
                .send(result)
                .expect("publish startup substitution result");
        }
    });
    second_probe_entered.wait();
    let original_identity = endpoint_identity(&policy).expect("inspect bound pre-ready endpoint");
    let (replacement, replacement_identity) = replace_test_endpoint(&path, &policy);
    assert_ne!(replacement_identity, original_identity);
    release_second_probe.wait();
    server_case(
        result_receiver
            .recv_timeout(Duration::from_secs(2))
            .expect("startup substitution is detected")
            .err(),
        ServerError::EndpointCleanupFailed,
    );
    server.join().expect("join pre-ready substituted broker");
    assert!(
        !ready.load(Ordering::Acquire),
        "endpoint substitution before the ready transition suppresses the callback"
    );
    assert_eq!(
        endpoint_identity(&policy).expect("pre-ready replacement remains"),
        replacement_identity
    );
    drop(replacement);
    fs::remove_file(&path).expect("remove pre-ready test replacement");
}

#[test]
fn broker_server_idle_loop_detects_endpoint_substitution_and_preserves_replacement() {
    let (_directory, path, policy) = broker_server_endpoint();
    let (lifecycle, ready_receiver, result_receiver, server) = spawn_empty_broker(&policy);
    ready_receiver
        .recv_timeout(Duration::from_secs(2))
        .expect("broker becomes ready before substitution")
        .expect("ready callback observes hardened endpoint");
    let original_identity = endpoint_identity(&policy).expect("inspect original endpoint");
    let (replacement, replacement_identity) = replace_test_endpoint(&path, &policy);
    assert_ne!(replacement_identity, original_identity);
    server_case(
        result_receiver
            .recv_timeout(Duration::from_secs(2))
            .expect("idle broker detects endpoint substitution")
            .err(),
        ServerError::EndpointCleanupFailed,
    );
    server.join().expect("join substituted endpoint broker");
    assert!(lifecycle.shutdown_requested());
    assert_eq!(
        endpoint_identity(&policy).expect("replacement endpoint remains"),
        replacement_identity,
        "cleanup must not knowingly unlink a substituted inode"
    );
    drop(replacement);
    fs::remove_file(&path).expect("remove test replacement endpoint");
}

#[test]
fn broker_server_callback_panic_still_cleans_bound_endpoint() {
    let (_directory, path, policy) = broker_server_endpoint();
    let bindings = Bindings::empty_for_test("server-test-chain");
    let lifecycle = Arc::new(RuntimeProviderBrokerLifecycleV1::new());
    let server_lifecycle = Arc::clone(&lifecycle);
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = serve_with_policy_and_lifecycle(
            &bindings,
            Backends::new(),
            &policy,
            server_lifecycle,
            || panic!("ready callback panic probe"),
        );
    }));
    assert!(panic.is_err());
    assert!(lifecycle.shutdown_requested());
    assert!(
        !path.exists(),
        "bound endpoint guard must run while callback panic unwinds"
    );
}

#[test]
fn broker_server_requalifies_complete_catalog_immediately_before_ready() {
    let (_directory, path, policy) = broker_server_endpoint();
    let lifecycle = Arc::new(RuntimeProviderBrokerLifecycleV1::new());
    let ready = AtomicBool::new(false);
    assert_eq!(
        serve_with_policy_and_lifecycle(
            &signer_catalog(),
            Backends::new()
                .with_governance_dag_signer(Arc::new(ScriptedReadySigner::new(ReadyProbe::Drift,))),
            &policy,
            lifecycle,
            || ready.store(true, Ordering::Release),
        ),
        Err(ServerError::BindingMismatch)
    );
    assert!(!ready.load(Ordering::Acquire));
    assert!(
        !path.exists(),
        "failed second qualification cleans the endpoint before returning"
    );
}

#[test]
fn broker_server_preserves_requalification_failure_during_shutdown() {
    let (_directory, path, policy) = broker_server_endpoint();
    let server_policy = policy.clone();
    let second_probe_entered = Arc::new(std::sync::Barrier::new(2));
    let release_second_probe = Arc::new(std::sync::Barrier::new(2));
    let lifecycle = Arc::new(RuntimeProviderBrokerLifecycleV1::new());
    let server_lifecycle = Arc::clone(&lifecycle);
    let ready = Arc::new(AtomicBool::new(false));
    let server_ready = Arc::clone(&ready);
    let server = thread::spawn({
        let second_probe_entered = Arc::clone(&second_probe_entered);
        let release_second_probe = Arc::clone(&release_second_probe);
        move || {
            serve_with_policy_and_lifecycle(
                &signer_catalog(),
                Backends::new().with_governance_dag_signer(Arc::new(ScriptedReadySigner::new(
                    ReadyProbe::Block {
                        entered: second_probe_entered,
                        release: release_second_probe,
                        error: Some("requalification failed after admission"),
                    },
                ))),
                &server_policy,
                server_lifecycle,
                move || server_ready.store(true, Ordering::Release),
            )
        }
    });
    second_probe_entered.wait();
    lifecycle.request_shutdown();
    release_second_probe.wait();
    server_case(
        server
            .join()
            .expect("join failed requalification server")
            .err(),
        ServerError::BindingMismatch,
    );
    assert!(!ready.load(Ordering::Acquire));
    assert!(lifecycle.shutdown_requested());
    assert!(
        !path.exists(),
        "failed requalification cleans the endpoint during shutdown"
    );
}

#[test]
fn stock_registry_projects_exact_streamed_provider_source_limits() {
    let limits = ProviderIngestSourceLimitsV1 {
        operation_timeout_ms: 30_000,
        max_content_bytes: 64 * 1024 * 1024,
        max_source_providers: 8,
        max_concurrent_streams: 2,
    };
    let bindings = Bindings::qualified_provider_ingest_source_for_test(
        "server-test-chain",
        "network://sorafs/provider-ingest/source-primary",
        5,
        [0xB1; 32],
        limits,
    );
    let projected = Binding::try_from_binding(bindings.iter().next().expect("source binding"))
        .expect("project source binding");
    assert_eq!(projected.provider_ingest_source_limits, Some(limits.into()));
    accept_binding(&projected);
    assert_state_error(&bindings, Backends::new(), ServerError::BackendSetMismatch);
}

#[derive(Clone, Copy)]
enum SourceBrokerScenario {
    StalledCapacity,
    PostEofDrift,
    AbsoluteTimeout,
}

type SourceBrokerParameters = (u8, usize, u64, u64, u64, bool, &'static str);
const SOURCE_BROKER_PARAMETERS: [SourceBrokerParameters; 3] = [
    (0xA7, 8 << 20, 10_000, 16 << 20, 0, false, "source"),
    (
        0xB8,
        (512 << 10) + 7,
        5_000,
        2 << 20,
        0,
        true,
        "drift source",
    ),
    (0xC9, 17, 200, 1024, 1_500, false, "timeout source"),
];

fn run_source_broker_scenario(scenario: SourceBrokerScenario) {
    use node::ProviderIngestAuthenticatedSourceFetchV1 as Fetch;

    let parameters = SOURCE_BROKER_PARAMETERS[scenario as usize];
    let (fill, len, timeout_ms, max_bytes, delay_ms, drift_on_eof, label) = parameters;
    let payload = vec![fill; len];
    let (authorization, manifest, plan) = test_source_material(payload.clone());
    let revision = Arc::new(AtomicU64::new(5));
    let backend = ProviderSource {
        payload,
        manifest,
        plan,
        revision: revision.clone(),
        fetch_delay: Duration::from_millis(delay_ms),
        drift_on_eof,
    };
    let bindings = source_catalog(Duration::from_millis(timeout_ms), max_bytes, 1);
    let broker = start_source_test_server(backend, bindings.clone());
    let source = connect_source(&broker.policy, &bindings);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build source client runtime");
    let request = || node::ProviderIngestSourceRequestV1 {
        authorization: authorization.clone(),
        source_provider_ids: TEST_SOURCE_PROVIDER_IDS.to_vec(),
    };

    match scenario {
        SourceBrokerScenario::StalledCapacity => {
            let fetched = runtime
                .block_on(Fetch::fetch(source.as_ref(), request()))
                .expect("open stalled source stream");
            assert!(matches!(
                runtime.block_on(Fetch::fetch(source.as_ref(), request())),
                Err(node::ProviderIngestSourceFetchErrorV1::ContentRejected)
            ));
            let started = std::time::Instant::now();
            crate::sorafs_provider_ingest_runtime::ProviderIngestAuthenticatedSourceRuntimeV1::check_readiness(
                source.as_ref(),
            )
            .expect("unary readiness remains responsive");
            assert!(
                started.elapsed() < Duration::from_secs(2),
                "a stalled stream must not retain unary broker capacity"
            );
            drop(fetched);
        }
        SourceBrokerScenario::PostEofDrift => {
            let mut fetched = runtime
                .block_on(Fetch::fetch(source.as_ref(), request()))
                .expect("open source stream");
            let mut observed = Vec::new();
            assert!(
                std::io::Read::read_to_end(&mut fetched.reader, &mut observed).is_err(),
                "qualification drift at exact backend EOF must invalidate the trailer"
            );
            assert_eq!(revision.load(Ordering::Acquire), 6);
        }
        SourceBrokerScenario::AbsoluteTimeout => {
            let started = std::time::Instant::now();
            assert!(matches!(
                runtime.block_on(Fetch::fetch(source.as_ref(), request())),
                Err(node::ProviderIngestSourceFetchErrorV1::Unavailable)
            ));
            assert!(
                started.elapsed() < Duration::from_secs(1),
                "the configured source deadline must preempt the slower backend future"
            );
        }
    }
    drop((source, runtime));
    broker.stop(label);
}

#[test]
fn source_broker_capacity_eof_and_timeout_scenarios() {
    for scenario in [
        SourceBrokerScenario::StalledCapacity,
        SourceBrokerScenario::PostEofDrift,
        SourceBrokerScenario::AbsoluteTimeout,
    ] {
        run_source_broker_scenario(scenario);
    }
}

#[test]
fn broker_server_pre_requested_shutdown_skips_qualification_and_bind() {
    let (_directory, path, policy) = broker_server_endpoint();
    let lifecycle = Arc::new(RuntimeProviderBrokerLifecycleV1::new());
    lifecycle.request_shutdown();
    serve_with_policy(&signer_catalog(), Backends::new(), &policy, lifecycle)
        .expect("pre-requested shutdown wins before missing-backend qualification");
    assert!(
        !path.exists(),
        "pre-requested shutdown must not create an endpoint"
    );
}

#[test]
fn lifecycle_linearizes_readiness_shutdown_and_operation_admission() {
    let stopped_before_ready = RuntimeProviderBrokerLifecycleV1::new();
    stopped_before_ready.request_shutdown();
    let stopped_callback = AtomicBool::new(false);
    assert!(!stopped_before_ready.publish_ready(|| {
        stopped_callback.store(true, Ordering::Release);
    }));
    assert!(!stopped_callback.load(Ordering::Acquire));

    let lifecycle = Arc::new(RuntimeProviderBrokerLifecycleV1::new());
    assert!(
        lifecycle.publish_ready(|| {}),
        "readiness wins the initial lifecycle transition"
    );
    let admitted = lifecycle
        .try_begin_operation()
        .expect("operation is admitted while ready");
    lifecycle.request_shutdown();
    assert!(
        lifecycle.try_begin_operation().is_none(),
        "shutdown prevents every later operation admission"
    );
    assert_eq!(
        lifecycle.active_provider_call_count(),
        1,
        "the already-admitted synchronous call remains explicitly in flight"
    );
    drop(admitted);
    assert_eq!(lifecycle.active_provider_call_count(), 0);
}

#[test]
fn lifecycle_shutdown_waits_for_competing_readiness_callback() {
    let lifecycle = Arc::new(RuntimeProviderBrokerLifecycleV1::new());
    let callback_finished = Arc::new(AtomicBool::new(false));
    let shutdown_started = Arc::new(AtomicBool::new(false));
    let shutdown_observed_callback = Arc::new(AtomicBool::new(false));
    let (callback_entered_sender, callback_entered_receiver) = mpsc::sync_channel(0);
    let (release_callback_sender, release_callback_receiver) = mpsc::sync_channel(0);

    let publisher_lifecycle = Arc::clone(&lifecycle);
    let publisher_callback_finished = Arc::clone(&callback_finished);
    let publisher = thread::spawn(move || {
        publisher_lifecycle.publish_ready(|| {
            callback_entered_sender
                .send(())
                .expect("publish callback gate acquisition");
            release_callback_receiver
                .recv()
                .expect("release blocked readiness callback");
            publisher_callback_finished.store(true, Ordering::Release);
        })
    });
    callback_entered_receiver
        .recv()
        .expect("readiness callback owns the publication gate");

    let shutdown_lifecycle = Arc::clone(&lifecycle);
    let shutdown_started_probe = Arc::clone(&shutdown_started);
    let shutdown_callback_probe = Arc::clone(&callback_finished);
    let shutdown_observation = Arc::clone(&shutdown_observed_callback);
    let shutdown = thread::spawn(move || {
        shutdown_started_probe.store(true, Ordering::Release);
        shutdown_lifecycle.request_shutdown();
        shutdown_observation.store(
            shutdown_callback_probe.load(Ordering::Acquire),
            Ordering::Release,
        );
    });
    while !shutdown_started.load(Ordering::Acquire) {
        thread::yield_now();
    }
    assert!(
        !callback_finished.load(Ordering::Acquire),
        "the callback remains blocked while shutdown competes for its gate"
    );
    release_callback_sender
        .send(())
        .expect("allow readiness callback to finish");
    assert!(
        publisher.join().expect("join readiness publisher"),
        "the callback won the readiness publication race"
    );
    shutdown.join().expect("join competing shutdown request");
    assert!(
        shutdown_observed_callback.load(Ordering::Acquire),
        "shutdown cannot return before the competing callback finishes"
    );
    assert!(lifecycle.shutdown_requested());
}

#[test]
fn accepted_session_controls_close_peer_during_unexpected_unwind() {
    let (mut peer, accepted) = UnixStream::pair().expect("create accepted-session socket pair");
    peer.set_read_timeout(Some(Duration::from_secs(1)))
        .expect("bound peer read");
    let unwind = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut controls = AcceptedSessionControlsV1::default();
        controls.insert(1, accepted);
        panic!("panic after accepted-session registration");
    }));
    assert!(unwind.is_err());
    let mut byte = [0_u8; 1];
    assert_eq!(
        std::io::Read::read(&mut peer, &mut byte).expect("observe accepted-session shutdown"),
        0,
        "RAII shutdown wakes a peer when serving unexpectedly unwinds"
    );
}

#[test]
fn broker_server_drains_two_live_persistent_sessions_on_shutdown() {
    let broker = start_test_server();
    let first = connect_signer_session(&broker.policy);
    let second = connect_signer_session(&broker.policy);
    assert!(
        !Arc::ptr_eq(&first, &second),
        "both persistent sessions complete independent handshakes"
    );
    broker.stop("server draining both sessions");
    drop((first, second));
}

#[test]
fn broker_server_rejects_excess_persistent_session_without_queueing() {
    let broker = start_test_server();
    let mut sessions = (0..MAX_BROKER_SESSIONS_V1)
        .map(|_| connect_signer_session(&broker.policy))
        .collect::<Vec<_>>();
    let mut excess = connect_verified(&broker.policy).expect("connect excess local peer");
    // `connect_verified` already applies the fixed broker I/O
    // timeout. Reapplying `SO_RCVTIMEO` after the server has won
    // the immediate-close race returns `EINVAL` on macOS, which is
    // itself compatible with the expected rejection.
    let request = make_handshake_request(
        "server-test-chain",
        vec![server_signer_binding()],
        [0xC7; 32],
    )
    .expect("build excess handshake");
    let frame = encode_frame(
        FRAME_KIND_HANDSHAKE_REQUEST_V1,
        &request,
        MAX_HANDSHAKE_FRAME_BYTES_V1,
    )
    .expect("encode excess handshake");
    let outcome = write_length_prefixed(&mut excess, &frame, MAX_HANDSHAKE_FRAME_BYTES_V1)
        .and_then(|()| read_length_prefixed(&mut excess, MAX_HANDSHAKE_FRAME_BYTES_V1).map(drop));
    assert!(
        outcome.is_err(),
        "the excess session must be closed rather than queued"
    );
    drop(excess);
    drop(sessions.pop());
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let replacement = loop {
        match BrokerSession::connect(
            &broker.policy,
            "server-test-chain",
            vec![server_signer_binding()],
        ) {
            Ok((session, _)) => break session,
            Err(_) if std::time::Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => {
                panic!("a released admission permit must accept a replacement: {error:?}")
            }
        }
    };
    drop(replacement);
    drop(sessions);
    broker.stop("server after excess admission");
}

struct FakePeer {
    stream: UnixStream,
}

impl FakePeer {
    fn accept(listener: UnixListener) -> (Self, HandshakeRequestV1) {
        let (stream, _) = listener.accept().expect("accept fake broker client");
        let mut peer = Self { stream };
        let frame = read_length_prefixed(&mut peer.stream, MAX_HANDSHAKE_FRAME_BYTES_V1)
            .expect("read fake broker handshake");
        let request = decode_frame::<HandshakeRequestV1>(
            &frame,
            FRAME_KIND_HANDSHAKE_REQUEST_V1,
            MAX_HANDSHAKE_FRAME_BYTES_V1,
        )
        .expect("decode fake broker handshake");
        assert_valid_handshake_request(&request);
        (peer, request)
    }

    fn authenticated(listener: UnixListener) -> Self {
        let (mut peer, handshake) = Self::accept(listener);
        peer.send_handshake(&handshake_response(&handshake));
        peer
    }

    fn send_handshake(&mut self, response: &HandshakeResponseV1) {
        let frame = encode_frame(
            FRAME_KIND_HANDSHAKE_RESPONSE_V1,
            response,
            MAX_HANDSHAKE_FRAME_BYTES_V1,
        )
        .expect("encode fake broker handshake response");
        write_length_prefixed(&mut self.stream, &frame, MAX_HANDSHAKE_FRAME_BYTES_V1)
            .expect("write fake broker handshake response");
    }

    fn read_operation(&mut self) -> Operation {
        let (announced_slot, announced_operation, frame) =
            read_operation_request_frame(&mut self.stream).expect("read fake broker operation");
        let request =
            decode_operation_frame::<Operation>(&frame, REQUEST_FRAME, announced_operation)
                .expect("decode fake broker operation");
        accept_request(&request);
        assert_eq!(request.binding.slot, announced_slot);
        assert_eq!(request.operation, announced_operation);
        request
    }

    fn expect_operation(&mut self, request_id: u64, operation: u16) -> Operation {
        let request = self.read_operation();
        assert_eq!(request.request_id, request_id);
        assert_eq!(request.operation, operation);
        request
    }

    fn send_operation(&mut self, response: &OperationResponseV1) {
        let frame = encode_frame(RESPONSE_FRAME, response, MAX_OPERATION_FRAME_BYTES_V1)
            .expect("encode fake broker operation response");
        write_length_prefixed(&mut self.stream, &frame, MAX_OPERATION_FRAME_BYTES_V1)
            .expect("write fake broker operation response");
    }

    #[track_caller]
    fn respond<T: NoritoSerialize>(
        &mut self,
        request: &Operation,
        status: u8,
        value: &T,
        limit: usize,
        context: &str,
    ) {
        let result = encode_canonical(value, limit).expect(context);
        self.send_operation(&operation_response(request, status, result));
    }

    #[track_caller]
    fn respond_qualification(&mut self, request: &Operation, context: &str) {
        self.respond(
            request,
            STATUS_OK_V1,
            &qualification_result(7, TEST_POLICY_DIGEST),
            MAX_OPERATION_FRAME_BYTES_V1,
            context,
        );
    }

    fn qualify(&mut self, request_id: u64, context: &str) -> Operation {
        let request = self.expect_operation(request_id, OPERATION_QUALIFY_V1);
        self.respond_qualification(&request, context);
        request
    }
}

fn source_reader_for_test(
    payload: &[u8],
    timeout: Duration,
) -> (ProviderIngestBrokerSourceReader, UnixStream, blake3::Hasher) {
    let (reader_stream, writer_stream) = UnixStream::pair().expect("create source stream pair");
    let content_length = u64::try_from(payload.len()).expect("test payload length fits u64");
    let frame_count = source_stream_frame_count(content_length).expect("nonempty test payload");
    let mut transcript = blake3::Hasher::new();
    transcript.update(PROVIDER_INGEST_SOURCE_STREAM_DOMAIN_V1);
    transcript.update(b"test-source-reader");
    (
        ProviderIngestBrokerSourceReader {
            stream: reader_stream,
            deadline: std::time::Instant::now() + timeout,
            content_length,
            remaining: content_length,
            frame_count,
            next_sequence: 0,
            pending: Vec::new(),
            pending_offset: 0,
            expected_payload_digest: blake3::hash(payload).into(),
            expected_provider_metadata_digest: [0xD4; 32],
            payload_hasher: blake3::Hasher::new(),
            transcript: transcript.clone(),
            finished: false,
            poisoned: false,
            _retained_memory: None,
        },
        writer_stream,
        transcript,
    )
}

fn write_source_chunk_for_test(
    writer: &mut UnixStream,
    transcript: &mut blake3::Hasher,
    sequence: u64,
    offset: u64,
    bytes: Vec<u8>,
) {
    let chunk = ProviderIngestSourceChunkWireV1 {
        sequence,
        offset,
        bytes,
    };
    update_source_stream_transcript(transcript, &chunk);
    let frame = encode_frame(
        FRAME_KIND_PROVIDER_INGEST_SOURCE_CHUNK_V1,
        &chunk,
        MAX_PROVIDER_INGEST_SOURCE_CHUNK_FRAME_BYTES_V1,
    )
    .expect("encode source chunk");
    write_length_prefixed(
        writer,
        &frame,
        MAX_PROVIDER_INGEST_SOURCE_CHUNK_FRAME_BYTES_V1,
    )
    .expect("write source chunk");
}

fn write_source_payload_for_test(
    writer: &mut UnixStream,
    transcript: &mut blake3::Hasher,
    payload: &[u8],
) {
    for (sequence, bytes) in payload.chunks(SOURCE_CHUNK_BYTES).enumerate() {
        let (sequence, offset) = source_chunk_position(sequence);
        write_source_chunk_for_test(writer, transcript, sequence, offset, bytes.to_vec());
    }
}

fn source_chunk_position(sequence: usize) -> (u64, u64) {
    let offset = sequence
        .checked_mul(SOURCE_CHUNK_BYTES)
        .and_then(|offset| u64::try_from(offset).ok())
        .expect("test source offset fits u64");
    (
        u64::try_from(sequence).expect("test sequence fits u64"),
        offset,
    )
}

fn write_source_trailer_for_test(
    writer: &mut UnixStream,
    transcript: &blake3::Hasher,
    payload: &[u8],
    payload_digest: [u8; 32],
) {
    let content_length = u64::try_from(payload.len()).expect("test payload length fits u64");
    let trailer = ProviderIngestSourceTrailerWireV1 {
        status: STATUS_OK_V1,
        content_length,
        frame_count: source_stream_frame_count(content_length).expect("nonempty test payload"),
        payload_digest,
        transcript_digest: *transcript.clone().finalize().as_bytes(),
        provider_metadata_digest: [0xD4; 32],
    };
    let frame = encode_frame(
        FRAME_KIND_PROVIDER_INGEST_SOURCE_TRAILER_V1,
        &trailer,
        MAX_PROVIDER_INGEST_SOURCE_TRAILER_FRAME_BYTES_V1,
    )
    .expect("encode source trailer");
    write_length_prefixed(
        writer,
        &frame,
        MAX_PROVIDER_INGEST_SOURCE_TRAILER_FRAME_BYTES_V1,
    )
    .expect("write source trailer");
}

fn test_source_authorization(content_length: u64) -> node::FinalizedProviderIngestAuthorizationV1 {
    node::FinalizedProviderIngestAuthorizationV1::from_finalized_state(
        7,
        [0x77; 32],
        [0x99; 32],
        [0x88; 32],
        [0x66; 32],
        vec![0x55; 36],
        "sorafs.sf1@1.0.0".to_owned(),
        [0x44; 32],
        [0x33; 32],
        content_length,
    )
    .expect("construct test finalized authorization")
}

#[test]
fn source_reader_preserves_backpressure_and_authenticates_exact_eof() {
    let payload = vec![0xA5; SOURCE_CHUNK_BYTES * 2 + 17];
    let (mut reader, mut writer, mut transcript) =
        source_reader_for_test(&payload, Duration::from_secs(2));
    let writer_payload = payload.clone();
    let writer_thread = thread::spawn(move || {
        for (sequence, bytes) in writer_payload.chunks(SOURCE_CHUNK_BYTES).enumerate() {
            thread::sleep(Duration::from_millis(5));
            let (sequence, offset) = source_chunk_position(sequence);
            write_source_chunk_for_test(
                &mut writer,
                &mut transcript,
                sequence,
                offset,
                bytes.to_vec(),
            );
        }
        write_source_trailer_for_test(
            &mut writer,
            &transcript,
            &writer_payload,
            blake3::hash(&writer_payload).into(),
        );
        writer
            .shutdown(std::net::Shutdown::Write)
            .expect("close source writer");
    });
    let mut observed = Vec::new();
    let mut scratch = [0_u8; 17];
    loop {
        let read =
            std::io::Read::read(&mut reader, &mut scratch).expect("read authenticated source");
        if read == 0 {
            break;
        }
        observed.extend_from_slice(&scratch[..read]);
    }
    assert_eq!(observed, payload);
    assert!(reader.finished);
    writer_thread.join().expect("join source writer");
}

#[test]
fn source_reader_rejects_truncation_reordering_duplicates_and_digest_mismatch() {
    let payload = vec![0x5A; SOURCE_CHUNK_BYTES + 7];

    let (mut truncated, writer, _) = source_reader_for_test(&payload, Duration::from_secs(1));
    writer
        .shutdown(std::net::Shutdown::Both)
        .expect("truncate source stream");
    assert!(
        std::io::Read::read_to_end(&mut truncated, &mut Vec::new()).is_err(),
        "truncated stream must not produce EOF"
    );

    for first_sequence in [1, 0] {
        let (mut reader, mut writer, mut transcript) =
            source_reader_for_test(&payload, Duration::from_secs(1));
        let first_chunk = payload[..SOURCE_CHUNK_BYTES].to_vec();
        let writer_thread = thread::spawn(move || {
            write_source_chunk_for_test(
                &mut writer,
                &mut transcript,
                first_sequence,
                0,
                first_chunk.clone(),
            );
            if first_sequence == 0 {
                write_source_chunk_for_test(&mut writer, &mut transcript, 0, 0, first_chunk);
            }
            let _ = writer.shutdown(std::net::Shutdown::Write);
        });
        assert!(
            std::io::Read::read_to_end(&mut reader, &mut Vec::new()).is_err(),
            "reordered or duplicate frames must fail"
        );
        writer_thread.join().expect("join malformed source writer");
    }

    let (mut reader, mut writer, mut transcript) =
        source_reader_for_test(&payload, Duration::from_secs(1));
    let writer_payload = payload.clone();
    let writer_thread = thread::spawn(move || {
        write_source_payload_for_test(&mut writer, &mut transcript, &writer_payload);
        write_source_trailer_for_test(&mut writer, &transcript, &writer_payload, [0xEE; 32]);
        let _ = writer.shutdown(std::net::Shutdown::Write);
    });
    assert!(
        std::io::Read::read_to_end(&mut reader, &mut Vec::new()).is_err(),
        "a mismatched digest trailer must fail before EOF"
    );
    writer_thread
        .join()
        .expect("join digest-mismatched source writer");
}

#[test]
fn source_reader_rejects_extra_frames_wire_trailing_bytes_and_timeout() {
    let payload = vec![0x6B; 17];
    let (mut extra_frame_reader, mut writer, mut transcript) =
        source_reader_for_test(&payload, Duration::from_secs(1));
    write_source_payload_for_test(&mut writer, &mut transcript, &payload);
    write_source_chunk_for_test(&mut writer, &mut transcript, 1, 17, vec![1]);
    writer
        .shutdown(std::net::Shutdown::Write)
        .expect("close extra-frame stream");
    assert!(std::io::Read::read_to_end(&mut extra_frame_reader, &mut Vec::new()).is_err());

    let (mut trailing_reader, mut writer, mut transcript) =
        source_reader_for_test(&payload, Duration::from_secs(1));
    write_source_payload_for_test(&mut writer, &mut transcript, &payload);
    write_source_trailer_for_test(
        &mut writer,
        &transcript,
        &payload,
        blake3::hash(&payload).into(),
    );
    std::io::Write::write_all(&mut writer, &[0xFF]).expect("append forbidden wire byte");
    writer
        .shutdown(std::net::Shutdown::Write)
        .expect("close trailing-byte stream");
    assert!(std::io::Read::read_to_end(&mut trailing_reader, &mut Vec::new()).is_err());

    let (mut timed_out, writer, _) = source_reader_for_test(&payload, Duration::from_millis(20));
    let error = std::io::Read::read(&mut timed_out, &mut [0_u8; 1])
        .expect_err("silent source must time out");
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
    drop(writer);
}

#[test]
fn source_reader_drop_closes_unverified_connection() {
    let payload = vec![0x7C; 17];
    let (reader, mut writer, _) = source_reader_for_test(&payload, Duration::from_secs(1));
    writer
        .set_read_timeout(Some(Duration::from_secs(1)))
        .expect("bound peer close observation");
    drop(reader);
    let mut byte = [0_u8; 1];
    match std::io::Read::read(&mut writer, &mut byte) {
        Ok(0) => {}
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::NotConnected
            ) => {}
        Ok(read) => {
            panic!("unverified source reader left {read} peer byte(s) readable")
        }
        Err(error) => panic!("failed to observe source reader shutdown: {error}"),
    }
}

#[test]
fn source_protocol_rejects_oversize_metadata_frame_count_and_total_without_allocating() {
    rejected((validate_source_metadata_lengths(manifest::MAX_MANIFEST_ENCODED_BYTES + 1, 1)).err());
    rejected(
        (validate_source_metadata_lengths(1, MAX_PROVIDER_INGEST_SOURCE_PLAN_BYTES_V1 + 1)).err(),
    );
    rejected((validate_source_plan_counts(sorafs_car::CAR_PLAN_MAX_CHUNKS + 1, 1)).err());
    rejected((validate_source_plan_counts(1, MAX_PROVIDER_INGEST_SOURCE_PLAN_FILES_V1 + 1)).err());
    let oversized_frame = u32::try_from(MAX_PROVIDER_INGEST_SOURCE_CHUNK_FRAME_BYTES_V1 + 1)
        .expect("source frame ceiling fits u32")
        .to_be_bytes();
    protocol_err(
        (read_length_prefixed(
            &mut Cursor::new(oversized_frame),
            MAX_PROVIDER_INGEST_SOURCE_CHUNK_FRAME_BYTES_V1,
        ))
        .err(),
    );

    let mut binding = provider_binding(
        Slot::ProviderIngestAuthenticatedSource,
        "network://sorafs/provider-ingest/source-primary",
        5,
        [0xB1; 32],
    );
    binding.provider_ingest_source_limits = Some(ProviderIngestSourceLimitsWireV1 {
        operation_timeout_ms: 1_000,
        max_content_bytes: 16,
        max_source_providers: 2,
        max_concurrent_streams: 1,
    });
    let fetch = ProviderIngestSourceFetchRequestWireV1 {
        authorization: test_source_authorization(17),
        source_provider_ids: vec![[1; 32], [2; 32]],
    };
    rejected((validate_source_fetch_request(&fetch, &binding, None)).err());
    let mut too_many_sources = fetch;
    too_many_sources.authorization = test_source_authorization(16);
    too_many_sources.source_provider_ids.push([3; 32]);
    rejected((validate_source_fetch_request(&too_many_sources, &binding, None)).err());
}

#[test]
fn source_plan_metadata_roundtrips_canonically_and_rejects_trailing_bytes() {
    let payload = vec![0xAB; 512 * 1024 + 3];
    let plan = sorafs_car::CarBuildPlan::single_file(&payload).expect("build test source plan");
    let bytes = encode_source_plan(&plan).expect("encode bounded source plan");
    assert_eq!(
        decode_source_plan(&bytes).expect("decode exact source plan"),
        plan
    );
    let mut trailing = bytes;
    trailing.push(0);
    rejected((decode_source_plan(&trailing)).err());
}

#[test]
fn source_streams_transfer_to_actual_retained_plan_reservations() {
    let payload = vec![0xAB; 512 * 1024 + 3];
    let plan =
        sorafs_car::CarBuildPlan::single_file(&payload).expect("build retained-memory test plan");
    let retained = source_retained_memory_bytes(&plan).expect("derive retained plan reservation");
    assert!(
        retained < SOURCE_PLAN_DECODE_POLICY_V1.max_composed_bytes,
        "a validated plan must not retain its full initial decode ceiling"
    );
    let pool_bytes = retained
        .checked_mul(2)
        .and_then(|bytes| {
            bytes.checked_add(SOURCE_STREAM_FRAME_DECODE_POLICY_V1.max_composed_bytes)
        })
        .expect("test pool arithmetic");
    let pool = Arc::new(DecodeResourcePoolV1::new(pool_bytes));
    let first = pool
        .try_acquire(retained)
        .expect("retain first validated source plan");
    let second = pool
        .try_acquire(retained)
        .expect("retain second validated source plan");
    let chunk = DecodeResourceAdmissionV1::acquire_from(
        Arc::clone(&pool),
        None,
        SOURCE_STREAM_FRAME_DECODE_POLICY_V1,
    )
    .expect("admit transient chunk beside retained plans");
    assert_eq!(pool.used_bytes.load(Ordering::Acquire), pool_bytes);
    drop(chunk);
    drop(second);
    drop(first);
    assert_eq!(pool.used_bytes.load(Ordering::Acquire), 0);
}

#[test]
fn canonical_framing_rejects_magic_version_kind_trailing_and_oversize() {
    let request = make_handshake_request("test-chain", vec![signer_binding()], [0x42; 32])
        .expect("build handshake");
    let frame = encode_frame(
        FRAME_KIND_HANDSHAKE_REQUEST_V1,
        &request,
        MAX_HANDSHAKE_FRAME_BYTES_V1,
    )
    .expect("encode handshake frame");
    assert_eq!(
        decode_frame::<HandshakeRequestV1>(
            &frame,
            FRAME_KIND_HANDSHAKE_REQUEST_V1,
            MAX_HANDSHAKE_FRAME_BYTES_V1,
        )
        .expect("decode canonical frame"),
        request
    );

    for mutation in 0..3 {
        let mut envelope = decode_canonical::<BrokerFrameV1>(&frame, MAX_HANDSHAKE_FRAME_BYTES_V1)
            .expect("decode frame envelope");
        match mutation {
            0 => envelope.magic[0] ^= 1,
            1 => envelope.version += 1,
            2 => envelope.kind += 1,
            _ => unreachable!(),
        }
        let confused = encode_canonical(&envelope, MAX_HANDSHAKE_FRAME_BYTES_V1)
            .expect("encode confused frame");
        protocol_err(
            (decode_frame::<HandshakeRequestV1>(
                &confused,
                FRAME_KIND_HANDSHAKE_REQUEST_V1,
                MAX_HANDSHAKE_FRAME_BYTES_V1,
            ))
            .err(),
        );
    }

    let mut trailing = ScrubbedBytes::new(frame.to_vec());
    trailing.push(0);
    protocol_err(
        (decode_frame::<HandshakeRequestV1>(
            &trailing,
            FRAME_KIND_HANDSHAKE_REQUEST_V1,
            MAX_HANDSHAKE_FRAME_BYTES_V1,
        ))
        .err(),
    );

    let oversized = u32::try_from(MAX_HANDSHAKE_FRAME_BYTES_V1 + 1)
        .expect("handshake bound fits u32")
        .to_be_bytes();
    protocol_err(
        (read_length_prefixed(&mut Cursor::new(oversized), MAX_HANDSHAKE_FRAME_BYTES_V1)).err(),
    );
    protocol_err(
        (read_length_prefixed(
            &mut Cursor::new(0_u32.to_be_bytes()),
            MAX_HANDSHAKE_FRAME_BYTES_V1,
        ))
        .err(),
    );
}

#[test]
fn operation_request_prelude_enforces_role_limit_and_global_inbound_budget() {
    let slot = Slot::ModerationQuarantineKeyWrapper.wire_id();
    let operation = MOD_WRAP;

    for (role, operation, limit, label) in [
        (
            slot,
            operation,
            MAX_MODERATION_QUARANTINE_FRAME_BYTES_V1,
            "moderation operation",
        ),
        (
            Slot::GovernanceDagIpfsAuthenticator.wire_id(),
            OPERATION_GOVERNANCE_REQUEST_AUTHENTICATE_V1,
            MAX_GOVERNANCE_REQUEST_AUTH_FRAME_BYTES_V1,
            "request-auth operation",
        ),
        (
            Slot::ProofOutcomeTransactionSigner.wire_id(),
            NATIVE_SIGN,
            MAX_NATIVE_TRANSACTION_FRAME_BYTES_V1,
            "native signer operation",
        ),
    ] {
        let mut prelude = Vec::with_capacity(8);
        prelude.extend_from_slice(&role.to_be_bytes());
        prelude.extend_from_slice(&operation.to_be_bytes());
        prelude.extend_from_slice(
            &u32::try_from(limit + 1)
                .expect("operation frame limit fits u32")
                .to_be_bytes(),
        );
        protocol_case(
            read_operation_request_frame(&mut Cursor::new(prelude)).err(),
            format_args!("{label} applies its announced limit before allocation"),
        );
    }

    let mut unknown_operation = Vec::new();
    unknown_operation.extend_from_slice(&slot.to_be_bytes());
    unknown_operation.extend_from_slice(&u16::MAX.to_be_bytes());
    protocol_err((read_operation_request_frame(&mut Cursor::new(unknown_operation))).err());

    let mut budget_exhaustion = Vec::new();
    budget_exhaustion.extend_from_slice(&slot.to_be_bytes());
    budget_exhaustion.extend_from_slice(&operation.to_be_bytes());
    budget_exhaustion.extend_from_slice(&9_u32.to_be_bytes());
    budget_exhaustion.extend_from_slice(&[0xAA; 9]);
    assert!(
        matches!(
            read_operation_request_frame_with_budget(
                &mut Cursor::new(budget_exhaustion),
                Arc::new(tokio::sync::Semaphore::new(8)),
            ),
            Err(BrokerError::Unavailable)
        ),
        "declared inbound bytes must fit the single shared operation budget"
    );
}

#[test]
fn stalled_operation_body_does_not_reserve_composed_decode_pool() {
    struct StalledBodyReader {
        prefix: Cursor<Vec<u8>>,
        decode_pool: Arc<DecodeResourcePoolV1>,
        observed_body_read: Arc<AtomicBool>,
    }

    impl std::io::Read for StalledBodyReader {
        fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
            if usize::try_from(self.prefix.position()).unwrap_or(usize::MAX)
                < self.prefix.get_ref().len()
            {
                return std::io::Read::read(&mut self.prefix, output);
            }
            assert_eq!(
                self.decode_pool.used_bytes.load(Ordering::Acquire),
                0,
                "the composed pool is acquired only after the full raw frame"
            );
            self.observed_body_read.store(true, Ordering::Release);
            Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "simulated stalled operation body",
            ))
        }
    }

    let operation = INGEST_CHECKPOINT_CAS;
    let policy = operation_decode_policy(operation);
    let decode_pool = Arc::new(DecodeResourcePoolV1::new(policy.max_composed_bytes));
    let observed_body_read = Arc::new(AtomicBool::new(false));
    let mut prefix = Vec::new();
    prefix.extend_from_slice(&Slot::ProviderIngestCheckpointStore.wire_id().to_be_bytes());
    prefix.extend_from_slice(&operation.to_be_bytes());
    prefix.extend_from_slice(&16_u32.to_be_bytes());
    let mut reader = StalledBodyReader {
        prefix: Cursor::new(prefix),
        decode_pool: Arc::clone(&decode_pool),
        observed_body_read: Arc::clone(&observed_body_read),
    };
    let raw_budget = Arc::new(tokio::sync::Semaphore::new(16));
    assert!(matches!(
        read_operation_request_frame_inner(
            &mut reader,
            Some(Arc::clone(&raw_budget)),
            Some(Arc::clone(&decode_pool)),
        ),
        Err(BrokerError::Unavailable)
    ));
    assert!(observed_body_read.load(Ordering::Acquire));
    assert_eq!(decode_pool.used_bytes.load(Ordering::Acquire), 0);
    assert_eq!(
        raw_budget.available_permits(),
        16,
        "failed body reads release the declared-byte reservation"
    );
}

#[test]
fn length_prefixed_reader_preallocates_large_frame_once_and_reads_in_chunks() {
    struct CountingReader {
        inner: Cursor<Vec<u8>>,
        body_reads: usize,
    }

    impl std::io::Read for CountingReader {
        fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
            let body = self.inner.position() >= 4;
            let read = std::io::Read::read(&mut self.inner, output)?;
            if body && read != 0 {
                self.body_reads += 1;
            }
            Ok(read)
        }
    }

    let frame_len = 2 * 1024 * 1024 + 17;
    let payload = vec![0xA5; frame_len];
    let mut framed = Vec::with_capacity(frame_len + 4);
    framed.extend_from_slice(
        &u32::try_from(frame_len)
            .expect("test frame length fits u32")
            .to_be_bytes(),
    );
    framed.extend_from_slice(&payload);
    let mut reader = CountingReader {
        inner: Cursor::new(framed),
        body_reads: 0,
    };
    let frame = read_length_prefixed(&mut reader, frame_len).expect("read bounded large frame");
    assert_eq!(frame.as_slice(), payload);
    assert!(frame.bytes.capacity() >= frame_len);
    assert_eq!(reader.body_reads, frame_len.div_ceil(64 * 1024));
}

#[test]
fn signer_observation_requires_governance_peer_and_strong_ed25519_key() {
    let binding = signer_binding();
    let valid = observation(&binding);
    accept_observation(&binding, &valid);

    let mut oversized_peer = valid.clone();
    oversized_peer
        .signer_metadata
        .as_mut()
        .expect("signer metadata")
        .publisher_peer_id = vec![b'A'; GOVERNANCE_DAG_PUBLISHER_PEER_ID_MAX_BYTES_V1 + 1];
    refresh_metadata_digest(&mut oversized_peer);
    binding_err((validate_observation(&binding, &oversized_peer)).err());

    for peer_id in [b"peer id".to_vec(), vec![0x7F], vec![0x80]] {
        let mut nonvisible_peer = valid.clone();
        nonvisible_peer
            .signer_metadata
            .as_mut()
            .expect("signer metadata")
            .publisher_peer_id = peer_id;
        refresh_metadata_digest(&mut nonvisible_peer);
        binding_err((validate_observation(&binding, &nonvisible_peer)).err());
    }

    let mut identity_key = [0; 32];
    identity_key[0] = 1;
    for public_key in [[0; 32], identity_key, [0xFF; 32]] {
        let mut invalid_key = valid.clone();
        invalid_key
            .signer_metadata
            .as_mut()
            .expect("signer metadata")
            .public_key = public_key;
        refresh_metadata_digest(&mut invalid_key);
        binding_err((validate_observation(&binding, &invalid_key)).err());
    }
}

#[test]
fn governance_request_auth_binds_scope_key_signature_and_body_bound() {
    let catalog = request_auth_catalog();
    assert_state_error(&catalog, Backends::new(), ServerError::BackendSetMismatch);
    assert_state_error(
        &catalog,
        Backends::new().with_governance_dag_ipfs_authenticator(Arc::new(
            RequestAuthenticator::with_public_key(TEST_SIGNER_KEY),
        )),
        ServerError::BindingMismatch,
    );
    assert_state_error(
        &catalog,
        request_auth_backends()
            .with_governance_dag_head_authenticator(Arc::new(RequestAuthenticator::exact())),
        ServerError::BackendSetMismatch,
    );

    let state = request_auth_state();
    let binding = &state.catalog[0];
    assert_eq!(
        binding.governance_request_auth_public_key,
        Some(request_auth_public_key())
    );
    assert_eq!(binding.governance_request_auth_max_body_bytes, Some(1024));
    let mut missing_key = binding.clone();
    missing_key.governance_request_auth_public_key = None;
    binding_err((validate_wire_binding(&missing_key)).err());
    let mut zero_bound = binding.clone();
    zero_bound.governance_request_auth_max_body_bytes = Some(0);
    binding_err((validate_wire_binding(&zero_bound)).err());

    let request = request_auth_request(node::GovernanceDagAuthenticationScope::Ipfs);
    let wire = governance_request_auth_to_wire(&request);
    assert_eq!(
        governance_request_auth_from_wire(&wire, 1024),
        Ok(request.clone())
    );

    let authenticator = RequestAuthenticator::exact();
    let envelope = node::GovernanceDagRequestAuthenticator::authenticate(&authenticator, &request)
        .expect("sign canonical broker request");
    let result = governance_request_auth_result_to_wire(&envelope);
    assert_eq!(
        validate_governance_request_auth_envelope(&request, result, request_auth_public_key(),),
        Ok(envelope)
    );

    let mut bad_signature = result;
    bad_signature.signature[0] ^= 1;
    rejected(
        (validate_governance_request_auth_envelope(
            &request,
            bad_signature,
            request_auth_public_key(),
        ))
        .err(),
    );
    let mut substituted_key = result;
    substituted_key.public_key[0] ^= 1;
    binding_err(
        (validate_governance_request_auth_envelope(
            &request,
            substituted_key,
            request_auth_public_key(),
        ))
        .err(),
    );

    let mut oversized_body = wire.clone();
    oversized_body.body_length = 1025;
    rejected((governance_request_auth_from_wire(&oversized_body, 1024)).err());
    let mut percent_alias = wire.clone();
    percent_alias.canonical_url = "https://kubo.example/api/%41".to_owned();
    rejected((governance_request_auth_from_wire(&percent_alias, 1024)).err());
    let mut noncanonical_url = wire;
    noncanonical_url.canonical_url = "https://kubo.example/api/v0/dag/put?z=1&a=2".to_owned();
    rejected((governance_request_auth_from_wire(&noncanonical_url, 1024)).err());

    let wrong_scope = request_auth_request(node::GovernanceDagAuthenticationScope::SignedHead);
    let operation = OperationFixture::for_state(&state, TEST_SESSION_ID)
        .canonical(
            1,
            OPERATION_GOVERNANCE_REQUEST_AUTHENTICATE_V1,
            &governance_request_auth_to_wire(&wrong_scope),
            MAX_GOVERNANCE_REQUEST_AUTH_FRAME_BYTES_V1,
            "encode wrong-scope request-auth operation",
        )
        .expect("seal wrong-scope request-auth operation");
    binding_err((validate_operation_request(&operation)).err());
}

#[test]
fn governance_request_auth_round_trips_over_the_stock_broker() {
    let broker = start_request_auth_test_server();
    let dependencies = resolve(&request_auth_catalog(), &broker.policy)
        .expect("resolve request-auth broker dependency");
    let authenticator = dependencies
        .sorafs_governance_dag_ipfs_authenticator
        .as_ref()
        .expect("resolved IPFS request authenticator");
    assert_eq!(authenticator.public_key(), request_auth_public_key());
    let request = request_auth_request(node::GovernanceDagAuthenticationScope::Ipfs);
    let envelope = authenticator
        .authenticate(&request)
        .expect("broker signs the exact canonical request");
    assert_eq!(envelope.scope(), request.scope());
    assert_eq!(envelope.request_digest(), request.request_digest());
    assert_eq!(envelope.public_key(), request_auth_public_key());

    drop(dependencies);
    broker.stop("request-auth");
}

#[test]
fn native_signer_catalog_backend_set_and_identity_are_exact() {
    use torii::SorafsNativeTransactionSignerRoleV1 as Role;

    let catalog = native_catalog();
    let wire = catalog
        .iter()
        .map(Binding::try_from_binding)
        .collect::<Result<Vec<_>, _>>()
        .expect("project native signer catalog");
    assert_eq!(wire.len(), 4);
    for (projected, configured) in wire.iter().zip(catalog.iter()) {
        accept_binding(projected);
        assert_eq!(
            native_transaction_signer_binding_from_wire(projected)
                .expect("reconstruct native signer binding"),
            configured
                .native_signer_binding()
                .expect("configured native signer binding")
                .clone()
        );
    }

    let mut role_confused_wire = wire[0].clone();
    role_confused_wire
        .native_signer_binding
        .as_mut()
        .expect("native signer metadata")
        .role = native_transaction_signer_role_to_wire(Role::Repair);
    binding_err((validate_wire_binding(&role_confused_wire)).err());
    let mut missing_native_identity = wire[0].clone();
    missing_native_identity.native_signer_binding = None;
    binding_err((validate_wire_binding(&missing_native_identity)).err());

    assert_state_error(&catalog, Backends::new(), ServerError::BackendSetMismatch);
    assert_state_error(
        &proof_signer_catalog(),
        native_backends(),
        ServerError::BackendSetMismatch,
    );
    assert_state_error(
        &proof_signer_catalog(),
        Backends::new().with_proof_outcome_transaction_signer(Arc::new(
            NativeSigner::exact(Role::ProofOutcome).with_seed(0xE1),
        )),
        ServerError::BindingMismatch,
    );
    assert_state_error(
        &proof_signer_catalog(),
        Backends::new().with_proof_outcome_transaction_signer(Arc::new(
            NativeSigner::exact(Role::ProofOutcome).with_role(Role::Repair),
        )),
        ServerError::BindingMismatch,
    );
    prepared_state(&catalog, native_backends());
}

#[test]
fn canonical_broker_codec_accounts_for_variable_payload_frame_header() {
    let value = SoracloudProvenanceSignRequestWireV1 {
        purpose: model::soracloud::SoracloudRuntimeProvenancePurposeV1::InrouHostAdvert.wire_id(),
        preimage: vec![0xA5; 257],
    };
    let bare_payload_len = value
        .encoded_len_exact()
        .expect("variable request has an exact bare payload length");
    let framed_len = norito::core::encoded_frame_len(&value).expect("compute exact framed length");
    assert!(
        framed_len > bare_payload_len,
        "the outer Norito frame must be included in broker limits"
    );

    let pool = Arc::new(DecodeResourcePoolV1::new(
        CONTROL_DECODE_POLICY_V1.max_composed_bytes,
    ));
    let admission = DecodeResourceAdmissionV1::acquire_from(pool, None, CONTROL_DECODE_POLICY_V1)
        .expect("acquire isolated broker admission");
    let framed = {
        let _scope = admission.enter();
        encode_canonical(&value, framed_len).expect("encode at the exact canonical frame limit")
    };
    assert_eq!(framed.len(), framed_len);
    assert_eq!(
        admission
            .usage
            .lock()
            .expect("read isolated broker admission")
            .consumed_bytes,
        framed_len,
        "encoder admission must charge the full canonical frame"
    );
    rejected_case(
        encode_canonical(&value, framed_len - 1).err(),
        format_args!("a limit that excludes one frame byte must fail closed"),
    );
    assert_eq!(
        decode_canonical::<SoracloudProvenanceSignRequestWireV1>(&framed, framed_len)
            .expect("decode the exact canonical variable request"),
        value
    );
}

#[test]
fn soracloud_broker_admission_rejects_explicit_purpose_mismatch() {
    let native = proof_signer_catalog();
    let mut binding =
        Binding::try_from_binding(native.iter().next().expect("proof signer binding"))
            .expect("project signer binding");
    binding.slot = Slot::SoracloudRuntimeMutationSigner.wire_id();
    binding.handle = "hsm://soracloud/runtime-broker-primary".to_owned();
    binding
        .native_signer_binding
        .as_mut()
        .expect("signer identity")
        .role = SORACLOUD_RUNTIME_SIGNER_ROLE_WIRE_V1;
    accept_binding(&binding);
    let operations = OperationFixture::new(TEST_SESSION_ID, binding, [0xC1; 32]);

    let preimage = model::soracloud::encode_soracloud_runtime_provenance_preimage_v1(
        model::soracloud::SoracloudRuntimeProvenancePurposeV1::InrouHostAdvert,
        b"canonical semantic payload",
    )
    .expect("encode purpose-bound preimage");
    let valid = operations
        .canonical(
            1,
            OPERATION_SORACLOUD_PROVENANCE_SIGN_V1,
            &SoracloudProvenanceSignRequestWireV1 {
                purpose: model::soracloud::SoracloudRuntimeProvenancePurposeV1::InrouHostAdvert
                    .wire_id(),
                preimage: preimage.clone(),
            },
            MAX_NATIVE_TRANSACTION_FRAME_BYTES_V1,
            "encode valid Soracloud request",
        )
        .expect("seal valid request");
    accept_request(&valid);

    let mismatched = operations
        .canonical(
            2,
            OPERATION_SORACLOUD_PROVENANCE_SIGN_V1,
            &SoracloudProvenanceSignRequestWireV1 {
                purpose: model::soracloud::SoracloudRuntimeProvenancePurposeV1::ModelHostHeartbeat
                    .wire_id(),
                preimage,
            },
            MAX_NATIVE_TRANSACTION_FRAME_BYTES_V1,
            "encode mismatched Soracloud request",
        )
        .expect("seal mismatched request");
    rejected((validate_operation_request(&mismatched)).err());
}

#[test]
fn native_signer_payload_hard_cut_precedes_provider_use() {
    use torii::SorafsNativeTransactionSignerRoleV1 as Role;

    let signer = Arc::new(NativeSigner::exact(Role::ProofOutcome));
    let state = proof_signer_state(signer.clone());
    let exact = native_transaction_signer_binding_from_wire(&state.catalog[0])
        .expect("native signer binding");
    let payload = native_payload(exact.authority().clone());
    let canonical = encode_native_transaction_payload(&payload).expect("canonical payload");
    assert_eq!(
        decode_native_transaction_payload(&canonical),
        Ok(payload.clone())
    );

    rejected((decode_native_transaction_payload(&[])).err());
    rejected((decode_native_transaction_payload(&[0xFF])).err());
    assert!(
        canonical[0] < 0x80,
        "the fixture starts with a canonical compact field length"
    );
    let mut noncanonical = Vec::with_capacity(canonical.len() + 1);
    noncanonical.push(canonical[0] | 0x80);
    noncanonical.push(0);
    noncanonical.extend_from_slice(&canonical[1..]);
    rejected((decode_native_transaction_payload(&noncanonical)).err());
    let mut trailing = canonical.clone();
    trailing.push(0);
    rejected((decode_native_transaction_payload(&trailing)).err());
    rejected(
        (decode_native_transaction_payload(&vec![0; MAX_NATIVE_TRANSACTION_PAYLOAD_BYTES_V1 + 1]))
            .err(),
    );
    let other = ed25519_keypair(0xD1);
    let wrong_authority = native_payload(AccountId::new(other.public_key().clone()));
    let wrong_request = native_sign_request(&state, 1, &wrong_authority);
    rejected((validate_operation_request(&wrong_request)).err());
    assert_eq!(signer.sign_calls.load(Ordering::Relaxed), 0);

    let cross_chain = native_payload_for_chain("other-chain", exact.authority().clone());
    let cross_chain_request = native_sign_request(&state, 2, &cross_chain);
    accept_request(&cross_chain_request);
    binding_err((dispatch_server_operation(&state, &cross_chain_request)).err());
    assert_eq!(
        signer.sign_calls.load(Ordering::Relaxed),
        0,
        "the HSM boundary must not see a foreign-chain transaction"
    );

    let request = native_sign_request(&state, 3, &payload);
    accept_request(&request);
    let signed = dispatch_server_operation(&state, &request)
        .and_then(|bytes| {
            decode_canonical::<SignedTransaction>(&bytes, MAX_NATIVE_SIGNED_TRANSACTION_BYTES_V1)
        })
        .expect("sign exact canonical payload");
    assert_eq!(signed.payload(), &payload);
    signed
        .verify_signature()
        .expect("verify exact signed payload");
    assert_eq!(signer.sign_calls.load(Ordering::Relaxed), 1);
}

#[test]
fn native_signer_rejects_tampered_and_drifting_provider_outputs() {
    use torii::SorafsNativeTransactionSignerRoleV1 as Role;

    for (mode, expected) in [
        (NativeSignerMode::InvalidSignature, BrokerError::Ambiguous),
        (
            NativeSignerMode::DriftAfterSign,
            BrokerError::StaleOrRevoked,
        ),
    ] {
        let signer = Arc::new(NativeSigner::exact(Role::ProofOutcome).with_mode(mode));
        let state = proof_signer_state(signer.clone());
        let exact = native_transaction_signer_binding_from_wire(&state.catalog[0])
            .expect("native signer binding");
        let payload = native_payload(exact.authority().clone());
        let request = native_sign_request(&state, 1, &payload);
        accept_request(&request);
        assert_eq!(dispatch_server_operation(&state, &request), Err(expected));
        assert_eq!(signer.sign_calls.load(Ordering::Relaxed), 1);
    }
}

#[test]
fn appeal_finance_signer_rejects_cross_chain_before_provider_use() {
    let signer = Arc::new(AppealSigner::exact());
    let state = appeal_signer_state(signer.clone());
    let operations = OperationFixture::for_state(&state, TEST_SESSION_ID);
    let exact = state.catalog[0]
        .appeal_finance_signer_binding
        .as_ref()
        .expect("exact appeal-finance signer binding");
    let cross_chain = native_payload_for_chain("other-chain", exact.authority.clone());
    let cross_chain_request = operations
        .request(
            1,
            OPERATION_APPEAL_FINANCE_TRANSACTION_SIGN_V1,
            encode_transaction_payload_bounded(
                &cross_chain,
                MAX_APPEAL_FINANCE_TRANSACTION_BYTES_V1,
            )
            .expect("encode cross-chain appeal-finance payload"),
        )
        .expect("seal cross-chain appeal-finance signer request");
    accept_request(&cross_chain_request);
    binding_err((dispatch_server_operation(&state, &cross_chain_request)).err());
    assert_eq!(
        signer.sign_calls.load(Ordering::Relaxed),
        0,
        "the appeal-finance HSM boundary must not see a foreign-chain transaction"
    );

    let exact_payload = native_payload(exact.authority.clone());
    let exact_request = operations
        .request(
            2,
            OPERATION_APPEAL_FINANCE_TRANSACTION_SIGN_V1,
            encode_transaction_payload_bounded(
                &exact_payload,
                MAX_APPEAL_FINANCE_TRANSACTION_BYTES_V1,
            )
            .expect("encode exact appeal-finance payload"),
        )
        .expect("seal exact appeal-finance signer request");
    accept_request(&exact_request);
    let signed = dispatch_server_operation(&state, &exact_request)
        .and_then(|bytes| {
            decode_canonical::<SignedTransaction>(
                &bytes,
                MAX_APPEAL_FINANCE_TRANSACTION_FRAME_BYTES_V1,
            )
        })
        .expect("sign exact appeal-finance payload");
    assert_eq!(signed.payload(), &exact_payload);
    signed
        .verify_signature()
        .expect("verify appeal-finance transaction signature");
    assert_eq!(signer.sign_calls.load(Ordering::Relaxed), 1);
}

#[test]
fn native_signer_proxy_poisons_the_session_after_tamper_or_drift() {
    use torii::{
        SoraFsProofOutcomeSigningError as SigningError,
        SorafsNativeTransactionSignerProbeErrorV1 as ProbeError,
        SorafsNativeTransactionSignerRoleV1 as Role,
    };

    for mode in [
        NativeSignerMode::InvalidSignature,
        NativeSignerMode::DriftAfterSign,
    ] {
        let catalog = proof_signer_catalog();
        let backend = Arc::new(NativeSigner::exact(Role::ProofOutcome).with_mode(mode));
        let broker = start_native_signer_server(
            catalog.clone(),
            Backends::new().with_proof_outcome_transaction_signer(backend),
        );
        let dependencies =
            resolve(&catalog, &broker.policy).expect("resolve proof-outcome signer proxy");
        let binding = catalog
            .iter()
            .next()
            .and_then(IrohaRuntimeProviderBindingV1::native_signer_binding)
            .expect("proof-outcome signer binding");
        let signer = dependencies
            .sorafs_proof_outcome_signer
            .as_ref()
            .expect("resolved proof-outcome signer");
        let payload = native_payload(binding.authority().clone());
        assert_eq!(
            signer.sign(payload),
            Err(SigningError::QualificationChanged),
            "a substituted or drifting response poisons the qualified proxy"
        );
        assert_eq!(
            signer.public_key(),
            Err(ProbeError::Unavailable),
            "a poisoned signer session cannot be reused"
        );

        drop(dependencies);
        broker.stop("adversarial native signer");
    }
}

#[test]
fn all_native_signer_roles_round_trip_over_the_stock_broker() {
    let catalog = native_catalog();
    let broker = start_native_signer_test_server();
    let dependencies =
        resolve(&catalog, &broker.policy).expect("resolve all native signer broker roles");

    macro_rules! assert_role_round_trip {
        ($field:ident, $slot:ident, $qualifier:ident) => {{
            let binding = catalog
                .iter()
                .find(|binding| binding.slot() == Slot::$slot)
                .and_then(IrohaRuntimeProviderBindingV1::native_signer_binding)
                .expect("native signer catalog binding")
                .clone();
            let proxy = dependencies
                .$field
                .as_ref()
                .expect("resolved native signer proxy")
                .clone();
            let signer = torii::$qualifier(binding.clone(), proxy)
                .expect("outer registry re-qualifies native signer proxy");
            let payload = native_payload(binding.authority().clone());
            let signed = signer
                .sign(payload.clone())
                .expect("native signer broker signs exact payload");
            assert_eq!(signed.payload(), &payload);
            assert_eq!(signed.authority(), binding.authority());
            signed
                .verify_signature()
                .expect("native signer output signature verifies");
        }};
    }

    assert_role_round_trip!(
        sorafs_proof_outcome_signer,
        ProofOutcomeTransactionSigner,
        qualify_sorafs_proof_outcome_transaction_signer_v1
    );
    assert_role_round_trip!(
        sorafs_repair_transaction_signer,
        RepairTransactionSigner,
        qualify_sorafs_repair_transaction_signer_v1
    );
    assert_role_round_trip!(
        sorafs_reserve_transaction_signer,
        ReserveTransactionSigner,
        qualify_sorafs_reserve_transaction_signer_v1
    );
    assert_role_round_trip!(
        sorafs_orderbook_transaction_signer,
        OrderbookTransactionSigner,
        qualify_sorafs_orderbook_transaction_signer_v1
    );

    drop(dependencies);
    broker.stop("native signer");
}

#[test]
fn moderation_transaction_signer_binding_backend_and_identity_are_exact() {
    let catalog = moderation_signer_catalog();
    let binding = project_single_binding(&catalog);
    accept_binding(&binding);
    assert!(
        binding.native_signer_binding.is_none(),
        "slot 18 uses only its exact outer provider binding"
    );

    let mut role_confused = binding.clone();
    role_confused.native_signer_binding = proof_signer_catalog()
        .iter()
        .next()
        .and_then(IrohaRuntimeProviderBindingV1::native_signer_binding)
        .map(NativeTransactionSignerBindingWireV1::from_binding);
    binding_case(
        validate_wire_binding(&role_confused).err(),
        format_args!("slot 18 must reject the authority-pinned native-role discriminator"),
    );

    assert_state_error(&catalog, Backends::new(), ServerError::BackendSetMismatch);
    server_case(
        validate_exact_backend_set(
            &[],
            &Backends::new()
                .with_moderation_transaction_signer(Arc::new(ModerationSigner::exact())),
        )
        .err(),
        ServerError::BackendSetMismatch,
    );
    for signer in [
        ModerationSigner::exact().with_handle("hsm://moderation/transaction-signer-substituted"),
        ModerationSigner::exact().with_revision(8),
        ModerationSigner::exact().with_mode(ModerationSignerMode::DriftOnSecondQualification),
    ] {
        assert_state_error(
            &catalog,
            Backends::new().with_moderation_transaction_signer(Arc::new(signer)),
            ServerError::BindingMismatch,
        );
    }
    prepared_state(
        &catalog,
        Backends::new().with_moderation_transaction_signer(Arc::new(ModerationSigner::exact())),
    );
}

#[test]
fn moderation_transaction_signer_payload_and_result_are_exact() {
    let fixture = ModerationSignerFixture::new(ModerationSignerMode::Exact);
    let operations = OperationFixture::for_state(&fixture.state, TEST_SESSION_ID);
    let payload = &fixture.payload;
    let canonical = encode_native_transaction_payload(payload).expect("encode moderation payload");

    for malformed in [
        Vec::new(),
        vec![0xFF],
        {
            let mut trailing = canonical.clone();
            trailing.push(0);
            trailing
        },
        vec![0; MAX_NATIVE_TRANSACTION_PAYLOAD_BYTES_V1 + 1],
    ] {
        let request = operations
            .request(1, NATIVE_SIGN, malformed)
            .expect("seal malformed moderation signer request");
        assert!(
            validate_operation_request(&request).is_err(),
            "malformed payload must fail before provider use"
        );
    }
    assert_eq!(fixture.signer.sign_calls.load(Ordering::Relaxed), 0);

    let cross_chain = native_payload_for_chain("other-chain", payload.authority().clone());
    let cross_chain_request = fixture.operation(2, &cross_chain);
    accept_request(&cross_chain_request);
    binding_err((dispatch_server_operation(&fixture.state, &cross_chain_request)).err());
    assert_eq!(
        fixture.signer.sign_calls.load(Ordering::Relaxed),
        0,
        "the moderation HSM boundary must not see a foreign-chain transaction"
    );

    let request = fixture.operation(3, payload);
    accept_request(&request);
    let result =
        dispatch_server_operation(&fixture.state, &request).expect("sign exact moderation payload");
    accept_result(&request, STATUS_OK_V1, &result);
    let signed =
        decode_canonical::<SignedTransaction>(&result, MAX_NATIVE_SIGNED_TRANSACTION_BYTES_V1)
            .expect("decode exact signed moderation transaction");
    assert_eq!(signed.payload(), payload);
    signed
        .verify_signature()
        .expect("verify moderation transaction signature");
    assert_eq!(fixture.signer.sign_calls.load(Ordering::Relaxed), 1);

    for mode in [
        ModerationSignerMode::InvalidSignature,
        ModerationSignerMode::SubstitutedPayload,
    ] {
        let fake = ModerationSigner::exact().with_mode(mode);
        let substituted =
            moderation_runtime::ModerationSignedTransactionSignerV1::sign(&fake, payload.clone())
                .expect("construct adversarial moderation signer result");
        let substituted = encode_canonical(&substituted, MAX_NATIVE_SIGNED_TRANSACTION_BYTES_V1)
            .expect("encode adversarial moderation signer result");
        protocol_err((validate_operation_result(&request, STATUS_OK_V1, &substituted)).err());
    }
}

#[test]
fn moderation_transaction_signer_rejects_substitution_and_post_sign_drift() {
    for mode in [
        ModerationSignerMode::InvalidSignature,
        ModerationSignerMode::SubstitutedPayload,
        ModerationSignerMode::DriftAfterSign,
    ] {
        let fixture = ModerationSignerFixture::new(mode);
        let request = fixture.operation(1, &fixture.payload);
        accept_request(&request);
        stale_err((dispatch_server_operation(&fixture.state, &request)).err());
        assert_eq!(fixture.signer.sign_calls.load(Ordering::Relaxed), 1);
    }
}

#[test]
fn moderation_transaction_signer_round_trips_and_poisons_on_substitution() {
    let catalog = moderation_signer_catalog();
    let broker = start_native_signer_server(
        catalog.clone(),
        Backends::new().with_moderation_transaction_signer(Arc::new(ModerationSigner::exact())),
    );
    let dependencies =
        resolve(&catalog, &broker.policy).expect("resolve moderation transaction signer");
    let signer = dependencies
        .sorafs_moderation_transaction_signer
        .as_ref()
        .expect("resolved moderation transaction signer");
    let qualification = moderation::ModerationRuntimeProviderV1::qualification(signer.as_ref())
        .expect("qualify moderation transaction signer proxy");
    assert_eq!(qualification.revision(), 7);
    assert_eq!(qualification.policy_digest(), TEST_POLICY_DIGEST);
    let payload = moderation_signer_payload();
    let signed = moderation_runtime::ModerationSignedTransactionSignerV1::sign(
        signer.as_ref(),
        payload.clone(),
    )
    .expect("moderation transaction signer proxy signs exact payload");
    assert_eq!(signed.payload(), &payload);
    signed
        .verify_signature()
        .expect("verify brokered moderation signature");

    drop(dependencies);
    broker.stop("moderation transaction signer");

    for mode in [
        ModerationSignerMode::InvalidSignature,
        ModerationSignerMode::DriftAfterSign,
    ] {
        let broker = start_native_signer_server(
            catalog.clone(),
            Backends::new().with_moderation_transaction_signer(Arc::new(
                ModerationSigner::exact().with_mode(mode),
            )),
        );
        let dependencies = resolve(&catalog, &broker.policy)
            .expect("resolve adversarial moderation transaction signer");
        let signer = dependencies
            .sorafs_moderation_transaction_signer
            .as_ref()
            .expect("resolved adversarial moderation transaction signer");
        assert_eq!(
            moderation_runtime::ModerationSignedTransactionSignerV1::sign(
                signer.as_ref(),
                moderation_signer_payload(),
            ),
            Err(moderation_runtime::ModerationSigningFailureV1::Refused,)
        );
        assert_eq!(
            moderation::ModerationRuntimeProviderV1::qualification(signer.as_ref()),
            Err(moderation::ModerationRuntimeProviderReadinessErrorV1::Unavailable,),
            "a substituted or drifting signer poisons its broker session"
        );

        drop(dependencies);
        broker.stop("adversarial moderation signer");
    }
}

#[test]
fn moderation_delivery_bindings_backends_and_startup_identity_are_exact() {
    use moderation::ModerationTerminalHandoffKindV1 as Kind;

    for slot in [
        Slot::ModerationSettlementHandoff,
        Slot::ModerationPublicationHandoff,
        Slot::ModerationPanelNotification,
    ] {
        let catalog = delivery_catalog(slot);
        let binding = project_single_binding(&catalog);
        accept_binding(&binding);
        assert!(
            binding.native_signer_binding.is_none(),
            "moderation delivery boundaries reject native signer aliases"
        );
        assert_state_error(&catalog, Backends::new(), ServerError::BackendSetMismatch);

        match slot {
            Slot::ModerationSettlementHandoff => {
                prepared_state(
                    &catalog,
                    Backends::new().with_moderation_settlement_handoff(Arc::new(
                        DeliveryBoundary::handoff(Kind::Settlement),
                    )),
                );
            }
            Slot::ModerationPublicationHandoff => {
                prepared_state(
                    &catalog,
                    Backends::new().with_moderation_publication_handoff(Arc::new(
                        DeliveryBoundary::handoff(Kind::Publication),
                    )),
                );
            }
            Slot::ModerationPanelNotification => {
                prepared_state(
                    &catalog,
                    Backends::new()
                        .with_moderation_panel_notification(Arc::new(DeliveryBoundary::panel())),
                );
            }
            _ => unreachable!(),
        }
    }

    let settlement_catalog = delivery_catalog(Slot::ModerationSettlementHandoff);
    assert_state_error(
        &settlement_catalog,
        Backends::new().with_moderation_publication_handoff(Arc::new(DeliveryBoundary::handoff(
            Kind::Publication,
        ))),
        ServerError::BackendSetMismatch,
    );
    for boundary in [
        DeliveryBoundary::handoff(Kind::Settlement)
            .with_handle("queue://moderation/settlement-handoff-substituted"),
        DeliveryBoundary::handoff(Kind::Settlement)
            .with_mode(DeliveryMode::DriftOnSecondQualification),
    ] {
        assert_state_error(
            &settlement_catalog,
            Backends::new().with_moderation_settlement_handoff(Arc::new(boundary)),
            ServerError::BindingMismatch,
        );
    }

    let panel_catalog = delivery_catalog(Slot::ModerationPanelNotification);
    for boundary in [
        DeliveryBoundary::panel().with_handle("queue://moderation/panel-notification-substituted"),
        DeliveryBoundary::panel().with_mode(DeliveryMode::DriftOnSecondQualification),
    ] {
        assert_state_error(
            &panel_catalog,
            Backends::new().with_moderation_panel_notification(Arc::new(boundary)),
            ServerError::BindingMismatch,
        );
    }

    let mut role_confused = project_single_binding(&settlement_catalog);
    role_confused.native_signer_binding = proof_signer_catalog()
        .iter()
        .next()
        .and_then(IrohaRuntimeProviderBindingV1::native_signer_binding)
        .map(NativeTransactionSignerBindingWireV1::from_binding);
    binding_err((validate_wire_binding(&role_confused)).err());
}
