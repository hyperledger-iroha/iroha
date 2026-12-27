//! Smoke tests for the refactored `iroha_monitor` CLI.
#[path = "attach_render.rs"]
mod attach_render;
#[path = "http_limits.rs"]
mod http_limits;
#[path = "invalid_credentials.rs"]
mod invalid_credentials;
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
    let stub = spawn_status_metrics_stub().expect("local status stub");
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
    let stdout = run_headless(
        &[
            "--spawn-lite",
            "--peers",
            "2",
            "--interval",
            "200",
            "--no-theme",
        ],
        7,
    );
    assert!(
        stdout.contains("[headless]"),
        "expected headless summary in stdout, got: {}",
        stdout.chars().take(200).collect::<String>()
    );
    assert!(
        stdout.contains("UPLINK ESTABLISHED") || stdout.contains("telemetry online"),
        "expected startup or recovery activity in stdout, got: {}",
        stdout.chars().take(300).collect::<String>()
    );
}
#[test]
fn headless_max_frames_triggers_auto_exit() {
    let _serial = crate::serial_guard();
    run_headless(
        &[
            "--spawn-lite",
            "--peers",
            "2",
            "--interval",
            "120",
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
    let stub1 = spawn_status_metrics_stub().expect("first local telemetry stub");
    let stub2 = spawn_status_metrics_stub().expect("second local telemetry stub");
    let stdout = run_headless(
        &[
            "--attach",
            &format!("http://{}", stub1.addr),
            &format!("http://{}", stub2.addr),
            "--interval",
            "250",
            "--no-theme",
        ],
        8,
    );
    assert!(stdout.contains("[headless]"));
    assert!(
        stdout.contains("telemetry online"),
        "expected telemetry in {stdout}"
    );
}
fn spawn_status_metrics_stub() -> Option<StatusStub> {
    use axum::{Router, response::IntoResponse, routing::get};
    let app = Router::new()
            .route(
                "/status",
                get(|| async move {
                    const BODY: &str =
                        "{\"alias\":\"祭りノード\",\"peers\":2,\"blocks\":4,\"blocks_non_empty\":3,\"commit_time_ms\":90,\"txs_approved\":12,\"txs_rejected\":0,\"queue_size\":0,\"uptime\":1,\"view_changes\":0,\"governance\":{\"proposals\":{\"proposed\":0,\"rejected\":0,\"enacted\":0,\"superseded\":0,\"execution_failed\":0},\"protected_namespace\":{\"total_checks\":0,\"allowed\":0,\"rejected\":0},\"manifest_quorum\":{\"total_checks\":0,\"satisfied\":0,\"rejected\":0},\"recent_manifest_activations\":[]}}";
                    (
                        axum::http::StatusCode::OK,
                        [(axum::http::header::CONTENT_TYPE, "application/json")],
                        BODY,
                    )
                        .into_response()
                }),
            )
            .route(
                "/metrics",
                get(|| async move {
                    let body = "block_gas_used 111\nblock_fee_total_units 222\n";
                    body.into_response()
                }),
            );
    serve_stub(app)
}
