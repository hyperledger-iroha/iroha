//! Regression tests: attached mode keeps rendering even with slow peers.
use crate::spawn_status_metrics_stub;
use std::time::Duration;
#[test]
fn attach_mode_with_slow_peer_renders_multiple_frames() {
    let _serial = crate::serial_guard();
    let slow_stub = spawn_status_metrics_stub(Duration::from_millis(600), 110).expect("slow peer");
    let fast_stub = spawn_status_metrics_stub(Duration::from_millis(50), 90).expect("fast peer");
    let stdout = crate::run_headless(
        &[
            "--attach",
            &format!("http://{}", slow_stub.addr),
            &format!("http://{}", fast_stub.addr),
            "--interval",
            "250",
        ],
        10,
    );
    let frames = stdout.matches("[headless]").count();
    assert!(
        frames >= 2,
        "expected monitor to render multiple headless frames; frames={frames}, stdout sample={}",
        stdout.chars().take(256).collect::<String>()
    );
    assert!(
        stdout.contains("telemetry online"),
        "expected the retained peer stubs to provide telemetry: {stdout}"
    );
}
