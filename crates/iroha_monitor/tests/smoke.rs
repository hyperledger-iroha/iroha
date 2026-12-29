//! CLI tests against complete Torii status documents and real loopback sockets.
#[path = "attach_render.rs"]
mod attach_render;
#[path = "http_limits.rs"]
mod http_limits;
#[path = "invalid_credentials.rs"]
mod invalid_credentials;
mod support;
use std::{
    io::{self, BufRead, BufReader},
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
fn serial_guard() -> std::sync::MutexGuard<'static, ()> {
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
fn monitor_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_iroha_monitor"))
}
struct StatusStub {
    addr: std::net::SocketAddr,
    // The listener and HTTP task stay live until the process assertion finishes.
    _runtime: tokio::runtime::Runtime,
}
fn serve_stub(app: axum::Router) -> Option<StatusStub> {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let addr = runtime.block_on(async move {
        let listener = match tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await
        {
            Ok(listener) => listener,
            Err(err) => {
                eprintln!("stub bind failed: {err}");
                return None;
            }
        };
        let addr = match listener.local_addr() {
            Ok(addr) => addr,
            Err(err) => {
                eprintln!("stub local addr failed: {err}");
                return None;
            }
        };
        tokio::spawn(async move {
            if let Err(err) = axum::serve(listener, app).await {
                eprintln!("stub server error: {err}");
            }
        });
        Some(addr)
    })?;
    Some(StatusStub {
        addr,
        _runtime: runtime,
    })
}
#[test]
fn status_stub_retains_listener_until_its_owner_drops() {
    let _serial = crate::serial_guard();
    let stub = spawn_status_metrics_stub(Duration::ZERO, 90).expect("local status stub");
    let response = stub._runtime.block_on(async {
        reqwest::get(format!("http://{}/status", stub.addr))
            .await
            .expect("retained runtime serves status")
    });
    assert!(response.status().is_success());
    let addr = stub.addr;
    drop(stub);
    assert!(std::net::TcpStream::connect(addr).is_err());
}
#[test]
fn spawn_lite_smoke_renders_frames() {
    let _serial = crate::serial_guard();
    let stdout = run_headless(&["--spawn-lite", "--peers", "2", "--interval", "200"], 7);
    assert!(
        stdout.contains("[headless]"),
        "expected headless summary in stdout, got: {}",
        stdout.chars().take(200).collect::<String>()
    );
    assert!(
        stdout.contains("[headless] DEMO") && stdout.contains("telemetry online"),
        "expected startup or recovery activity in stdout, got: {}",
        stdout.chars().take(300).collect::<String>()
    );
}
#[test]
fn redirected_run_skips_audio_even_with_an_explicit_player() {
    let _serial = crate::serial_guard();
    // Opening the player would fail the run before the first observation.
    let output = run_headless(
        &[
            "--spawn-lite",
            "--intro",
            "--midi-player",
            "./nonexistent-monitor-test-player",
            "--midi-file",
            "ignored.mid",
        ],
        1,
    );
    assert!(output.starts_with("[headless] DEMO"), "{output}");
}
#[cfg(unix)]
#[test]
fn headless_interrupt_exits_cleanly_after_polling_starts() {
    let _serial = crate::serial_guard();
    let mut child = Command::new(monitor_bin())
        .args([
            "--spawn-lite",
            "--no-audio",
            "--interval",
            "200",
            "--headless-max-frames",
            "15",
        ])
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn interruptible monitor");
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    assert!(lines.next().unwrap().unwrap().starts_with("[headless]"));
    assert!(
        Command::new("kill")
            .args(["-INT", &child.id().to_string()])
            .status()
            .expect("send Ctrl+C to test monitor")
            .success()
    );
    // The frame cap bounds the test if the interrupt is lost.
    let remaining = lines.count();
    assert!(child.wait().unwrap().success());
    assert!(
        remaining < 14,
        "monitor ran to its frame limit despite Ctrl+C"
    );
}

#[test]
fn headless_max_frames_triggers_auto_exit() {
    let _serial = crate::serial_guard();
    // Even a one-frame live capture waits for the first observation.
    let stub = spawn_status_metrics_stub(Duration::from_millis(75), 90).expect("local status stub");
    let output = run_headless(&["--attach", &stub.addr.to_string()], 1);
    assert!(output.starts_with("[headless] LIVE"), "{output}");
    assert!(
        output.contains("Fresh 1/1") && output.contains("gas 111"),
        "{output}"
    );
    assert_eq!(output.lines().count(), 1);
    run_headless(
        &[
            "--spawn-lite",
            "--peers",
            "2",
            "--interval",
            "120",
            "--intro",
            "--no-audio",
        ],
        3,
    );
}
// Complete a bounded frame sequence even if process startup is slow. The
// deadline only guards against a hung child. It never determines success.
fn run_headless(args: &[&str], frames: usize) -> String {
    let mut child = Command::new(monitor_bin())
        .args(args)
        .arg("--headless-max-frames")
        .arg(frames.to_string())
        // Capturing stdout must bypass the intro even if stdin is a real terminal.
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn iroha_monitor with auto-exit");
    // Drain both pipes while the monitor runs. A full pipe would otherwise
    // block the renderer before it could reach its automatic exit.
    let out = child.stdout.take().expect("captured monitor stdout");
    let err = child.stderr.take().expect("captured monitor stderr");
    let (ready, first_output) = mpsc::channel();
    let stdout = thread::spawn(move || {
        let mut reader = BufReader::new(out);
        if !reader
            .fill_buf()
            .expect("read first monitor frame")
            .is_empty()
        {
            let _ = ready.send(());
        }
        io::read_to_string(reader).expect("read monitor frames")
    });
    let stderr = thread::spawn(move || io::read_to_string(err).expect("read monitor diagnostics"));
    // Keep the frame deadline independent of cold process and HTTP client startup.
    let mut deadline = Instant::now() + Duration::from_secs(30);
    let mut started = false;
    let mut timed_out = false;
    while child.try_wait().expect("check monitor exit").is_none() {
        if !started && first_output.try_recv().is_ok() {
            started = true;
            deadline = Instant::now() + Duration::from_secs(10);
        }
        if Instant::now() >= deadline {
            timed_out = true;
            let _ = child.kill();
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let status = child.wait().expect("reap monitor");
    let stdout = stdout.join().expect("join monitor stdout");
    let stderr = stderr.join().expect("join monitor stderr");
    assert!(
        !timed_out,
        "monitor timed out during {} with {}/{} frames: {stderr}",
        if started { "rendering" } else { "startup" },
        stdout.matches("[headless]").count(),
        frames
    );
    assert!(status.success(), "monitor exited with {status}: {stderr}");
    assert_eq!(stdout.matches("[headless]").count(), frames);
    assert!(
        !stdout.contains('\x1b'),
        "terminal controls leaked to stdout"
    );
    assert!(stderr.contains(&format!("automatic exit after {frames} headless frame(s)")));
    assert!(
        stderr.contains("falling back to headless output"),
        "expected headless fallback notice in stderr: {stderr}"
    );
    stdout
}
#[test]
fn attach_mode_with_stubs_runs_cleanly() {
    let _serial = crate::serial_guard();
    let stub1 = spawn_status_metrics_stub(Duration::ZERO, 90).expect("first local telemetry stub");
    let stub2 =
        spawn_status_metrics_stub(Duration::ZERO, 110).expect("second local telemetry stub");
    let stdout = run_headless(
        &[
            "--attach",
            &format!("http://{}", stub1.addr),
            &format!("http://{}", stub2.addr),
            "--interval",
            "250",
        ],
        8,
    );
    assert!(stdout.contains("[headless]"));
    assert!(
        stdout.contains("telemetry online"),
        "expected telemetry in {stdout}"
    );
}
fn spawn_status_metrics_stub(delay: Duration, commit_time_ms: u64) -> Option<StatusStub> {
    use axum::{Router, http::header::CONTENT_TYPE, routing::get};
    use iroha_torii_shared::status::Status;
    use norito::json;

    let mut payload: Status = json::from_json(support::status_body()).expect("Torii status");
    // Keep this peer's first online event visible in the headless output. The
    // complete, unmodified golden document is exercised in the polling tests.
    payload.commit_time_ms = commit_time_ms;
    payload.crypto.sm_helpers_available = false;
    payload.crypto.sm_openssl_preview_enabled = false;
    if let Some(consensus) = &mut payload.sumeragi {
        consensus.tx_queue_saturated = false;
        consensus.lane_governance_sealed_total = 0;
        consensus.lane_governance_sealed_aliases.clear();
    }
    let body = json::to_json(&payload).expect("encode canonical status");
    let app = Router::new()
        .route(
            "/status",
            get(move || {
                let body = body.clone();
                async move {
                    tokio::time::sleep(delay).await;
                    ([(CONTENT_TYPE, "application/json")], body)
                }
            }),
        )
        .route(
            "/metrics",
            get(|| async {
                "block_gas_used 111\nblock_fee_total_units 42\nblock_fee_total_scale 3\n"
            }),
        );
    serve_stub(app)
}
