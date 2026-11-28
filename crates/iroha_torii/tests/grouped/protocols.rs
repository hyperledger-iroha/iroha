//! Grouped Torii protocol, MCP, Norito ingress, and WebSocket tests.

#[path = "../../src/build_identity_test_fixture.rs"]
mod build_identity_test_fixture;
#[path = "../fixtures.rs"]
mod fixtures;
#[path = "../common/norito_rpc_harness.rs"]
mod norito_rpc_harness;
#[path = "../common/proof_events.rs"]
mod proof_events;

#[path = "../connect_gating.rs"]
mod connect_gating;
#[path = "../mcp_endpoints.rs"]
mod mcp_endpoints;
#[path = "../norito_ingress.rs"]
mod norito_ingress;
#[path = "../ws_proof_integration.rs"]
mod ws_proof_integration;
#[path = "../ws_proof_json_mapping.rs"]
mod ws_proof_json_mapping;

#[test]
fn iso_notary_writer_contract() {
    use std::{env, path::Path, process::Command};

    let decoder = Path::new(env!("CARGO_BIN_EXE_iroha-verify-iso-native-payment"));
    assert!(decoder.is_file());
    let path = env::var_os("PATH").unwrap_or_default();
    let path = env::join_paths(
        std::iter::once(decoder.parent().unwrap().to_owned()).chain(env::split_paths(&path)),
    )
    .unwrap();
    let status = Command::new("python3")
        .args(["-m", "unittest", "pytests.scripts.iso_notary_writer_test"])
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
        .env("PATH", path)
        .status()
        .expect("run the Python 3.11+ notary writer contract tests");
    assert!(status.success());
}
