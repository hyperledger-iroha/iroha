#[cfg(all(
    feature = "app_api",
    feature = "telemetry",
    feature = "profiling",
    feature = "schema",
    feature = "p2p_ws",
    feature = "connect",
    feature = "zk-verify-batch",
    feature = "push",
))]
#[test]
fn generated_spec_matches_checked_in_release_artifact() {
    let expected: norito::json::Value =
        norito::json::from_str(include_str!("../../../../artifacts/openapi/torii.json"))
            .expect("checked-in Torii OpenAPI release artifact must be valid Norito JSON");
    assert_eq!(super::generate_spec(), expected);
}

include!("tests/parts/part_1.rs");
include!("tests/parts/part_2.rs");
include!("tests/parts/part_3.rs");
include!("tests/parts/part_4.rs");
include!("tests/parts/part_5.rs");
