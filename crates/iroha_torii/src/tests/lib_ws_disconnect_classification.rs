use super::is_expected_ws_disconnect;

#[test]
fn detects_expected_disconnect_errors() {
    assert!(is_expected_ws_disconnect(&eyre::eyre!(
        "WebSocket error: IO error: Broken pipe (os error 32)"
    )));
    assert!(is_expected_ws_disconnect(&eyre::eyre!(
        "Event consumption resulted in an error: Connection is closed"
    )));
}

#[test]
fn keeps_unexpected_errors_as_failures() {
    assert!(!is_expected_ws_disconnect(&eyre::eyre!(
        "event stream lagged; skipping buffered events"
    )));
}
