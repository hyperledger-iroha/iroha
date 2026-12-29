//! Validate FASTPQ Metal queue overrides parse correctly from env and reject invalid values.
use std::{
    collections::HashMap,
    panic::{self, AssertUnwindSafe},
    path::PathBuf,
    sync::Once,
};

use iroha_config::parameters::{
    actual::{FastpqExecutionMode, FastpqPoseidonMode, Root as ActualConfig},
    defaults::zk::fastpq::{
        PROOF_SIDECAR_MAX_BYTES, PROOF_SIDECAR_MAX_RETRIES, PROOF_SIDECAR_QUEUE_CAP,
    },
    user::Root as UserConfig,
};
use iroha_config_base::{env::MockEnv, read::ConfigReader};

fn fixtures_dir() -> PathBuf {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        std::env::set_current_dir(env!("CARGO_MANIFEST_DIR"))
            .expect("tests run relative to crate root");
    });
    PathBuf::from("tests/fixtures")
}

fn load_with_env(env: MockEnv) -> ActualConfig {
    ConfigReader::new()
        .with_env(env)
        .read_toml_with_extends(fixtures_dir().join("base.toml"))
        .expect("fixture should load")
        .read_and_complete::<UserConfig>()
        .expect("user config should read")
        .parse()
        .expect("config should parse")
}

fn load_panics(env: MockEnv) -> bool {
    panic::catch_unwind(AssertUnwindSafe(|| {
        let _ = load_with_env(env);
    }))
    .is_err()
}

fn one_var_env(key: &str, value: &str) -> MockEnv {
    MockEnv::with_map(HashMap::from([(key.to_owned(), value.to_owned())]))
}

#[test]
fn metal_queue_overrides_parse_from_env() {
    let env = MockEnv::with_map(HashMap::from([
        ("FASTPQ_METAL_QUEUE_FANOUT".to_string(), "3".to_string()),
        (
            "FASTPQ_METAL_COLUMN_THRESHOLD".to_string(),
            "24".to_string(),
        ),
        ("FASTPQ_DEVICE_CLASS".to_string(), " apple-m4 ".to_string()),
        ("FASTPQ_CHIP_FAMILY".to_string(), "  m4".to_string()),
        ("FASTPQ_GPU_KIND".to_string(), "integrated ".to_string()),
        ("FASTPQ_METAL_MAX_IN_FLIGHT".to_string(), "5".to_string()),
        ("FASTPQ_METAL_THREADGROUP".to_string(), "128".to_string()),
        ("FASTPQ_METAL_TRACE".to_string(), "true".to_string()),
        ("FASTPQ_DEBUG_METAL_ENUM".to_string(), "1".to_string()),
        ("FASTPQ_DEBUG_FUSED".to_string(), "on".to_string()),
    ]));

    let cfg = load_with_env(env);
    let fastpq = &cfg.zk.fastpq;
    assert_eq!(fastpq.metal_queue_fanout, Some(3));
    assert_eq!(fastpq.metal_queue_column_threshold, Some(24));
    assert_eq!(fastpq.device_class.as_deref(), Some("apple-m4"));
    assert_eq!(fastpq.chip_family.as_deref(), Some("m4"));
    assert_eq!(fastpq.gpu_kind.as_deref(), Some("integrated"));
    assert_eq!(fastpq.metal_max_in_flight, Some(5));
    assert_eq!(fastpq.metal_threadgroup_width, Some(128));
    assert!(fastpq.metal_trace);
    assert!(fastpq.metal_debug_enum);
    assert!(fastpq.metal_debug_fused);
    assert_eq!(fastpq.execution_mode, FastpqExecutionMode::Cpu);
    assert_eq!(fastpq.poseidon_mode, FastpqPoseidonMode::Cpu);
    assert_eq!(fastpq.proof_sidecar_queue_cap, PROOF_SIDECAR_QUEUE_CAP);
    assert_eq!(
        fastpq.proof_sidecar_max_bytes.get(),
        PROOF_SIDECAR_MAX_BYTES.get()
    );
    assert_eq!(fastpq.proof_sidecar_max_retries, PROOF_SIDECAR_MAX_RETRIES);
}

#[test]
fn metal_queue_overrides_reject_invalid_values() {
    let bad_fanout = one_var_env("FASTPQ_METAL_QUEUE_FANOUT", "0");
    let bad_threshold = one_var_env("FASTPQ_METAL_COLUMN_THRESHOLD", "0");
    let bad_max_in_flight = one_var_env("FASTPQ_METAL_MAX_IN_FLIGHT", "0");
    let bad_threadgroup = one_var_env("FASTPQ_METAL_THREADGROUP", "0");

    assert!(load_panics(bad_fanout), "fanout <1 must be rejected");

    assert!(
        load_panics(bad_threshold),
        "column threshold <=0 must be rejected"
    );

    assert!(
        load_panics(bad_max_in_flight),
        "max_in_flight <=0 must be rejected"
    );

    assert!(
        load_panics(bad_threadgroup),
        "threadgroup width <=0 must be rejected"
    );
}
