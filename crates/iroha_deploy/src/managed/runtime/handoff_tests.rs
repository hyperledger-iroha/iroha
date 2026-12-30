//! Genuine inherited runtime ownership, pre-session closure and shared startup budget controls.

use super::*;
use iroha_fs::{FileIdentity, FileSnapshot};

const CHILD: &str = "managed::runtime::handoff_tests::inherited_worker_child";

fn budget(deadline: Option<u128>) -> activation::Budget {
    activation::Budget {
        started: Instant::now(),
        timeout: Duration::from_secs(30),
        startup_deadline_ns: deadline,
        utc_ceiling_unix_ms: None,
        cancelled: Arc::new(AtomicBool::new(false)),
        progress: Arc::new(progress::Progress::default()),
    }
}

fn wait_record(directory: &PrivateDirectory, name: &str) {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        match directory.read_optional(name, 1) {
            Ok(Some(bytes)) => {
                assert_eq!(bytes.as_slice(), b"1");
                return;
            }
            Ok(None) => {}
            // The atomic rename is visible just before the publisher closes its write handle.
            #[cfg(windows)]
            Err(error) if error.raw_os_error() == Some(32) => {}
            Err(error) => panic!("cannot read child handshake {name}: {error}"),
        }
        assert!(Instant::now() < end, "child handshake did not arrive");
        thread::sleep(Duration::from_millis(2));
    }
}

fn child_command(directory: &PrivateDirectory, owner: &File, mode: &str) -> Command {
    let log = directory.open_append("handoff-child.log").unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .arg("--exact")
        .arg(CHILD)
        .arg("--nocapture")
        .arg("--test-threads=1")
        .env("IROHA_TEST_HANDOFF_DIRECTORY", directory.path())
        .env("IROHA_TEST_HANDOFF_MODE", mode)
        .stdin(Stdio::from(owner.try_clone().unwrap()))
        .stdout(Stdio::from(log.try_clone().unwrap()))
        .stderr(Stdio::from(log));
    command
}

/// Reap the bounded worker even on a failed observation, then propagate the original panic.
fn observe_child(mut child: Child, observe: impl FnOnce() + std::panic::UnwindSafe) {
    let observed = std::panic::catch_unwind(observe);
    let closed = child.wait();
    if let Err(payload) = observed {
        std::panic::resume_unwind(payload);
    }
    assert!(closed.unwrap().success());
}

#[test]
#[should_panic(expected = "handoff observation failed")]
fn reaping_the_worker_preserves_the_observation_panic() {
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", CHILD])
        .env_remove("IROHA_TEST_HANDOFF_DIRECTORY")
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    observe_child(child, || panic!("handoff observation failed"));
}

#[test]
fn inherited_worker_child() {
    let Some(path) = std::env::var_os("IROHA_TEST_HANDOFF_DIRECTORY") else {
        return;
    };
    let directory = PrivateDirectory::open_exact(std::path::Path::new(&path)).unwrap();
    directory
        .write_atomic("loaded", b"1", PublishMode::CreateNew)
        .unwrap();
    wait_record(&directory, "go");
    let mode = std::env::var("IROHA_TEST_HANDOFF_MODE").unwrap();
    if mode == "expired" || mode == "program-fail" {
        let root = std::env::var_os("IROHA_TEST_HANDOFF_STORE").unwrap();
        let store = ManagedStore::open(std::path::Path::new(&root)).unwrap();
        let deadline: u128 = std::env::var("IROHA_TEST_HANDOFF_DEADLINE")
            .unwrap()
            .parse()
            .unwrap();
        let result = run_worker(&store, "local", Duration::from_secs(30), deadline);
        if mode == "program-fail" {
            assert!(
                matches!(result, Err(Error::Io(error)) if error.kind() == std::io::ErrorKind::NotFound)
            );
        } else {
            assert!(result.is_err());
        }
        let status: ManagedStatus = decode(&directory.read(STATUS, MAX_METADATA).unwrap()).unwrap();
        assert_eq!(status.phase, ManagedPhase::Failed);
        assert_eq!(status.running_peers, 0);
        assert!(
            status
                .failure
                .unwrap()
                .contains("verifying the installed runtime")
        );
        assert!(
            directory
                .read_optional(WORKER, MAX_METADATA)
                .unwrap()
                .is_none()
        );
        for slot in 0..4 {
            assert!(!directory.path().join(format!("peer{slot}.launch")).exists());
        }
    } else {
        let _owner =
            adopt_worker_ownership(&directory, inherited_worker_file().unwrap(), "handoff")
                .unwrap();
        directory
            .write_atomic("admitted", b"1", PublishMode::CreateNew)
            .unwrap();
        wait_record(&directory, "finish");
    }
}

#[test]
fn inherited_runtime_owner_fences_delayed_admission_and_retires_only_the_old_session() {
    let temporary = tempfile::tempdir().unwrap();
    let directory = PrivateDirectory::open_or_create(temporary.path().join("network")).unwrap();
    let operation = store::acquire(&directory, "operation.lock", "handoff").unwrap();
    let owner = store::acquire(&directory, "runtime.lock", "handoff").unwrap();
    let original = FileIdentity::of(&owner).unwrap();
    directory
        .write_atomic(
            WORKER,
            &encode(&WorkerRecord {
                token: "a".repeat(64),
            })
            .unwrap(),
            PublishMode::CreateNew,
        )
        .unwrap();
    directory
        .write_atomic("retained", b"original bytes", PublishMode::CreateNew)
        .unwrap();
    store::clear_worker_session(&directory).unwrap();
    assert!(
        directory
            .read_optional(WORKER, MAX_METADATA)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        directory.read("retained", 64).unwrap().as_slice(),
        b"original bytes"
    );
    assert_eq!(FileIdentity::of(&owner).unwrap(), original);
    let child = child_command(&directory, &owner, "adopt").spawn().unwrap();
    drop(owner);
    // Observe a real loaded child which deliberately has not adopted its stdin yet. The
    // inherited object, rather than a child PID guess or a session record, fences this window.
    observe_child(child, || {
        wait_record(&directory, "loaded");
        assert!(matches!(
            store::acquire(&directory, "runtime.lock", "handoff"),
            Err(Error::Busy(_))
        ));
        assert!(
            directory
                .read_optional(WORKER, MAX_METADATA)
                .unwrap()
                .is_none()
        );
        directory
            .write_atomic("go", b"1", PublishMode::CreateNew)
            .unwrap();
        wait_record(&directory, "admitted");
        assert!(matches!(
            store::acquire(&directory, "runtime.lock", "handoff"),
            Err(Error::Busy(_))
        ));
        directory
            .write_atomic("finish", b"1", PublishMode::CreateNew)
            .unwrap();
    });
    let retry = store::acquire(&directory, "runtime.lock", "handoff").unwrap();
    assert_eq!(FileIdentity::of(&retry).unwrap(), original);
    drop(operation);
}

#[test]
fn wrong_runtime_descriptor_refuses_before_generation_or_failed_status_publication() {
    let temporary = tempfile::tempdir().unwrap();
    let directory = PrivateDirectory::open_or_create(temporary.path().join("network")).unwrap();
    let owner = store::acquire(&directory, "runtime.lock", "handoff").unwrap();
    let original = FileIdentity::of(&owner).unwrap();
    let wrong = directory.open_ownership_lock("another.lock").unwrap();
    assert!(adopt_worker_ownership(&directory, wrong, "handoff").is_err());
    assert!(
        directory
            .read_optional(STATUS, MAX_METADATA)
            .unwrap()
            .is_none()
    );
    assert!(
        directory
            .read_optional(WORKER, MAX_METADATA)
            .unwrap()
            .is_none()
    );
    assert_eq!(FileIdentity::of(&owner).unwrap(), original);
    FileSnapshot::private_journal(&owner).unwrap();
    #[cfg(unix)]
    {
        let path = directory.path().join("runtime.lock");
        let displaced = directory.path().join("displaced.lock");
        std::fs::rename(&path, &displaced).unwrap();
        assert!(adopt_worker_ownership(&directory, owner.try_clone().unwrap(), "handoff").is_err());
        let replacement = directory.open_ownership_lock("runtime.lock").unwrap();
        assert_ne!(FileIdentity::of(&replacement).unwrap(), original);
        assert!(adopt_worker_ownership(&directory, owner.try_clone().unwrap(), "handoff").is_err());
        drop(replacement);
        std::fs::remove_file(&path).unwrap();
        std::fs::rename(&displaced, &path).unwrap();
    }
    #[cfg(windows)]
    assert!(
        std::fs::rename(
            directory.path().join("runtime.lock"),
            directory.path().join("displaced.lock")
        )
        .is_err()
    );
    let admitted =
        adopt_worker_ownership(&directory, owner.try_clone().unwrap(), "handoff").unwrap();
    assert_eq!(FileIdentity::of(&admitted).unwrap(), original);
    drop(admitted);
    drop(owner);
    assert_eq!(
        FileIdentity::of(&store::acquire(&directory, "runtime.lock", "handoff").unwrap()).unwrap(),
        original
    );
}

#[test]
fn delayed_worker_refuses_the_original_expired_budget_and_closes_starting_without_peers() {
    let _resources = super::super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let (store, directory, prepared) =
        super::super::tests::fixture(&temporary.path().join("state"), "local");
    let operation = store::acquire(&directory, "operation.lock", "local").unwrap();
    let owner = store::acquire(&directory, "runtime.lock", "local").unwrap();
    let before = generation::read(&directory).unwrap();
    let initial = ManagedStatus {
        context: prepared.context.clone(),
        phase: ManagedPhase::Starting,
        running_peers: 0,
        failure: None,
        validators: Vec::new(),
    };
    publish(&directory, &initial).unwrap();
    let deadline = startup_deadline(Instant::now(), Duration::from_secs(1)).unwrap();
    let mut command = child_command(&directory, &owner, "expired");
    command
        .env("IROHA_TEST_HANDOFF_STORE", store.root())
        .env("IROHA_TEST_HANDOFF_DEADLINE", deadline.to_string());
    let child = command.spawn().unwrap();
    drop(command);
    drop(owner);
    observe_child(child, || {
        wait_record(&directory, "loaded");
        assert!(matches!(
            store::acquire(&directory, "runtime.lock", "local"),
            Err(Error::Busy(_))
        ));
        while continuous_remaining(deadline).unwrap().is_some() {
            thread::sleep(Duration::from_millis(2));
        }
        directory
            .write_atomic("go", b"1", PublishMode::CreateNew)
            .unwrap();
    });
    let bytes = directory.read("handoff-child.log", MAX_METADATA).unwrap();
    let log = std::str::from_utf8(&bytes).unwrap();
    let elapsed = log
        .split_once("managed_startup component=worker phase=generation_validated elapsed_us=")
        .expect("worker timed generation validation before checking the inherited deadline")
        .1;
    assert!(elapsed.lines().next().unwrap().parse::<u128>().is_ok());
    assert!(!log.contains("phase=programs_verified"));
    let after = generation::read(&directory).unwrap();
    assert_eq!(after.prepared, before.prepared);
    let status: ManagedStatus = decode(&directory.read(STATUS, MAX_METADATA).unwrap()).unwrap();
    assert_eq!(status.context, prepared.context);
    assert_eq!(status.phase, ManagedPhase::Failed);
    assert_eq!(status.running_peers, 0);
    assert!(
        status
            .failure
            .unwrap()
            .starts_with("startup deadline expired")
    );
    store::acquire(&directory, "runtime.lock", "local").unwrap();
    drop(operation);
}

#[test]
fn shared_budget_closes_late_handoffs_and_peer_spawn_while_renewal_remains_independent() {
    let _resources = super::super::native_test_guard();
    let started = Instant::now();
    let deadline = startup_deadline(started, Duration::from_secs(30)).unwrap();
    let mut original = budget(Some(deadline));
    let before = continuous_remaining(deadline).unwrap().unwrap();
    assert!(original.check().unwrap() <= before);
    let observed = Instant::now();
    let derived = original.deadline().unwrap();
    assert!(derived <= observed + before);
    assert!(continuous_remaining(u128::MAX).is_err());
    original.startup_deadline_ns = Some(0);
    assert_eq!(original.check().unwrap_err(), original.progress.deadline());
    let (sender, receiver) = mpsc::sync_channel(1);
    sender.send(Ok(())).unwrap();
    // This is the main loop's real close: a queued success and fresh local Instant cannot
    // override the original frontend's expired shared deadline.
    assert_eq!(original.check().unwrap_err(), original.progress.deadline());
    assert!(matches!(
        observe_readiness(
            &receiver,
            &original.progress,
            original.started,
            original.timeout
        ),
        Some(Ok(()))
    ));
    let temporary = tempfile::tempdir().unwrap();
    let directory = PrivateDirectory::open_or_create(temporary.path().join("network")).unwrap();
    let daemon =
        super::super::program::NativeProgram::capture(&std::env::current_exe().unwrap()).unwrap();
    let mut command = Command::new(daemon.path());
    assert!(spawn_with_launch_fence(&directory, 0, &mut command, &daemon, &original).is_err());
    assert_eq!(directory.read("peer0.launch", 1).unwrap().as_slice(), b"0");
    assert!(budget(None).check().is_ok());
    original.startup_deadline_ns = Some(u128::MAX);
    assert_eq!(
        original.check().unwrap_err(),
        original.progress.unconfirmed()
    );
}

#[test]
fn admitted_worker_closes_native_program_failure_without_creating_a_session_or_peers() {
    let _resources = super::super::native_test_guard();
    let temporary = tempfile::tempdir().unwrap();
    let (store, directory, prepared) =
        super::super::tests::fixture(&temporary.path().join("state"), "local");
    let operation = store::acquire(&directory, "operation.lock", "local").unwrap();
    let owner = store::acquire(&directory, "runtime.lock", "local").unwrap();
    let original = generation::read(&directory).unwrap();
    let mut changed = original.clone();
    changed.daemon.path = temporary.path().join("missing-daemon");
    let manifest = directory.open_child(generation::DIRECTORY).unwrap();
    manifest
        .write_atomic(MANIFEST, &encode(&changed).unwrap(), PublishMode::Replace)
        .unwrap();
    publish(
        &directory,
        &ManagedStatus {
            context: prepared.context.clone(),
            phase: ManagedPhase::Starting,
            running_peers: 0,
            failure: None,
            validators: Vec::new(),
        },
    )
    .unwrap();
    let deadline = startup_deadline(Instant::now(), Duration::from_secs(30)).unwrap();
    let mut command = child_command(&directory, &owner, "program-fail");
    command
        .env("IROHA_TEST_HANDOFF_STORE", store.root())
        .env("IROHA_TEST_HANDOFF_DEADLINE", deadline.to_string());
    let child = command.spawn().unwrap();
    drop(command);
    drop(owner);
    observe_child(child, || {
        wait_record(&directory, "loaded");
        directory
            .write_atomic("go", b"1", PublishMode::CreateNew)
            .unwrap();
    });
    let status: ManagedStatus = decode(&directory.read(STATUS, MAX_METADATA).unwrap()).unwrap();
    assert_eq!(status.context, prepared.context);
    assert_eq!(status.phase, ManagedPhase::Failed);
    assert_eq!(status.running_peers, 0);
    assert!(
        status
            .failure
            .unwrap()
            .starts_with("startup could not be confirmed")
    );
    manifest
        .write_atomic(MANIFEST, &encode(&original).unwrap(), PublishMode::Replace)
        .unwrap();
    assert_eq!(
        generation::read(&directory).unwrap().prepared,
        original.prepared
    );
    store::acquire(&directory, "runtime.lock", "local").unwrap();
    drop(operation);
}

/// Reproduce losing all four first processes after exec, before listener
/// adoption and before any daemon has opened its signing store. A retry
/// against these exact keys must still certify the readiness transaction.
#[test]
#[ignore = "requires installed matching Kagami and iroha3d executables"]
fn installed_interrupted_first_dispatch_reopens_the_same_four_validators() {
    let _resources = crate::managed::native_test_guard();
    let runtime = InstalledRuntime::from_directory(&std::path::PathBuf::from(
        std::env::var_os("IROHA_TEST_RUNTIME_DIRECTORY").expect("installed runtime directory"),
    ))
    .unwrap();
    let temporary = tempfile::tempdir().unwrap();
    let store = ManagedStore::open(&temporary.path().join("managed")).unwrap();
    let request = runtime.localnet_request("local", Duration::from_secs(30));
    let prepared = store.prepare_stopped_fixture(&request).unwrap();
    {
        let directory = store.directory("local").unwrap();
        let _operation = store::acquire(&directory, "operation.lock", "local").unwrap();
        let ownership = store::acquire(&directory, "runtime.lock", "local").unwrap();
        let reservations = LocalnetPorts::reserve_prepared(&prepared).unwrap();
        let retained = generation::read(&directory).unwrap();
        let daemon = program::NativeProgram::matching(&retained.daemon).unwrap();
        assert_eq!(
            preflight::daemon_refusal(
                daemon.path(),
                &prepared.peers[0].config_path,
                &RootKind::Global,
                Instant::now() + request.startup_timeout,
                request.startup_timeout,
            )
            .unwrap(),
            None
        );
        let _sender = listeners::FrontendListeners::bind(&directory).unwrap();
        let endpoint = directory.open_child("startup-listeners").unwrap();
        // A real endpoint and an already elapsed handoff deadline ensure the
        // children fail specifically at listener adoption. Never signal a child.
        let expired = iroha_primitives::time::native_continuous_clock_nanos().unwrap();
        let dispatch = budget(None);
        assert_eq!(prepared.peers.len(), 4);
        thread::scope(|scope| {
            for (index, peer) in prepared.peers.iter().enumerate() {
                let mut command =
                    daemon_command(daemon.path(), &peer.config_path, &RootKind::Global).unwrap();
                command
                    .arg("--managed-listeners")
                    .arg(endpoint.path())
                    .arg("--managed-listener-deadline-ns")
                    .arg(expired.to_string())
                    .stdin(Stdio::from(ownership.try_clone().unwrap()))
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped());
                let child =
                    spawn_with_launch_fence(&directory, index, &mut command, &daemon, &dispatch)
                        .unwrap();
                scope.spawn(move || {
                    let output = child.wait_with_output().unwrap();
                    assert_eq!(output.status.code(), Some(1));
                    assert!(
                        String::from_utf8_lossy(&output.stderr)
                            .contains("native operation I/O deadline elapsed"),
                        "validator {index} did not reach listener expiry"
                    );
                });
            }
        });
        assert_eq!(reservations.reserved_count(), 8);
        for index in 0..4 {
            assert_eq!(
                directory
                    .read(format!("peer{index}.launch"), 1)
                    .unwrap()
                    .as_slice(),
                b"1"
            );
        }
    }
    let started = Instant::now();
    let result = store.up_retained(&request, &prepared.context);
    let elapsed = started.elapsed();
    let stopped = store.down("local").unwrap();
    assert_eq!(stopped.running_peers, 0);
    let ready = result.unwrap();
    assert_eq!(ready.phase, ManagedPhase::Ready);
    assert_eq!(ready.running_peers, 4);
    assert_eq!(ready.context, prepared.context);
    assert_eq!(stopped.phase, ManagedPhase::Stopped);
    assert_eq!(store.prepared("local").unwrap(), prepared);
    assert!(elapsed <= request.startup_timeout);
    assert_eq!(
        LocalnetPorts::reserve_prepared(&prepared)
            .unwrap()
            .reserved_count(),
        8
    );
    eprintln!(
        "MOCHI_INTERRUPTED expired=4 ready=4 stopped=0 rebound=8 elapsed_us={}",
        elapsed.as_micros()
    );
}
