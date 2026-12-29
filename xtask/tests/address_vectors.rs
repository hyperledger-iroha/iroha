use std::fs;

use assert_cmd::cargo::cargo_bin_cmd;
use tempfile::TempDir;

use super::workspace_root;

#[test]
fn address_vectors_verify_defaults() {
    let mut cmd = cargo_bin_cmd!("xtask");
    cmd.current_dir(workspace_root());
    cmd.arg("address-vectors");
    cmd.arg("--verify");
    cmd.assert().success();
}

#[test]
fn address_vectors_write_custom_path() {
    let dir = TempDir::new().expect("temp dir");
    let output_path = dir.path().join("vectors.json");

    let mut cmd = cargo_bin_cmd!("xtask");
    cmd.current_dir(workspace_root());
    cmd.args(["address-vectors", "--out", output_path.to_str().unwrap()]);
    cmd.assert().success();

    let raw = fs::read_to_string(&output_path).expect("vector output");
    assert!(raw.contains("\"format_version\""), "expected ADDR-2 format");
}
