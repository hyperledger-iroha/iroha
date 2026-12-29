//! Unit tests for Sumeragi localnet smoke helpers and deterministic fixtures.

use super::realistic_target_blocks as target_blocks;
use super::*;

async fn env_guard() -> tokio::sync::MutexGuard<'static, ()> {
    LOCALNET_SMOKE_GUARD
        .get_or_init(|| Mutex::new(()))
        .lock()
        .await
}

fn fault_config_from_env() -> Realistic30TpsRotatingFaultConfig {
    Realistic30TpsRotatingFaultConfig::from_env().expect("rotating fault config")
}

fn fault_config_with(key: &str, value: &str) -> Realistic30TpsRotatingFaultConfig {
    set_env_var(key, value);
    fault_config_from_env()
}

fn client_status(blocks_non_empty: u64, txs_approved: u64) -> iroha::client::Status {
    iroha::client::Status {
        blocks_non_empty,
        txs_approved,
        ..Default::default()
    }
}

fn block_status(blocks: u64) -> iroha::client::Status {
    iroha::client::Status {
        blocks,
        ..Default::default()
    }
}

fn catch_up_target(blocks_non_empty: u64, txs_approved: u64) -> Realistic30TpsCatchUpTarget {
    Realistic30TpsCatchUpTarget {
        blocks_non_empty,
        txs_approved,
    }
}

fn convergence_span(
    min_blocks_non_empty: u64,
    max_blocks_non_empty: u64,
    min_txs_approved: u64,
    max_txs_approved: u64,
) -> Realistic30TpsConvergenceSpan {
    Realistic30TpsConvergenceSpan {
        min_blocks_non_empty,
        max_blocks_non_empty,
        min_txs_approved,
        max_txs_approved,
    }
}

fn status_snapshot(
    blocks: u64,
    blocks_non_empty: u64,
    queue_size: u64,
    txs_approved: u64,
    txs_rejected: u64,
    view_changes: u32,
) -> StatusSnapshot {
    StatusSnapshot {
        blocks,
        blocks_non_empty,
        queue_size,
        txs_approved,
        txs_rejected,
        view_changes,
    }
}

fn queue_sample(phase: Option<&str>, timestamp_ms: u64, queue_sizes: &[u64]) -> ThroughputSample {
    ThroughputSample {
        phase: phase.map(str::to_owned),
        timestamp_ms,
        statuses: queue_sizes
            .iter()
            .map(|&queue_size| StatusSnapshot {
                queue_size,
                ..StatusSnapshot::default()
            })
            .collect(),
        sumeragi: Vec::new(),
    }
}

fn json_file(path: impl AsRef<Path>) -> Value {
    let json = fs::read_to_string(path).expect("read JSON artifact");
    norito::json::from_json(&json).expect("parse JSON artifact")
}

fn value_object(value: &Value) -> &Map {
    let Value::Object(map) = value else {
        panic!("expected object");
    };
    map
}

fn value_array(value: &Value) -> &[Value] {
    let Value::Array(values) = value else {
        panic!("expected array");
    };
    values
}

fn object_field<'a>(map: &'a Map, key: &str) -> &'a Map {
    map.get(key)
        .map(value_object)
        .unwrap_or_else(|| panic!("expected `{key}` object"))
}

fn array_field<'a>(map: &'a Map, key: &str) -> &'a [Value] {
    let Some(Value::Array(values)) = map.get(key) else {
        panic!("expected `{key}` array");
    };
    values
}

fn first_object_field<'a>(map: &'a Map, key: &str) -> &'a Map {
    array_field(map, key)
        .first()
        .map(value_object)
        .unwrap_or_else(|| panic!("expected first `{key}` object"))
}

fn assert_json_field(map: &Map, key: &str, expected: impl Into<Value>) {
    let expected = expected.into();
    assert_eq!(map.get(key), Some(&expected), "unexpected `{key}` value");
}

fn fault_window(
    peer_index: usize,
    mnemonic: impl Into<String>,
    fault: &'static str,
    started_ms: u64,
    ended_ms: u64,
) -> Realistic30TpsFaultWindow {
    Realistic30TpsFaultWindow {
        peer_index,
        mnemonic: mnemonic.into(),
        fault,
        started_ms,
        ended_ms: Some(ended_ms),
    }
}

fn recovery_sample(
    peer_index: usize,
    restart_started_ms: u64,
    status_wait_started_ms: u64,
    ended_ms: u64,
    bound_ms: u64,
    poll_attempts: u64,
) -> Realistic30TpsStatusRecoverySample {
    Realistic30TpsStatusRecoverySample {
        peer_index,
        mnemonic: format!("peer{peer_index}"),
        context: "heal rotating Byzantine peer".to_owned(),
        restart_started_ms,
        status_wait_started_ms,
        ended_ms,
        bound_ms,
        recovered: true,
        poll_attempts,
        last_error: None,
        snapshot_before_shutdown: Realistic30TpsSnapshotObservation::default(),
        snapshot_after_shutdown: Realistic30TpsSnapshotObservation::default(),
        snapshot_after_status: Realistic30TpsSnapshotObservation::default(),
    }
}

fn assert_target_blocks(cases: &[(u64, u64, u64, u64)]) {
    for &(configured, transactions, block_capacity, expected) in cases {
        assert_eq!(
            target_blocks(configured, transactions, block_capacity),
            expected
        );
    }
}

fn assert_f64_eq(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < f64::EPSILON);
}

fn peer_logs() -> [PeerLogInfo; 1] {
    [PeerLogInfo {
        index: 0,
        mnemonic: "peer0".to_owned(),
        stdout_log: None,
        stderr_log: None,
    }]
}

#[tokio::test]
async fn env_or_default_reads_positive_values() {
    let _guard = env_guard().await;
    let key = "IROHA_ENV_OR_DEFAULT_TEST";
    set_env_var(key, "42");
    assert_eq!(env_or_default(key, 7), 42);
    remove_env_var(key);
}

#[tokio::test]
async fn env_or_default_ignores_invalid_or_zero() {
    let _guard = env_guard().await;
    let key = "IROHA_ENV_OR_DEFAULT_TEST";
    set_env_var(key, "0");
    assert_eq!(env_or_default(key, 7), 7);
    set_env_var(key, "nope");
    assert_eq!(env_or_default(key, 7), 7);
    remove_env_var(key);
}

#[tokio::test]
async fn finish_client_ttl_run_restores_previous_value() -> Result<()> {
    let _guard = env_guard().await;
    let key = "IROHA_TEST_CLIENT_TTL_MS";
    let previous = std::env::var_os(key);
    set_env_var(key, "temporary");

    finish_client_ttl_run(Ok(()), previous.clone(), "finish-client-ttl-run-test")?;

    assert_eq!(std::env::var_os(key), previous);
    Ok(())
}

#[test]
fn local_throughput_torii_limits_write_expected_policy() {
    let table = with_local_throughput_torii_limits(Table::new());
    let torii = table
        .get("torii")
        .and_then(TomlValue::as_table)
        .expect("Torii table");

    assert_eq!(
        torii["preauth_rate_per_ip_per_sec"].as_integer(),
        Some(1_000_000)
    );
    assert_eq!(torii["preauth_burst_per_ip"].as_integer(), Some(2_000_000));
    assert_eq!(
        torii["api_high_load_tx_threshold"].as_integer(),
        Some(262_144)
    );
    assert_eq!(torii["preauth_allow_cidrs"], torii["api_allow_cidrs"]);
}

#[tokio::test]
async fn env_or_default_usize_reads_positive_values() {
    let _guard = env_guard().await;
    let key = "IROHA_ENV_OR_DEFAULT_USIZE_TEST";
    set_env_var(key, "64");
    assert_eq!(env_or_default_usize(key, 8), 64);
    remove_env_var(key);
}

#[tokio::test]
async fn env_or_default_f64_reads_values() {
    let _guard = env_guard().await;
    let key = "IROHA_ENV_OR_DEFAULT_F64_TEST";
    set_env_var(key, "1.25");
    assert_f64_eq(env_or_default_f64(key, 0.5), 1.25);
    set_env_var(key, "-1.0");
    assert_f64_eq(env_or_default_f64(key, 0.5), 0.5);
    remove_env_var(key);
}

#[tokio::test]
async fn realistic_max_avg_secs_per_block_is_fault_aware_and_overridable() {
    let _guard = env_guard().await;
    remove_env_var(REALISTIC_30TPS_MAX_AVG_SECS_PER_BLOCK_ENV);
    assert_f64_eq(
        realistic_max_avg_secs_per_block(false),
        REALISTIC_30TPS_MAX_AVG_SECS_PER_BLOCK,
    );
    assert_f64_eq(
        realistic_max_avg_secs_per_block(true),
        REALISTIC_30TPS_ROTATING_FAULT_MAX_AVG_SECS_PER_BLOCK,
    );

    set_env_var(REALISTIC_30TPS_MAX_AVG_SECS_PER_BLOCK_ENV, "2.5");
    assert_f64_eq(realistic_max_avg_secs_per_block(false), 2.5);
    assert_f64_eq(realistic_max_avg_secs_per_block(true), 2.5);
    remove_env_var(REALISTIC_30TPS_MAX_AVG_SECS_PER_BLOCK_ENV);
}

#[tokio::test]
async fn queue_progress_timeout_reads_override() {
    let _guard = env_guard().await;
    set_env_var(THROUGHPUT_QUEUE_PROGRESS_TIMEOUT_ENV, "12");
    assert_eq!(queue_progress_timeout(), Duration::from_secs(12));
    set_env_var(THROUGHPUT_QUEUE_PROGRESS_TIMEOUT_ENV, "0");
    assert_eq!(queue_progress_timeout(), SOAK_QUEUE_PROGRESS_TIMEOUT);
    remove_env_var(THROUGHPUT_QUEUE_PROGRESS_TIMEOUT_ENV);
}

#[tokio::test]
async fn fail_on_sandbox_skip_parses_truthy_values() {
    let _guard = env_guard().await;
    for value in ["1", "true", "yes"] {
        set_env_var(FAIL_ON_SANDBOX_SKIP_ENV, value);
        assert!(fail_on_sandbox_skip());
    }
    remove_env_var(FAIL_ON_SANDBOX_SKIP_ENV);
}

#[tokio::test]
async fn fail_on_sandbox_skip_defaults_to_false() {
    let _guard = env_guard().await;
    remove_env_var(FAIL_ON_SANDBOX_SKIP_ENV);
    assert!(!fail_on_sandbox_skip());
    for value in ["0", "off"] {
        set_env_var(FAIL_ON_SANDBOX_SKIP_ENV, value);
        assert!(!fail_on_sandbox_skip());
    }
    remove_env_var(FAIL_ON_SANDBOX_SKIP_ENV);
}

#[tokio::test]
async fn realistic_30tps_load_kind_parses_email_mode_and_defaults_to_transfer() {
    let _guard = env_guard().await;
    remove_env_var("IROHA_REALISTIC_30TPS_LOAD_KIND");
    assert_eq!(
        Realistic30TpsLoadKind::from_env().expect("default load kind"),
        Realistic30TpsLoadKind::Transfer
    );
    for value in ["ram-lfe-email", "emails"] {
        set_env_var("IROHA_REALISTIC_30TPS_LOAD_KIND", value);
        assert_eq!(
            Realistic30TpsLoadKind::from_env().expect("email load kind"),
            Realistic30TpsLoadKind::RamLfeEmail
        );
    }
    set_env_var("IROHA_REALISTIC_30TPS_LOAD_KIND", "unsupported");
    assert!(Realistic30TpsLoadKind::from_env().is_err());
    remove_env_var("IROHA_REALISTIC_30TPS_LOAD_KIND");
}

#[tokio::test]
async fn realistic_30tps_rotating_fault_config_reads_rotate_interval_override() {
    let _guard = env_guard().await;
    remove_env_var(REALISTIC_30TPS_FAULT_KINDS_ENV);
    remove_env_var(REALISTIC_30TPS_RECOVERY_BOUND_SECS_ENV);
    remove_env_var(REALISTIC_30TPS_STRICT_ROTATION_CONVERGENCE_ENV);
    remove_env_var(REALISTIC_30TPS_CONVERGENCE_BOUND_SECS_ENV);
    assert_eq!(
        fault_config_with(REALISTIC_30TPS_BAD_PEER_ROTATE_SECS_ENV, "7").rotate_interval,
        Duration::from_secs(7)
    );
    assert_eq!(
        fault_config_with(REALISTIC_30TPS_BAD_PEER_ROTATE_SECS_ENV, "0").rotate_interval,
        Duration::from_secs(REALISTIC_30TPS_BAD_PEER_ROTATE_SECS)
    );
    assert_eq!(
        fault_config_with(REALISTIC_30TPS_BAD_PEER_RECOVERY_SECS_ENV, "240").recovery_timeout,
        Duration::from_secs(240)
    );
    assert_eq!(
        fault_config_with(REALISTIC_30TPS_BAD_PEER_RECOVERY_SECS_ENV, "0").recovery_timeout,
        Duration::from_secs(REALISTIC_30TPS_BAD_PEER_RECOVERY_SECS)
    );
    assert_eq!(fault_config_from_env().recovery_bound, None);
    assert!(!fault_config_from_env().requires_bounded_convergence());
    let config = fault_config_with(REALISTIC_30TPS_RECOVERY_BOUND_SECS_ENV, "120");
    assert_eq!(config.recovery_bound, Some(Duration::from_secs(120)));
    assert_eq!(
        config.convergence_total_bound,
        Some(Duration::from_secs(120))
    );
    assert!(!config.requires_bounded_convergence());
    let config = fault_config_with(REALISTIC_30TPS_STRICT_ROTATION_CONVERGENCE_ENV, "true");
    assert!(config.strict_rotation_convergence);
    assert!(config.requires_bounded_convergence());
    assert_eq!(
        config.convergence_progress_timeout(),
        Duration::from_secs(REALISTIC_30TPS_CONVERGENCE_BOUND_SECS)
    );
    assert_eq!(
        config.convergence_total_bound(),
        Some(Duration::from_secs(120))
    );
    assert_eq!(
        fault_config_with(REALISTIC_30TPS_CONVERGENCE_BOUND_SECS_ENV, "30")
            .convergence_total_bound(),
        Some(Duration::from_secs(30))
    );
    set_env_var(REALISTIC_30TPS_STRICT_ROTATION_CONVERGENCE_ENV, "maybe");
    assert!(Realistic30TpsRotatingFaultConfig::from_env().is_err());
    remove_env_var(REALISTIC_30TPS_BAD_PEER_ROTATE_SECS_ENV);
    remove_env_var(REALISTIC_30TPS_BAD_PEER_RECOVERY_SECS_ENV);
    remove_env_var(REALISTIC_30TPS_RECOVERY_BOUND_SECS_ENV);
    remove_env_var(REALISTIC_30TPS_STRICT_ROTATION_CONVERGENCE_ENV);
    remove_env_var(REALISTIC_30TPS_CONVERGENCE_BOUND_SECS_ENV);
}

#[tokio::test]
async fn realistic_30tps_rotating_fault_stall_threshold_covers_fault_windows() {
    let _guard = env_guard().await;
    remove_env_var(REALISTIC_30TPS_STALL_SECS_ENV);
    let config = Realistic30TpsRotatingFaultConfig {
        rotate_interval: Duration::from_secs(60),
        recovery_timeout: Duration::from_secs(REALISTIC_30TPS_BAD_PEER_RECOVERY_SECS),
        recovery_bound: None,
        strict_rotation_convergence: false,
        convergence_total_bound: None,
        fault_kinds: default_realistic_30tps_fault_kinds(),
    };

    assert_eq!(
        realistic_30tps_stall_threshold(None),
        REALISTIC_30TPS_STALL_THRESHOLD
    );
    assert_eq!(
        realistic_30tps_stall_threshold(Some(&config)),
        Duration::from_secs(120)
    );

    set_env_var(REALISTIC_30TPS_STALL_SECS_ENV, "45");
    assert_eq!(
        realistic_30tps_stall_threshold(Some(&config)),
        Duration::from_secs(45)
    );

    set_env_var(REALISTIC_30TPS_STALL_SECS_ENV, "0");
    assert_eq!(
        realistic_30tps_stall_threshold(Some(&config)),
        Duration::from_secs(120)
    );
    remove_env_var(REALISTIC_30TPS_STALL_SECS_ENV);
}

#[test]
fn realistic_30tps_fault_kind_parsing_accepts_default_matrix_and_rejects_unknown() -> Result<()> {
    assert_eq!(
        parse_realistic_30tps_fault_kinds("default")?,
        default_realistic_30tps_fault_kinds()
    );
    assert_eq!(
        parse_realistic_30tps_fault_kinds(
            "conflicting-ready, duplicate-inits, drop-validator-chunks"
        )?,
        default_realistic_30tps_fault_kinds()
    );
    assert!(parse_realistic_30tps_fault_kinds("conflicting-ready,unknown").is_err());
    Ok(())
}

fn realistic_30tps_fault_layer_rbc(layer: &ConfigLayer) -> &Table {
    layer
        .as_ref()
        .get("sumeragi")
        .and_then(TomlValue::as_table)
        .and_then(|value| value.get("debug"))
        .and_then(TomlValue::as_table)
        .and_then(|value| value.get("rbc"))
        .and_then(TomlValue::as_table)
        .expect("fault layer should include sumeragi.debug.rbc")
}

#[test]
fn realistic_30tps_fault_kind_layers_set_only_expected_rbc_knob() {
    for (kind, key, expected) in [
        (
            Realistic30TpsFaultKind::ConflictingReady,
            "conflicting_ready_mask",
            TomlValue::Integer(0b1111),
        ),
        (
            Realistic30TpsFaultKind::DuplicateInits,
            "duplicate_inits",
            TomlValue::Boolean(true),
        ),
        (
            Realistic30TpsFaultKind::DropValidatorChunks,
            "drop_validator_mask",
            TomlValue::Integer(0b1111),
        ),
    ] {
        let layer = kind.layer(4);
        let rbc = realistic_30tps_fault_layer_rbc(&layer);
        assert_eq!(rbc.len(), 1);
        assert_eq!(rbc.get(key), Some(&expected));
    }
}

#[test]
fn realistic_30tps_fault_rotation_schedule_cycles_peer_and_fault_without_overlap() -> Result<()> {
    let fault_kinds = default_realistic_30tps_fault_kinds();
    let windows = (0..6)
        .map(|idx| {
            let kind = realistic_30tps_fault_kind_at(&fault_kinds, idx)
                .expect("default fault kind sequence");
            Ok(fault_window(
                realistic_30tps_peer_index_at(REALISTIC_30TPS_PEERS, idx).expect("peer sequence"),
                format!("peer{idx}"),
                kind.as_str(),
                u64::try_from(idx)? * 60_000,
                u64::try_from(idx + 1)? * 60_000,
            ))
        })
        .collect::<Result<Vec<_>>>()?;

    assert_eq!(
        windows
            .iter()
            .map(|window| window.peer_index)
            .collect::<Vec<_>>(),
        vec![0, 1, 2, 3, 0, 1]
    );
    assert_eq!(
        windows
            .iter()
            .map(|window| window.fault)
            .collect::<Vec<_>>(),
        vec![
            "conflicting-ready",
            "duplicate-inits",
            "drop-validator-chunks",
            "conflicting-ready",
            "duplicate-inits",
            "drop-validator-chunks"
        ]
    );
    assert!(realistic_fault_windows_have_no_overlap(&windows));
    assert!(realistic_fault_windows_observed_all_kinds(
        &windows,
        &fault_kinds
    ));
    Ok(())
}

#[test]
fn realistic_default_block_max_txs_uses_larger_rotating_fault_batches() {
    assert_eq!(
        realistic_default_block_max_txs(false),
        REALISTIC_30TPS_BLOCK_MAX_TXS
    );
    assert_eq!(
        realistic_default_block_max_txs(true),
        REALISTIC_30TPS_ROTATING_FAULT_BLOCK_MAX_TXS
    );
    assert!(
        realistic_default_block_max_txs(true) > realistic_default_block_max_txs(false),
        "rotating fault soak needs enough per-block capacity to absorb one faulty validator"
    );
    assert_eq!(realistic_default_block_max_txs(true), 512);
}

#[test]
fn realistic_default_queue_soft_limit_is_fault_aware() {
    assert_eq!(
        realistic_default_queue_soft_limit(false),
        REALISTIC_30TPS_QUEUE_SOFT_LIMIT
    );
    assert_eq!(
        realistic_default_queue_soft_limit(true),
        REALISTIC_30TPS_ROTATING_FAULT_QUEUE_SOFT_LIMIT
    );
    assert!(
        realistic_default_queue_soft_limit(true) > realistic_default_queue_soft_limit(false),
        "rotating fault soak allows restart bursts without accepting unbounded backlog"
    );
}

#[test]
fn realistic_30tps_snapshot_settings_enable_read_write_for_rotating_faults() {
    assert_eq!(realistic_30tps_snapshot_settings(false), ("disabled", 0));
    assert_eq!(
        realistic_30tps_snapshot_settings(true),
        (
            REALISTIC_30TPS_ROTATING_FAULT_SNAPSHOT_MODE,
            REALISTIC_30TPS_ROTATING_FAULT_SNAPSHOT_CREATE_EVERY_MS
        )
    );
}

#[test]
fn realistic_30tps_validator_mask_covers_roster_bits() {
    for (peers, expected) in [(0, 0), (1, 0b1), (4, 0b1111), (63, i64::MAX)] {
        assert_eq!(realistic_30tps_validator_mask(peers), expected);
    }
}

#[test]
fn realistic_30tps_catch_up_target_uses_leading_statuses() -> Result<()> {
    let statuses = [
        client_status(7, 11),
        client_status(9, 10),
        client_status(8, 13),
    ];
    assert_eq!(
        realistic_30tps_catch_up_target_from_statuses(&statuses)?,
        catch_up_target(9, 13)
    );
    assert!(realistic_30tps_catch_up_target_from_statuses(&[]).is_err());
    Ok(())
}

#[test]
fn realistic_30tps_catch_up_progress_tracks_block_or_transaction_advances() {
    let last_seen = catch_up_target(10, 100);
    for (blocks, approved, expected) in [
        (10, 100, None),
        (11, 100, Some(catch_up_target(11, 100))),
        (10, 101, Some(catch_up_target(10, 101))),
        (12, 130, Some(catch_up_target(12, 130))),
    ] {
        assert_eq!(
            realistic_30tps_catch_up_progress_since(&client_status(blocks, approved), last_seen),
            expected
        );
    }
}

#[test]
fn realistic_30tps_strict_progress_target_uses_lagging_statuses() -> Result<()> {
    let statuses = [
        client_status(7, 11),
        client_status(9, 10),
        client_status(8, 13),
    ];
    assert_eq!(
        realistic_30tps_strict_progress_target_from_statuses(&statuses)?,
        catch_up_target(7, 10)
    );
    assert!(realistic_30tps_strict_progress_target_from_statuses(&[]).is_err());
    Ok(())
}

#[test]
fn realistic_30tps_strict_progress_requires_all_peers_to_advance() {
    let target = catch_up_target(10, 100);
    for (statuses, expected) in [
        ([client_status(10, 100), client_status(11, 120)], false),
        ([client_status(10, 101), client_status(11, 120)], true),
        ([client_status(11, 100), client_status(12, 100)], true),
    ] {
        assert_eq!(
            realistic_30tps_statuses_exceed_strict_progress_target(&statuses, target),
            expected
        );
    }
    assert!(!realistic_30tps_statuses_exceed_strict_progress_target(
        &[],
        target
    ));
}

#[test]
fn realistic_30tps_post_heal_progress_accepts_completed_target() {
    let target = catch_up_target(1379, 216_016);
    let all_peers_at_final_target = [client_status(1379, 216_016), client_status(1379, 216_016)];
    assert!(!realistic_30tps_statuses_exceed_strict_progress_target(
        &all_peers_at_final_target,
        target
    ));
    assert!(realistic_30tps_statuses_satisfy_post_heal_progress(
        &all_peers_at_final_target,
        target,
        216_016
    ));

    let one_peer_before_final_target = [client_status(1379, 216_016), client_status(1379, 216_015)];
    assert!(!realistic_30tps_statuses_satisfy_post_heal_progress(
        &one_peer_before_final_target,
        target,
        216_016
    ));
}

#[test]
fn realistic_30tps_all_peer_convergence_rejects_deep_lag() -> Result<()> {
    let converged = [client_status(42, 10_000), client_status(43, 10_300)];
    assert!(realistic_30tps_statuses_are_converged(&converged)?);

    let lagging = [client_status(42, 10_000), client_status(47, 13_000)];
    assert!(!realistic_30tps_statuses_are_converged(&lagging)?);
    assert!(realistic_30tps_statuses_are_converged(&[]).is_err());
    Ok(())
}

#[test]
fn realistic_30tps_convergence_progress_tracks_lagging_peer_catch_up() {
    let last_seen = convergence_span(1_111, 1_196, 163_597, 180_156);
    for (current, expected_progress) in [
        (convergence_span(1_111, 1_197, 163_597, 180_668), false),
        (convergence_span(1_112, 1_197, 163_700, 180_668), true),
        (convergence_span(1_111, 1_195, 163_597, 180_156), true),
        (convergence_span(1_111, 1_196, 163_597, 179_900), true),
    ] {
        assert_eq!(
            realistic_30tps_convergence_progress_since(current, last_seen),
            expected_progress.then_some(current)
        );
    }
}

#[test]
fn realistic_fault_windows_detect_overlap() {
    let first = fault_window(0, "peer0", "conflicting-ready", 10, 20);
    let second = fault_window(1, "peer1", "duplicate-inits", 20, 30);
    assert!(realistic_fault_windows_have_no_overlap(&[
        second.clone(),
        first.clone(),
    ]));
    let overlapping = Realistic30TpsFaultWindow {
        started_ms: 19,
        ..second
    };
    assert!(!realistic_fault_windows_have_no_overlap(&[
        first,
        overlapping,
    ]));
}

#[test]
fn realistic_strict_fault_windows_require_convergence_before_next_fault() {
    let first = fault_window(0, "peer0", "conflicting-ready", 10, 40);
    let second = fault_window(1, "peer1", "duplicate-inits", 75, 100);
    let convergence = Realistic30TpsConvergenceWindow {
        healed_peer_index: 0,
        healed_fault: "conflicting-ready",
        started_ms: 40,
        ended_ms: 70,
        start_span: Some(convergence_span(10, 14, 1_000, 1_600)),
        end_span: convergence_span(14, 15, 1_600, 1_700),
    };
    assert!(realistic_strict_fault_windows_start_after_convergence(
        &[first.clone(), second.clone()],
        std::slice::from_ref(&convergence)
    ));

    let early_second = Realistic30TpsFaultWindow {
        started_ms: 69,
        ..second
    };
    assert!(!realistic_strict_fault_windows_start_after_convergence(
        &[first, early_second],
        &[convergence]
    ));
}

#[test]
fn realistic_status_recovery_summary_distinguishes_startup_bound_from_convergence() {
    let within = recovery_sample(0, 10, 12, 72, 120, 3);
    let outside = Realistic30TpsStatusRecoverySample {
        status_wait_started_ms: 100,
        ended_ms: 230,
        last_error: Some("connection refused".to_string()),
        ..within.clone()
    };

    assert_eq!(within.total_duration_ms(), 62);
    assert_eq!(within.status_wait_ms(), 60);
    assert!(within.recovered_within_bound());
    assert!(!outside.recovered_within_bound());

    let summary = status_recovery_summary_value(&[within, outside]);
    let summary = value_object(&summary);
    assert_json_field(summary, "recoveries", 2_u64);
    assert_json_field(summary, "failures", 0_u64);
    assert_json_field(summary, "outside_bound", 1_u64);
    assert_json_field(summary, "all_recovered_within_bound", false);
}

#[test]
fn realistic_load_metadata_stamps_unique_sequence() {
    let sequence_key = Name::from_str("tx_sequence").expect("tx_sequence metadata key");
    let first = realistic_load_metadata(7);
    let second = realistic_load_metadata(8);

    assert_eq!(
        first.get(&sequence_key).map(ToString::to_string).as_deref(),
        Some("7")
    );
    assert_eq!(
        second
            .get(&sequence_key)
            .map(ToString::to_string)
            .as_deref(),
        Some("8")
    );
    assert_ne!(first, second);
}

#[test]
fn realistic_submit_retry_filter_only_matches_local_transport_errors() {
    for (message, expected) in [
        (
            "Failed to send http GET request to http://127.0.0.1:40097/v1/node/capabilities: tcp connect error: Connection refused",
            true,
        ),
        (
            "connection reset by peer while reading /v1/node/capabilities",
            true,
        ),
        ("transaction rejected: insufficient balance", false),
        ("validation failed after transaction reached Torii", false),
    ] {
        assert_eq!(
            realistic_submit_error_is_retryable_message(message),
            expected
        );
    }
}

#[test]
fn realistic_submit_already_known_filter_counts_queue_conflicts_as_accepts() {
    for (message, expected) in [
        (
            "Unexpected transaction response: 409 Conflict already_enqueued",
            true,
        ),
        ("transaction already present in the queue", true),
        ("transaction already committed to the blockchain", true),
        ("transaction rejected: insufficient balance", false),
    ] {
        assert_eq!(
            realistic_submit_error_is_already_known_message(message),
            expected
        );
    }
}

#[test]
fn realistic_submit_accept_quorum_requires_one_more_than_tolerated_faults() {
    for (peers, tolerated_faults, expected) in [(4, 0, 1), (4, 1, 2), (4, 2, 3), (1, 1, 1)] {
        assert_eq!(
            realistic_submit_accept_quorum(peers, tolerated_faults),
            expected
        );
    }
}

#[test]
fn realistic_npos_fee_funding_instruction_chunks_target_fee_asset() {
    let accounts = realistic_transfer_accounts(3, 7);
    let chunks = realistic_npos_fee_funding_instruction_chunks(&accounts);
    let fee_asset_definition_id = route_fee_asset_definition_id();

    assert_eq!(chunks.len(), 1);
    assert_eq!(chunks[0].len(), accounts.len());
    for (instruction, account) in chunks[0].iter().zip(&accounts) {
        let Some(iroha::data_model::isi::MintBox::Asset(mint)) = instruction
            .as_any()
            .downcast_ref::<iroha::data_model::isi::MintBox>(
        ) else {
            panic!("expected asset mint instruction");
        };
        assert_eq!(
            mint.destination(),
            &AssetId::new(fee_asset_definition_id.clone(), account.id.clone())
        );
        assert_eq!(
            mint.object(),
            &Quantity::from(ROUTE_VALIDATOR_FEE_SEED_AMOUNT)
        );
    }
}

#[test]
fn realistic_ram_lfe_email_receipt_is_signed_for_generated_email_claim() {
    let resolver = checked_localnet_smoke_keypair(
        b"integration_tests::realistic-ram-lfe-email-receipt-test".to_vec(),
        Algorithm::Ed25519,
    );
    let owner = (*ALICE_ID).clone();
    let (policy, program_policy) = realistic_ram_lfe_email_policy_bundle(&owner, &resolver);
    let context = realistic_ram_lfe_email_policy_context(policy.id.clone(), &program_policy)
        .expect("policy context");
    let account = realistic_ram_lfe_email_accounts(1, 9)
        .pop()
        .expect("account");

    let receipt =
        realistic_ram_lfe_email_receipt(&context, &resolver, &account.id, account.uaid, 7, 9);

    receipt
        .verify(resolver.public_key())
        .expect("receipt signature should verify");
    assert_eq!(receipt.payload.policy_id, policy.id);
    assert_eq!(receipt.payload.account_id, account.id);
    assert_eq!(receipt.payload.uaid, account.uaid);
    assert_eq!(
        receipt.payload.execution.associated_data_hash,
        Hash::new(&context.program_id_bytes)
    );
}

#[test]
fn localnet_smoke_fixture_keypairs_use_checked_seed_derivation() {
    let seed = b"integration_tests::sumeragi_localnet_smoke::checked-fixture".to_vec();
    let key_pair = checked_localnet_smoke_keypair(seed.clone(), Algorithm::Ed25519);
    let expected = KeyPair::try_from_seed(seed, Algorithm::Ed25519)
        .expect("derive expected localnet smoke fixture key");

    assert_eq!(key_pair.public_key(), expected.public_key());
    assert!(
        KeyPair::try_from_seed(vec![0; 32], Algorithm::Ed25519).is_err(),
        "checked localnet smoke fixtures must reject invalid Ed25519 seed material"
    );
}

#[test]
fn realistic_ram_lfe_email_claim_counts_are_deterministic() {
    let first = expected_realistic_ram_lfe_email_claim_counts(4, 25, 123);
    let second = expected_realistic_ram_lfe_email_claim_counts(4, 25, 123);
    assert_eq!(first, second);
    assert_eq!(first.iter().sum::<usize>(), 25);
    assert_ne!(
        first,
        expected_realistic_ram_lfe_email_claim_counts(4, 25, 124)
    );
}

#[test]
fn write_throughput_artifacts_writes_error_summary() {
    let dir = tempdir().expect("tempdir");
    let artifact_root = dir.path().join("artifacts");
    let network_dir = dir.path().join("network");
    let artifacts = ThroughputArtifacts {
        error: Some("boom".to_string()),
        samples: vec![queue_sample(Some("load"), 7, &[])],
        ..ThroughputArtifacts::default()
    };
    let peer_logs = peer_logs();

    let run_dir = write_throughput_artifacts(&artifact_root, &network_dir, &peer_logs, &artifacts)
        .expect("write artifacts");
    let summary = json_file(run_dir.join("summary.json"));
    let map = value_object(&summary);
    assert_json_field(map, "error", "boom".to_owned());
    let samples = json_file(run_dir.join("status_samples.json"));
    let Value::Array(samples) = samples else {
        panic!("expected samples array");
    };
    let sample = samples.first().map(value_object).expect("first sample");
    assert_json_field(sample, "phase", "load".to_owned());
}

#[test]
fn throughput_status_summary_uses_min_and_max_peer_values() {
    let statuses = vec![
        status_snapshot(10, 9, 4, 90, 0, 0),
        status_snapshot(12, 11, 7, 100, 2, 0),
    ];

    let summary = ThroughputStatusSummary::from_statuses(&statuses);

    assert_eq!(summary.min_blocks, 10);
    assert_eq!(summary.max_blocks, 12);
    assert_eq!(summary.min_blocks_non_empty, 9);
    assert_eq!(summary.max_blocks_non_empty, 11);
    assert_eq!(summary.min_txs_approved, 90);
    assert_eq!(summary.max_txs_rejected, 2);
    assert_eq!(summary.max_queue_size, 7);

    let live_statuses = [
        iroha::client::Status {
            blocks: 10,
            blocks_non_empty: 9,
            queue_size: 4,
            txs_approved: 90,
            ..Default::default()
        },
        iroha::client::Status {
            blocks: 12,
            blocks_non_empty: 11,
            queue_size: 7,
            txs_approved: 100,
            txs_rejected: 2,
            ..Default::default()
        },
    ];
    let live_summary = ThroughputStatusSummary::from_live_statuses(&live_statuses);
    assert_eq!(live_summary.min_blocks, summary.min_blocks);
    assert_eq!(
        live_summary.max_blocks_non_empty,
        summary.max_blocks_non_empty
    );
    assert_eq!(live_summary.max_txs_approved, summary.max_txs_approved);
    assert_eq!(live_summary.max_txs_rejected, summary.max_txs_rejected);
    assert_eq!(live_summary.max_queue_size, summary.max_queue_size);
}

#[test]
fn throughput_status_summary_can_ignore_one_lagging_peer_for_progress() {
    let statuses = vec![
        status_snapshot(201, 201, 1_847, 48_193, 0, 0),
        status_snapshot(208, 208, 517, 51_777, 0, 0),
        status_snapshot(208, 208, 525, 51_777, 1, 0),
    ];

    let summary = ThroughputStatusSummary::from_statuses_tolerating_lagging(&statuses, 1);

    assert_eq!(summary.min_blocks, 208);
    assert_eq!(summary.min_blocks_non_empty, 208);
    assert_eq!(summary.min_txs_approved, 51_777);
    assert_eq!(summary.max_blocks_non_empty, 208);
    assert_eq!(summary.max_txs_rejected, 1);
    assert_eq!(summary.max_queue_size, 1_847);
}

#[test]
fn throughput_status_summary_uses_strict_min_without_lag_tolerance() {
    let statuses = vec![
        status_snapshot(0, 7, 0, 70, 0, 0),
        status_snapshot(0, 9, 0, 90, 0, 0),
    ];

    let summary = ThroughputStatusSummary::from_statuses_tolerating_lagging(&statuses, 0);

    assert_eq!(summary.min_blocks_non_empty, 7);
    assert_eq!(summary.min_txs_approved, 70);
}

#[test]
fn height_quorum_with_bounded_lag_accepts_one_block_tail_lag() {
    let statuses = [
        block_status(2),
        block_status(3),
        block_status(3),
        block_status(3),
    ];

    assert!(height_quorum_with_bounded_lag(&statuses, 3, 3));
}

#[test]
fn height_quorum_with_bounded_lag_accepts_tolerated_tail_lag() {
    let statuses = [
        block_status(1),
        block_status(3),
        block_status(4),
        block_status(4),
    ];

    assert!(height_quorum_with_bounded_lag(&statuses, 3, 3));
}

#[test]
fn height_quorum_with_bounded_lag_rejects_missing_quorum_or_split_quorum() {
    let missing_quorum = [
        block_status(2),
        block_status(2),
        block_status(3),
        block_status(3),
    ];
    assert!(!height_quorum_with_bounded_lag(&missing_quorum, 3, 3));

    let split_quorum = [
        block_status(1),
        block_status(3),
        block_status(3),
        block_status(5),
    ];
    assert!(!height_quorum_with_bounded_lag(&split_quorum, 3, 3));
    assert!(!height_quorum_with_bounded_lag(&[], 3, 3));
}

#[test]
fn quorum_low_watermark_height_ignores_tolerated_tail_lag() {
    let statuses = [
        block_status(1),
        block_status(2),
        block_status(2),
        block_status(2),
    ];

    assert_eq!(quorum_low_watermark_height(&statuses, 1), 2);
    assert_eq!(quorum_low_watermark_height(&statuses, 0), 1);
    assert_eq!(quorum_low_watermark_height(&[], 1), 0);
}

#[test]
fn realistic_artifact_summary_counts_load_samples_and_keeps_zero_block_rates_finite() {
    let load_end = ThroughputStatusSummary {
        min_txs_approved: 10,
        ..ThroughputStatusSummary::default()
    };
    let final_status = ThroughputStatusSummary {
        min_txs_approved: 25,
        ..ThroughputStatusSummary::default()
    };
    let samples = vec![
        queue_sample(Some("load"), 1, &[]),
        queue_sample(Some("drain"), 2, &[]),
    ];

    let summary = realistic_artifact_summary(
        0,
        10,
        5,
        30,
        15,
        Duration::from_secs(5),
        Duration::from_secs(5),
        Duration::from_secs(8),
        load_end,
        final_status,
        0,
        0,
        &samples,
    );

    assert_eq!(summary.load_sample_count, 1);
    assert_eq!(summary.drain_elapsed_ms, 3_000);
    assert_eq!(summary.load_avg_secs_per_block, 0.0);
    assert_eq!(summary.avg_secs_per_block, 0.0);
    assert!(summary.final_committed_tps.is_finite());
}

#[test]
fn realistic_target_blocks_cover_load_capacity() {
    assert_target_blocks(&[
        (0, 216_000, 512, 422),
        (0, 36_000, 100, 360),
        (600, 36_000, 100, 600),
        (0, 36_001, 50, 721),
        (600, 36_000, 0, 600),
    ]);
}

#[test]
fn realistic_target_blocks_handle_extreme_counters() {
    assert_target_blocks(&[
        (0, u64::MAX, 1, u64::MAX),
        (0, u64::MAX, 2, 1_u64 << 63),
        (u64::MAX, 1, 1, u64::MAX),
        (u64::MAX - 1, 1, 0, u64::MAX - 1),
    ]);
}

#[test]
fn realistic_target_blocks_zero_transactions_never_inflates_default() {
    assert_target_blocks(&[(0, 0, 100, 0), (7, 0, 100, 7), (7, 0, 0, 7)]);
}

#[test]
fn realistic_target_blocks_rounds_up_partial_capacity() {
    assert_target_blocks(&[
        (0, 1, 100, 1),
        (0, 100, 100, 1),
        (0, 101, 100, 2),
        (1, 101, 100, 2),
    ]);
}

#[test]
fn realistic_target_blocks_handles_near_max_capacity_without_overflow() {
    assert_target_blocks(&[
        (0, u64::MAX, u64::MAX, 1),
        (0, u64::MAX - 1, u64::MAX, 1),
        (0, u64::MAX - 1, (u64::MAX / 2) + 1, 2),
    ]);
}

#[test]
fn max_queue_size_for_phase_filters_samples() {
    let samples = vec![
        queue_sample(Some("load"), 1, &[7]),
        queue_sample(Some("drain"), 2, &[99]),
        queue_sample(Some("load"), 3, &[11]),
    ];

    assert_eq!(max_queue_size_for_phase(&samples, "load"), 11);
    assert_eq!(max_queue_size_for_phase(&samples, "drain"), 99);
    assert_eq!(max_queue_size_for_phase(&samples, "missing"), 0);
}

#[test]
fn max_queue_size_for_phase_ignores_adversarial_non_matching_samples() {
    let samples = vec![
        queue_sample(None, 1, &[u64::MAX]),
        queue_sample(Some("Load"), 2, &[u64::MAX - 1]),
        queue_sample(Some("load"), 3, &[]),
        queue_sample(Some("load"), 4, &[13, 21]),
    ];

    assert_eq!(max_queue_size_for_phase(&samples, "load"), 21);
    assert_eq!(max_queue_size_for_phase(&samples, "Load"), u64::MAX - 1);
    assert_eq!(max_queue_size_for_phase(&samples, ""), 0);
}

#[test]
fn max_queue_size_for_phase_counts_all_matching_statuses_without_summing() {
    let samples = vec![
        queue_sample(Some("load"), 1, &[u64::MAX - 10, 9]),
        queue_sample(Some("drain"), 2, &[u64::MAX]),
        queue_sample(Some("load"), 3, &[u64::MAX - 1]),
    ];

    assert_eq!(max_queue_size_for_phase(&samples, "load"), u64::MAX - 1);
    assert_eq!(max_queue_size_for_phase(&samples, "drain"), u64::MAX);
}

#[test]
fn max_queue_size_for_phase_requires_exact_phase_match() {
    let samples = vec![
        queue_sample(Some("load "), 1, &[u64::MAX]),
        queue_sample(Some("load\n"), 2, &[u64::MAX - 1]),
        queue_sample(Some("load\0"), 3, &[u64::MAX - 2]),
        queue_sample(Some("load"), 4, &[5]),
    ];

    assert_eq!(max_queue_size_for_phase(&samples, "load"), 5);
    assert_eq!(max_queue_size_for_phase(&samples, "load "), u64::MAX);
}

#[test]
fn write_throughput_artifacts_writes_realistic_summary_and_sample_phases() {
    let dir = tempdir().expect("tempdir");
    let artifact_root = dir.path().join("artifacts");
    let network_dir = dir.path().join("network");
    let status = status_snapshot(5, 4, 3, 120, 0, 1);
    let summary = ThroughputStatusSummary::from_statuses(std::slice::from_ref(&status));
    let recovering_status = status_snapshot(4, 3, 0, 80, 0, 2);
    let healthy_status = status_snapshot(6, 5, 0, 150, 0, 1);
    let recovered_snapshot = Realistic30TpsSnapshotObservation {
        store_dir: "peer2/storage/snapshot".to_owned(),
        data_bytes: Some(4096),
        digest_bytes: Some(64),
        signature_bytes: Some(128),
        merkle_bytes: Some(256),
        data_modified_ms: Some(180),
        errors: Vec::new(),
    };
    let artifacts = ThroughputArtifacts {
        realistic: Some(ThroughputArtifactRealistic {
            baseline_non_empty: 1,
            baseline_approved: 8,
            target_non_empty: 4,
            target_approved: 98,
            submitted: 90,
            load_sample_count: 1,
            load_elapsed_ms: 3_000,
            submit_elapsed_ms: 3_000,
            drain_elapsed_ms: 1_000,
            total_elapsed_ms: 4_000,
            load_end: summary.clone(),
            final_status: summary,
            load_end_produced_blocks: 3,
            produced_blocks: 3,
            load_submitted_tps: 30.0,
            load_committed_tps: 28.0,
            final_committed_tps: 22.5,
            load_avg_secs_per_block: 1.0,
            avg_secs_per_block: 1.333,
        }),
        samples: vec![ThroughputSample {
            phase: Some("load".to_string()),
            timestamp_ms: 42,
            statuses: vec![status.clone()],
            sumeragi: Vec::new(),
        }],
        fault_windows: vec![fault_window(2, "peer2", "conflicting-ready", 100, 160)],
        status_recovery_samples: vec![Realistic30TpsStatusRecoverySample {
            last_error: Some("connection refused".to_string()),
            snapshot_after_shutdown: recovered_snapshot.clone(),
            snapshot_after_status: recovered_snapshot,
            ..recovery_sample(2, 170, 172, 210, 120_000, 4)
        }],
        catch_up_samples: vec![Realistic30TpsCatchUpSample {
            timestamp_ms: 200,
            recovering_peer_index: 2,
            target: catch_up_target(4, 98),
            recovering_status: Some(recovering_status),
            healthy_statuses: vec![status, healthy_status],
            healthy_status_error: None,
            recovering_no_progress_ms: 12_000,
        }],
        convergence_windows: vec![Realistic30TpsConvergenceWindow {
            healed_peer_index: 2,
            healed_fault: "conflicting-ready",
            started_ms: 170,
            ended_ms: 230,
            start_span: Some(convergence_span(4, 7, 98, 150)),
            end_span: convergence_span(8, 9, 180, 200),
        }],
        ..ThroughputArtifacts::default()
    };
    let peer_logs = peer_logs();

    let run_dir = write_throughput_artifacts(&artifact_root, &network_dir, &peer_logs, &artifacts)
        .expect("write artifacts");
    let summary = json_file(run_dir.join("summary.json"));
    let summary_map = value_object(&summary);
    let realistic = object_field(summary_map, "realistic");
    assert_json_field(realistic, "submitted", 90_u64);
    assert_json_field(realistic, "load_end_produced_blocks", 3_u64);
    let first_fault = first_object_field(summary_map, "fault_windows");
    assert_json_field(first_fault, "peer_index", 2_u64);
    assert_json_field(first_fault, "duration_ms", 60_u64);
    let first_status_recovery = first_object_field(summary_map, "status_recovery_samples");
    assert_json_field(first_status_recovery, "status_wait_ms", 38_u64);
    assert_json_field(first_status_recovery, "recovered_within_bound", true);
    let snapshot_after_shutdown = object_field(first_status_recovery, "snapshot_after_shutdown");
    assert_json_field(snapshot_after_shutdown, "bundle_complete", true);
    let status_recovery_summary = object_field(summary_map, "status_recovery_summary");
    assert_json_field(status_recovery_summary, "max_status_wait_ms", 38_u64);
    assert_json_field(status_recovery_summary, "outside_bound", 0_u64);
    assert_json_field(
        status_recovery_summary,
        "complete_bundle_after_shutdown",
        1_u64,
    );
    assert_json_field(
        status_recovery_summary,
        "all_complete_bundle_after_shutdown",
        true,
    );
    let first_catch_up = first_object_field(summary_map, "catch_up_samples");
    assert_json_field(first_catch_up, "recovering_peer_index", 2_u64);
    assert_json_field(first_catch_up, "recovering_no_progress_ms", 12_000_u64);
    let target = object_field(first_catch_up, "target");
    assert_json_field(target, "blocks_non_empty", 4_u64);
    assert_json_field(target, "txs_approved", 98_u64);
    let recovering_status = object_field(first_catch_up, "recovering_status");
    assert_json_field(recovering_status, "blocks_non_empty", 3_u64);
    assert_eq!(array_field(first_catch_up, "healthy_statuses").len(), 2);
    let healthy_summary = object_field(first_catch_up, "healthy_summary");
    assert_json_field(healthy_summary, "min_txs_approved", 120_u64);
    assert_json_field(healthy_summary, "max_txs_approved", 150_u64);
    let first_convergence = first_object_field(summary_map, "strict_convergence_windows");
    assert_json_field(first_convergence, "healed_peer_index", 2_u64);
    assert_json_field(first_convergence, "duration_ms", 60_u64);
    let strict_summary = object_field(summary_map, "strict_convergence_summary");
    assert_json_field(strict_summary, "post_heal_lag_windows", 1_u64);
    assert_json_field(strict_summary, "max_start_block_gap", 3_u64);

    let samples = json_file(run_dir.join("status_samples.json"));
    let sample = value_array(&samples)
        .first()
        .map(value_object)
        .expect("first status sample");
    assert_json_field(sample, "phase", "load".to_owned());
    let status = first_object_field(sample, "status");
    assert_json_field(status, "blocks_non_empty", 4_u64);
}

#[test]
fn throughput_payload_is_deterministic() {
    let payload = throughput_payload(7, 64, 123);
    let payload_repeat = throughput_payload(7, 64, 123);
    assert_eq!(payload, payload_repeat);
    assert_eq!(payload.len(), 64);
    assert!(payload.contains("localnet throughput 7"));
    let different = throughput_payload(8, 64, 123);
    assert_ne!(payload, different);
}

#[test]
fn metrics_url_handles_variants() {
    for input in [
        "http://127.0.0.1:8080",
        "http://127.0.0.1:8080/",
        "http://127.0.0.1:8080/metrics",
    ] {
        assert_eq!(metrics_url(input), "http://127.0.0.1:8080/metrics");
    }
}

#[test]
fn parse_prom_histogram_extracts_quantiles() {
    let payload = r#"
# HELP commit_time_ms Average block commit time on this peer
# TYPE commit_time_ms histogram
commit_time_ms_bucket{le="5"} 1
commit_time_ms_bucket{le="10"} 3
commit_time_ms_bucket{le="+Inf"} 4
commit_time_ms_sum 27
commit_time_ms_count 4
"#;
    let hist = parse_prom_histogram(payload, "commit_time_ms");
    assert_eq!(hist.count, 4);
    assert_eq!(hist.buckets.len(), 3);
    let p50 = hist.quantile(0.5).expect("p50");
    assert!((p50 - 7.5).abs() < 0.25);
}

#[test]
fn aggregate_histograms_sums_counts() {
    let h1 = HistogramSnapshot {
        buckets: vec![(1.0, 2), (2.0, 3)],
        sum: 5.0,
        count: 3,
    };
    let h2 = HistogramSnapshot {
        buckets: vec![(1.0, 1), (2.0, 2)],
        sum: 4.0,
        count: 2,
    };
    let merged = aggregate_histograms([&h1, &h2]);
    assert_eq!(merged.count, 5);
    assert_f64_eq(merged.sum, 9.0);
    assert_eq!(merged.buckets.len(), 2);
}

#[test]
fn commit_time_quantiles_use_delta_histogram() {
    let warmup = PeerMetricsSnapshot {
        peer: "peer0".to_string(),
        payload: String::new(),
        commit_time_hist: HistogramSnapshot {
            buckets: vec![(5.0, 1), (10.0, 2), (f64::INFINITY, 2)],
            sum: 15.0,
            count: 2,
        },
    };
    let steady = PeerMetricsSnapshot {
        peer: "peer0".to_string(),
        payload: String::new(),
        commit_time_hist: HistogramSnapshot {
            buckets: vec![(5.0, 1), (10.0, 4), (f64::INFINITY, 4)],
            sum: 35.0,
            count: 4,
        },
    };
    let (p95, p99, count) = commit_time_quantiles(&[warmup], &[steady]);
    assert_eq!(count, 2);
    assert_eq!(p95, Some(10));
    assert_eq!(p99, Some(10));
}

#[test]
fn rate_summary_reports_avg_and_max() {
    let (avg, max) = rate_summary(&[0, 10], &[10, 40], Duration::from_secs(10));
    assert_f64_eq(avg, 2.0);
    assert_f64_eq(max, 3.0);
}

#[test]
fn config_fingerprint_changes_on_update() {
    let dir = tempdir().expect("tempdir");
    let config_path = dir.path().join("config.base.toml");
    fs::write(&config_path, "a = 1").expect("write config");
    let first = config_fingerprint(dir.path())
        .expect("fingerprint")
        .expect("fingerprint value");
    fs::write(&config_path, "a = 2").expect("write config");
    let second = config_fingerprint(dir.path())
        .expect("fingerprint")
        .expect("fingerprint value");
    assert_ne!(first, second);
}

#[test]
fn status_snapshot_value_contains_only_general_telemetry() {
    let snapshot = StatusSnapshot {
        blocks: 1,
        blocks_non_empty: 1,
        queue_size: 2,
        txs_approved: 3,
        txs_rejected: 4,
        view_changes: 5,
    };
    let value = status_snapshot_value(&snapshot);
    let map = value_object(&value);
    assert_json_field(map, "blocks", 1_u64);
    assert!(!map.contains_key("leader_index"));
    assert!(!map.contains_key("highest_qc_height"));
    assert!(!map.contains_key("tx_queue_saturated"));
}

#[test]
fn sumeragi_snapshot_value_maps_fields() {
    let snapshot = SumeragiStatusSnapshot {
        tx_queue_depth: 3,
        tx_queue_capacity: 4,
        tx_queue_retained_bytes: 5,
        tx_queue_max_retained_bytes: 6,
        tx_queue_saturated: true,
        tx_queue_saturated_by_count: false,
        tx_queue_saturated_by_bytes: true,
        tx_queue_saturated_by_age: true,
        tx_queue_oldest_queued_age_ms: 7,
    };
    let value = sumeragi_snapshot_value(&snapshot);
    let map = value_object(&value);
    assert!(map.get("commit_qc_height").is_none());
    assert_json_field(map, "tx_queue_retained_bytes", 5_u64);
    assert_json_field(map, "tx_queue_saturated_by_bytes", true);
    assert_json_field(map, "tx_queue_oldest_queued_age_ms", 7_u64);
    assert_json_field(map, "tx_queue_saturated", true);
}
