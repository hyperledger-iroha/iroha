//! Integration test: status payload limit warnings bubble into the TUI.
#[test]
fn status_limit_warning_is_rendered() {
    let _serial = crate::serial_guard();
    let stub = spawn_oversized_status_stub().expect("local oversized status stub");
    let stdout = crate::run_headless(
        &[
            "--attach",
            &format!("http://{}", stub.addr),
            "--interval",
            "250",
            "--no-theme",
        ],
        8,
    );
    assert!(
        stdout.contains("body exceeds"),
        "expected warning about status payload limit, stdout sample={}",
        stdout.chars().take(256).collect::<String>()
    );
}
fn spawn_oversized_status_stub() -> Option<crate::StatusStub> {
    let app = axum::Router::new()
        .route(
            "/status",
            axum::routing::get({
                move || async move {
                    let payload =
                        format!("{{\"alias\":\"巨大\",\"pad\":\"{}\"}}", "x".repeat(200_000));
                    axum::http::Response::builder()
                        .status(axum::http::StatusCode::OK)
                        .header(axum::http::header::CONTENT_TYPE, "application/json")
                        .body(axum::body::Body::from(payload))
                        .expect("stub response")
                }
            }),
        )
        .route(
            "/metrics",
            axum::routing::get(|| async move { "block_gas_used 1\n" }),
        );
    crate::serve_stub(app)
}
