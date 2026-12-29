//! The shared Torii golden document exercises the actual JSON status contract.

use std::sync::OnceLock;

use norito::json::{self, Value};

/// Return one complete JSON response for HTTP tests and the loopback benchmark.
pub(crate) fn status_body() -> &'static str {
    static BODY: OnceLock<String> = OnceLock::new();
    BODY.get_or_init(|| {
        let fixtures: Value = json::from_json(include_str!(
            "../../../../fixtures/torii/status_wire_golden.v1.json"
        ))
        .expect("Torii status fixtures");
        let status = fixtures
            .get("Status")
            .and_then(|status| status.get("json"))
            .expect("complete Torii status");
        json::to_json(status).expect("compact Torii status")
    })
}
