use super::*;

#[test]
fn gating_rejects_when_nexus_disabled() {
    let err = ensure_nexus_lanes_enabled(false, routing::ENDPOINT_NEXUS_PUBLIC_LANE_STAKE)
        .expect_err("lane endpoints must reject when Nexus is disabled");
    match err {
        Error::AppQueryValidation { code, message } => {
            assert_eq!(code, "nexus_disabled");
            assert!(
                message.contains("nexus.enabled=true"),
                "message should explain the required flag: {message}"
            );
        }
        other => panic!("unexpected error variant: {other:?}"),
    }
}

#[test]
fn gating_allows_when_nexus_enabled() {
    ensure_nexus_lanes_enabled(true, routing::ENDPOINT_NEXUS_PUBLIC_LANE_STAKE)
        .expect("lane endpoints should be available when Nexus is enabled");
}
