#[cfg(unix)]
#[test]
#[allow(clippy::too_many_lines)]
fn start_and_stop_scripts_are_executable() {
    let temp = tempfile::tempdir().expect("tmp dir");
    let client_account_literal = localnet_client_account_literal(None);
    let fee_asset_definition_id = localnet_fee_asset_literal();
    write_scripts(
        temp.path(),
        1,
        BuildLine::Iroha3,
        false,
        &client_account_literal,
        &fee_asset_definition_id,
    )
    .expect("write scripts");

    let start_path = temp.path().join("start.sh");
    let stop_path = temp.path().join("stop.sh");
    let start_mode = fs::metadata(&start_path)
        .expect("start metadata")
        .permissions()
        .mode();
    let stop_mode = fs::metadata(&stop_path)
        .expect("stop metadata")
        .permissions()
        .mode();
    assert_ne!(
        start_mode & 0o111,
        0,
        "start script should be marked executable"
    );
    assert_ne!(
        stop_mode & 0o111,
        0,
        "stop script should be marked executable"
    );

    let start_contents = fs::read_to_string(&start_path).expect("read start script");
    assert_eq!(
        start_contents.lines().take(3).collect::<Vec<_>>(),
        ["#!/usr/bin/env bash", "set -euo pipefail", "umask 077"],
        "generated startup must keep logs, pidfiles, and runtime directories owner-only",
    );
    let (debug_path, release_path) = default_irohad_bin_paths();
    let expected_debug = format!("DEFAULT_IROHAD_BIN_DEBUG=\"{}\"", debug_path.display());
    let expected_release = format!("DEFAULT_IROHAD_BIN_RELEASE=\"{}\"", release_path.display());
    assert!(
        start_contents.lines().any(|line| line == expected_debug),
        "start script should set debug default"
    );
    assert!(
        start_contents.lines().any(|line| line == expected_release),
        "start script should set release default"
    );
    assert!(
        start_contents.contains("if [ -x \"$DEFAULT_IROHAD_BIN_DEBUG\" ]; then"),
        "start script should prefer the debug irohad for local contract development"
    );
    assert!(
        start_contents.contains("elif [ -x \"$DEFAULT_IROHAD_BIN_RELEASE\" ]; then"),
        "start script should fall back to the release irohad when no debug binary exists"
    );
    assert!(
        start_contents.contains("DEFAULT_IROHA_CLI_RELEASE="),
        "start script should also wire the iroha CLI defaults"
    );
    assert!(
        start_contents.contains("FAUCET_RESERVE_TARGET="),
        "start script should declare a faucet reserve target"
    );
    assert!(
        start_contents.contains("FAUCET_RESERVE_RETRIES="),
        "start script should make faucet reserve retries configurable"
    );
    assert!(
        start_contents.contains("ledger asset mint --definition \"$FAUCET_ASSET_DEFINITION_ID\""),
        "start script should mint the fee asset back to the faucet when reserve is low"
    );
    assert!(
        start_contents.contains("--fee-payer authority --output-format json"),
        "start script should explicitly select authority-paid typed fees for faucet reserve top-ups"
    );
    assert!(!start_contents.contains("faucet-topup.metadata.json"));
    assert!(!start_contents.contains("gas_asset_id"));
    assert!(
        start_contents
            .lines()
            .any(|line| line == "export IROHA_BUILD_LINE=\"iroha3\""),
        "start script should export build line"
    );
    assert!(
        start_contents.contains("start_new_session=True"),
        "start script should detach peers into a new session when python3 is available"
    );
    assert!(
        start_contents.contains("nohup env SNAPSHOT_STORE_DIR="),
        "start script should keep a nohup fallback for minimal shells"
    );
    assert!(
        start_contents.contains("SNAPSHOT_STORE_DIR=\"$DIR/state/peer${i}/snapshot\""),
        "snapshot state must remain outside the pristine Kura root"
    );
    assert!(
        start_contents.contains("mkdir -p \"$SNAPSHOT_STORE_DIR/generations\""),
        "start script should create the snapshot generations directory"
    );
    assert!(
        start_contents.contains("peer$i already running with pid $existing_pid"),
        "start script should refuse to overwrite live pidfiles"
    );
    assert!(
        start_contents.contains("pid_is_running()")
            && start_contents.contains("pid_is_running \"$existing_pid\""),
        "start script should probe pid liveness without null signals"
    );
    assert!(
        start_contents.contains("command -v ps >/dev/null 2>&1 || return 0"),
        "start script should treat missing ps as live rather than stale"
    );
    assert!(
        !start_contents.contains("kill -0"),
        "start script should not use null-signal pid probes"
    );
    assert!(
        start_contents.contains("rm -f \"$PIDFILE\""),
        "start script should clear stale pidfiles before relaunch"
    );
    let stop_contents = fs::read_to_string(&stop_path).expect("read stop script");
    assert_eq!(
        stop_contents.lines().take(3).collect::<Vec<_>>(),
        ["#!/usr/bin/env bash", "set -euo pipefail", "umask 077"],
        "generated shutdown must preserve owner-only runtime custody",
    );
    assert!(
        stop_contents.contains("pid_matches_peer()"),
        "stop script should validate pid ownership before signaling"
    );
    assert!(
        stop_contents.contains("pid_is_running()"),
        "stop script should probe pid liveness without null signals"
    );
    assert!(
        stop_contents.contains("command -v ps >/dev/null 2>&1 || return 0"),
        "stop script should treat missing ps as live rather than stale"
    );
    assert!(
        !stop_contents.contains("kill -0"),
        "stop script should not use null-signal pid probes"
    );
    assert!(
        stop_contents.contains("grep -F -- \"--config $config\""),
        "stop script should bind live pid checks to the peer config path"
    );
    assert!(
        stop_contents.contains("live pid $pid does not match $config"),
        "stop script should leave reused pidfiles untouched"
    );
    assert!(
        !stop_contents.contains("kill -9 \"$pid\""),
        "stop script should not escalate to SIGKILL"
    );
    assert!(
        stop_contents.contains("localnet peer $peer_name pid $pid is still running"),
        "stop script should leave still-running owned peers visible"
    );
    assert!(
        stop_contents.contains("rm -f \"$pidfile\""),
        "stop script should clean pidfiles after shutdown"
    );
}

#[cfg(unix)]
#[test]
fn start_script_includes_sora_flag_when_enabled() {
    let temp = tempfile::tempdir().expect("tmp dir");
    let client_account_literal = localnet_client_account_literal(None);
    let fee_asset_definition_id = localnet_fee_asset_literal();
    write_scripts(
        temp.path(),
        1,
        BuildLine::Iroha3,
        true,
        &client_account_literal,
        &fee_asset_definition_id,
    )
    .expect("write scripts");
    let start_contents =
        fs::read_to_string(temp.path().join("start.sh")).expect("read start script");
    assert!(
        start_contents.contains(" --sora --config "),
        "start script should include --sora when profile enabled"
    );
}

// Keep the generated rANS table contract tests in a focused child while
// retaining their paths under `localnet::tests`.
include!("../rans_table_tests.rs");
