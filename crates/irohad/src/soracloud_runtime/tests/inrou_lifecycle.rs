// Failure, replacement and maintenance behavior of a host that already serves a guest.

/// Answers every health probe with the status that the test selects.
#[cfg(unix)]
struct HealthEndpoint {
    base_url: String,
    healthy: Arc<AtomicBool>,
    requests: Arc<AtomicUsize>,
    /// Runs once, between the next request and its answer.
    before_answer: Arc<parking_lot::Mutex<Option<Box<dyn FnOnce() + Send>>>>,
    stop: Arc<AtomicBool>,
    server: Option<thread::JoinHandle<()>>,
}

#[cfg(unix)]
impl HealthEndpoint {
    fn start() -> Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let base_url = format!("http://{}/", listener.local_addr()?);
        let healthy = Arc::new(AtomicBool::new(true));
        let requests = Arc::new(AtomicUsize::new(0));
        let before_answer = Arc::new(parking_lot::Mutex::new(None::<Box<dyn FnOnce() + Send>>));
        let stop = Arc::new(AtomicBool::new(false));
        let (answer, ended) = (Arc::clone(&healthy), Arc::clone(&stop));
        let before = Arc::clone(&before_answer);
        let received = Arc::clone(&requests);
        let server = thread::spawn(move || {
            use std::io::BufRead as _;
            for stream in listener.incoming() {
                if ended.load(AtomicOrdering::Acquire) {
                    return;
                }
                let Ok(mut stream) = stream else { continue };
                let mut lines = io::BufReader::new(&stream).lines();
                while lines
                    .next()
                    .is_some_and(|line| line.is_ok_and(|line| !line.is_empty()))
                {}
                received.fetch_add(1, AtomicOrdering::AcqRel);
                if let Some(run) = before.lock().take() {
                    run();
                }
                let status = if answer.load(AtomicOrdering::Acquire) {
                    "204 No Content"
                } else {
                    "500 Internal Server Error"
                };
                let _ = write!(stream, "HTTP/1.1 {status}\r\nConnection: close\r\n\r\n");
            }
        });
        Ok(Self {
            base_url,
            healthy,
            requests,
            before_answer,
            stop,
            server: Some(server),
        })
    }
}

#[cfg(unix)]
impl Drop for HealthEndpoint {
    fn drop(&mut self) {
        self.stop.store(true, AtomicOrdering::Release);
        let address = self
            .base_url
            .trim_start_matches("http://")
            .trim_end_matches('/');
        let _ = TcpStream::connect(address);
        if let Some(server) = self.server.take() {
            let _ = server.join();
        }
    }
}

/// A host whose ledger state lets it serve one replica, with the replica's reporter open.
#[cfg(unix)]
fn serving_host_fixture(
    temp: &tempfile::TempDir,
    sink: Arc<RecordingRuntimeMutationSink>,
) -> Result<(SoracloudRuntimeManager, SoraDeploymentBundleV1)> {
    let (mut manager, bundle) = inrou_handoff_fixture(temp, sink)?;
    let mut deployment = sample_deployment_state(&bundle);
    let mut checkpoint = sample_lease_egress_checkpoint(
        (1, 1),
        bundle.service.service_version.clone(),
        1,
        Hash::new(b"placement-1"),
        ALICE_ID.clone(),
        0,
        false,
    );
    checkpoint.assignment.placement.selected_guest_isa =
        current_host_inrou_guest_isa().expect("fixture guest ISA");
    deployment
        .service_lease
        .as_mut()
        .expect("hosted service lease")
        .egress_reporter_checkpoints
        .push(checkpoint);
    insert_service_deployment_fixture(
        &mut Arc::get_mut(&mut manager.state)
            .expect("unique state")
            .world,
        &bundle,
        deployment,
    );
    push_committed_test_block_hash(&mut manager.state, 2)?;
    // The local counter exists before the ledger opens the reporter.
    InrouDurableEgressCheckpoint::load_or_create(
        &manager.config.state_dir,
        bundle.service.service_name.as_ref(),
        (1, 1),
        &bundle.service.service_version,
        (1, &Hash::new(b"placement-1")),
        &ALICE_ID,
        None,
    )?;
    fs::create_dir_all(manager.artifacts_root())?;
    let view = manager.state.view();
    let prepared = manager.runtime_reconcile_plan(&view, true)?;
    manager.hydrate_missing_artifacts(&view, &prepared.snapshot)?;
    drop(view);
    Ok((manager, bundle))
}

/// One pass over the workers. Returns the state that it recorded for the replica.
#[cfg(unix)]
fn reconcile_replica(
    manager: &SoracloudRuntimeManager,
    bundle: &SoraDeploymentBundleV1,
) -> Result<SoracloudHostedHttpRuntimeStateV1> {
    let view = manager.state.view();
    let plan = manager.runtime_reconcile_plan(&view, true)?;
    manager.launch_orders.lock().clear();
    manager.reconcile_hosted_http_workers(&view, &plan.snapshot)?;
    assert!(
        manager.failures.lock().services.is_empty(),
        "{:?}",
        manager.failures.lock().services
    );
    let service = &plan.snapshot.services[bundle.service.service_name.as_ref()]
        [&bundle.service.service_version];
    Ok(
        read_hosted_http_runtime_state(Path::new(&service.materialization_dir))?
            .expect("recorded replica state"),
    )
}

/// A process that takes the place of the guest of `order`.
#[cfg(unix)]
fn worker_fixture(
    manager: &SoracloudRuntimeManager,
    order: &InrouLaunchOrder,
    endpoint: &HealthEndpoint,
    lifecycle: InrouWorkerLifecycle,
) -> Result<HostedHttpWorker> {
    let child = Command::new("/bin/sleep").arg("60").spawn()?;
    Ok(HostedHttpWorker {
        lifecycle,
        cache_key: order.cache_key.clone(),
        child,
        log_drains: Vec::new(),
        listen_base_url: endpoint.base_url.clone(),
        egress_accounting: order.egress_accounting.clone(),
        stderr_log_path: manager.config.state_dir.join("worker.stderr.log"),
        stop_grace: InrouStopGrace {
            workload: Duration::ZERO,
            operator: Duration::ZERO,
            daemon_shutdown: ShutdownSignal::new(),
        },
        failed_probes: 0,
        port_forward: None,
        qmp_control: None,
        #[cfg(target_os = "linux")]
        loopback_firewall: None,
        #[cfg(target_os = "linux")]
        confinement: Some(InrouWorkerConfinement::DirectChild),
    })
}

/// Registers a process as the serving worker of `order`. Returns its process ID.
#[cfg(unix)]
fn insert_worker(
    manager: &SoracloudRuntimeManager,
    order: &InrouLaunchOrder,
    endpoint: &HealthEndpoint,
    port_forward: Option<PortableVmLoopbackBridge>,
) -> Result<u32> {
    let mut worker = worker_fixture(manager, order, endpoint, InrouWorkerLifecycle::Serving)?;
    worker.port_forward = port_forward;
    let child_pid = worker.pid();
    manager.hosted_http_workers.lock().insert(
        order.reporter.clone(),
        Arc::new(parking_lot::Mutex::new(worker)),
    );
    Ok(child_pid)
}

/// The state of a guest that has `grace` left to answer its first probe.
#[cfg(unix)]
fn booting(
    grace: Duration,
    commit_disks: impl Fn() -> eyre::Result<()> + Send + 'static,
) -> InrouWorkerLifecycle {
    InrouWorkerLifecycle::Starting(InrouGuestBoot {
        deadline: std::time::Instant::now() + grace,
        commit_disks: Box::new(commit_disks),
    })
}

/// Registers a process as the worker that `order` has just launched. Returns its process ID.
#[cfg(unix)]
fn launch_fixture(
    manager: &SoracloudRuntimeManager,
    order: &InrouLaunchOrder,
    endpoint: &HealthEndpoint,
    lifecycle: InrouWorkerLifecycle,
) -> Result<u32> {
    let worker = worker_fixture(manager, order, endpoint, lifecycle)?;
    let child_pid = worker.pid();
    manager.register_launch(
        order.reporter.clone(),
        InrouLaunch {
            worker,
            attached: Ok(()),
        },
    )?;
    Ok(child_pid)
}

#[cfg(unix)]
fn process_runs(pid: u32) -> Result<bool> {
    let process =
        rustix::process::Pid::from_raw(i32::try_from(pid)?).expect("a process ID is not zero");
    Ok(rustix::process::test_kill_process(process).is_ok())
}

#[cfg(unix)]
#[test]
fn a_booting_guest_is_probed_once_per_pass_until_it_serves() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let (manager, bundle) =
        serving_host_fixture(&temp, Arc::new(RecordingRuntimeMutationSink::default()))?;
    reconcile_replica(&manager, &bundle)?;
    let order = manager.launch_orders.lock().pop().expect("launch order");
    let endpoint = HealthEndpoint::start()?;
    endpoint.healthy.store(false, AtomicOrdering::Release);
    let commits = Arc::new(AtomicUsize::new(0));
    let committed = Arc::clone(&commits);
    let child_pid = launch_fixture(
        &manager,
        &order,
        &endpoint,
        booting(Duration::from_secs(600), move || {
            committed.fetch_add(1, AtomicOrdering::AcqRel);
            Ok(())
        }),
    )?;
    // More failed probes than a serving guest may have.
    let passes = usize::try_from(SORACLOUD_INROU_MAX_FAILED_PROBES)? + 2;
    for pass in 1..=passes {
        let state = reconcile_replica(&manager, &bundle)?;
        assert_eq!(
            endpoint.requests.load(AtomicOrdering::Acquire),
            pass,
            "a pass must not wait for a guest"
        );
        assert_eq!(state.health_status, SoraServiceHealthStatusV1::Hydrating);
        let replica = &state.replicas[0];
        assert_eq!(replica.pid, Some(child_pid));
        assert_eq!(replica.listen_base_url, None, "nobody is sent to it yet");
        assert_eq!(replica.last_error.as_deref(), Some(INROU_GUEST_STARTING));
    }
    assert_eq!(commits.load(AtomicOrdering::Acquire), 0);
    assert!(manager.launch_orders.lock().is_empty());
    let matches_projection = || -> Result<bool> {
        let view = manager.state.view();
        let plan = manager.runtime_reconcile_plan(&view, true)?;
        let now_ms = view
            .world()
            .soracloud_inrou_host_capabilities()
            .get(&*ALICE_ID)
            .expect("host advert")
            .advertised_at_ms;
        Ok(manager.inrou_workers_match_projection(&plan, &view, now_ms))
    };
    assert!(matches_projection()?);
    let worker = manager.hosted_http_workers.lock()[&order.reporter].clone();
    worker.lock().cache_key.process_generation += 1;
    assert!(!matches_projection()?, "a boot of another generation");
    worker.lock().cache_key.process_generation -= 1;

    manager.back_off_launch(
        order.reporter.clone(),
        order.cache_key.clone(),
        "an earlier start failed".to_owned(),
    );
    endpoint.healthy.store(true, AtomicOrdering::Release);
    for _ in 0..2 {
        let state = reconcile_replica(&manager, &bundle)?;
        assert_eq!(state.health_status, SoraServiceHealthStatusV1::Healthy);
        assert_eq!(state.pid, Some(child_pid));
        assert_eq!(
            state.listen_base_url.as_deref(),
            Some(endpoint.base_url.as_str())
        );
        assert!(matches_projection()?);
    }
    assert_eq!(commits.load(AtomicOrdering::Acquire), 1);
    assert!(manager.launch_backoff.lock().is_empty());
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_guest_that_never_gets_ready_is_stopped_at_the_end_of_its_grace() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let (manager, bundle) =
        serving_host_fixture(&temp, Arc::new(RecordingRuntimeMutationSink::default()))?;
    reconcile_replica(&manager, &bundle)?;
    let order = manager.launch_orders.lock().pop().expect("launch order");
    let endpoint = HealthEndpoint::start()?;
    endpoint.healthy.store(false, AtomicOrdering::Release);
    let child_pid = launch_fixture(
        &manager,
        &order,
        &endpoint,
        booting(Duration::ZERO, || Ok(())),
    )?;
    fs::write(
        manager.config.state_dir.join("worker.stderr.log"),
        b"no bootable device\n",
    )?;
    // Without metering no probe can run, and the guest is not to blame for that.
    break_egress_checkpoints(&manager.config.state_dir)?;
    order
        .egress_accounting
        .precharge(1)
        .expect_err("the byte cannot be covered");
    let unmetered = reconcile_replica(&manager, &bundle)?;
    assert_eq!(
        unmetered.health_status,
        SoraServiceHealthStatusV1::Unavailable
    );
    assert_eq!(unmetered.replicas[0].pid, Some(child_pid));
    assert_eq!(endpoint.requests.load(AtomicOrdering::Acquire), 0);
    repair_egress_checkpoints(&manager.config.state_dir)?;

    let stopped = reconcile_replica(&manager, &bundle)?;
    assert_eq!(stopped.health_status, SoraServiceHealthStatusV1::Degraded);
    assert_eq!(stopped.replicas[0].pid, None);
    let reason = stopped.last_error.expect("reason");
    assert!(reason.contains("within its start grace"), "{reason}");
    assert!(reason.contains("no bootable device"), "{reason}");
    assert!(manager.hosted_http_workers.lock().is_empty());
    assert!(!process_runs(child_pid)?);
    assert_eq!(manager.launch_backoff.lock()[&order.reporter].failures, 1);
    assert!(manager.launch_orders.lock().is_empty(), "not at once");
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_guest_whose_disks_fail_verification_never_serves() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let (manager, bundle) =
        serving_host_fixture(&temp, Arc::new(RecordingRuntimeMutationSink::default()))?;
    reconcile_replica(&manager, &bundle)?;
    let order = manager.launch_orders.lock().pop().expect("launch order");
    let endpoint = HealthEndpoint::start()?;
    let child_pid = launch_fixture(
        &manager,
        &order,
        &endpoint,
        booting(Duration::from_secs(600), || {
            eyre::bail!("the root disk was replaced")
        }),
    )?;
    let state = reconcile_replica(&manager, &bundle)?;
    assert_eq!(state.health_status, SoraServiceHealthStatusV1::Degraded);
    assert_eq!((state.pid, &state.listen_base_url), (None, &None));
    let reason = state.last_error.expect("reason");
    assert!(reason.contains("the root disk was replaced"), "{reason}");
    assert!(manager.hosted_http_workers.lock().is_empty());
    assert!(!process_runs(child_pid)?);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_booting_guest_ends_with_its_process_its_plan_or_the_daemon() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let (manager, bundle) =
        serving_host_fixture(&temp, Arc::new(RecordingRuntimeMutationSink::default()))?;
    reconcile_replica(&manager, &bundle)?;
    let order = manager.launch_orders.lock().pop().expect("launch order");
    let endpoint = HealthEndpoint::start()?;
    let boot = || booting(Duration::from_secs(600), || Ok(()));

    let exited = launch_fixture(&manager, &order, &endpoint, boot())?;
    let process =
        rustix::process::Pid::from_raw(i32::try_from(exited)?).expect("a process ID is not zero");
    rustix::process::kill_process(process, rustix::process::Signal::KILL)?;
    let worker = manager.hosted_http_workers.lock()[&order.reporter].clone();
    worker.lock().child.wait()?;
    drop(worker);
    let state = reconcile_replica(&manager, &bundle)?;
    let reason = state.last_error.expect("reason");
    assert!(reason.contains("did not start: inrou exited"), "{reason}");
    assert!(manager.launch_orders.lock().is_empty(), "not at once");
    manager.launch_backoff.lock().clear();

    let superseded = launch_fixture(&manager, &order, &endpoint, boot())?;
    let worker = manager.hosted_http_workers.lock()[&order.reporter].clone();
    worker.lock().cache_key.entrypoint = "/another/revision".to_owned();
    drop(worker);
    let state = reconcile_replica(&manager, &bundle)?;
    assert_eq!(state.health_status, SoraServiceHealthStatusV1::Hydrating);
    assert_eq!(state.replicas[0].pid, None);
    assert!(!process_runs(superseded)?);
    assert!(manager.launch_backoff.lock().is_empty(), "it did not fail");
    let order = manager.launch_orders.lock().pop().expect("the next launch");

    let ended = launch_fixture(&manager, &order, &endpoint, boot())?;
    manager.stop_local_workers_for_shutdown();
    assert!(!process_runs(ended)?);
    Ok(())
}

/// The control channel of a VMM that accepts every shutdown request, and the number of requests.
#[cfg(unix)]
fn qmp_fixture() -> Result<(
    Arc<parking_lot::Mutex<PortableVmQmpControl>>,
    Arc<AtomicUsize>,
)> {
    use std::io::BufRead as _;
    let (supervisor, vmm) = std::os::unix::net::UnixStream::pair()?;
    let requests = Arc::new(AtomicUsize::new(0));
    let received = Arc::clone(&requests);
    thread::spawn(move || {
        for line in io::BufReader::new(&vmm).lines() {
            if !line.is_ok_and(|line| line.contains("system_powerdown")) {
                return;
            }
            let id = received.fetch_add(1, AtomicOrdering::AcqRel) + 1;
            if writeln!(&vmm, "{{\"return\":{{}},\"id\":\"inrou-{id}\"}}").is_err() {
                return;
            }
        }
    });
    let control = PortableVmQmpControl::new(supervisor);
    Ok((Arc::new(parking_lot::Mutex::new(control)), requests))
}

/// Registers a serving guest that accepts a shutdown request and then ignores it. Returns its
/// worker, its process ID and the number of requests.
#[cfg(unix)]
fn insert_slow_worker(
    manager: &SoracloudRuntimeManager,
    order: &InrouLaunchOrder,
    endpoint: &HealthEndpoint,
    grace: Duration,
) -> Result<(
    Arc<parking_lot::Mutex<HostedHttpWorker>>,
    u32,
    Arc<AtomicUsize>,
)> {
    let child_pid = insert_worker(manager, order, endpoint, None)?;
    let worker = manager.hosted_http_workers.lock()[&order.reporter].clone();
    let (control, requests) = qmp_fixture()?;
    {
        let mut worker = worker.lock();
        worker.qmp_control = Some(control);
        worker.stop_grace.workload = grace;
    }
    Ok((worker, child_pid, requests))
}

#[cfg(unix)]
#[test]
fn a_pass_does_not_wait_for_a_guest_that_shuts_down() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let (manager, bundle) =
        serving_host_fixture(&temp, Arc::new(RecordingRuntimeMutationSink::default()))?;
    reconcile_replica(&manager, &bundle)?;
    let order = manager.launch_orders.lock().pop().expect("launch order");
    let endpoint = HealthEndpoint::start()?;
    let (worker, child_pid, requests) =
        insert_slow_worker(&manager, &order, &endpoint, Duration::from_secs(600))?;
    // The ledger now asks for another guest.
    worker.lock().cache_key.entrypoint = "/another/revision".to_owned();

    let started = std::time::Instant::now();
    for _ in 0..3 {
        assert!(
            manager.continue_inrou_stops(),
            "a guest may use its whole grace"
        );
        let state = reconcile_replica(&manager, &bundle)?;
        assert_eq!(state.health_status, SoraServiceHealthStatusV1::Hydrating);
        let replica = &state.replicas[0];
        assert_eq!((replica.pid, &replica.listen_base_url), (None, &None));
        assert_eq!(
            replica.last_error.as_deref(),
            Some(INROU_PREVIOUS_GUEST_STOPPING)
        );
        assert!(process_runs(child_pid)?);
        assert_eq!(manager.hosted_http_workers.lock().len(), 1);
        assert!(
            manager.launch_orders.lock().is_empty(),
            "the previous guest still uses the disks"
        );
    }
    assert!(started.elapsed() < Duration::from_secs(300));
    assert_eq!(requests.load(AtomicOrdering::Acquire), 1);

    // Its grace ends.
    worker.lock().stop_grace.workload = Duration::ZERO;
    assert!(manager.continue_inrou_stops());
    assert!(!process_runs(child_pid)?);
    assert!(manager.hosted_http_workers.lock().is_empty());
    let state = reconcile_replica(&manager, &bundle)?;
    assert_eq!(state.last_error.as_deref(), Some(INROU_GUEST_STARTING));
    assert_eq!(manager.launch_orders.lock().len(), 1);
    assert_eq!(requests.load(AtomicOrdering::Acquire), 1);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_failed_guest_keeps_its_reason_while_it_shuts_down() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let (manager, bundle) =
        serving_host_fixture(&temp, Arc::new(RecordingRuntimeMutationSink::default()))?;
    reconcile_replica(&manager, &bundle)?;
    let order = manager.launch_orders.lock().pop().expect("launch order");
    let endpoint = HealthEndpoint::start()?;
    endpoint.healthy.store(false, AtomicOrdering::Release);
    let (_, child_pid, requests) =
        insert_slow_worker(&manager, &order, &endpoint, Duration::from_secs(600))?;
    for _ in 1..SORACLOUD_INROU_MAX_FAILED_PROBES {
        assert_eq!(
            reconcile_replica(&manager, &bundle)?.replicas[0].pid,
            Some(child_pid)
        );
    }
    for _ in 0..3 {
        assert!(manager.continue_inrou_stops());
        let state = reconcile_replica(&manager, &bundle)?;
        assert_eq!(state.health_status, SoraServiceHealthStatusV1::Degraded);
        assert_eq!(state.replicas[0].pid, None);
        assert_eq!(
            state.last_error,
            Some(InrouWorkerFailure::ProbesFailed(SORACLOUD_INROU_MAX_FAILED_PROBES).to_string())
        );
        assert!(process_runs(child_pid)?);
        assert_eq!(manager.launch_backoff.lock()[&order.reporter].failures, 1);
    }
    assert_eq!(requests.load(AtomicOrdering::Acquire), 1);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_guest_that_shuts_down_sends_its_last_report_after_its_end() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let sink = Arc::new(RecordingRuntimeMutationSink::default());
    let (mut manager, bundle) = serving_host_fixture(&temp, Arc::clone(&sink))?;
    reconcile_replica(&manager, &bundle)?;
    let order = manager.launch_orders.lock().pop().expect("launch order");
    let endpoint = HealthEndpoint::start()?;
    let (_, child_pid, requests) =
        insert_slow_worker(&manager, &order, &endpoint, Duration::from_secs(600))?;
    // End the assignment on the ledger while the guest still uses the reporter.
    *Arc::get_mut(&mut manager.state)
        .expect("unique test state")
        .world
        .soracloud_inrou_host_capabilities_mut_for_testing() = Default::default();
    push_committed_test_block_hash(&mut manager.state, 3)?;
    let last_reports = || {
        sink.submitted_service_lease_usage()
            .iter()
            .filter(|report| report.finalize_reporter)
            .count()
    };
    let view = manager.state.view();
    let nothing = SoracloudRuntimeSnapshot::default();
    for _ in 0..3 {
        assert!(manager.continue_inrou_stops());
        manager.reconcile_hosted_http_workers(&view, &nothing)?;
        assert_eq!(manager.hosted_http_workers.lock().len(), 1);
        assert!(process_runs(child_pid)?);
        assert_eq!(last_reports(), 0, "it can still use its reporter");
    }

    // The guest ends by itself, long before its grace does.
    let process = rustix::process::Pid::from_raw(i32::try_from(child_pid)?)
        .expect("a process ID is not zero");
    rustix::process::kill_process(process, rustix::process::Signal::TERM)?;
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while !manager.hosted_http_workers.lock().is_empty() {
        assert!(std::time::Instant::now() < deadline);
        assert!(manager.continue_inrou_stops());
        thread::sleep(Duration::from_millis(10));
    }
    manager.reconcile_hosted_http_workers(&view, &nothing)?;
    assert_eq!(last_reports(), 1);
    assert_eq!(requests.load(AtomicOrdering::Acquire), 1);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_daemon_shutdown_ends_the_longer_grace_of_a_workload() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let (manager, bundle) =
        serving_host_fixture(&temp, Arc::new(RecordingRuntimeMutationSink::default()))?;
    reconcile_replica(&manager, &bundle)?;
    let order = manager.launch_orders.lock().pop().expect("launch order");
    let endpoint = HealthEndpoint::start()?;
    let (worker, child_pid, requests) =
        insert_slow_worker(&manager, &order, &endpoint, Duration::from_secs(3_600))?;
    let signal = manager.shutdown_signal.clone();
    let grace = {
        let mut worker = worker.lock();
        worker.stop_grace.operator = Duration::from_millis(50);
        worker.stop_grace.daemon_shutdown = signal.clone();
        worker.stop_grace.clone()
    };
    assert_eq!(grace.current(), Duration::from_secs(3_600));
    // The guest already shuts down when the operator stops the daemon, and the stop that waits for
    // it began before that too.
    assert!(!worker.lock().advance_stop()?);
    let started = std::time::Instant::now();
    let shutdown = thread::spawn(move || {
        thread::sleep(Duration::from_millis(200));
        signal.send();
    });
    manager.stop_local_workers_for_shutdown();
    shutdown.join().expect("shutdown thread");

    assert!(started.elapsed() >= Duration::from_millis(200));
    assert!(started.elapsed() < Duration::from_secs(30));
    assert!(!process_runs(child_pid)?);
    assert_eq!(grace.current(), Duration::from_millis(50));
    assert_eq!(requests.load(AtomicOrdering::Acquire), 1);
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn a_quarantine_after_a_panic_leaves_the_async_runtime_free() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let (manager, bundle) =
        serving_host_fixture(&temp, Arc::new(RecordingRuntimeMutationSink::default()))?;
    reconcile_replica(&manager, &bundle)?;
    let order = manager.launch_orders.lock().pop().expect("launch order");
    let endpoint = HealthEndpoint::start()?;
    let child_pid = insert_worker(&manager, &order, &endpoint, None)?;
    // This VMM never answers, so the shutdown request takes all of its time.
    let (supervisor, _vmm) = std::os::unix::net::UnixStream::pair()?;
    {
        let worker = manager.hosted_http_workers.lock()[&order.reporter].clone();
        let mut worker = worker.lock();
        worker.qmp_control = Some(Arc::new(parking_lot::Mutex::new(
            PortableVmQmpControl::new(supervisor),
        )));
        worker.stop_grace.workload = Duration::from_secs(3);
    }
    let manager = Arc::new(manager);
    // The runtime of this test has one thread.
    let timer = tokio::spawn(async {
        tokio::time::sleep(Duration::from_millis(10)).await;
        std::time::Instant::now()
    });
    assert!(Arc::clone(&manager).quarantine_after_panic().await);
    let quarantined_at = std::time::Instant::now();

    assert!(timer.await? < quarantined_at);
    assert!(!process_runs(child_pid)?);
    assert!(manager.hosted_http_workers.lock().is_empty());
    assert_eq!(
        manager.snapshot.read().last_error.as_deref(),
        Some("Soracloud runtime-manager reconciliation panicked")
    );
    Ok(())
}

/// Takes away what proves the end of a worker, or gives it back.
#[cfg(unix)]
fn set_end_is_provable(worker: &mut HostedHttpWorker, provable: bool) {
    #[cfg(target_os = "linux")]
    {
        worker.confinement = provable.then_some(InrouWorkerConfinement::DirectChild);
    }
    #[cfg(not(target_os = "linux"))]
    if provable {
        worker.child = Command::new("/bin/sleep")
            .arg("60")
            .spawn()
            .expect("start a process that can be stopped");
    } else {
        // Its exit status is gone, so the worker cannot learn whether it ended.
        let pid = i32::try_from(worker.pid()).expect("a process ID fits i32");
        let child = rustix::process::Pid::from_raw(pid).expect("a process ID is not zero");
        rustix::process::kill_process(child, rustix::process::Signal::KILL)
            .expect("kill the guest");
        rustix::process::waitpid(Some(child), rustix::process::WaitOptions::empty())
            .expect("take its exit status");
    }
}

#[cfg(unix)]
#[test]
fn a_failed_launch_whose_end_is_unproven_keeps_the_host_fenced() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let sink = Arc::new(RecordingRuntimeMutationSink::default());
    let (mut manager, bundle) = serving_host_fixture(&temp, Arc::clone(&sink))?;
    manager.inrou_startup_checked_config = Some(manager.config.clone());
    let service_name = bundle.service.service_name.to_string();
    reconcile_replica(&manager, &bundle)?;
    let order = manager.launch_orders.lock().pop().expect("launch order");
    let endpoint = HealthEndpoint::start()?;
    let mut worker = worker_fixture(
        &manager,
        &order,
        &endpoint,
        booting(Duration::from_secs(600), || Ok(())),
    )?;
    set_end_is_provable(&mut worker, false);
    let unproven = manager
        .register_launch(
            order.reporter.clone(),
            InrouLaunch {
                worker,
                attached: Err(eyre::eyre!("QMP did not answer")),
            },
        )
        .expect_err("the pass must not go on");
    assert!(
        !format!("{unproven:#}").contains("QMP did not answer"),
        "the unproven stop ends the pass, not the failed launch: {unproven:#}"
    );
    let failed = manager.launch_backoff.lock()[&order.reporter]
        .reason
        .clone();
    assert!(failed.contains("QMP did not answer"), "{failed}");

    for _ in 0..2 {
        manager.reconcile_once()?;
        assert_eq!(manager.hosted_http_workers.lock().len(), 1);
        assert!(manager.launch_orders.lock().is_empty());
        let snapshot = Arc::clone(&manager.snapshot.read());
        assert_eq!(snapshot.hosting, SoracloudRuntimeHostingStateV1::Fenced);
        let reason = &snapshot.service_failures[&service_name];
        assert!(
            reason.contains("until the previous one is proven dead"),
            "{reason}"
        );
    }
    assert_eq!(sink.submitted_inrou_host_withdrawals(), 1);
    assert!(
        sink.submitted_service_lease_usage()
            .iter()
            .all(|report| !report.finalize_reporter),
        "a guest that may still run has no final usage"
    );

    let worker = manager.hosted_http_workers.lock()[&order.reporter].clone();
    set_end_is_provable(&mut worker.lock(), true);
    manager.reconcile_once()?;
    assert!(!worker.lock().is_running());
    assert!(manager.hosted_http_workers.lock().is_empty());
    assert!(manager.snapshot.read().service_failures.is_empty());
    Ok(())
}

#[cfg(unix)]
#[test]
fn unproven_startup_custody_reports_and_removes_nothing_until_it_is_proven() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let sink = Arc::new(RecordingRuntimeMutationSink::default());
    let (mut manager, bundle) = serving_host_fixture(&temp, Arc::clone(&sink))?;
    let service_name = bundle.service.service_name.to_string();
    let materialization = manager
        .services_root()
        .join(storage_path_component(&service_name))
        .join("retained");
    fs::create_dir_all(&materialization)?;
    let ended = inrou_storage::lease_directory(
        &native_service_data_root(&manager.config.state_dir)
            .join(storage_path_component(&service_name)),
        0,
    );
    fs::create_dir_all(ended.join("volumes"))?;
    manager.config.inrou.ended_lease_retention = Duration::ZERO;
    manager.fence_failed_inrou_startup(eyre::eyre!("no guest can be started"), |_| {
        eyre::bail!("a worker cgroup is populated")
    });
    assert!(!manager.startup_custody_retry_is_due(), "not at once");
    let assert_fenced = |manager: &SoracloudRuntimeManager| {
        let snapshot = Arc::clone(&manager.snapshot.read());
        assert_eq!(snapshot.hosting, SoracloudRuntimeHostingStateV1::Fenced);
        assert!(!snapshot.services.contains_key(&service_name));
        let reason = snapshot.last_error.as_deref().expect("reason");
        assert!(reason.contains("a worker cgroup is populated"), "{reason}");
        assert!(manager.launch_orders.lock().is_empty());
        assert!(materialization.is_dir() && ended.is_dir());
        assert!(sink.submitted_inrou_host_capabilities().is_empty());
        assert!(sink.submitted_inrou_replica_runtime_states().is_empty());
        assert!(
            sink.submitted_inrou_replica_runtime_state_clears()
                .is_empty()
        );
        assert!(sink.submitted_service_lease_usage().is_empty());
        assert_eq!(sink.submitted_inrou_host_withdrawals(), 1);
    };
    manager.reconcile_once()?;
    assert_fenced(&manager);
    // The ledger ends the assignment. Proven custody would now permit the last usage report.
    *Arc::get_mut(&mut manager.state)
        .expect("unique test state")
        .world
        .soracloud_inrou_host_capabilities_mut_for_testing() = Default::default();
    push_committed_test_block_hash(&mut manager.state, 3)?;
    manager.reconcile_once()?;
    assert_fenced(&manager);

    // A later check proves the end. This host still cannot run a guest of its own.
    manager.examine_inrou_startup(|_| Ok(()), |_| Ok(()));
    assert!(!manager.startup_custody_is_unproven());
    manager.reconcile_once()?;
    let reports = sink.submitted_service_lease_usage();
    assert_eq!(reports.len(), 1);
    assert!(reports[0].finalize_reporter);
    assert!(!materialization.exists() && !ended.exists());
    let snapshot = Arc::clone(&manager.snapshot.read());
    assert_eq!(snapshot.hosting, SoracloudRuntimeHostingStateV1::Fenced);
    let reason = snapshot.last_error.as_deref().expect("reason");
    assert!(reason.contains("requires a preseed store"), "{reason}");
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_guest_that_loses_its_bridge_is_replaced_at_once() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let (manager, bundle) =
        serving_host_fixture(&temp, Arc::new(RecordingRuntimeMutationSink::default()))?;
    reconcile_replica(&manager, &bundle)?;
    let order = manager.launch_orders.lock().pop().expect("launch order");
    let mut bridge = PortableVmLoopbackBridge::start_with_connector(
        TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?,
        (Ipv4Addr::LOCALHOST, 1).into(),
        order.egress_accounting.clone(),
        Arc::new(|_, _| None),
    )?;
    assert!(bridge.is_serving());
    bridge.stop();
    assert!(!bridge.is_serving());
    // The guest process and its health endpoint still work, but no request can reach it.
    let endpoint = HealthEndpoint::start()?;
    insert_worker(&manager, &order, &endpoint, Some(bridge))?;

    let replaced = reconcile_replica(&manager, &bundle)?;
    assert_eq!(replaced.health_status, SoraServiceHealthStatusV1::Degraded);
    assert_eq!(replaced.pid, None);
    assert_eq!(
        replaced.last_error,
        Some(InrouWorkerFailure::BridgeStopped.to_string())
    );
    assert!(manager.hosted_http_workers.lock().is_empty());
    Ok(())
}

/// Makes every write of an egress checkpoint fail until `repair_egress_checkpoints`.
#[cfg(unix)]
fn break_egress_checkpoints(state_dir: &Path) -> io::Result<()> {
    let directory = state_dir.join(SORACLOUD_INROU_EGRESS_CHECKPOINT_DIR);
    fs::rename(&directory, state_dir.join("set-aside-checkpoints"))?;
    fs::write(&directory, b"block atomic checkpoint writes")
}
#[cfg(unix)]
fn repair_egress_checkpoints(state_dir: &Path) -> io::Result<()> {
    let directory = state_dir.join(SORACLOUD_INROU_EGRESS_CHECKPOINT_DIR);
    fs::remove_file(&directory)?;
    fs::rename(state_dir.join("set-aside-checkpoints"), &directory)
}

#[cfg(unix)]
#[test]
fn a_probe_that_loses_its_metering_is_no_failed_probe() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let (manager, bundle) =
        serving_host_fixture(&temp, Arc::new(RecordingRuntimeMutationSink::default()))?;
    reconcile_replica(&manager, &bundle)?;
    let order = manager.launch_orders.lock().pop().expect("launch order");
    let endpoint = HealthEndpoint::start()?;
    let child_pid = insert_worker(&manager, &order, &endpoint, None)?;
    endpoint.healthy.store(false, AtomicOrdering::Release);
    let state_dir = manager.config.state_dir.clone();
    for _ in 0..=SORACLOUD_INROU_MAX_FAILED_PROBES {
        // The pass finds capacity. It is gone before the guest answers.
        let (state_dir, accounting) = (state_dir.clone(), order.egress_accounting.clone());
        *endpoint.before_answer.lock() = Some(Box::new(move || {
            break_egress_checkpoints(&state_dir).expect("break the checkpoints");
            accounting
                .precharge(1)
                .expect_err("the byte cannot be covered");
        }));
        let state = reconcile_replica(&manager, &bundle)?;
        assert!(endpoint.before_answer.lock().is_none(), "the probe ran");
        assert_eq!(state.health_status, SoraServiceHealthStatusV1::Unavailable);
        assert_eq!(state.replicas[0].pid, Some(child_pid));
        let reason = state.last_error.expect("reason");
        assert!(
            reason.contains("egress checkpoint cannot be written"),
            "{reason}"
        );
        // While the file cannot be written, the pass does not spend a probe on it.
        *endpoint.before_answer.lock() = Some(Box::new(|| ()));
        reconcile_replica(&manager, &bundle)?;
        assert!(endpoint.before_answer.lock().take().is_some());
        repair_egress_checkpoints(&manager.config.state_dir)?;
    }
    endpoint.healthy.store(true, AtomicOrdering::Release);
    let healthy = reconcile_replica(&manager, &bundle)?;
    assert_eq!(healthy.health_status, SoraServiceHealthStatusV1::Healthy);
    assert_eq!(healthy.pid, Some(child_pid));
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_terminal_report_waits_until_the_exact_counter_is_on_disk() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let sink = Arc::new(RecordingRuntimeMutationSink::default());
    let (mut manager, bundle) = serving_host_fixture(&temp, Arc::clone(&sink))?;
    reconcile_replica(&manager, &bundle)?;
    let order = manager.launch_orders.lock().pop().expect("launch order");
    assert_eq!(order.egress_accounting.precharge(100)?, 100);
    // Without its capability this host has no assignment, so the reporter must end.
    *Arc::get_mut(&mut manager.state)
        .expect("unique test state")
        .world
        .soracloud_inrou_host_capabilities_mut_for_testing() = Default::default();
    push_committed_test_block_hash(&mut manager.state, 3)?;
    let recorded = || -> io::Result<u64> {
        let directory = manager
            .config
            .state_dir
            .join(SORACLOUD_INROU_EGRESS_CHECKPOINT_DIR);
        let name = fs::read_dir(&directory)?.next().expect("one counter")?;
        let digest = parse_inrou_egress_checkpoint_file_name(&name.file_name())
            .expect("checkpoint file name");
        read_inrou_durable_egress_checkpoint(&name.path(), &digest)
    };
    assert_eq!(recorded()?, SORACLOUD_INROU_EGRESS_BLOCK_BYTES);
    let retire = || {
        manager.reconcile_hosted_http_workers(
            &manager.state.view(),
            &SoracloudRuntimeSnapshot::default(),
        )
    };
    break_egress_checkpoints(&manager.config.state_dir)?;
    retire()?;
    assert!(
        sink.submitted_service_lease_usage()
            .iter()
            .all(|report| !report.finalize_reporter),
        "after a restart the counter would resume above its final value"
    );
    let reason = manager.failures.lock().maintenance.clone().expect("reason");
    assert!(reason.contains("its last report waits"), "{reason}");
    assert!(
        manager
            .inrou_replica_egress_accounting
            .lock()
            .contains_key(&order.reporter)
    );

    repair_egress_checkpoints(&manager.config.state_dir)?;
    retire()?;
    let last = sink
        .submitted_service_lease_usage()
        .pop()
        .expect("terminal report");
    assert!(last.finalize_reporter);
    assert_eq!(last.replica_accounted_egress_bytes, 100);
    assert_eq!(recorded()?, 100);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_failed_service_stops_but_keeps_its_reporter_open() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let sink = Arc::new(RecordingRuntimeMutationSink::default());
    let (manager, bundle) = serving_host_fixture(&temp, Arc::clone(&sink))?;
    let service_name = bundle.service.service_name.to_string();
    reconcile_replica(&manager, &bundle)?;
    let order = manager.launch_orders.lock().pop().expect("launch order");
    let endpoint = HealthEndpoint::start()?;
    insert_worker(&manager, &order, &endpoint, None)?;

    let view = manager.state.view();
    let mut plan = manager.runtime_reconcile_plan(&view, true)?;
    plan.snapshot.services.remove(&service_name);
    plan.snapshot
        .service_failures
        .insert(service_name.clone(), "unreadable plan".to_owned());
    manager.reconcile_hosted_http_workers(&view, &plan.snapshot)?;

    assert!(manager.hosted_http_workers.lock().is_empty());
    assert!(
        manager
            .inrou_replica_egress_accounting
            .lock()
            .contains_key(&order.reporter),
        "the counter of an assigned replica must survive the failure"
    );
    assert!(
        sink.submitted_service_lease_usage()
            .iter()
            .all(|report| !report.finalize_reporter),
        "a terminal report could not be withdrawn after the service recovers"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_lost_local_counter_fails_only_its_own_service() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let (manager, bundle) =
        serving_host_fixture(&temp, Arc::new(RecordingRuntimeMutationSink::default()))?;
    let counters = manager
        .config
        .state_dir
        .join(SORACLOUD_INROU_EGRESS_CHECKPOINT_DIR);
    for counter in fs::read_dir(&counters)? {
        fs::remove_file(counter?.path())?;
    }
    let view = manager.state.view();
    let plan = manager.runtime_reconcile_plan(&view, true)?;
    // The pass goes on, so other services are still reconciled.
    manager.reconcile_hosted_http_workers(&view, &plan.snapshot)?;
    let failures = manager.failures.lock();
    assert_eq!(
        failures.services.keys().collect::<Vec<_>>(),
        [bundle.service.service_name.as_ref()]
    );
    let reason = failures.services.values().next().expect("reason");
    assert!(reason.contains("is missing although"), "{reason}");
    assert!(manager.launch_orders.lock().is_empty());
    assert_eq!(
        fs::read_dir(&counters)?.count(),
        0,
        "a new counter at zero would forget billed traffic"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn storage_of_an_ended_lease_is_reclaimed_after_its_retention() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let (mut manager, bundle) =
        serving_host_fixture(&temp, Arc::new(RecordingRuntimeMutationSink::default()))?;
    let service = native_service_data_root(&manager.config.state_dir)
        .join(storage_path_component(bundle.service.service_name.as_ref()));
    // The ledger's lease started at height 1.
    let ended = inrou_storage::lease_directory(&service, 0);
    let live = inrou_storage::lease_directory(&service, 1);
    for lease in [&ended, &live] {
        fs::create_dir_all(lease.join("volumes"))?;
    }
    manager.config.inrou.ended_lease_retention = Duration::from_secs(60 * 60);
    manager.reclaim_inrou_storage(&manager.state.view())?;
    assert!(ended.is_dir() && live.is_dir());
    manager.config.inrou.ended_lease_retention = Duration::ZERO;
    // A node that rebuilds its ledger does not know the live lease yet.
    manager.reclaim_inrou_storage(&test_state().view())?;
    assert!(ended.is_dir() && live.is_dir());
    manager.reclaim_inrou_storage(&manager.state.view())?;
    assert!(!ended.exists() && live.is_dir());
    Ok(())
}

#[test]
fn a_ledger_error_names_no_host_path() {
    for (error, public) in [
        (
            "open `/var/lib/iroha/a.raw`: No such file",
            "open `<path>`: No such file",
        ),
        (
            "/proc/self/exe: denied; path=/srv/x (os error 13)",
            "<path>: denied; path=<path> (os error 13)",
        ),
        ("moved /a/b to /c/d.", "moved <path> to <path>"),
        (
            "GET http://127.0.0.1:80/health gave text/html, 3/4 / 5",
            "GET http://127.0.0.1:80/health gave text/html, 3/4 / 5",
        ),
        ("é/é stays", "é/é stays"),
    ] {
        assert_eq!(redact_host_paths(error), public);
    }
}

#[cfg(unix)]
#[test]
fn a_guest_that_stops_answering_is_replaced_after_a_delay() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let (manager, bundle) =
        serving_host_fixture(&temp, Arc::new(RecordingRuntimeMutationSink::default()))?;
    let service_name = bundle.service.service_name.to_string();

    // The boot is ordered, not run, so the caller can publish it first.
    let starting = reconcile_replica(&manager, &bundle)?;
    assert_eq!(starting.health_status, SoraServiceHealthStatusV1::Hydrating);
    let order = manager.launch_orders.lock().pop().expect("launch order");
    assert!(manager.hosted_http_workers.lock().is_empty());

    let endpoint = HealthEndpoint::start()?;
    let child_pid = insert_worker(&manager, &order, &endpoint, None)?;
    let healthy = reconcile_replica(&manager, &bundle)?;
    assert_eq!(healthy.health_status, SoraServiceHealthStatusV1::Healthy);
    assert_eq!(healthy.pid, Some(child_pid));
    let view = manager.state.view();
    *manager.snapshot.write() = manager.runtime_reconcile_plan(&view, true)?.snapshot.into();
    drop(view);

    // One good answer in between starts the count again.
    let failing = |passes: u32| -> Result<()> {
        endpoint.healthy.store(false, AtomicOrdering::Release);
        for _ in 0..passes {
            let state = reconcile_replica(&manager, &bundle)?;
            assert_eq!(state.health_status, SoraServiceHealthStatusV1::Degraded);
            // The combined record names a listener only while a replica is healthy.
            assert_eq!(state.replicas[0].pid, Some(child_pid));
        }
        Ok(())
    };
    failing(SORACLOUD_INROU_MAX_FAILED_PROBES - 1)?;
    endpoint.healthy.store(true, AtomicOrdering::Release);
    assert_eq!(
        reconcile_replica(&manager, &bundle)?.health_status,
        SoraServiceHealthStatusV1::Healthy
    );
    failing(SORACLOUD_INROU_MAX_FAILED_PROBES - 1)?;
    assert!(manager.snapshot.read().services.contains_key(&service_name));

    let replaced = reconcile_replica(&manager, &bundle)?;
    assert_eq!(replaced.health_status, SoraServiceHealthStatusV1::Degraded);
    assert_eq!((replaced.pid, &replaced.listen_base_url), (None, &None));
    let reason = replaced.last_error.expect("reason of the replacement");
    assert!(reason.contains("consecutive health probes"), "{reason}");
    assert!(manager.hosted_http_workers.lock().is_empty());
    assert!(
        !manager.snapshot.read().services.contains_key(&service_name),
        "requests must not go to a guest that is being stopped"
    );
    assert!(
        manager.launch_orders.lock().is_empty(),
        "a failed guest is not started again at once"
    );

    manager
        .launch_backoff
        .lock()
        .get_mut(&order.reporter)
        .expect("launch delay")
        .retry_at = std::time::Instant::now();
    assert_eq!(
        reconcile_replica(&manager, &bundle)?.health_status,
        SoraServiceHealthStatusV1::Hydrating
    );
    assert_eq!(manager.launch_orders.lock().len(), 1);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_failed_launch_waits_longer_each_time_until_the_plan_changes() -> Result<()> {
    assert_eq!(
        [1, 2, 3, 7, u32::MAX].map(inrou_launch_backoff_delay),
        [5, 10, 20, 300, 300].map(Duration::from_secs)
    );
    let temp = canonical_runtime_fixture_tempdir()?;
    let (manager, bundle) =
        serving_host_fixture(&temp, Arc::new(RecordingRuntimeMutationSink::default()))?;
    reconcile_replica(&manager, &bundle)?;
    let order = manager.launch_orders.lock().pop().expect("launch order");
    let fail = |cache_key: &HostedHttpWorkerCacheKey| {
        manager.back_off_launch(
            order.reporter.clone(),
            cache_key.clone(),
            "no guest".to_owned(),
        );
        manager.launch_backoff.lock()[&order.reporter].failures
    };
    assert_eq!([fail(&order.cache_key), fail(&order.cache_key)], [1, 2]);
    let waiting = reconcile_replica(&manager, &bundle)?;
    assert_eq!(waiting.last_error.as_deref(), Some("no guest"));
    assert!(manager.launch_orders.lock().is_empty());

    let mut changed = order.cache_key.clone();
    changed
        .effective_env
        .insert("FIXED".to_owned(), "yes".to_owned());
    assert_eq!(fail(&changed), 1);
    // The delay belongs to the changed plan. The ledger still asks for the first one.
    assert_eq!(
        reconcile_replica(&manager, &bundle)?.health_status,
        SoraServiceHealthStatusV1::Hydrating
    );
    assert_eq!(manager.launch_orders.lock().len(), 1);
    Ok(())
}

#[test]
fn an_uncommitted_host_advert_is_submitted_again() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let mut state = test_state();
    let bundle = sample_inrou_test_bundle()?;
    let peer = canonical_inrou_test_peer_id();
    let isa = current_host_inrou_guest_isa().expect("fixture guest ISA");
    insert_local_inrou_host_capability_fixture(&mut state, &bundle, peer, isa);
    let advert = {
        let view = state.view();
        view.world()
            .soracloud_inrou_host_capabilities()
            .get(&*ALICE_ID)
            .expect("host advert")
            .clone()
    };
    let manager = SoracloudRuntimeManager::new(
        test_runtime_manager_config(canonical_test_runtime_state_dir(&temp)?)
            .with_local_host_identity(ALICE_ID.clone(), peer),
        state,
    );
    *manager.pending_inrou_host_capability_advert.lock() = Some(advert.clone());
    let submitted = advert.advertised_at_ms;
    assert!(advert.is_active_at(submitted + INROU_HOST_ADVERT_COMMIT_TIMEOUT_MS));
    for (elapsed_ms, suppressed) in [
        (0, true),
        (INROU_HOST_ADVERT_COMMIT_TIMEOUT_MS - 1, true),
        (INROU_HOST_ADVERT_COMMIT_TIMEOUT_MS, false),
    ] {
        assert_eq!(
            manager
                .pending_inrou_host_capability_advert_suppresses(&advert, submitted + elapsed_ms),
            suppressed,
            "{elapsed_ms} ms after submission"
        );
    }
    Ok(())
}

#[test]
fn a_runtime_error_fits_the_ledger_and_never_splits_a_character() {
    let long = eyre::eyre!("é".repeat(SORACLOUD_RUNTIME_STATE_MAX_STRING_BYTES));
    let summary = runtime_error_summary(&long);
    assert!(summary.len() <= SORACLOUD_RUNTIME_STATE_MAX_STRING_BYTES);
    assert!(summary.len() + 2 > SORACLOUD_RUNTIME_STATE_MAX_STRING_BYTES);
    assert!(summary.starts_with('é') && summary.ends_with("..."));
    let exact = "x".repeat(SORACLOUD_RUNTIME_STATE_MAX_STRING_BYTES);
    assert_eq!(runtime_error_summary(&eyre::eyre!("{exact}")), exact);
}

#[test]
fn a_failed_health_probe_does_not_repeat_the_tenant_path() -> Result<()> {
    let closed = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?.local_addr()?;
    let path = format!("/{}", "secret".repeat(4_096));
    let error = probe_hosted_http_health(&format!("http://{closed}/"), Some(&path))
        .expect_err("nothing listens");
    assert!(!format!("{error:#}").contains("secret"), "{error:#}");
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_process_that_exits_during_a_scan_is_not_an_error() {
    assert!(process_has_exited(&io::Error::from(
        io::ErrorKind::NotFound
    )));
    assert!(process_has_exited(&rustix::io::Errno::SRCH.into()));
    assert!(!process_has_exited(&rustix::io::Errno::ACCESS.into()));
}

#[cfg(unix)]
#[test]
fn a_descriptor_on_a_filesystem_out_of_reach_does_not_block_a_disk() {
    use rustix::io::Errno;
    for errno in [Errno::ACCESS, Errno::PERM, Errno::NOTCONN, Errno::STALE] {
        assert!(descriptor_is_out_of_reach(&errno.into()), "{errno:?}");
    }
    for errno in [Errno::SRCH, Errno::NOENT, Errno::IO, Errno::MFILE] {
        assert!(!descriptor_is_out_of_reach(&errno.into()), "{errno:?}");
    }
    assert!(!descriptor_is_out_of_reach(&io::Error::other("unknown")));
}

#[test]
fn cache_pruning_bounds_files_as_well_as_bytes_and_removes_the_oldest() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let write = |name: &str| fs::write(temp.path().join(name), b"0123456789");
    for name in ["unobserved", "old", "recent"] {
        write(name)?;
    }
    fs::create_dir(temp.path().join("directory"))?;
    let candidates = || -> Result<Vec<CachePruneCandidate>> {
        let mut files = collect_cache_files(temp.path(), "test")?;
        for (name, sequence) in [("old", 3), ("recent", 9)] {
            if let Some(file) = files.get_mut(name) {
                file.observation_sequence = sequence;
            }
        }
        Ok(files.into_values().collect())
    };
    let names = || -> Result<Vec<String>> {
        Ok(candidates()?
            .into_iter()
            .map(|file| file.stable_key)
            .collect())
    };
    prune_cache_bucket(candidates()?, 30, 3)?;
    assert_eq!(names()?, ["test/old", "test/recent", "test/unobserved"]);
    prune_cache_bucket(candidates()?, 30, 2)?;
    assert_eq!(names()?, ["test/old", "test/recent"]);
    prune_cache_bucket(candidates()?, 19, 2)?;
    assert_eq!(names()?, ["test/recent"]);
    assert!(temp.path().join("directory").is_dir());
    assert!(collect_cache_files(&temp.path().join("absent"), "test")?.is_empty());
    Ok(())
}

#[cfg(unix)]
#[test]
fn an_interrupted_disk_copy_is_removed_before_the_next_one() -> Result<()> {
    use std::os::unix::fs::symlink;

    let temp = canonical_runtime_fixture_tempdir()?;
    let directory = ensure_secure_inrou_disk_directory(&temp.path().join("volume"))?;
    let path = |name: &str| directory.path().join(name);
    let abandoned = format!(".rootfs.ext4.inrou-stage-{}", "0a".repeat(16));
    fs::write(path(&abandoned), b"partial copy")?;
    // The names differ in more than letter case, which some development hosts ignore.
    let kept = [
        "rootfs.ext4".to_owned(),
        ".rootfs.ext4.inrou-stage-short".to_owned(),
        format!(".rootfs.ext4.inrou-stage-{}", "0B".repeat(16)),
        format!(".lease.raw.inrou-stage-{}", "0a".repeat(16)),
    ];
    for name in &kept {
        fs::write(path(name), b"not an abandoned copy of this disk")?;
    }

    let staging = create_unique_inrou_disk_staging_file(&directory, "rootfs.ext4")?;
    assert!(!path(&abandoned).exists());
    assert!(directory.path().join(&staging.name).is_file());
    for name in &kept {
        assert!(path(name).is_file(), "{name}");
    }

    // Nothing this runtime writes is a symbolic link, so one is not removed silently.
    symlink(path("rootfs.ext4"), path(&abandoned))?;
    let refused = create_unique_inrou_disk_staging_file(&directory, "rootfs.ext4")
        .err()
        .expect("a substituted staging entry must fail closed");
    assert!(
        format!("{refused:#}").contains("unexpected Inrou disk staging entry"),
        "{refused:#}"
    );
    assert!(fs::symlink_metadata(path(&abandoned))?.is_symlink());
    assert!(path("rootfs.ext4").is_file());
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_guest_that_cannot_be_proven_dead_fences_hosting_and_nothing_else() -> Result<()> {
    let mut fixture = local_inrou_worker_fixture()?;
    fixture.manager.inrou_startup_checked_config = Some(fixture.manager.config.clone());
    let manager = &fixture.manager;
    // On Linux the fixture has no worker cgroup. Elsewhere, take the exit status away from it.
    #[cfg(not(target_os = "linux"))]
    {
        let child = rustix::process::Pid::from_raw(i32::try_from(fixture.child_pid)?)
            .expect("child process");
        rustix::process::kill_process(child, rustix::process::Signal::KILL)?;
        rustix::process::waitpid(Some(child), rustix::process::WaitOptions::empty())?;
    }
    let service_name = manager
        .hosted_http_workers
        .lock()
        .keys()
        .next()
        .expect("registered worker")
        .0
        .clone();
    let materialization = manager
        .services_root()
        .join(storage_path_component(&service_name))
        .join("retained");
    fs::create_dir_all(&materialization)?;

    let unproven = manager
        .reconcile_once()
        .expect_err("the pass that finds the unproven stop fails");
    assert_eq!(
        manager.snapshot.read().last_error,
        Some(runtime_error_summary(&unproven))
    );
    for _ in 0..2 {
        manager.reconcile_once()?;
        assert_eq!(manager.hosted_http_workers.lock().len(), 1);
        let snapshot = Arc::clone(&manager.snapshot.read());
        assert_eq!(snapshot.hosting, SoracloudRuntimeHostingStateV1::Fenced);
        let reason = &snapshot.service_failures[&service_name];
        assert!(
            reason.contains("until the previous one is proven dead"),
            "{reason}"
        );
        assert!(
            materialization.is_dir(),
            "the guest may still use its files"
        );
    }
    assert!(
        fixture.sink.submitted_service_lease_usage().is_empty(),
        "a guest that may still run has no final usage"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn an_unreadable_egress_record_does_not_stop_the_pass() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let manager = SoracloudRuntimeManager::new(
        test_runtime_manager_config(canonical_test_runtime_state_dir(&temp)?),
        test_state(),
    );
    manager.reconcile_once()?;
    assert_eq!(manager.snapshot.read().last_error, None);
    let foreign = manager
        .config
        .state_dir
        .join(SORACLOUD_INROU_EGRESS_CHECKPOINT_DIR)
        .join("foreign");
    fs::write(&foreign, b"not a record")?;
    manager.reconcile_once()?;
    let reason = manager.snapshot.read().last_error.clone().expect("reason");
    assert!(
        reason.contains("remove unused Inrou egress checkpoints"),
        "{reason}"
    );
    assert!(foreign.is_file());
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_node_that_never_hosts_needs_no_egress_directory() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let mut config = test_runtime_manager_config(canonical_test_runtime_state_dir(&temp)?);
    config.inrou = iroha_config::parameters::actual::SoracloudRuntimeInrou::default();
    let directory = config.state_dir.join(SORACLOUD_INROU_EGRESS_CHECKPOINT_DIR);
    let manager = SoracloudRuntimeManager::new(config, test_state());
    manager.reconcile_once()?;
    assert!(!directory.exists());
    Ok(())
}

#[test]
fn only_the_service_that_keeps_changing_its_launch_authority_waits() {
    let target = |service: &str, process_generation| InrouReconcileTarget {
        reporter: (service.to_owned(), "1".to_owned(), 1, 1, 1, "p".to_owned()),
        checkpoint_open: false,
        service_manifest_hash: Hash::new(b"service"),
        process_generation: Some(process_generation),
        config_generation: 0,
        secret_generation: 0,
        guest: None,
        volumes: Vec::new(),
        launch_env: BTreeMap::new(),
    };
    let mut history = LaunchAuthorityHistory::default();
    let mut steady = target("steady", 1);
    for generation in 1..=MAX_LAUNCH_AUTHORITY_CHANGES {
        // The launch itself opens the reporter of the steady service.
        steady.checkpoint_open = generation > 1;
        let targets = [target("busy", u64::from(generation)), steady.clone()];
        assert!(history.observe(&targets).is_empty());
        assert!(history.observe(&targets).is_empty(), "nothing changed");
    }
    let last = target("busy", u64::from(MAX_LAUNCH_AUTHORITY_CHANGES) + 1);
    assert_eq!(history.observe(&[last, steady.clone()]), ["busy"]);
    // A failed service has no target any more, and it is reported once.
    assert!(history.observe(&[steady]).is_empty());
}

#[cfg(unix)]
#[test]
fn local_state_outlives_a_ledger_that_is_being_rebuilt() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let config = test_runtime_manager_config(canonical_test_runtime_state_dir(&temp)?);
    let record = config.state_dir.join(SORACLOUD_INROU_LEDGER_HEIGHT_FILE);
    let mut never_hosted = config.clone();
    never_hosted.inrou.enabled = false;
    let never_hosted = SoracloudRuntimeManager::new(never_hosted, test_state());
    assert!(never_hosted.advance_inrou_ledger_height(&never_hosted.state.view())?);
    assert!(!record.exists());

    let manager = SoracloudRuntimeManager::new(config, test_state());
    let at_height = |height| -> Result<bool> {
        let mut state = test_state();
        for committed in 1..=height {
            push_committed_test_block_hash(&mut state, committed)?;
        }
        Ok(manager.advance_inrou_ledger_height(&state.view())?)
    };
    for (height, current) in [
        (1, true),
        (3, true),
        (3, true),
        (2, false),
        (3, true),
        (4, true),
    ] {
        assert_eq!(at_height(height)?, current, "height {height}");
    }

    // After a reset, the disks and records of the old network have no owner.
    let mut old_network: InrouLedgerHeightV1 =
        read_json_optional(&record, SORACLOUD_INROU_LEDGER_HEIGHT_MAX_BYTES, "record")?
            .expect("recorded height");
    assert_eq!(old_network.height, 4);
    old_network.network_id.push('0');
    old_network.height = u64::MAX;
    write_json_atomic(&record, &old_network)?;
    assert!(at_height(1)?);
    assert!(!never_hosted.advance_inrou_ledger_height(&never_hosted.state.view())?);

    fs::write(&record, b"not a record")?;
    assert!(
        at_height(5).is_err(),
        "an unknown height permits no removal"
    );
    Ok(())
}

/// Adds another admitted Inrou service, without a replica on this host.
#[cfg(unix)]
fn insert_second_inrou_service(
    manager: &mut SoracloudRuntimeManager,
    bundle: &SoraDeploymentBundleV1,
    change: impl FnOnce(&mut SoraServiceDeploymentStateV1),
) -> Result<String> {
    let mut second = bundle.clone();
    second.service.service_name = "second_service".parse()?;
    second.validate_for_admission()?;
    let mut deployment = sample_deployment_state(&second);
    change(&mut deployment);
    let world = &mut Arc::get_mut(&mut manager.state)
        .expect("unique test state")
        .world;
    insert_service_revision_fixture(world, &second);
    insert_service_deployment_fixture(world, &second, deployment);
    Ok(second.service.service_name.to_string())
}

#[cfg(unix)]
#[test]
fn a_contradictory_ledger_row_fails_only_its_own_service() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let (mut manager, bundle) =
        serving_host_fixture(&temp, Arc::new(RecordingRuntimeMutationSink::default()))?;
    reconcile_replica(&manager, &bundle)?;
    let order = manager.launch_orders.lock().pop().expect("launch order");
    let endpoint = HealthEndpoint::start()?;
    let child_pid = insert_worker(&manager, &order, &endpoint, None)?;
    let second = insert_second_inrou_service(&mut manager, &bundle, |_| ())?;
    let prepared = manager.runtime_reconcile_plan(&manager.state.view(), true)?;
    assert!(prepared.snapshot.services.contains_key(&second));
    assert!(prepared.snapshot.service_failures.is_empty());

    // Change only the row so the prepared plan still passes the block identity check.
    insert_second_inrou_service(&mut manager, &bundle, |deployment| {
        deployment.current_service_manifest_hash = Hash::new(b"another manifest");
    })?;

    let view = manager.state.view();
    let stale = manager
        .reconcile_hosted_http_workers(&view, &prepared.snapshot)
        .expect_err("a prepared plan must still match its authoritative deployment");
    assert!(
        stale.to_string().contains(&format!(
            "validate authoritative Inrou deployment `{second}`"
        )),
        "{stale:#}"
    );

    // A fresh projection checks the active bundle before it creates the service plan.
    let plan = manager.runtime_reconcile_plan(&view, true)?;
    assert_eq!(plan.targets.len(), 1);
    assert_eq!(plan.targets[0].reporter, order.reporter);
    assert_eq!(
        plan.snapshot.service_failures.keys().collect::<Vec<_>>(),
        [&second]
    );
    let reason = &plan.snapshot.service_failures[&second];
    assert!(
        reason.contains(&format!(
            "validate active bundle binding for service `{second}`"
        )),
        "{reason}"
    );
    assert!(!plan.snapshot.services.contains_key(&second));
    manager.reconcile_hosted_http_workers(&view, &plan.snapshot)?;
    manager.submit_http_service_runtime_state_updates(&view, &plan.snapshot)?;
    let workers = manager.hosted_http_workers.lock();
    assert_eq!(workers.keys().collect::<Vec<_>>(), [&order.reporter]);
    assert!(workers[&order.reporter].lock().is_running());
    drop(workers);
    assert!(process_runs(child_pid)?);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_contradictory_usage_counter_fails_only_its_own_service() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let sink = Arc::new(RecordingRuntimeMutationSink::default());
    let (mut manager, bundle) = serving_host_fixture(&temp, Arc::clone(&sink))?;
    reconcile_replica(&manager, &bundle)?;
    let order = manager.launch_orders.lock().pop().expect("launch order");
    let endpoint = HealthEndpoint::start()?;
    let child_pid = insert_worker(&manager, &order, &endpoint, None)?;
    let second = insert_second_inrou_service(&mut manager, &bundle, |_| ())?;
    let service = bundle.service.service_name.to_string();
    // The ledger has never admitted these reporters, so their usage cannot be explained.
    let retired = |service_name: &str| -> HostedHttpReporterKey {
        (
            service_name.to_owned(),
            "2026.01.0".to_owned(),
            1,
            1,
            1,
            Hash::new(b"placement-1").to_string(),
        )
    };
    let pass = |manager: &SoracloudRuntimeManager| -> Result<()> {
        let view = manager.state.view();
        let plan = manager.runtime_reconcile_plan(&view, true)?;
        manager.launch_orders.lock().clear();
        manager.reconcile_hosted_http_workers(&view, &plan.snapshot)
    };
    let failed = |manager: &SoracloudRuntimeManager| {
        manager
            .failures
            .lock()
            .services
            .keys()
            .cloned()
            .collect::<Vec<_>>()
    };

    manager
        .inrou_replica_egress_accounting
        .lock()
        .insert(retired(&second), PortableVmEgressAccounting::new(5));
    for _ in 0..2 {
        pass(&manager)?;
        assert_eq!(failed(&manager), [second.clone()]);
        assert!(process_runs(child_pid)?);
    }

    manager
        .inrou_replica_egress_accounting
        .lock()
        .insert(retired(&service), PortableVmEgressAccounting::new(5));
    for _ in 0..2 {
        pass(&manager)?;
        assert!(failed(&manager).contains(&service));
        assert!(manager.hosted_http_workers.lock().is_empty());
        assert!(!process_runs(child_pid)?);
        assert!(manager.launch_orders.lock().is_empty());
        let reporters = manager.inrou_replica_egress_accounting.lock();
        assert!(reporters.contains_key(&retired(&service)));
        assert!(reporters.contains_key(&order.reporter));
    }
    assert!(
        sink.submitted_service_lease_usage()
            .iter()
            .all(|report| !report.finalize_reporter),
        "the reporters of a failed service stay open"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_shutdown_ends_the_preparation_of_a_pass_without_a_failure() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let sink = Arc::new(RecordingRuntimeMutationSink::default());
    let (mut manager, _bundle) = inrou_handoff_fixture(&temp, Arc::clone(&sink))?;
    // A started host withdraws its plans if the VM is unavailable during shutdown.
    manager.inrou_startup_checked_config = Some(manager.config.clone());
    fs::create_dir_all(manager.artifacts_root())?;
    manager.shutdown_signal.send();
    let view = manager.state.view();
    let prepared = manager.runtime_reconcile_plan(&view, true)?;
    assert_eq!(prepared.targets.len(), 1);
    manager.hydrate_missing_artifacts(&view, &prepared.snapshot)?;
    drop(view);
    assert!(fs::read_dir(manager.artifacts_root())?.next().is_none());
    assert_eq!(manager.failures.lock().count(), 0);

    let published = Arc::clone(&manager.snapshot.read());
    manager.reconcile_once()?;
    assert_eq!(manager.failures.lock().count(), 0);
    assert_eq!(
        *manager.snapshot.read(),
        published,
        "the shutdown unpublishes the guests"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_shutdown_ends_a_pass_that_is_checking_its_artifact_cache() -> Result<()> {
    let temp = canonical_runtime_fixture_tempdir()?;
    let sink = Arc::new(RecordingRuntimeMutationSink::default());
    let (mut manager, _bundle) = serving_host_fixture(&temp, Arc::clone(&sink))?;
    // A started host withdraws its plans if the VM is unavailable during shutdown.
    manager.inrou_startup_checked_config = Some(manager.config.clone());
    let cached = |manager: &SoracloudRuntimeManager| -> Result<bool> {
        let plan = manager.runtime_reconcile_plan(&manager.state.view(), true)?;
        Ok(plan
            .snapshot
            .services
            .values()
            .flat_map(BTreeMap::values)
            .flat_map(|service| &service.artifacts)
            .all(|artifact| artifact.available_locally))
    };
    let prepared = manager.runtime_reconcile_plan(&manager.state.view(), true)?;
    assert!(cached(&manager)?);
    manager.shutdown_signal.send();
    assert!(
        !cached(&manager)?,
        "no cached file is hashed after the signal"
    );

    // Neither step acts on a plan that misses what the cache holds.
    let published = Arc::clone(&manager.snapshot.read());
    let targets = prepared.targets.clone();
    assert!(!manager.publish_reconciled_runtime(&targets, true)?);
    let mut outdated = prepared;
    outdated.snapshot.observed_height += 1;
    assert!(
        manager
            .reconcile_hydrated_workers(outdated, true)?
            .is_none()
    );
    manager.reconcile_once()?;
    assert_eq!(manager.failures.lock().count(), 0);
    assert_eq!(*manager.snapshot.read(), published);
    assert!(sink.submitted_inrou_replica_runtime_states().is_empty());
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_replaced_program_file_is_named_before_a_launch_is_tried() -> Result<()> {
    for (target, removed) in [
        ("/usr/bin/iroha3d", false),
        ("/usr/bin/iroha3d (deleted)", true),
        ("/usr/bin (deleted)/iroha3d", false),
    ] {
        assert_eq!(names_a_removed_file(Path::new(target)), removed, "{target}");
    }
    assert!(INROU_PROGRAM_REPLACED.contains("restart the daemon to host again"));

    let temp = canonical_runtime_fixture_tempdir()?;
    let (manager, bundle) =
        serving_host_fixture(&temp, Arc::new(RecordingRuntimeMutationSink::default()))?;
    reconcile_replica(&manager, &bundle)?;
    let order = manager.launch_orders.lock().pop().expect("launch order");
    let endpoint = HealthEndpoint::start()?;
    let child_pid = insert_worker(&manager, &order, &endpoint, None)?;
    manager.failures.lock().hosting(INROU_PROGRAM_REPLACED);
    let serving = reconcile_replica(&manager, &bundle)?;
    assert_eq!(serving.health_status, SoraServiceHealthStatusV1::Healthy);
    assert_eq!(serving.pid, Some(child_pid), "a running guest continues");

    let worker = manager
        .hosted_http_workers
        .lock()
        .remove(&order.reporter)
        .expect("serving worker");
    worker.lock().stop()?;
    let refused = reconcile_replica(&manager, &bundle)?;
    assert_eq!(refused.health_status, SoraServiceHealthStatusV1::Degraded);
    assert_eq!(refused.last_error.as_deref(), Some(INROU_PROGRAM_REPLACED));
    assert!(manager.launch_orders.lock().is_empty());

    let mut failures = LocalFailures::default();
    failures.maintenance(&eyre::eyre!("a full disk"));
    assert_eq!(failures.node_reason().as_deref(), Some("a full disk"));
    failures.hosting(INROU_PROGRAM_REPLACED);
    failures.hosting("a later reason");
    assert_eq!(
        failures.node_reason().as_deref(),
        Some(INROU_PROGRAM_REPLACED)
    );
    Ok(())
}
