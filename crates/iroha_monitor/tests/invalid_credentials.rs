//! CLI regression tests for error surfaces.
use axum::{Router, http::StatusCode, routing::get};
#[test]
fn invalid_endpoint_surfaces_warning() {
    let _serial = crate::serial_guard();
    // A fixed port may be in use, and Winsock can retry a refused connection
    // beyond the first few frames. Return a known failure from a retained peer.
    let stub = crate::serve_stub(
        Router::new()
            .route("/status", get(|| async { StatusCode::SERVICE_UNAVAILABLE }))
            .route("/metrics", get(|| async { "block_gas_used 0\n" })),
    )
    .expect("local failing status stub");
    let stdout = crate::run_headless(
        &[
            "--attach",
            &format!("http://{}", stub.addr),
            "--interval",
            "200",
            "--no-theme",
        ],
        7,
    );
    assert!(
        stdout.contains("[headless]") && stdout.contains("/status failed: server returned 503"),
        "expected status fetch failure in stdout, sample={}",
        stdout.chars().take(256).collect::<String>()
    );
}
