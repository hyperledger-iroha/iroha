#[cfg(test)]
mod post_genesis_liveness_tests {
    use super::*;
    use tokio::sync::broadcast;
    #[tokio::test]
    async fn detects_none_when_timer_expires() {
        let (_tx, rx) = broadcast::channel(4);
        assert!(
            detect_peer_termination(rx, Duration::from_millis(25))
                .await
                .is_none()
        );
    }
    #[tokio::test]
    async fn detects_killed_event() {
        let (tx, rx) = broadcast::channel(4);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            let _ = tx.send(PeerLifecycleEvent::Killed);
        });
        assert_eq!(
            detect_peer_termination(rx, Duration::from_secs(1)).await,
            Some(TerminationKind::Killed)
        );
    }
    #[test]
    fn advances_next_height_for_each_block() {
        let mut block_height = BlockHeight {
            total: 1,
            non_empty: 1,
        };
        let mut next_height = block_height.total.checked_add(1).expect("setup overflow");
        advance_block_height(&mut block_height, &mut next_height, 2, false);
        advance_block_height(&mut block_height, &mut next_height, 3, true);
        assert_eq!(block_height.total, 3);
        assert_eq!(block_height.non_empty, 2);
        assert_eq!(next_height, 4);
    }
}
#[cfg(test)]
mod start_event_tests {
    use super::*;
    use tokio::sync::broadcast;
    #[tokio::test]
    async fn waits_until_server_started_event() {
        let (tx, rx) = broadcast::channel(4);
        tokio::spawn(async move {
            let _ = tx.send(PeerLifecycleEvent::Spawned);
            let _ = tx.send(PeerLifecycleEvent::BlockApplied { height: 1 });
            let _ = tx.send(PeerLifecycleEvent::ServerStarted);
        });
        let event = wait_for_start_event(rx).await;
        assert!(matches!(event, Some(PeerLifecycleEvent::ServerStarted)));
    }
    #[test]
    fn storage_fallback_requires_bootstrap_grace_running_and_block_1() {
        let grace = START_CHECKED_STORAGE_FALLBACK_GRACE;
        assert!(!start_checked_storage_fallback_ready(
            false, grace, true, true
        ));
        assert!(!start_checked_storage_fallback_ready(
            true,
            grace.saturating_sub(Duration::from_millis(1)),
            true,
            true
        ));
        assert!(!start_checked_storage_fallback_ready(
            true, grace, false, true
        ));
        assert!(!start_checked_storage_fallback_ready(
            true, grace, true, false
        ));
    }
    #[test]
    fn storage_fallback_allows_ready_bootstrap_peer() {
        assert!(start_checked_storage_fallback_ready(
            true,
            START_CHECKED_STORAGE_FALLBACK_GRACE,
            true,
            true
        ));
    }
}
#[cfg(test)]
mod diagnostics_tests {
    use super::*;
    use tempfile::tempdir;
    #[test]
    fn snapshot_dir_entries_are_sorted_and_truncated() {
        let dir = tempdir().expect("tempdir");
        for name in ["z", "a", "c", "b", "y", "x"] {
            let path = dir.path().join(name);
            std::fs::write(path, name).expect("create file");
        }
        let entries = snapshot_dir_entries(dir.path(), 3);
        assert_eq!(entries[0], "a");
        assert_eq!(entries[1], "b");
        assert_eq!(entries[2], "c");
        assert!(
            entries.last().unwrap().starts_with("(+"),
            "should include truncation marker"
        );
    }
    #[test]
    fn snapshot_snippet_keeps_short_strings_intact() {
        let message = "ok";
        assert_eq!(snapshot_snippet(message), message);
    }
    #[test]
    fn snapshot_snippet_truncates_and_marks_long_messages() {
        let message = "a".repeat(SNAPSHOT_MESSAGE_SNIPPET_MAX_CHARS + 5);
        let snippet = snapshot_snippet(&message);
        assert_eq!(
            snippet.len(),
            SNAPSHOT_MESSAGE_SNIPPET_MAX_CHARS + '…'.len_utf8()
        );
        assert!(
            snippet.ends_with('…'),
            "snippet should mark truncation with an ellipsis"
        );
    }
    #[test]
    fn storage_snapshot_detects_existing_pipeline_entries() {
        let dir = tempdir().expect("tempdir");
        let storage = dir.path().join("storage");
        let blocks = storage.join("blocks").join("lane_000_default");
        let pipeline = blocks.join("pipeline");
        std::fs::create_dir_all(&pipeline).expect("pipeline dir");
        std::fs::create_dir_all(&blocks).expect("block dir");
        std::fs::write(pipeline.join(PIPELINE_SIDECARS_DATA_FILE), b"genesis")
            .expect("pipeline data file");
        std::fs::write(
            pipeline.join(PIPELINE_SIDECARS_INDEX_FILE),
            vec![0u8; PIPELINE_INDEX_ENTRY_SIZE_U64 as usize],
        )
        .expect("pipeline index file");
        let snapshot = PeerStorageSnapshot::capture(storage.clone(), true);
        assert!(snapshot.store_exists);
        assert!(snapshot.has_block_1_artifact);
        assert!(
            snapshot
                .pipeline_entries
                .iter()
                .any(|entry| entry == PIPELINE_SIDECARS_DATA_FILE),
            "expected pipeline snapshot to include sidecar data file"
        );
    }
}
#[cfg(test)]
mod shutdown_tests {
    use super::*;
    use iroha_fs::{ProcessCommand as Command, ProcessStdio as Stdio};
    use tempfile::tempdir;
    use tokio::fs::File;
    use tokio::io::{AsyncWriteExt, duplex};

    const SHUTDOWN_FIXTURE_MODE: &str = "IROHA_TEST_PEER_SHUTDOWN_CHILD";

    // Spawn this compiled Rust test executable, so native race controls never depend on sh.
    fn shutdown_fixture_command(mode: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().expect("current test executable"))
            .expect("absolute fixture executable");
        let (_, module) = module_path!().split_once("::").expect("test module path");
        command
            .arg("--ignored")
            .arg("--exact")
            .arg(format!("{module}::peer_shutdown_child_fixture"))
            .arg("--nocapture")
            .env(SHUTDOWN_FIXTURE_MODE, mode)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        command
    }

    #[tokio::test]
    #[ignore = "subprocess fixture invoked by the peer shutdown tests"]
    async fn peer_shutdown_child_fixture() {
        let mode = std::env::var(SHUTDOWN_FIXTURE_MODE).expect("parent supplies shutdown mode");
        if mode == "exit" {
            return;
        }
        use std::io::Write as _;
        if mode == "stdout-failure" {
            println!("\npeer-shutdown-ready");
            println!(
                "ERROR irohad: Panic occurred, shutting down Iroha gracefully... private context"
            );
            std::io::stdout().flush().expect("flush only stdout");
            std::process::exit(101);
        }
        #[cfg(unix)]
        if matches!(mode.as_str(), "drain-term" | "ignore-term") {
            use tokio::signal::unix::{SignalKind, signal};
            let mut term = signal(SignalKind::terminate()).expect("install TERM handler");
            let mut quit = signal(SignalKind::quit()).expect("install QUIT handler");
            println!("\npeer-shutdown-ready");
            std::io::stdout().flush().expect("flush ready");
            term.recv().await.expect("original TERM signal");
            println!("peer-shutdown-term");
            std::io::stdout().flush().expect("flush TERM receipt");
            // A validator draining workers during a full committee restart can
            // take more than 18 seconds to exit even after receiving SIGTERM.
            let drain_seconds = if mode == "drain-term" { 20 } else { 120 };
            tokio::select! {
                _ = quit.recv() => panic!("validator shutdown requested a core dump"),
                _ = tokio::time::sleep(Duration::from_secs(drain_seconds)) => {}
            }
            return;
        }
        assert!(matches!(mode.as_str(), "eof" | "eof-failed" | "ignore-eof"));
        let mut output = std::io::stdout().lock();
        output.write_all(b"\npeer-shutdown-ready\n").expect("ready");
        output.flush().expect("flush ready");
        std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink())
            .expect("read original input to EOF");
        output
            .write_all(b"peer-shutdown-eof\n")
            .expect("EOF receipt");
        output.flush().expect("flush EOF receipt");
        if mode == "eof-failed" {
            std::process::exit(23);
        }
        if mode == "ignore-eof" {
            std::thread::sleep(Duration::from_secs(60));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn shutdown_waits_for_a_draining_validator_after_sigterm() {
        use tokio::io::AsyncReadExt as _;
        let (mut peer, mut output, _fatal_tx) = native_shutdown_fixture("drain-term").await;
        let mut events = peer.events.subscribe();
        let status = peer.shutdown_or_kill().await.expect("reap draining peer");
        assert!(
            status.success(),
            "validator must finish its original drain: {status:?}"
        );
        assert!(matches!(
            events.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
        let mut receipt = String::new();
        output
            .read_to_string(&mut receipt)
            .await
            .expect("signal receipt");
        assert!(receipt.contains("peer-shutdown-term"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn shutdown_reaps_an_unresponsive_validator_without_requesting_a_core_dump() {
        use std::os::unix::process::ExitStatusExt as _;
        use tokio::io::AsyncReadExt as _;
        let (peer, mut output, _fatal_tx) = native_shutdown_fixture("ignore-term").await;
        let mut events = peer.events.subscribe();
        let (request, shutdown) = oneshot::channel();
        request.send(()).expect("request peer shutdown");
        peer.monitor(shutdown)
            .await
            .expect("reap unresponsive peer");
        assert!(matches!(events.try_recv(), Ok(PeerLifecycleEvent::Killed)));
        let PeerLifecycleEvent::Terminated { status } =
            events.try_recv().expect("original terminal observation")
        else {
            panic!("missing original exit status");
        };
        assert_eq!(status.signal(), Some(nix::libc::SIGKILL));
        let mut receipt = String::new();
        output
            .read_to_string(&mut receipt)
            .await
            .expect("signal receipt");
        assert!(receipt.contains("peer-shutdown-term"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn signal_errors_preserve_the_original_exit_and_only_esrch_waits_for_it() {
        use nix::errno::Errno;

        let (mut peer, _output, _fatal) = native_shutdown_fixture("eof-failed").await;
        let mut events = peer.events.subscribe();
        let input = peer.child.stdin.take().expect("retain the original input");
        let short = Duration::from_millis(50);
        let denied = peer
            .observe_term_race(Err(Errno::EPERM), short)
            .await
            .unwrap_err();
        assert_eq!(denied.downcast_ref::<Errno>(), Some(&Errno::EPERM));
        let denied = peer
            .observe_forced_shutdown(Err(std::io::Error::from_raw_os_error(nix::libc::EPERM)))
            .await
            .unwrap_err();
        assert_eq!(
            denied
                .downcast_ref::<std::io::Error>()
                .unwrap()
                .raw_os_error(),
            Some(nix::libc::EPERM)
        );

        let pending = peer
            .observe_term_race(Err(Errno::ESRCH), short)
            .await
            .unwrap_err();
        assert!(
            pending
                .downcast_ref::<tokio::time::error::Elapsed>()
                .is_some()
        );
        assert!(
            peer.child
                .try_wait()
                .expect("poll original child")
                .is_none()
        );
        let observed = peer.observe_term_race(Err(Errno::ESRCH), Duration::from_secs(10));
        tokio::pin!(observed);
        assert!(timeout(short, &mut observed).await.is_err());
        drop(input);
        let status = observed
            .await
            .unwrap()
            .expect("ESRCH must observe the original");
        assert_eq!(status.code(), Some(23));
        assert!(matches!(
            events.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn failed_forced_signal_preserves_a_racing_terminal_without_a_killed_event() {
        let (mut peer, _output, _fatal) = native_shutdown_fixture("eof-failed").await;
        let mut events = peer.events.subscribe();
        // Waiting on this original closes stdin and observes its nonzero exit.
        let status = peer
            .observe_forced_shutdown(Err(std::io::Error::from_raw_os_error(nix::libc::ESRCH)))
            .await
            .expect("bound the original wait after ESRCH");
        assert_eq!(status.code(), Some(23));
        let observed = peer
            .observe_forced_shutdown(Err(std::io::Error::from_raw_os_error(nix::libc::EPERM)))
            .await
            .expect("independently observed terminal");
        assert_eq!(observed, status);
        assert!(matches!(
            events.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
    }
    #[tokio::test]
    async fn shutdown_treats_already_exited_child_as_graceful_completion() {
        let mut child = shutdown_fixture_command("exit")
            .spawn()
            .and_then(ResolvedAsyncChild::from_development_child)
            .expect("spawn compiled short-lived child");
        #[cfg(windows)]
        let shutdown_input = child.stdin.take();
        let status = timeout(Duration::from_secs(10), child.wait())
            .await
            .expect("short-lived child exit deadline")
            .expect("short-lived child wait");
        assert!(status.success());
        let (events, _rx) = broadcast::channel(4);
        let (block_height, _rx) = watch::channel(None);
        let (_fatal_tx, fatal_rx) = watch::channel(false);
        let mut peer_exit = PeerExit {
            child,
            #[cfg(windows)]
            shutdown_input,
            span: tracing::Span::none(),
            is_running: Arc::new(AtomicBool::new(true)),
            is_normal_shutdown_started: Arc::new(AtomicBool::new(false)),
            events,
            block_height,
            fatal_rx,
            stderr_log_ready: Arc::new(Notify::new()),
            stdout_exit: Arc::default(),
            stderr_live: Arc::new(StdMutex::new(LiveStderrState::default())),
        };
        let status = peer_exit
            .shutdown_or_kill()
            .await
            .expect("already-exited child should be handled cleanly");
        assert!(
            status.success(),
            "expected successful exit status, got {status:?}"
        );
    }
    #[tokio::test]
    async fn monitor_handles_shutdown_race_after_child_already_exited() {
        let mut child = shutdown_fixture_command("exit")
            .spawn()
            .and_then(ResolvedAsyncChild::from_development_child)
            .expect("spawn compiled short-lived child");
        #[cfg(windows)]
        let shutdown_input = child.stdin.take();
        let status = timeout(Duration::from_secs(10), child.wait())
            .await
            .expect("short-lived child exit deadline")
            .expect("short-lived child wait");
        assert!(status.success());
        let (events, _rx) = broadcast::channel(4);
        let (block_height, _rx) = watch::channel(None);
        let (_fatal_tx, fatal_rx) = watch::channel(false);
        let stderr_log_ready = Arc::new(Notify::new());
        let peer_exit = PeerExit {
            child,
            #[cfg(windows)]
            shutdown_input,
            span: tracing::Span::none(),
            is_running: Arc::new(AtomicBool::new(true)),
            is_normal_shutdown_started: Arc::new(AtomicBool::new(false)),
            events,
            block_height,
            fatal_rx,
            stderr_log_ready: Arc::clone(&stderr_log_ready),
            stdout_exit: Arc::default(),
            stderr_live: Arc::new(StdMutex::new(LiveStderrState::default())),
        };
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            stderr_log_ready.notify_waiters();
        });
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        shutdown_tx
            .send(())
            .expect("shutdown signal should be delivered");
        tokio::time::timeout(Duration::from_secs(1), peer_exit.monitor(shutdown_rx))
            .await
            .expect("peer monitor should complete")
            .expect("already-exited child should be treated as graceful during shutdown race");
    }
    #[cfg(any(unix, windows))]
    async fn native_shutdown_fixture(
        mode: &str,
    ) -> (
        PeerExit,
        tokio::io::BufReader<tokio::process::ChildStdout>,
        watch::Sender<bool>,
    ) {
        use tokio::io::AsyncBufReadExt as _;
        let mut command = shutdown_fixture_command(mode);
        command.stdout(Stdio::piped());
        let mut child = command
            .spawn()
            .and_then(ResolvedAsyncChild::from_development_child)
            .expect("spawn native shutdown child");
        #[cfg(windows)]
        let shutdown_input = Some(child.stdin.take().expect("original stdin writer"));
        let mut output = tokio::io::BufReader::new(child.stdout.take().expect("child stdout"));
        timeout(Duration::from_secs(10), async {
            loop {
                let mut line = String::new();
                assert_ne!(output.read_line(&mut line).await.expect("read ready"), 0);
                if line.trim_end() == "peer-shutdown-ready" {
                    break;
                }
            }
        })
        .await
        .expect("native child readiness");
        let (events, _rx) = broadcast::channel(4);
        let (block_height, _rx) = watch::channel(None);
        let (fatal_tx, fatal_rx) = watch::channel(false);
        let stderr_log_ready = Arc::new(Notify::new());
        stderr_log_ready.notify_one();
        let peer = PeerExit {
            child,
            #[cfg(windows)]
            shutdown_input,
            span: tracing::Span::none(),
            is_running: Arc::new(AtomicBool::new(true)),
            is_normal_shutdown_started: Arc::new(AtomicBool::new(false)),
            events,
            block_height,
            fatal_rx,
            stderr_log_ready,
            stdout_exit: Arc::default(),
            stderr_live: Arc::new(StdMutex::new(LiveStderrState::default())),
        };
        if mode != "stdout-failure" {
            peer.stdout_exit.ready.notify_one();
        }
        (peer, output, fatal_tx)
    }

    #[test]
    fn stdout_failure_markers_keep_only_the_first_known_label_per_boot() {
        for (message, label) in [
            (
                "Panic occurred, shutting down Iroha gracefully...",
                "panic_shutdown",
            ),
            (
                "Some task panicked, shutting down everything...",
                "supervisor_panic",
            ),
            (
                "Some task exited unexpectedly, shutting down everything...",
                "supervisor_unexpected_exit",
            ),
            ("sumeragi: the instance halted", "sumeragi_instance_halted"),
            (
                "sumeragi driver thread stopped; the instance stops",
                "sumeragi_worker_stopped",
            ),
            (
                "sumeragi: a worker stopped and the instance with it; a restart recovers",
                "sumeragi_worker_stopped",
            ),
            ("Torii failed to terminate gracefully", "torii_failure"),
        ] {
            let exit = PeerExitStdout::default();
            exit.observe("ERROR private details");
            exit.observe("WARN Panic occurred with shutdown suppression active");
            exit.observe(&format!("WARN {message} private details"));
            assert!(exit.marker.get().is_none());
            exit.observe(&format!("ERROR {message} private details"));
            exit.observe("ERROR Some task exited unexpectedly, shutting down everything...");
            exit.observe("ERROR Some task panicked, shutting down everything...");
            assert_eq!(exit.marker.get().copied(), Some(label));
        }
    }

    #[cfg(any(unix, windows))]
    #[tokio::test]
    async fn unsuccessful_peer_drains_stdout_even_with_empty_stderr() {
        let (peer, output, _fatal_tx) = native_shutdown_fixture("stdout-failure").await;
        let mut events = peer.events.subscribe();
        peer.stderr_live.lock().expect("live logs").reset(2);
        let observed = Arc::clone(&peer.stdout_exit);
        let running = Arc::clone(&peer.is_running);
        let fatal = peer.fatal_rx.clone();
        let directory = tempdir().expect("log directory");
        let log = File::create(directory.path().join("stdout"))
            .await
            .expect("stdout");
        let (_tx, rx) = oneshot::channel();
        let monitor = peer.monitor(rx);
        let drain = async {
            drain_log_lines(
                output,
                log,
                fatal,
                running,
                |line| observed.observe(line),
                Some(Arc::clone(&observed.ready)),
                "stdout",
            )
            .await;
        };
        let (result, ()) = tokio::join!(biased; monitor, drain);
        result.expect("observe original process");
        let PeerLifecycleEvent::Terminated { status } = events.try_recv().expect("terminal status")
        else {
            panic!("expected a terminal observation")
        };
        assert_eq!(status.code(), Some(101));
        assert_eq!(observed.marker.get().copied(), Some("panic_shutdown"));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn native_shutdown_closes_original_input_and_waits_for_clean_exit() {
        use tokio::io::AsyncReadExt as _;
        let (mut peer, mut output, _fatal_tx) = native_shutdown_fixture("eof").await;
        assert!(peer.child.try_wait().expect("child is live").is_none());
        assert!(peer.shutdown_input.is_some());
        let status = timeout(Duration::from_secs(3), peer.shutdown_or_kill())
            .await
            .expect("EOF must finish before the force-kill deadline")
            .expect("graceful EOF shutdown");
        assert!(
            status.success(),
            "graceful handler must complete: {status:?}"
        );
        assert!(peer.shutdown_input.is_none());
        let mut receipt = String::new();
        output
            .read_to_string(&mut receipt)
            .await
            .expect("EOF receipt");
        assert!(receipt.contains("peer-shutdown-eof"));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn native_monitor_retains_input_until_shutdown_is_requested() {
        use tokio::io::AsyncReadExt as _;
        let (peer, mut output, _fatal_tx) = native_shutdown_fixture("eof").await;
        let running = Arc::clone(&peer.is_running);
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let monitor = peer.monitor(shutdown_rx);
        tokio::pin!(monitor);
        assert!(
            timeout(Duration::from_millis(100), &mut monitor)
                .await
                .is_err(),
            "ordinary Child::wait must not close the supervisor's original input"
        );
        assert!(running.load(Ordering::Relaxed));
        shutdown_tx.send(()).expect("request shutdown");
        timeout(Duration::from_secs(3), monitor)
            .await
            .expect("native monitor exits after EOF")
            .expect("native monitor succeeds");
        assert!(!running.load(Ordering::Relaxed));
        let mut receipt = String::new();
        output
            .read_to_string(&mut receipt)
            .await
            .expect("EOF receipt");
        assert!(receipt.contains("peer-shutdown-eof"));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn native_shutdown_escalates_only_after_unresponsive_eof_child() {
        use tokio::io::AsyncReadExt as _;
        let (mut peer, mut output, _fatal_tx) = native_shutdown_fixture("ignore-eof").await;
        let mut events = peer.events.subscribe();
        let started = Instant::now();
        let status = timeout(PEER_SHUTDOWN_TIMEOUT, peer.shutdown_or_kill())
            .await
            .expect("bounded forced shutdown")
            .expect("forced child exit is reaped");
        assert!(started.elapsed() >= PEER_GRACEFUL_EXIT_TIMEOUT);
        assert!(matches!(events.try_recv(), Ok(PeerLifecycleEvent::Killed)));
        assert!(
            !status.success(),
            "unresponsive child must not claim clean shutdown"
        );
        assert!(peer.shutdown_input.is_none());
        let mut receipt = String::new();
        output
            .read_to_string(&mut receipt)
            .await
            .expect("EOF receipt");
        assert!(
            receipt.contains("peer-shutdown-eof"),
            "EOF precedes escalation"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn task_timeout_leaves_the_live_owner_of_a_stale_diagnostic_pid_untouched() {
        let environment = Environment::new();
        let peer = NetworkPeer::builder().build(&environment);
        let (original, _output, fatal_tx) = native_shutdown_fixture("eof").await;
        let mut terminal = original.events.subscribe();
        let (shutdown, request) = oneshot::channel();
        let mut tasks = JoinSet::new();
        tasks.spawn(async move {
            original
                .monitor(request)
                .await
                .expect("reap original child")
        });
        let event = timeout(Duration::from_secs(10), terminal.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(event, PeerLifecycleEvent::Terminated { status } if status.success()));

        // Model PID reuse deterministically: only our separate, independently owned
        // live fixture is named by the stale diagnostic value in the finished run.
        let (mut sentinel, _output, _fatal) = native_shutdown_fixture("eof").await;
        let input = sentinel.child.stdin.take().expect("keep sentinel alive");
        let (pending, cancelled) = oneshot::channel::<()>();
        tasks.spawn(async move {
            let _retained = pending;
            std::future::pending::<()>().await;
        });
        *peer.run.lock().await = Some(PeerRun {
            tasks,
            shutdown,
            fatal_tx,
            pid: Some(sentinel.child.id().expect("live sentinel")),
            broker_child: None,
            broker_shutdown: None,
        });
        assert!(peer.shutdown_if_started().await);
        assert!(
            cancelled.await.is_err(),
            "outer deadline must abort the pending task"
        );
        assert!(
            sentinel.child.try_wait().unwrap().is_none(),
            "sentinel was signalled"
        );
        drop(input);
        let status = timeout(Duration::from_secs(10), sentinel.child.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(
            status.success(),
            "sentinel must exit cleanly on its own EOF"
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn native_run_config_owns_stdin_lifecycle_after_caller_layers() {
        let environment = Environment::new();
        let peer = NetworkPeer::builder().build(&environment);
        let caller = Table::new().write(["lifecycle", "exit_on_stdin_close"], false);
        let path = peer
            .write_run_config(std::iter::once(Arc::new(caller)), None, None, 1)
            .await
            .expect("write native supervisor config");
        let config: Table = toml::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(
            config["lifecycle"]["exit_on_stdin_close"].as_bool(),
            Some(true),
            "the final node file overrides caller lifecycle layers"
        );
    }

    #[tokio::test]
    async fn reaping_terminated_runs_drains_tasks_before_releasing_lifecycle_ownership() {
        let env = Environment::new();
        let peer = NetworkPeer::builder().build(&env);
        for run_num in 1..=2 {
            let refusal = format!("expected startup refusal {run_num}");
            {
                let mut stderr = peer.stderr_live.lock().expect("stderr lock");
                stderr.reset(run_num);
                stderr.push_line(&refusal);
            }
            let (shutdown_tx, _shutdown_rx) = oneshot::channel();
            let (fatal_tx, mut fatal_rx) = watch::channel(false);
            let (draining_tx, draining_rx) = oneshot::channel();
            let (release_tx, release_rx) = oneshot::channel();
            let drained = Arc::new(AtomicBool::new(false));
            let task_drained = Arc::clone(&drained);
            let mut tasks = JoinSet::new();
            tasks.spawn(async move {
                fatal_rx.changed().await.expect("cleanup wakes the task");
                assert!(*fatal_rx.borrow());
                draining_tx.send(()).expect("report pending drain");
                release_rx.await.expect("release retained task");
                task_drained.store(true, Ordering::Relaxed);
            });
            {
                let mut slot = peer.run.lock().await;
                assert!(slot.is_none(), "the prior run must be fully reaped");
                *slot = Some(PeerRun {
                    tasks,
                    shutdown: shutdown_tx,
                    fatal_tx,
                    // There is no OS child: this models the retained owner after exit.
                    pid: None,
                    #[cfg(unix)]
                    broker_child: None,
                    #[cfg(unix)]
                    broker_shutdown: None,
                });
            }
            peer.is_running.store(false, Ordering::Relaxed);
            assert!(peer.run.lock().await.is_some());
            let cleanup = peer.shutdown_if_started();
            tokio::pin!(cleanup);
            tokio::time::timeout(Duration::from_secs(1), async {
                tokio::select! {
                    _ = &mut cleanup => panic!("cleanup returned before the retained task drained"),
                    started = draining_rx => started.expect("cleanup started draining"),
                }
            })
            .await
            .expect("cleanup must wake retained tasks promptly");
            assert!(
                peer.run.try_lock().is_err(),
                "restart ownership must remain locked until task drainage completes"
            );
            assert!(!drained.load(Ordering::Relaxed));
            release_tx.send(()).expect("complete retained task");
            assert!(
                tokio::time::timeout(Duration::from_secs(1), cleanup)
                    .await
                    .expect("cleanup must finish after task drainage")
            );
            assert!(drained.load(Ordering::Relaxed));
            assert!(!peer.is_running());
            assert!(peer.run.lock().await.is_none());
            assert_eq!(peer.process_id().await, None);
            assert!(
                peer.stderr_preview()
                    .is_some_and(|text| text.contains(&refusal))
            );
            assert!(!peer.shutdown_if_started().await);
        }
    }
    #[tokio::test]
    async fn log_drain_exits_on_shutdown_notify() {
        let dir = tempdir().expect("tempdir");
        let log_path = dir.path().join("stdout.log");
        let file = File::create(&log_path).await.expect("create log file");
        let (mut writer, reader) = duplex(64);
        let (fatal_tx, fatal_rx) = watch::channel(false);
        let is_running = Arc::new(AtomicBool::new(true));
        let handle = tokio::spawn(drain_log_lines(
            reader,
            file,
            fatal_rx,
            is_running.clone(),
            |_| {},
            None,
            "stdout",
        ));
        writer.write_all(b"hello\n").await.expect("write line");
        writer.flush().await.expect("flush");
        is_running.store(false, Ordering::Relaxed);
        let _ = fatal_tx.send(true);
        tokio::time::timeout(Duration::from_secs(1), handle)
            .await
            .expect("log task should exit")
            .expect("log task should not panic");
    }
}
#[cfg(test)]
mod sora_profile_tests {
    use super::*;
    #[test]
    fn sora_profile_detection_defaults_parse_with_bls_keys() {
        let (_peer_directory, _peer, defaults) = sora_profile_runtime_config_fixture(&[]);
        let config =
            iroha_config::parameters::actual::Root::from_toml_source(TomlSource::inline(defaults))
                .expect("sora profile detection defaults should parse");
        assert_eq!(
            config.genesis.expected_hash.to_string(),
            NON_RUNTIME_GENESIS_EXPECTED_HASH_BODY_FOR_CONFIG_PROJECTION,
            "profile detection must use only the marked non-runtime projection sentinel"
        );
        assert_eq!(
            config.streaming.key_material.identity().algorithm(),
            iroha_crypto::Algorithm::Ed25519
        );
        let trusted = config.common.trusted_peers.value();
        let myself_pk = trusted.myself.id().public_key().clone();
        let pop = trusted
            .pops
            .get(&myself_pk)
            .expect("sora profile default must provide PoP for self");
        iroha_crypto::bls_normal_pop_verify(&myself_pk, pop)
            .expect("sora profile default PoP should verify");
    }
    #[test]
    fn sora_profile_detection_overrides_streaming_identity_keys() {
        let mut streaming = Table::new();
        streaming.insert(
            "identity_public_key".into(),
            Value::String(SORA_PROFILE_BLS_PUBLIC_KEY.to_string()),
        );
        streaming.insert(
            "identity_private_key".into(),
            Value::String(SORA_PROFILE_BLS_PRIVATE_KEY.to_string()),
        );
        let mut layer = Table::new();
        layer.insert("streaming".into(), Value::Table(streaming));
        let (_peer_directory, _peer, merged) = sora_profile_runtime_config_fixture(&[layer]);
        let config =
            iroha_config::parameters::actual::Root::from_toml_source(TomlSource::inline(merged))
                .expect("merged sora profile detection config should parse");
        assert_eq!(
            config.streaming.key_material.identity().algorithm(),
            iroha_crypto::Algorithm::Ed25519
        );
    }
    #[test]
    fn sora_profile_detection_preserves_exact_supplied_pop_roster() {
        let other =
            checked_key_pair_from_seed(b"sora-profile-pop-merge".to_vec(), Algorithm::BlsNormal);
        let other_pop =
            iroha_crypto::bls_normal_pop_prove(other.private_key()).expect("BLS PoP generation");
        let other_pk = other.public_key().to_string();
        let mut pop_entry = Table::new();
        pop_entry.insert("public_key".into(), Value::String(other_pk.clone()));
        pop_entry.insert(
            "pop_hex".into(),
            Value::String(format!("0x{}", hex_lower(&other_pop))),
        );
        let supplied = vec![Value::Table(pop_entry)];
        let mut layer = Table::new();
        layer.insert("trusted_peers_pop".into(), Value::Array(supplied.clone()));
        let merged = merged_sora_profile_detection_config(&[layer]);
        let entries = merged
            .get("trusted_peers_pop")
            .and_then(Value::as_array)
            .expect("trusted_peers_pop array");
        assert_eq!(
            entries, &supplied,
            "profile detection must preserve the exact caller-owned roster without adding a voter"
        );
        iroha_crypto::bls_normal_pop_verify(other.public_key(), &other_pop)
            .expect("the preserved caller PoP remains valid");
    }
    #[test]
    fn sora_profile_detection_is_false_for_defaults() {
        assert!(!config_requires_sora_profile(&[Table::new()]));
    }
    #[test]
    fn sora_profile_detection_allows_empty_nexus_table_without_overrides() {
        let nexus = toml::map::Map::new();
        let mut table = Table::new();
        table.insert("nexus".into(), toml::Value::Table(nexus));
        assert!(!config_requires_sora_profile(&[table]));
    }
    #[test]
    fn sora_profile_detection_flags_nexus_lane_overrides() {
        let mut lane = toml::map::Map::new();
        lane.insert("alias".into(), toml::Value::String("lane0".into()));
        lane.insert("index".into(), toml::Value::Integer(0));
        let mut scheduler = toml::map::Map::new();
        scheduler.insert("teu_capacity".into(), toml::Value::Integer(262_144));
        lane.insert("scheduler".into(), toml::Value::Table(scheduler));
        let mut fusion = toml::map::Map::new();
        fusion.insert("floor_teu".into(), toml::Value::Integer(131_072));
        fusion.insert("exit_teu".into(), toml::Value::Integer(262_144));
        let mut audit = toml::map::Map::new();
        audit.insert("sample_size".into(), toml::Value::Integer(1));
        audit.insert("window_count".into(), toml::Value::Integer(1));
        audit.insert("interval_ms".into(), toml::Value::Integer(60_000));
        let mut da = toml::map::Map::new();
        da.insert("q_in_slot_total".into(), toml::Value::Integer(1));
        da.insert("q_in_slot_per_ds_min".into(), toml::Value::Integer(1));
        da.insert("sample_size_base".into(), toml::Value::Integer(1));
        da.insert("sample_size_max".into(), toml::Value::Integer(1));
        da.insert("threshold_base".into(), toml::Value::Integer(1));
        da.insert("per_attester_shards".into(), toml::Value::Integer(1));
        da.insert("audit".into(), toml::Value::Table(audit));
        let mut nexus = toml::map::Map::new();
        nexus.insert("lane_count".into(), toml::Value::Integer(1));
        nexus.insert(
            "lane_catalog".into(),
            toml::Value::Array(vec![toml::Value::Table(lane)]),
        );
        nexus.insert("fusion".into(), toml::Value::Table(fusion));
        nexus.insert("da".into(), toml::Value::Table(da));
        let mut table = Table::new();
        table.insert("nexus".into(), toml::Value::Table(nexus));
        assert!(config_requires_sora_profile(&[table]));
    }
    #[test]
    fn sora_profile_detection_ignores_default_routing_policy() {
        let mut policy = toml::map::Map::new();
        policy.insert("default_lane".into(), toml::Value::Integer(0));
        policy.insert(
            "default_dataspace".into(),
            toml::Value::String("universal".into()),
        );
        let mut nexus = toml::map::Map::new();
        nexus.insert("routing_policy".into(), toml::Value::Table(policy));
        let mut table = Table::new();
        table.insert("nexus".into(), toml::Value::Table(nexus));
        assert!(!config_requires_sora_profile(&[table]));
    }
    #[test]
    fn raw_nexus_overrides_ignores_default_routing_policy() {
        let mut policy = toml::map::Map::new();
        policy.insert(
            "default_lane".into(),
            toml::Value::Integer(i64::from(
                iroha_config::parameters::defaults::nexus::DEFAULT_ROUTING_LANE_INDEX,
            )),
        );
        policy.insert(
            "default_dataspace".into(),
            toml::Value::String(
                iroha_config::parameters::defaults::nexus::DEFAULT_DATASPACE_ALIAS.to_string(),
            ),
        );
        let mut nexus = toml::map::Map::new();
        nexus.insert("routing_policy".into(), toml::Value::Table(policy));
        let mut table = Table::new();
        table.insert("nexus".into(), toml::Value::Table(nexus));
        assert!(
            !typed_sora_profile_requirements(&table).expect("canonical default routing policy")
        );
    }
}
#[cfg(test)]
mod retry_backoff_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    #[tokio::test]
    async fn retry_with_backoff_for_succeeds_before_timeout() {
        let attempts = AtomicUsize::new(0);
        let result = retry_with_backoff_for(Duration::from_millis(500), || {
            let count = attempts.fetch_add(1, Ordering::Relaxed);
            async move {
                if count < 2 {
                    Err::<usize, ()>(())
                } else {
                    Ok(count)
                }
            }
        })
        .await
        .expect("should not time out");
        assert!(result >= 2);
    }
    #[tokio::test]
    async fn retry_with_backoff_for_times_out() {
        let attempts = AtomicUsize::new(0);
        let result = retry_with_backoff_for(Duration::from_millis(75), || {
            let _ = attempts.fetch_add(1, Ordering::Relaxed);
            async move { Err::<(), ()>(()) }
        })
        .await;
        assert!(result.is_err());
        assert!(attempts.load(Ordering::Relaxed) > 0);
    }
}
