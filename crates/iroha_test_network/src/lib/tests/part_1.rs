#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::{
    collections::HashSet,
    env,
    ffi::{OsStr, OsString},
    fs, io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use iroha_config::parameters::defaults;
use iroha_core::sumeragi::consensus::compute_consensus_fingerprint_from_params;
use iroha_crypto::Algorithm;
use iroha_data_model::{
    block::{
        decode_framed_signed_block, decode_versioned_signed_block,
        deframe_versioned_signed_block_bytes,
    },
    isi::{Instruction, SetParameter},
    parameter::{Parameter, system::consensus_metadata},
    transaction::{Executable, ExecutableBatchItem},
};
use iroha_version::{Version, codec::EncodeVersioned};
use tempfile::tempdir;
use tokio::sync::{Mutex as AsyncMutex, MutexGuard as AsyncMutexGuard};
use toml::Value as TomlValue;

use super::*;

static LOG_ENV_GUARD: AsyncMutex<()> = AsyncMutex::const_new(());
/// Serializes async tests that override `TEST_NETWORK_BIN_*` variables so they
/// cannot leak into concurrently running cases.
static PROGRAM_BIN_ENV_GUARD: AsyncMutex<()> = AsyncMutex::const_new(());
/// Serializes mutations of client timeout overrides.
static CLIENT_ENV_GUARD: AsyncMutex<()> = AsyncMutex::const_new(());
/// Serializes mutations of config env overrides so local parsing ignores host overrides.
static CONFIG_ENV_GUARD: AsyncMutex<()> = AsyncMutex::const_new(());
/// Serializes network permit env overrides so tests do not race on temp directories.
///
/// Tests needing both guards must acquire `CONFIG_ENV_GUARD` first.
static NETWORK_PERMIT_ENV_GUARD: AsyncMutex<()> = AsyncMutex::const_new(());

fn lock_env_guard(mutex: &'static AsyncMutex<()>) -> AsyncMutexGuard<'static, ()> {
    mutex.blocking_lock()
}

async fn lock_env_guard_async(mutex: &'static AsyncMutex<()>) -> AsyncMutexGuard<'static, ()> {
    mutex.lock().await
}

fn skip_network_tests(test_name: &str) -> bool {
    static LOOPBACK_BIND_ALLOWED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let can_bind = *LOOPBACK_BIND_ALLOWED
        .get_or_init(|| std::net::TcpListener::bind(("127.0.0.1", 0)).is_ok());
    if can_bind {
        false
    } else {
        eprintln!("skipping {test_name}: environment denies binding TCP sockets on 127.0.0.1");
        true
    }
}

fn set_env_var<K, V>(key: K, value: V)
where
    K: AsRef<OsStr>,
    V: AsRef<OsStr>,
{
    unsafe { std::env::set_var(key, value) }
}

fn remove_env_var<K>(key: K)
where
    K: AsRef<OsStr>,
{
    unsafe { std::env::remove_var(key) }
}

struct EnvVarRestore {
    key: &'static str,
    previous: Option<OsString>,
}

impl EnvVarRestore {
    fn set<K: AsRef<OsStr>>(key: &'static str, value: K) -> Self {
        let previous = env::var_os(key);
        set_env_var(key, value);
        Self { key, previous }
    }
}

impl Drop for EnvVarRestore {
    fn drop(&mut self) {
        if let Some(value) = self.previous.take() {
            set_env_var(self.key, value);
        } else {
            remove_env_var(self.key);
        }
    }
}

#[test]
fn config_env_override_keys_include_core_settings() {
    let keys = config_env_override_keys();
    assert!(keys.contains(&"API_ADDRESS"));
    assert!(keys.contains(&"P2P_ADDRESS"));
    assert!(keys.contains(&"CHAIN"));
    assert!(!keys.is_empty());
}

#[test]
fn strip_config_env_overrides_marks_keys_for_removal() {
    struct DummyCommand {
        removed: Vec<String>,
    }

    impl CommandEnv for DummyCommand {
        fn env_remove(&mut self, key: &str) {
            self.removed.push(key.to_string());
        }
    }

    let mut cmd = DummyCommand {
        removed: Vec::new(),
    };
    strip_config_env_overrides(&mut cmd);
    let removed: HashSet<_> = cmd.removed.into_iter().collect();
    assert!(removed.contains("API_ADDRESS"));
    assert!(removed.contains("P2P_ADDRESS"));
    assert!(removed.contains("CHAIN"));
}

#[test]
fn network_parallelism_env_override_applies() {
    let _guard = lock_env_guard(&NETWORK_PERMIT_ENV_GUARD);
    let _parallel_guard = EnvVarRestore::set(NETWORK_PARALLELISM_ENV, "2");
    let _serialize_guard = EnvVarRestore::set(SERIALIZE_NETWORKS_ENV, "0");
    assert_eq!(network_parallelism_limit(), 2);
}

#[test]
fn network_parallelism_defaults_to_serial_networks() {
    let _guard = lock_env_guard(&NETWORK_PERMIT_ENV_GUARD);
    remove_env_var(NETWORK_PARALLELISM_ENV);
    let _serialize_guard = EnvVarRestore::set(SERIALIZE_NETWORKS_ENV, "0");
    assert_eq!(
        network_parallelism_limit(),
        DEFAULT_NETWORK_PARALLELISM_LIMIT
    );
}

#[test]
fn serialization_overrides_parallelism_limit() {
    let _guard = lock_env_guard(&NETWORK_PERMIT_ENV_GUARD);
    let _parallel_guard = EnvVarRestore::set(NETWORK_PARALLELISM_ENV, "4");
    let _serialize_guard = EnvVarRestore::set(SERIALIZE_NETWORKS_ENV, "1");
    assert_eq!(network_parallelism_limit(), 1);
}

#[test]
fn status_results_satisfy_predicate_requires_all_successes() {
    let predicate = BlockHeight::predicate_total(2);

    assert!(Network::status_results_satisfy_predicate(
        vec![
            Ok::<BlockHeight, ()>(BlockHeight {
                total: 2,
                non_empty: 1
            }),
            Ok::<BlockHeight, ()>(BlockHeight {
                total: 3,
                non_empty: 2
            }),
        ],
        &predicate
    ));
    assert!(!Network::status_results_satisfy_predicate(
        vec![Ok::<BlockHeight, ()>(BlockHeight {
            total: 1,
            non_empty: 1
        })],
        &predicate
    ));
    assert!(!Network::status_results_satisfy_predicate(
        vec![Err::<BlockHeight, ()>(())],
        &predicate
    ));
}

#[test]
fn network_permit_wait_timeout_env_override_applies() {
    let _guard = lock_env_guard(&NETWORK_PERMIT_ENV_GUARD);

    remove_env_var(NETWORK_PERMIT_WAIT_TIMEOUT_ENV);
    assert_eq!(
        network_permit_wait_timeout(),
        Some(NETWORK_PERMIT_WAIT_TIMEOUT_DEFAULT)
    );

    let _timeout_guard = EnvVarRestore::set(NETWORK_PERMIT_WAIT_TIMEOUT_ENV, "250ms");
    assert_eq!(
        network_permit_wait_timeout(),
        Some(Duration::from_millis(250))
    );

    drop(_timeout_guard);

    let _timeout_guard = EnvVarRestore::set(NETWORK_PERMIT_WAIT_TIMEOUT_ENV, "0");
    assert_eq!(network_permit_wait_timeout(), None);
}

#[test]
fn permit_dir_env_override_wins() {
    let _guard = lock_env_guard(&NETWORK_PERMIT_ENV_GUARD);
    let dir = tempdir().expect("permit dir");
    let _dir_guard = EnvVarRestore::set(NETWORK_PERMIT_DIR_ENV, dir.path());

    assert_eq!(permit_dir(), dir.path());
}

#[cfg(unix)]
#[test]
fn default_permit_dir_is_namespaced_by_parent_pid() {
    let _guard = lock_env_guard(&NETWORK_PERMIT_ENV_GUARD);
    remove_env_var(NETWORK_PERMIT_DIR_ENV);

    let dir = permit_dir();
    let expected_prefix = std::env::temp_dir().join("iroha_test_network_permits");
    assert!(
        dir.starts_with(&expected_prefix),
        "default permit dir should use temp root {expected_prefix:?}, got {dir:?}"
    );

    let expected_namespace = format!("ppid-{}", nix::unistd::getppid().as_raw());
    assert_eq!(
        dir.file_name().and_then(OsStr::to_str),
        Some(expected_namespace.as_str()),
        "default permit dir should be namespaced by parent pid"
    );
}

#[test]
fn describe_permit_holders_reports_lock_owner() {
    let _guard = lock_env_guard(&NETWORK_PERMIT_ENV_GUARD);
    let dir = tempdir().expect("permit dir");
    let _dir_guard = EnvVarRestore::set(NETWORK_PERMIT_DIR_ENV, dir.path());

    let path = dir.path().join("permit-0.lock");
    let mut file = fs::File::create(&path).expect("create permit lock");
    writeln!(file, "pid={}", std::process::id()).expect("write pid");
    writeln!(file, "started=1").expect("write started");

    let holders = describe_permit_holders(1);
    assert!(
        holders.contains("slot=0"),
        "expected slot details in holder summary: {holders}"
    );
    assert!(
        holders.contains(&format!("pid={}", std::process::id())),
        "expected pid details in holder summary: {holders}"
    );
    #[cfg(unix)]
    assert!(
        holders.contains("alive=yes"),
        "expected liveness details in holder summary: {holders}"
    );
}

#[test]
fn acquire_network_permit_panics_after_wait_timeout() {
    let _guard = lock_env_guard(&NETWORK_PERMIT_ENV_GUARD);
    let dir = tempdir().expect("permit dir");
    let _dir_guard = EnvVarRestore::set(NETWORK_PERMIT_DIR_ENV, dir.path());
    let _parallel_guard = EnvVarRestore::set(NETWORK_PARALLELISM_ENV, "1");
    let _serialize_guard = EnvVarRestore::set(SERIALIZE_NETWORKS_ENV, "0");
    let _timeout_guard = EnvVarRestore::set(NETWORK_PERMIT_WAIT_TIMEOUT_ENV, "25ms");

    let path = dir.path().join("permit-0.lock");
    let mut file = fs::File::create(&path).expect("create permit lock");
    writeln!(file, "pid={}", std::process::id()).expect("write pid");
    writeln!(file, "started=1").expect("write started");

    let started = std::time::Instant::now();
    let panic = match std::panic::catch_unwind(acquire_network_permit) {
        Ok(_) => panic!("acquire_network_permit should panic when wait timeout elapses"),
        Err(panic) => panic,
    };
    let panic_message = panic
        .downcast_ref::<&str>()
        .map(std::string::ToString::to_string)
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "<missing panic message>".to_owned());
    assert!(
        panic_message.contains("timed out"),
        "panic should explain permit wait timeout, got: {panic_message}"
    );
    assert!(
        started.elapsed() >= Duration::from_millis(20),
        "permit wait should not panic before timeout elapsed"
    );
}

#[test]
fn peer_startup_timeout_override_is_applied() {
    if skip_network_tests("peer_startup_timeout_override_is_applied") {
        return;
    }
    let network = build_with_isolated_permit(
        NetworkBuilder::new()
            .with_min_peers(4)
            .with_peer_startup_timeout(Duration::from_secs(300)),
    );
    assert_eq!(network.peer_startup_timeout(), Duration::from_secs(300));
}

#[test]
fn sync_timeout_override_is_applied() {
    if skip_network_tests("sync_timeout_override_is_applied") {
        return;
    }
    let network = build_with_isolated_permit(
        NetworkBuilder::new()
            .with_min_peers(4)
            .with_sync_timeout(Duration::from_secs(300)),
    );
    assert_eq!(network.sync_timeout(), Duration::from_secs(300));
}

#[test]
fn with_base_seed_if_unset_sets_only_when_missing() {
    let builder = NetworkBuilder::new().with_base_seed_if_unset("seed-a");
    assert_eq!(builder.seed.as_deref(), Some("seed-a"));

    let builder = NetworkBuilder::new()
        .with_base_seed("seed-b")
        .with_base_seed_if_unset("seed-c");
    assert_eq!(builder.seed.as_deref(), Some("seed-b"));
}

#[test]
fn cloned_builder_recipe_allocates_an_isolated_network_environment() {
    if skip_network_tests("cloned_builder_recipe_allocates_an_isolated_network_environment") {
        return;
    }

    let recipe = NetworkBuilder::new()
        .with_peers(4)
        .with_base_seed("fresh-network-retry-recipe");
    let first = build_with_isolated_permit(recipe.clone());
    let second = build_with_isolated_permit(recipe);

    assert_ne!(
        first.env_dir(),
        second.env_dir(),
        "each build of one retry recipe must own a fresh filesystem root"
    );
    assert_eq!(
        first
            .peers()
            .iter()
            .map(NetworkPeer::id)
            .collect::<Vec<_>>(),
        second
            .peers()
            .iter()
            .map(NetworkPeer::id)
            .collect::<Vec<_>>(),
        "fresh attempts must preserve the deterministic test topology"
    );
    for (first_peer, second_peer) in first.peers().iter().zip(second.peers()) {
        assert_ne!(first_peer.dir, second_peer.dir);
        assert_ne!(first_peer.p2p_address(), second_peer.p2p_address());
        assert_ne!(first_peer.api_address(), second_peer.api_address());
    }
}

#[test]
fn peer_startup_timeout_applies_per_peer_floor() {
    if skip_network_tests("peer_startup_timeout_applies_per_peer_floor") {
        return;
    }
    let _timeout_guard = EnvVarRestore::set("IROHA_TEST_PEER_START_TIMEOUT_SECS", "10");
    let network = build_with_isolated_permit(NetworkBuilder::new().with_min_peers(4));
    let expected = Duration::from_secs(
        PEER_STARTUP_TIMEOUT_PER_PEER_SECS.saturating_mul(network.peers().len() as u64),
    );
    assert_eq!(network.peer_startup_timeout(), expected);
}

#[test]
fn network_permit_creates_and_clears_lock_file() {
    let _guard = lock_env_guard(&NETWORK_PERMIT_ENV_GUARD);
    let dir = tempdir().expect("permit dir");
    let _dir_guard = EnvVarRestore::set(NETWORK_PERMIT_DIR_ENV, dir.path());
    let _parallel_guard = EnvVarRestore::set(NETWORK_PARALLELISM_ENV, "1");
    let _serialize_guard = EnvVarRestore::set(SERIALIZE_NETWORKS_ENV, "0");

    let permit = acquire_network_permit();
    let file_count = fs::read_dir(dir.path())
        .expect("permit dir listing")
        .count();
    assert_eq!(file_count, 1, "expected a single permit file");
    drop(permit);

    let file_count = fs::read_dir(dir.path())
        .expect("permit dir listing")
        .count();
    assert_eq!(file_count, 0, "permit file should be removed");
}

#[cfg(unix)]
#[test]
fn stale_permit_file_is_reclaimed() {
    let _guard = lock_env_guard(&NETWORK_PERMIT_ENV_GUARD);
    let dir = tempdir().expect("permit dir");
    let _dir_guard = EnvVarRestore::set(NETWORK_PERMIT_DIR_ENV, dir.path());
    let _parallel_guard = EnvVarRestore::set(NETWORK_PARALLELISM_ENV, "1");
    let _serialize_guard = EnvVarRestore::set(SERIALIZE_NETWORKS_ENV, "0");
    let path = dir.path().join("permit-0.lock");
    let mut file = fs::File::create(&path).expect("stale permit file");
    writeln!(file, "pid={}", i32::MAX).expect("write pid");

    let permit = try_acquire_file_permit(1).expect("expected reclaimed permit");
    drop(permit);
}

#[cfg(unix)]
#[test]
fn pid_alive_detects_current_and_dead_processes() {
    assert_eq!(pid_alive(std::process::id()), Some(true));
    assert_eq!(pid_alive(i32::MAX as u32), Some(false));
}

#[test]
fn config_requires_sora_profile_ignores_env_overrides() {
    let _guard = lock_env_guard(&CONFIG_ENV_GUARD);
    struct EnvRestore {
        key: &'static str,
        previous: Option<OsString>,
    }

    impl EnvRestore {
        fn set(key: &'static str, value: OsString) -> Self {
            let previous = env::var_os(key);
            set_env_var(key, value);
            Self { key, previous }
        }

        fn clear(key: &'static str) -> Self {
            let previous = env::var_os(key);
            remove_env_var(key);
            Self { key, previous }
        }
    }

    impl Drop for EnvRestore {
        fn drop(&mut self) {
            if let Some(value) = self.previous.take() {
                set_env_var(self.key, value);
            } else {
                remove_env_var(self.key);
            }
        }
    }

    let _public_key_guard = EnvRestore::set(
        "PUBLIC_KEY",
        OsString::from(ALICE_KEYPAIR.public_key().to_string()),
    );
    let _private_key_guard = EnvRestore::clear("PRIVATE_KEY");

    let layer = Table::new().write(["torii", "sorafs", "storage", "enabled"], true);
    assert!(
        config_requires_sora_profile(&[layer]),
        "profile detection should not be influenced by host env overrides"
    );
}

#[tokio::test]
async fn once_block_falls_back_to_storage_snapshot() {
    let dir = tempdir().expect("tempdir");
    let pipeline_dir = dir.path().join("storage/blocks/lane_000_default/pipeline");
    fs::create_dir_all(&pipeline_dir).expect("pipeline dir");

    let mut index =
        fs::File::create(pipeline_dir.join(PIPELINE_SIDECARS_INDEX_FILE)).expect("index file");
    for height in 1u64..=2 {
        index
            .write_all(&height.to_le_bytes())
            .expect("height entry");
        index.write_all(&1u64.to_le_bytes()).expect("len entry");
    }

    let (events_tx, _events_rx) = tokio::sync::broadcast::channel(4);
    let (block_height, _rx) = tokio::sync::watch::channel(None);

    let storage_root = dir.path().to_path_buf();

    let peer = NetworkPeer {
        mnemonic: "once-block-fallback".to_string(),
        span: tracing::Span::none(),
        key_pair: KeyPair::try_random().expect("generate once-block fallback peer key"),
        streaming_key_pair: KeyPair::try_random()
            .expect("generate once-block fallback streaming key"),
        bls_key_pair: None,
        bls_pop: None,
        dir: storage_root,
        run: Arc::new(tokio::sync::Mutex::new(None)),
        runs_count: Arc::new(AtomicUsize::new(0)),
        is_running: Arc::new(AtomicBool::new(true)),
        events: events_tx,
        block_height,
        stderr_live: Arc::new(StdMutex::new(LiveStderrState::default())),
        startup_probe: Arc::new(StdMutex::new(PeerStartupProbe::default())),
        start_context: Arc::new(StdMutex::new(None)),
        program: Program::Irohad,
        consensus_message_control: None,
        port_p2p: Arc::new(AllocatedPort::new()),
        port_api: Arc::new(AllocatedPort::new()),
    };

    let result = tokio::time::timeout(Duration::from_secs(1), peer.once_block(2)).await;
    assert!(
        result.is_ok(),
        "once_block should observe storage height via fallback"
    );
}

#[tokio::test]
async fn wait_for_block_1_with_watchdog_uses_storage_on_status_failure() {
    let dir = tempdir().expect("tempdir");
    let pipeline_dir = dir.path().join("storage/blocks/lane_000_default/pipeline");
    fs::create_dir_all(&pipeline_dir).expect("pipeline dir");
    write_sidecar_index(&pipeline_dir, 1);

    let (events_tx, _events_rx) = tokio::sync::broadcast::channel(4);
    let (block_height, _rx) = tokio::sync::watch::channel(None);

    let storage_root = dir.path().to_path_buf();

    let peer = NetworkPeer {
        mnemonic: "wait-block-watchdog".to_string(),
        span: tracing::Span::none(),
        key_pair: KeyPair::try_random().expect("generate wait-block watchdog peer key"),
        streaming_key_pair: KeyPair::try_random()
            .expect("generate wait-block watchdog streaming key"),
        bls_key_pair: None,
        bls_pop: None,
        dir: storage_root,
        run: Arc::new(tokio::sync::Mutex::new(None)),
        runs_count: Arc::new(AtomicUsize::new(0)),
        is_running: Arc::new(AtomicBool::new(true)),
        events: events_tx,
        block_height,
        stderr_live: Arc::new(StdMutex::new(LiveStderrState::default())),
        startup_probe: Arc::new(StdMutex::new(PeerStartupProbe::default())),
        start_context: Arc::new(StdMutex::new(None)),
        program: Program::Irohad,
        consensus_message_control: None,
        port_p2p: Arc::new(AllocatedPort::new()),
        port_api: Arc::new(AllocatedPort::new()),
    };

    let mnemonic = peer.mnemonic().to_string();
    let result = tokio::time::timeout(
        Duration::from_secs(1),
        Network::wait_for_block_1_with_watchdog(&peer, 0, &mnemonic, "test"),
    )
    .await;
    assert!(
        result.is_ok(),
        "wait_for_block_1_with_watchdog should return when storage has block 1"
    );
}

#[tokio::test]
async fn wait_for_block_1_with_watchdog_uses_best_effort_height_without_storage() {
    let dir = tempdir().expect("tempdir");
    let (events_tx, _events_rx) = tokio::sync::broadcast::channel(4);
    let (block_height, _rx) = tokio::sync::watch::channel(Some(BlockHeight {
        total: 1,
        non_empty: 1,
    }));

    let peer = NetworkPeer {
        mnemonic: "wait-block-best-effort".to_string(),
        span: tracing::Span::none(),
        key_pair: KeyPair::try_random().expect("generate wait-block best-effort peer key"),
        streaming_key_pair: KeyPair::try_random()
            .expect("generate wait-block best-effort streaming key"),
        bls_key_pair: None,
        bls_pop: None,
        dir: dir.path().to_path_buf(),
        run: Arc::new(tokio::sync::Mutex::new(None)),
        runs_count: Arc::new(AtomicUsize::new(0)),
        is_running: Arc::new(AtomicBool::new(true)),
        events: events_tx,
        block_height,
        stderr_live: Arc::new(StdMutex::new(LiveStderrState::default())),
        startup_probe: Arc::new(StdMutex::new(PeerStartupProbe::default())),
        start_context: Arc::new(StdMutex::new(None)),
        program: Program::Irohad,
        consensus_message_control: None,
        port_p2p: Arc::new(AllocatedPort::new()),
        port_api: Arc::new(AllocatedPort::new()),
    };

    let mnemonic = peer.mnemonic().to_string();
    let result = tokio::time::timeout(
        Duration::from_secs(1),
        Network::wait_for_block_1_with_watchdog(&peer, 0, &mnemonic, "test"),
    )
    .await;
    assert!(
        result.is_ok(),
        "wait_for_block_1_with_watchdog should return when best-effort height already reached block 1"
    );
}

#[test]
fn startup_snapshot_formats_compact_sumeragi_v2_progress_state() {
    let dir = tempdir().expect("tempdir");
    let v2 = PeerSumeragiV2Snapshot {
        height: 1,
        view: 13,
        generation: 17,
        phase: "Commit".to_string(),
        body_state: "Validated".to_string(),
        leader: 2,
        locked_prepare_qc: Some("h1/v6/Prepare/block=799af30d96fa".to_string()),
        highest_prepare_qc: Some("h1/v6/Prepare/block=799af30d96fa".to_string()),
        prepare_quorums: vec!["h1/v6:signers=3/3,power=3/4".to_string()],
        commit_quorums: vec!["h1/v6:signers=2/3,power=2/4".to_string()],
        timeout_quorums: vec!["h1/v13:signers=2/3,power=2/4,tc=false".to_string()],
        outbound_intents: vec!["CommitVote@h1/v6:Sent".to_string()],
        work: "candidate=Complete,recovery=Idle,store=Complete,validation=Complete,application=Idle,successor=Idle".to_string(),
        queues: vec!["DeferredProgress=1/64,oldest=50ms,debt=2".to_string()],
        last_progress: Some(
            "TimeoutCertificateInstalled@h1/v12/g16,age=10000ms".to_string(),
        ),
        no_progress_age_ms: 70_000,
        blocker: Some("CommitQuorumMissing".to_string()),
        ignore_counts: vec!["Duplicate=42".to_string()],
        restart_required: false,
        pending_persistence_id: None,
    };

    let rendered = PeerStartupState {
        index: 3,
        mnemonic: "diagnostic-peer".to_string(),
        is_running: true,
        last_block: Some(BlockHeight {
            total: 0,
            non_empty: 0,
        }),
        logs: PeerLogSnapshot::default(),
        status_snapshot: Some(PeerStatusSnapshot::default()),
        status_error: None,
        status_unix_timestamp_ms: Some(1),
        sumeragi_v2_snapshot: Some(v2),
        sumeragi_v2_error: None,
        sumeragi_v2_unix_timestamp_ms: Some(2),
        storage: PeerStorageSnapshot::capture(dir.path().join("storage"), false),
    }
    .to_string();

    for expected in [
        "sumeragi_v2=ok(h1/v13/g17",
        "phase=Commit body=Validated leader=2",
        "lock=h1/v6/Prepare/block=799af30d96fa",
        "highest=h1/v6/Prepare/block=799af30d96fa",
        "quorums=P[h1/v6:signers=3/3,power=3/4] C[h1/v6:signers=2/3,power=2/4] T[h1/v13:signers=2/3,power=2/4,tc=false]",
        "intents=[CommitVote@h1/v6:Sent]",
        "work=[candidate=Complete",
        "queues=[DeferredProgress=1/64,oldest=50ms,debt=2]",
        "progress=TimeoutCertificateInstalled@h1/v12/g16,age=10000ms",
        "no_progress=70000ms blocker=CommitQuorumMissing",
        "ignores=[Duplicate=42] restart=false persist=-)@2ms",
    ] {
        assert!(
            rendered.contains(expected),
            "startup diagnostic omitted `{expected}`: {rendered}"
        );
    }
}

/// Restores environment variable to its previous value when dropped.
struct EnvVarGuard {
    key: &'static str,
    original: Option<OsString>,
}

impl EnvVarGuard {
    fn cleared(key: &'static str) -> Self {
        let original = env::var_os(key);
        remove_env_var(key);
        Self { key, original }
    }
}

#[test]
fn cargo_build_enables_bundled_rans() {
    assert!(
        build_env_overrides()
            .iter()
            .any(|(key, value)| *key == "ENABLE_RANS_BUNDLES" && *value == "1")
    );
}

#[test]
fn preflight_bind_detects_in_use_port() {
    let listener = match std::net::TcpListener::bind(("127.0.0.1", 0)) {
        Ok(listener) => listener,
        Err(err) => {
            if err.kind() == io::ErrorKind::PermissionDenied {
                eprintln!("skipping preflight_bind_detects_in_use_port: {err}");
                return;
            }
            panic!("unexpected error binding ephemeral port: {err}");
        }
    };
    let addr = listener
        .local_addr()
        .expect("listener should expose local address");
    let addr = SocketAddr::from(addr);

    let result = preflight_bind_addresses([addr]);
    match result {
        Err(err) if err.kind() == io::ErrorKind::AddrInUse => {}
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
            eprintln!("skipping preflight check: {err}");
        }
        Err(err) => panic!("unexpected preflight bind error: {err}"),
        Ok(()) => panic!("preflight should fail when port is already in use"),
    }
}

#[test]
fn bind_preflight_runs_only_before_first_start_attempt() {
    assert!(should_run_bind_preflight_for_runs_started(0));
    assert!(!should_run_bind_preflight_for_runs_started(1));
    assert!(!should_run_bind_preflight_for_runs_started(2));
}

#[test]
fn startup_warn_gate_waits_for_grace() {
    let grace = Duration::from_millis(25);
    let gate = StartupWarnGate::new(grace);
    assert!(!gate.should_warn());
    thread::sleep(grace + Duration::from_millis(10));
    assert!(gate.should_warn());
    // Subsequent warnings should be throttled until the interval elapses.
    assert!(!gate.should_warn());
    thread::sleep(STARTUP_STATUS_WARN_INTERVAL);
    assert!(gate.should_warn());
}

#[test]
fn status_error_is_connection_refused_detects_io_error() {
    let err = std::io::Error::new(ErrorKind::ConnectionRefused, "refused");
    let report = Report::from(err);
    assert!(status_error_is_connection_refused(&report));
}

#[test]
fn status_error_is_connection_refused_detects_nested_io_error() {
    let report = Err::<(), Report>(Report::from(std::io::Error::new(
        ErrorKind::ConnectionRefused,
        "refused",
    )))
    .wrap_err("client status probe failed")
    .unwrap_err();

    assert!(status_error_is_connection_refused(&report));
}

#[test]
fn status_error_is_connection_refused_ignores_other_errors() {
    let err = std::io::Error::other("other");
    let report = Report::from(err);
    assert!(!status_error_is_connection_refused(&report));
}

#[test]
fn status_error_is_connection_refused_ignores_nested_non_refusal_io_errors() {
    let report = Err::<(), Report>(Report::from(std::io::Error::new(
        ErrorKind::AddrInUse,
        "address already in use",
    )))
    .wrap_err("client status probe failed")
    .unwrap_err();

    assert!(!status_error_is_connection_refused(&report));
}

#[test]
fn status_error_is_torii_query_backpressure_detects_status_throttle() {
    let report = eyre!(
        "Norito decode failed: Unexpected status response; status: 429 Too Many Requests; response body: Reached the limit of parallel queries"
    );

    assert!(status_error_is_torii_query_backpressure(&report));
}

#[test]
fn status_error_is_torii_query_backpressure_detects_nested_status_throttle() {
    let report = Err::<(), Report>(eyre!(
        "Unexpected status response; status: 429 Too Many Requests; response body: Reached the limit of parallel queries"
    ))
    .wrap_err("client status probe failed")
    .unwrap_err();

    assert!(status_error_is_torii_query_backpressure(&report));
}

#[test]
fn status_error_is_torii_query_backpressure_ignores_other_throttles() {
    let report = eyre!("Unexpected status response; status: 429 Too Many Requests");

    assert!(!status_error_is_torii_query_backpressure(&report));
}

#[test]
fn status_error_is_torii_query_backpressure_ignores_limit_phrase_without_429() {
    let report = eyre!("Reached the limit of parallel queries while validating locally");

    assert!(!status_error_is_torii_query_backpressure(&report));
}

#[test]
fn status_error_is_torii_query_backpressure_ignores_split_status_and_limit_causes() {
    let report = Err::<(), Report>(eyre!("Reached the limit of parallel queries"))
        .wrap_err("Unexpected status response; status: 429 Too Many Requests")
        .unwrap_err();

    assert!(!status_error_is_torii_query_backpressure(&report));
}

#[test]
fn torii_request_error_is_transient_detects_query_timeout() {
    let report = eyre!(
        "Failed to send http POST request to http://127.0.0.1:47173/v1/query\n\nCaused by:\n   0: error sending request for url\n   1: operation timed out"
    );

    assert!(torii_request_error_is_transient(&report));
}

#[test]
fn torii_request_error_is_transient_detects_connection_reset_transport() {
    let report = eyre!(
        "Failed to send http POST request to http://127.0.0.1:47173/v1/query\n\nCaused by:\n   0: error sending request for url\n   1: connection reset"
    );

    assert!(torii_request_error_is_transient(&report));
}

#[test]
fn torii_request_error_is_transient_detects_connect_error_phrase() {
    let report = eyre!(
        "Failed to send http POST request to http://127.0.0.1:47173/v1/query\n\nCaused by:\n   0: client error (Connect)\n   1: Connection refused"
    );

    assert!(torii_request_error_is_transient(&report));
}

#[test]
fn torii_request_error_is_transient_detects_raw_connection_refused_io_error() {
    let report = Report::from(std::io::Error::new(
        ErrorKind::ConnectionRefused,
        "connection refused",
    ));

    assert!(torii_request_error_is_transient(&report));
}

#[test]
fn torii_request_error_is_transient_requires_http_transport_context() {
    let report = eyre!("connection reset while applying local validation");

    assert!(!torii_request_error_is_transient(&report));
}

#[test]
fn torii_request_error_is_transient_ignores_plain_timeout_without_http_context() {
    let report = eyre!("operation timed out while applying local validation");

    assert!(!torii_request_error_is_transient(&report));
}

#[test]
fn torii_request_error_is_transient_ignores_http_context_without_transport_failure() {
    let report = eyre!(
        "Failed to send http POST request to http://127.0.0.1:47173/v1/query\n\nCaused by:\n   0: validation rejected duplicate domain"
    );

    assert!(!torii_request_error_is_transient(&report));
}

#[test]
fn torii_request_error_is_transient_ignores_backpressure_phrase_without_status() {
    let report = eyre!(
        "Failed to send http POST request to http://127.0.0.1:47173/v1/query\n\nCaused by:\n   0: Reached the limit of parallel queries"
    );

    assert!(!torii_request_error_is_transient(&report));
}

#[test]
fn torii_request_error_is_transient_ignores_validation_errors() {
    let report = eyre!("Validation failed: domain already exists");

    assert!(!torii_request_error_is_transient(&report));
}

#[test]
fn client_status_timeout_defaults_are_generous() {
    let _guard = lock_env_guard(&CLIENT_ENV_GUARD);
    let _secs_guard = EnvVarGuard::cleared("IROHA_TEST_CLIENT_STATUS_TIMEOUT_SECS");
    let _ms_guard = EnvVarGuard::cleared("IROHA_TEST_CLIENT_STATUS_TIMEOUT_MS");

    assert_eq!(
        client_status_timeout_env(),
        CLIENT_STATUS_TIMEOUT_DEFAULT,
        "default client status timeout should tolerate slow integration runs",
    );
}

#[test]
fn client_request_timeout_defaults_match_client_config_default() {
    let _guard = lock_env_guard(&CLIENT_ENV_GUARD);
    let _secs_guard = EnvVarGuard::cleared("IROHA_TEST_CLIENT_REQUEST_TIMEOUT_SECS");
    let _ms_guard = EnvVarGuard::cleared("IROHA_TEST_CLIENT_REQUEST_TIMEOUT_MS");

    assert_eq!(
        client_request_timeout_env(),
        iroha::config::DEFAULT_TORII_REQUEST_TIMEOUT,
        "test-network clients should inherit the same routed request budget as normal clients",
    );
}

#[test]
fn client_ttl_exceeds_status_timeout_by_default() {
    let _guard = lock_env_guard(&CLIENT_ENV_GUARD);
    let _status_secs_guard = EnvVarGuard::cleared("IROHA_TEST_CLIENT_STATUS_TIMEOUT_SECS");
    let _status_ms_guard = EnvVarGuard::cleared("IROHA_TEST_CLIENT_STATUS_TIMEOUT_MS");
    let _ttl_secs_guard = EnvVarGuard::cleared("IROHA_TEST_CLIENT_TTL_SECS");
    let _ttl_ms_guard = EnvVarGuard::cleared("IROHA_TEST_CLIENT_TTL_MS");

    let status_timeout = client_status_timeout_env();
    let ttl = client_ttl_env(status_timeout);
    assert_eq!(
        ttl, CLIENT_TTL_DEFAULT,
        "default TTL should stay above the status timeout cushion"
    );
}

#[tokio::test]
async fn shutdown_resets_running_flag_even_if_monitor_is_absent() {
    if skip_network_tests("shutdown_resets_running_flag_even_if_monitor_is_absent") {
        return;
    }

    let env = Environment::new();
    let peer = NetworkPeer::builder().build(&env);

    let (shutdown_tx, _shutdown_rx) = tokio::sync::oneshot::channel();
    let tasks = tokio::task::JoinSet::new();
    let (fatal_tx, mut fatal_rx) = watch::channel(false);
    {
        let mut guard = peer.run.lock().await;
        *guard = Some(PeerRun {
            tasks,
            shutdown: shutdown_tx,
            fatal_tx: fatal_tx.clone(),
            pid: None,
        });
    }
    peer.is_running.store(true, Ordering::Relaxed);

    let notify_wait = fatal_rx.changed();
    tokio::pin!(notify_wait);
    peer.shutdown().await;

    assert!(!peer.is_running());
    assert!(peer.run.lock().await.is_none());
    tokio::time::timeout(Duration::from_secs(1), &mut notify_wait)
        .await
        .expect("shutdown should notify fatal listeners")
        .expect("fatal signal should be delivered");
}

#[tokio::test]
async fn shutdown_if_started_returns_false_when_peer_is_not_running() {
    if skip_network_tests("shutdown_if_started_returns_false_when_peer_is_not_running") {
        return;
    }

    let env = Environment::new();
    let peer = NetworkPeer::builder().build(&env);
    assert!(
        !peer.shutdown_if_started().await,
        "shutdown_if_started should be a no-op when the peer never started"
    );
}

#[tokio::test]
async fn network_drop_cleanup_tolerates_peer_that_already_stopped() {
    if skip_network_tests("network_drop_cleanup_tolerates_peer_that_already_stopped") {
        return;
    }

    let env = Environment::new();
    let running_peer = NetworkPeer::builder().build(&env);
    let stopped_peer = NetworkPeer::builder().build(&env);

    let (shutdown_tx, _shutdown_rx) = tokio::sync::oneshot::channel();
    let tasks = tokio::task::JoinSet::new();
    let (fatal_tx, _fatal_rx) = watch::channel(false);
    {
        let mut guard = running_peer.run.lock().await;
        *guard = Some(PeerRun {
            tasks,
            shutdown: shutdown_tx,
            fatal_tx,
            pid: None,
        });
    }
    running_peer.is_running.store(true, Ordering::Relaxed);

    shutdown_peers_for_drop(vec![running_peer.clone(), stopped_peer.clone()]).await;

    assert!(!running_peer.is_running());
    assert!(running_peer.run.lock().await.is_none());
    assert!(!stopped_peer.is_running());
    assert!(stopped_peer.run.lock().await.is_none());
}

#[tokio::test]
async fn network_shutdown_clears_stale_peer_runs_even_when_not_marked_running() {
    if skip_network_tests("network_shutdown_clears_stale_peer_runs_even_when_not_marked_running") {
        return;
    }

    let network = NetworkBuilder::new().build();
    let peer = network
        .peers()
        .first()
        .expect("network builder creates at least one peer")
        .clone();

    let (shutdown_tx, _shutdown_rx) = tokio::sync::oneshot::channel();
    let tasks = tokio::task::JoinSet::new();
    let (fatal_tx, _fatal_rx) = watch::channel(false);
    {
        let mut guard = peer.run.lock().await;
        *guard = Some(PeerRun {
            tasks,
            shutdown: shutdown_tx,
            fatal_tx,
            pid: None,
        });
    }
    peer.is_running.store(false, Ordering::Relaxed);

    network.shutdown().await;

    assert!(
        peer.run.lock().await.is_none(),
        "network shutdown should clear stale peer run handles"
    );
}

impl Drop for EnvVarGuard {
    fn drop(&mut self) {
        if let Some(value) = self.original.as_ref() {
            set_env_var(self.key, value);
        } else {
            remove_env_var(self.key);
        }
    }
}

#[test]
fn write_base_config_uses_addr_literals() {
    let env = Environment::new();
    let peer = NetworkPeer::builder().build(&env);
    peer.write_base_config();
    let base_path = peer.dir.join("config.base.toml");
    let contents = fs::read_to_string(&base_path).expect("read base config");
    let parsed: TomlValue = toml::from_str(&contents).expect("parse config.toml");

    let network = parsed
        .get("network")
        .and_then(TomlValue::as_table)
        .expect("network table exists");
    let torii = parsed
        .get("torii")
        .and_then(TomlValue::as_table)
        .expect("torii table exists");

    for key in ["address", "public_address"] {
        let value = network
            .get(key)
            .and_then(TomlValue::as_str)
            .unwrap_or_else(|| panic!("{key} missing"));
        assert!(
            value.starts_with("addr:"),
            "{key} should be addr literal, got {value}"
        );
        let body = norito::literal::parse("addr", value).expect("parse addr literal");
        let port_p2p: u16 = **peer.port_p2p;
        assert!(
            body.ends_with(&port_p2p.to_string()),
            "{key} literal body should contain peer port"
        );
    }

    let torii_addr = torii
        .get("address")
        .and_then(TomlValue::as_str)
        .expect("torii.address present");
    assert!(
        torii_addr.starts_with("addr:"),
        "torii.address should be addr literal, got {torii_addr}"
    );
    let torii_body = norito::literal::parse("addr", torii_addr).expect("parse torii addr literal");
    let port_api: u16 = **peer.port_api;
    assert!(
        torii_body.ends_with(&port_api.to_string()),
        "torii literal body should contain API port"
    );
}

#[test]
fn has_committed_block_detects_indexed_pipeline_layouts() {
    let env = Environment::new();
    let modern_peer = NetworkPeer::builder().build(&env);

    let modern_dir = modern_peer
        .dir
        .join("storage")
        .join("blocks")
        .join("lane_000_default")
        .join("pipeline");
    fs::create_dir_all(&modern_dir).expect("create modern pipeline dir");
    write_sidecar_index(&modern_dir, 1);
    assert!(modern_peer.has_committed_block(1));
    assert!(!modern_peer.has_committed_block(2));
}

#[test]
fn has_committed_block_uses_resolved_kura_store_dir() {
    let env = Environment::new();
    let peer = NetworkPeer::builder().build(&env);
    let custom_storage_dir = peer.dir.join("custom-storage");
    let pipeline_dir = custom_storage_dir
        .join("blocks")
        .join("lane_000_default")
        .join("pipeline");
    fs::create_dir_all(&pipeline_dir).expect("create custom pipeline dir");
    write_sidecar_index(&pipeline_dir, 1);

    {
        let mut context = peer
            .start_context
            .lock()
            .expect("startup context lock should not be poisoned");
        *context = Some(PeerStartContext {
            run_num: 1,
            config_path: peer.dir.join("run-1-config.toml"),
            genesis_path: None,
            stdout_path: peer.dir.join("run-1-stdout.log"),
            stderr_path: peer.dir.join("run-1-stderr.log"),
            kura_store_dir_key: "kura.store_dir".to_string(),
            kura_store_dir: custom_storage_dir.clone(),
            kura_store_dir_value: custom_storage_dir.display().to_string(),
        });
    }

    assert!(peer.has_committed_block(1));
    assert!(!peer.has_committed_block(2));
}

#[test]
fn detect_block_height_reads_lane_pipeline_index() {
    let env = Environment::new();
    let peer = NetworkPeer::builder().build(&env);
    let pipeline_dir = peer
        .dir
        .join("storage")
        .join("blocks")
        .join("lane_000_default")
        .join("pipeline");
    fs::create_dir_all(&pipeline_dir).expect("create lane pipeline dir");
    write_sidecar_index(&pipeline_dir, 3);

    let height =
        detect_block_height_from_storage(&peer.dir.join("storage"), 0).expect("detect height");
    assert_eq!(height.total, 3);
    assert_eq!(height.non_empty, 3);
}

#[test]
fn detect_block_height_prefers_block_hashes_over_pipeline() {
    let env = Environment::new();
    let peer = NetworkPeer::builder().build(&env);
    let lane_dir = peer
        .dir
        .join("storage")
        .join("blocks")
        .join("lane_000_default");
    let pipeline_dir = lane_dir.join("pipeline");
    fs::create_dir_all(&pipeline_dir).expect("create lane pipeline dir");
    write_sidecar_index(&pipeline_dir, 3);
    fs::write(lane_dir.join("blocks.hashes"), vec![0u8; 32]).expect("write blocks hash file");

    let height =
        detect_block_height_from_storage(&peer.dir.join("storage"), 0).expect("detect height");
    assert_eq!(height.total, 1);
    assert_eq!(height.non_empty, 1);
}

#[test]
fn best_effort_block_height_uses_storage_without_status() {
    let env = Environment::new();
    let peer = NetworkPeer::builder().build(&env);
    let pipeline_dir = peer
        .dir
        .join("storage")
        .join("blocks")
        .join("lane_000_default")
        .join("pipeline");
    fs::create_dir_all(&pipeline_dir).expect("create pipeline dir");
    write_sidecar_index(&pipeline_dir, 2);

    let height = peer.best_effort_block_height().expect("best-effort height");
    assert_eq!(height.total, 2);
    assert_eq!(height.non_empty, 2);
}

#[test]
fn last_known_peers_reflects_recorded_status() {
    let env = Environment::new();
    let peer = NetworkPeer::builder().build(&env);
    let status = Status {
        peers: 5,
        blocks: 1,
        blocks_non_empty: 1,
        ..Status::default()
    };
    let _ = NetworkPeer::record_probe_status(&peer.startup_probe, &status);

    assert_eq!(peer.last_known_peers(), Some(5));
}

#[cfg(test)]
fn write_sidecar_index(pipeline_dir: &Path, entries: u64) {
    let mut index_bytes = Vec::new();
    for i in 0..entries {
        index_bytes.extend_from_slice(&0u64.to_le_bytes());
        index_bytes.extend_from_slice(&(i + 1).to_le_bytes());
    }
    fs::write(pipeline_dir.join(PIPELINE_SIDECARS_DATA_FILE), b"sidecar")
        .expect("write sidecar data");
    fs::write(
        pipeline_dir.join(PIPELINE_SIDECARS_INDEX_FILE),
        &index_bytes,
    )
    .expect("write sidecar index");
}

#[test]
fn write_base_config_copies_rans_tables() {
    let env = Environment::new();
    let peer = NetworkPeer::builder().build(&env);
    peer.write_base_config();
    let tables_path = peer
        .dir
        .join("codec")
        .join("rans")
        .join("tables")
        .join("rans_seed0.toml");
    assert!(
        tables_path.exists(),
        "expected deterministic rANS tables at {}",
        tables_path.display()
    );
}

#[test]
fn trusted_peers_use_addr_literals() {
    let network = build_with_isolated_permit(NetworkBuilder::new().with_peers(2));
    let mut layers = network.config_layers();
    let base_layer = layers
        .next()
        .expect("base config layer present")
        .into_owned();
    let trusted_peers = base_layer
        .get("trusted_peers")
        .and_then(TomlValue::as_array)
        .expect("trusted_peers array present");
    assert!(
        !trusted_peers.is_empty(),
        "trusted_peers should contain entries"
    );

    for entry in trusted_peers {
        let peer_literal = entry
            .as_str()
            .unwrap_or_else(|| panic!("trusted_peers entry should be string"));
        let (_, addr_literal) = peer_literal
            .rsplit_once('@')
            .unwrap_or_else(|| panic!("trusted peer entry malformed: {peer_literal}"));
        assert!(
            addr_literal.starts_with("addr:"),
            "trusted peer address should be literal: {addr_literal}"
        );
        let _body =
            norito::literal::parse("addr", addr_literal).expect("parse trusted peer literal");
    }
}

#[test]
fn with_min_peers_clamps_builder() {
    let network = build_with_isolated_permit(NetworkBuilder::new().with_peers(2).with_min_peers(4));
    assert_eq!(network.peers().len(), 4);

    let network = build_with_isolated_permit(NetworkBuilder::new().with_peers(5).with_min_peers(4));
    assert_eq!(network.peers().len(), 5);
}

#[test]
fn network_builder_defaults_to_four_peers() {
    let network = build_with_isolated_permit(NetworkBuilder::new());
    assert_eq!(network.peers().len(), DEFAULT_NETWORK_PEERS);
}

#[test]
fn enables_norito_rpc_ga_stage_for_test_networks() {
    let network = build_with_isolated_permit(NetworkBuilder::new());
    let base_layer = network
        .config_layers()
        .find(|layer| {
            layer
                .as_ref()
                .get("torii")
                .and_then(TomlValue::as_table)
                .and_then(|torii| torii.get("transport"))
                .is_some()
        })
        .expect("base config layer present")
        .into_owned();

    let torii_table = base_layer
        .get("torii")
        .and_then(TomlValue::as_table)
        .expect("torii table present");
    let transport_table = torii_table
        .get("transport")
        .and_then(TomlValue::as_table)
        .expect("torii.transport table present");
    let norito_rpc_table = transport_table
        .get("norito_rpc")
        .and_then(TomlValue::as_table)
        .expect("torii.transport.norito_rpc table present");

    let stage = norito_rpc_table
        .get("stage")
        .and_then(TomlValue::as_str)
        .expect("stage should be present");
    assert_eq!(
        stage, "ga",
        "default NetworkBuilder must enable GA Norito-RPC for tests"
    );
    let enabled = norito_rpc_table
        .get("enabled")
        .and_then(TomlValue::as_bool)
        .unwrap_or(false);
    assert!(
        enabled,
        "Norito-RPC must stay enabled for auto-built test networks"
    );
}

#[test]
fn workspace_fingerprint_detects_source_modifications() {
    let temp = tempdir().expect("temporary workspace");
    let root = temp.path();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"member\"]\n",
    )
    .expect("write manifest");
    fs::create_dir_all(root.join("member/src")).expect("create member src directory");
    let file = root.join("member/src/lib.rs");
    fs::write(&file, b"pub fn greet() {}\n").expect("write source file");

    let initial = workspace_fingerprint(root).expect("initial fingerprint");
    thread::sleep(Duration::from_millis(20));
    fs::write(&file, b"pub fn greet() { println!(\"hi\"); }\n").expect("update source file");
    let updated = workspace_fingerprint(root).expect("updated fingerprint");

    assert_ne!(initial, updated);
}

#[test]
fn workspace_fingerprint_ignores_target_directory() {
    let temp = tempdir().expect("temporary workspace");
    let root = temp.path();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"member\"]\n",
    )
    .expect("write manifest");
    fs::create_dir_all(root.join("member/src")).expect("create member src directory");
    fs::write(root.join("member/src/lib.rs"), b"pub fn greet() {}\n").expect("write source file");

    fs::create_dir_all(root.join("member/target")).expect("create target directory");
    let artifact = root.join("member/target").join("artifact");
    fs::write(&artifact, b"one").expect("write artifact");

    let before = workspace_fingerprint(root).expect("initial fingerprint");
    thread::sleep(Duration::from_millis(20));
    fs::write(&artifact, b"two").expect("update artifact");
    let after = workspace_fingerprint(root).expect("post-artifact fingerprint");

    assert_eq!(before, after);

    thread::sleep(Duration::from_millis(20));
    fs::write(root.join("member/src/lib.rs"), b"pub fn greet() { 1 }\n")
        .expect("update source file");
    let final_fp = workspace_fingerprint(root).expect("final fingerprint");

    assert_ne!(after, final_fp);
}

#[test]
fn workspace_fingerprint_respects_gitignore_directories() {
    let temp = tempdir().expect("temporary workspace");
    let root = temp.path();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"member\"]\n",
    )
    .expect("write manifest");
    fs::write(root.join(".gitignore"), "member/ignored/\n").expect("write gitignore");
    fs::create_dir_all(root.join("member/src")).expect("create member src directory");
    fs::create_dir_all(root.join("member/ignored")).expect("create ignored directory");
    fs::write(root.join("member/src/lib.rs"), b"pub fn greet() {}\n").expect("write source file");
    let ignored_file = root.join("member/ignored/data.bin");
    fs::write(&ignored_file, b"a").expect("write ignored file");

    let before = workspace_fingerprint(root).expect("initial fingerprint");
    thread::sleep(Duration::from_millis(20));
    fs::write(&ignored_file, b"b").expect("update ignored file");
    let after = workspace_fingerprint(root).expect("post-ignore fingerprint");

    assert_eq!(before, after);

    fs::write(root.join("member/src/lib.rs"), b"pub fn greet() { 2 }\n")
        .expect("update source file");
    let final_fp = workspace_fingerprint(root).expect("final fingerprint");

    assert_ne!(after, final_fp);
}

#[test]
fn workspace_fingerprint_respects_gitignore_globs() {
    let temp = tempdir().expect("temporary workspace");
    let root = temp.path();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"member\"]\n",
    )
    .expect("write manifest");
    fs::write(root.join(".gitignore"), "target*/\n*.log\n").expect("write gitignore");
    fs::create_dir_all(root.join("member/src")).expect("create member src directory");
    fs::write(root.join("member/src/lib.rs"), b"pub fn greet() {}\n").expect("write source file");

    let target_dir = root.join("member/target-codex");
    fs::create_dir_all(&target_dir).expect("create target-codex directory");
    let target_artifact = target_dir.join("artifact");
    fs::write(&target_artifact, b"one").expect("write target artifact");

    let log_path = root.join("member/build.log");
    fs::write(&log_path, b"initial").expect("write log file");

    let before = workspace_fingerprint(root).expect("initial fingerprint");
    thread::sleep(Duration::from_millis(20));
    fs::write(&target_artifact, b"two").expect("update target artifact");
    fs::write(&log_path, b"updated").expect("update log file");
    let after = workspace_fingerprint(root).expect("post-ignore fingerprint");

    assert_eq!(before, after);

    thread::sleep(Duration::from_millis(20));
    fs::write(root.join("member/src/lib.rs"), b"pub fn greet() { 3 }\n")
        .expect("update source file");
    let final_fp = workspace_fingerprint(root).expect("final fingerprint");

    assert_ne!(after, final_fp);
}

#[test]
fn fingerprint_with_build_args_changes_on_arg_differences() {
    let base = 42_u64;
    let args_a = vec![
        OsString::from("--features"),
        OsString::from("expensive-telemetry"),
    ];
    let args_b = vec![
        OsString::from("--features"),
        OsString::from("other-feature"),
    ];

    let fingerprint_a = fingerprint_with_build_args(base, &args_a);
    let fingerprint_b = fingerprint_with_build_args(base, &args_b);
    assert_ne!(fingerprint_a, fingerprint_b);
    assert_eq!(fingerprint_a, fingerprint_with_build_args(base, &args_a));
}

#[test]
fn workspace_fingerprint_ignores_custom_target_dir_env() {
    let _guard = lock_env_guard(&PROGRAM_BIN_ENV_GUARD);
    let temp = tempdir().expect("temporary workspace");
    let root = temp.path();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"member\"]\n",
    )
    .expect("write manifest");
    fs::create_dir_all(root.join("member/src")).expect("create member src directory");
    fs::write(root.join("member/src/lib.rs"), b"pub fn greet() {}\n").expect("write source file");

    let _override_guard = EnvVarGuard::cleared(IROHA_TEST_TARGET_DIR_ENV);
    let _target_guard = EnvVarRestore::set("CARGO_TARGET_DIR", "member/build-output");
    let target_dir = root.join("member/build-output");
    fs::create_dir_all(&target_dir).expect("create target directory");
    let artifact = target_dir.join("artifact");
    fs::write(&artifact, b"one").expect("write target artifact");

    let before = workspace_fingerprint(root).expect("initial fingerprint");
    thread::sleep(Duration::from_millis(20));
    fs::write(&artifact, b"two").expect("update target artifact");
    let after = workspace_fingerprint(root).expect("post-artifact fingerprint");

    assert_eq!(before, after);

    thread::sleep(Duration::from_millis(20));
    fs::write(root.join("member/src/lib.rs"), b"pub fn greet() { 4 }\n")
        .expect("update source file");
    let final_fp = workspace_fingerprint(root).expect("final fingerprint");

    assert_ne!(after, final_fp);
}

#[test]
fn workspace_fingerprint_ignores_test_target_dir_env() {
    let _guard = lock_env_guard(&PROGRAM_BIN_ENV_GUARD);
    let temp = tempdir().expect("temporary workspace");
    let root = temp.path();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"member\"]\n",
    )
    .expect("write manifest");
    fs::create_dir_all(root.join("member/src")).expect("create member src directory");
    fs::write(root.join("member/src/lib.rs"), b"pub fn greet() {}\n").expect("write source file");

    let _cargo_guard = EnvVarGuard::cleared("CARGO_TARGET_DIR");
    let _target_guard = EnvVarRestore::set(IROHA_TEST_TARGET_DIR_ENV, "member/test-output");
    let target_dir = root.join("member/test-output");
    fs::create_dir_all(&target_dir).expect("create test target directory");
    let artifact = target_dir.join("artifact");
    fs::write(&artifact, b"one").expect("write target artifact");

    let before = workspace_fingerprint(root).expect("initial fingerprint");
    thread::sleep(Duration::from_millis(20));
    fs::write(&artifact, b"two").expect("update target artifact");
    let after = workspace_fingerprint(root).expect("post-artifact fingerprint");

    assert_eq!(before, after);

    thread::sleep(Duration::from_millis(20));
    fs::write(root.join("member/src/lib.rs"), b"pub fn greet() { 5 }\n")
        .expect("update source file");
    let final_fp = workspace_fingerprint(root).expect("final fingerprint");

    assert_ne!(after, final_fp);
}

#[test]
fn resolve_target_dir_prefers_test_override_and_namespaces_cargo() {
    let _guard = lock_env_guard(&PROGRAM_BIN_ENV_GUARD);
    let temp = tempdir().expect("temporary workspace");
    let root = temp.path();

    let _clear_release = EnvVarGuard::cleared(IROHA_RELEASE_SOURCE_MANIFEST_SHA256_ENV);
    let _clear_prebuilt = EnvVarGuard::cleared(IROHA_RELEASE_PREBUILT_MANIFEST_SHA256_ENV);
    let _clear_test = EnvVarGuard::cleared(IROHA_TEST_TARGET_DIR_ENV);
    let _clear_cargo = EnvVarGuard::cleared("CARGO_TARGET_DIR");
    assert_eq!(
        resolve_target_dir(root),
        root.join("target").join(IROHA_TEST_TARGET_SUBDIR)
    );

    let _cargo_guard = EnvVarRestore::set("CARGO_TARGET_DIR", "cargo-target");
    assert_eq!(
        resolve_target_dir(root),
        root.join("cargo-target").join(IROHA_TEST_TARGET_SUBDIR)
    );

    let _test_guard = EnvVarRestore::set(IROHA_TEST_TARGET_DIR_ENV, "test-target");
    assert_eq!(resolve_target_dir(root), root.join("test-target"));
}

struct ReleasePrebuiltFixture {
    _temp: tempfile::TempDir,
    repo: PathBuf,
    source_manifest_sha256: String,
    cargo_lock_sha256: String,
    target: PathBuf,
    manifest: PathBuf,
    manifest_sha256: String,
}

impl Drop for ReleasePrebuiltFixture {
    fn drop(&mut self) {
        for directory in [
            self.target.join("message-control/release"),
            self.target.join("message-control"),
            self.target.join("release"),
            self.target.clone(),
        ] {
            set_mode(&directory, 0o700);
        }
    }
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .unwrap_or_else(|err| panic!("set mode {mode:04o} on {}: {err}", path.display()));
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) {}

fn release_manifest_text(
    source_manifest_sha256: &str,
    cargo_lock_sha256: &str,
    target: &Path,
) -> String {
    let mut rows = vec![
        ("schema_version".to_owned(), "2".to_owned()),
        (
            "source_manifest_sha256".to_owned(),
            source_manifest_sha256.to_owned(),
        ),
        ("cargo_lock_sha256".to_owned(), cargo_lock_sha256.to_owned()),
        ("cargo_version_sha256".to_owned(), "c".repeat(64)),
        ("rustc_version_sha256".to_owned(), "d".repeat(64)),
        ("host_triple".to_owned(), "test-host".to_owned()),
        ("target_triple".to_owned(), "test-target".to_owned()),
        ("profile".to_owned(), "release".to_owned()),
        (
            "bundle_dir".to_owned(),
            target
                .to_str()
                .expect("fixture target must be Unicode")
                .to_owned(),
        ),
    ];
    for kind in ReleasePrebuiltBinary::ALL {
        let path = target.join(kind.relative_path());
        let bytes = fs::read(&path).expect("read fixture release binary");
        let prefix = kind.manifest_prefix();
        rows.extend([
            (
                format!("{prefix}_relative_path"),
                kind.relative_path().to_owned(),
            ),
            (format!("{prefix}_sha256"), hex_lower(&sha256(&bytes))),
            (format!("{prefix}_size_bytes"), bytes.len().to_string()),
            (
                format!("{prefix}_mode_octal"),
                RELEASE_BINARY_MODE_OCTAL.to_owned(),
            ),
        ]);
    }
    let mut text = String::new();
    for (key, value) in rows {
        text.push_str(&key);
        text.push('\t');
        text.push_str(&value);
        text.push('\n');
    }
    text
}

fn create_release_prebuilt_fixture() -> ReleasePrebuiltFixture {
    let temp = tempdir().expect("temporary release workspace");
    let repo = temp.path().join("repo");
    fs::create_dir_all(&repo).expect("create release workspace");
    let cargo_lock = repo.join("Cargo.lock");
    fs::write(&cargo_lock, b"release-lock-v1\n").expect("write Cargo.lock");
    let cargo_lock_sha256 = hex_lower(&sha256(b"release-lock-v1\n"));
    let source_manifest_sha256 = "a".repeat(64);
    let target = repo
        .join("target")
        .join(SUMERAGI_V2_RELEASE_TARGET_SUBDIR)
        .join(&source_manifest_sha256)
        .join(SUMERAGI_V2_RELEASE_PROGRAMS_SUBDIR)
        .join("invocation.A1b2C3");
    for kind in ReleasePrebuiltBinary::ALL {
        let path = target.join(kind.relative_path());
        fs::create_dir_all(path.parent().expect("binary parent")).expect("create binary parent");
        fs::write(
            &path,
            format!("{} release executable\n", kind.manifest_prefix()),
        )
        .expect("write release binary");
        set_mode(&path, RELEASE_BINARY_MODE);
    }
    let manifest = target.join(SUMERAGI_V2_PREBUILT_MANIFEST);
    let manifest_text = release_manifest_text(&source_manifest_sha256, &cargo_lock_sha256, &target);
    fs::write(&manifest, &manifest_text).expect("write prebuilt manifest");
    set_mode(&manifest, RELEASE_MANIFEST_MODE);
    for directory in [
        target.join("message-control/release"),
        target.join("message-control"),
        target.join("release"),
        target.clone(),
    ] {
        set_mode(&directory, RELEASE_BINARY_MODE);
    }
    let manifest_sha256 = hex_lower(&sha256(manifest_text.as_bytes()));
    ReleasePrebuiltFixture {
        _temp: temp,
        repo,
        source_manifest_sha256,
        cargo_lock_sha256,
        target,
        manifest,
        manifest_sha256,
    }
}

fn release_prebuilt_env(
    fixture: &ReleasePrebuiltFixture,
    manifest_sha256: &str,
    reentrant: &str,
) -> Vec<EnvVarRestore> {
    vec![
        EnvVarRestore::set(
            IROHA_RELEASE_SOURCE_MANIFEST_SHA256_ENV,
            &fixture.source_manifest_sha256,
        ),
        EnvVarRestore::set(IROHA_RELEASE_PREBUILT_MANIFEST_SHA256_ENV, manifest_sha256),
        EnvVarRestore::set(
            IROHA_RELEASE_CARGO_LOCK_SHA256_ENV,
            &fixture.cargo_lock_sha256,
        ),
        EnvVarRestore::set(IROHA_TEST_TARGET_DIR_ENV, fixture.target.as_os_str()),
        EnvVarRestore::set(IROHA_TEST_SKIP_BUILD_ENV, "1"),
        EnvVarRestore::set(IROHA_TEST_ALLOW_REENTRANT_BUILD_ENV, reentrant),
        EnvVarRestore::set(IROHA_TEST_BUILD_PROFILE_ENV, "release"),
        EnvVarRestore::set("PROFILE", "release"),
    ]
}

fn rewrite_release_manifest(fixture: &ReleasePrebuiltFixture, from: &str, to: &str) -> String {
    let text = fs::read_to_string(&fixture.manifest).expect("read release manifest");
    let updated = text.replacen(from, to, 1);
    assert_ne!(updated, text, "fixture manifest replacement must apply");
    set_mode(&fixture.manifest, 0o600);
    fs::write(&fixture.manifest, &updated).expect("rewrite release manifest");
    set_mode(&fixture.manifest, RELEASE_MANIFEST_MODE);
    hex_lower(&sha256(updated.as_bytes()))
}

#[test]
fn release_prebuilt_manifest_and_all_program_paths_validate_exactly() {
    let _guard = lock_env_guard(&PROGRAM_BIN_ENV_GUARD);
    let fixture = create_release_prebuilt_fixture();
    let _env = release_prebuilt_env(&fixture, &fixture.manifest_sha256, "0");
    let contract = release_program_contract(&fixture.repo)
        .expect("validate release contract")
        .expect("release contract active");

    for kind in ReleasePrebuiltBinary::ALL {
        let expected = fixture.target.join(kind.relative_path());
        assert_eq!(
            validate_release_program_candidate(&contract, kind, &expected)
                .expect("validate exact release candidate"),
            expected.canonicalize().expect("canonical candidate")
        );
    }
    let escaped = fixture.repo.join("escaped");
    fs::write(&escaped, b"irohad release executable\n").expect("write escaped candidate");
    set_mode(&escaped, RELEASE_BINARY_MODE);
    assert!(
        validate_release_program_candidate(&contract, ReleasePrebuiltBinary::Irohad, escaped)
            .is_err()
    );
}

#[test]
fn release_prebuilt_manifest_rejects_forged_external_digest() {
    let _guard = lock_env_guard(&PROGRAM_BIN_ENV_GUARD);
    let fixture = create_release_prebuilt_fixture();
    let _env = release_prebuilt_env(&fixture, &"f".repeat(64), "0");

    let err =
        release_program_contract(&fixture.repo).expect_err("forged manifest digest must fail");
    assert!(err.to_string().contains("manifest digest"));
}

#[test]
fn release_source_contract_requires_inherited_prebuilt_manifest_digest() {
    let _guard = lock_env_guard(&PROGRAM_BIN_ENV_GUARD);
    let fixture = create_release_prebuilt_fixture();
    let _source = EnvVarRestore::set(
        IROHA_RELEASE_SOURCE_MANIFEST_SHA256_ENV,
        &fixture.source_manifest_sha256,
    );
    let _prebuilt = EnvVarGuard::cleared(IROHA_RELEASE_PREBUILT_MANIFEST_SHA256_ENV);

    let err = release_program_contract(&fixture.repo)
        .expect_err("source-bound release contract requires manifest anchor");
    assert!(
        err.to_string()
            .contains(IROHA_RELEASE_PREBUILT_MANIFEST_SHA256_ENV)
    );
}

#[test]
fn release_prebuilt_manifest_rejects_wrong_binary_path_and_hash() {
    let _guard = lock_env_guard(&PROGRAM_BIN_ENV_GUARD);

    let path_fixture = create_release_prebuilt_fixture();
    let path_manifest_sha256 = rewrite_release_manifest(
        &path_fixture,
        "irohad_relative_path\trelease/irohad",
        "irohad_relative_path\trelease/not-irohad",
    );
    {
        let _env = release_prebuilt_env(&path_fixture, &path_manifest_sha256, "0");
        assert!(
            release_program_contract(&path_fixture.repo).is_err(),
            "non-exact binary path must fail manifest parsing"
        );
    }

    let hash_fixture = create_release_prebuilt_fixture();
    let original = fs::read_to_string(&hash_fixture.manifest).expect("read manifest");
    let irohad_hash = original
        .lines()
        .find_map(|line| line.strip_prefix("irohad_sha256\t"))
        .expect("irohad digest field");
    let hash_manifest_sha256 = rewrite_release_manifest(
        &hash_fixture,
        &format!("irohad_sha256\t{irohad_hash}"),
        &format!("irohad_sha256\t{}", "0".repeat(64)),
    );
    let _env = release_prebuilt_env(&hash_fixture, &hash_manifest_sha256, "0");
    let contract = release_program_contract(&hash_fixture.repo)
        .expect("parse hash-forged manifest")
        .expect("release contract active");
    assert!(
        validate_release_program_candidate(
            &contract,
            ReleasePrebuiltBinary::Irohad,
            hash_fixture.target.join("release/irohad")
        )
        .is_err(),
        "forged binary digest must fail independent hashing"
    );
}

#[cfg(unix)]
#[test]
fn release_prebuilt_binary_rejects_symlink() {
    use std::os::unix::fs::symlink;

    let _guard = lock_env_guard(&PROGRAM_BIN_ENV_GUARD);
    let fixture = create_release_prebuilt_fixture();
    let _env = release_prebuilt_env(&fixture, &fixture.manifest_sha256, "0");
    let contract = release_program_contract(&fixture.repo)
        .expect("parse release manifest")
        .expect("release contract active");
    let binary = fixture.target.join("release/irohad");
    let replacement = fixture.repo.join("replacement-irohad");
    fs::write(&replacement, b"irohad release executable\n").expect("write replacement");
    set_mode(&replacement, RELEASE_BINARY_MODE);
    let parent = binary.parent().expect("binary parent");
    set_mode(parent, 0o700);
    fs::remove_file(&binary).expect("remove original binary");
    symlink(&replacement, &binary).expect("install symlink");
    set_mode(parent, RELEASE_BINARY_MODE);

    assert!(
        validate_release_program_candidate(&contract, ReleasePrebuiltBinary::Irohad, &binary)
            .is_err()
    );
}

#[test]
fn release_prebuilt_binary_revalidates_mutation_after_initial_resolution() {
    let _guard = lock_env_guard(&PROGRAM_BIN_ENV_GUARD);
    let fixture = create_release_prebuilt_fixture();
    let _env = release_prebuilt_env(&fixture, &fixture.manifest_sha256, "0");
    let contract = release_program_contract(&fixture.repo)
        .expect("parse release manifest")
        .expect("release contract active");
    let binary = fixture.target.join("release/irohad");
    validate_release_program_candidate(&contract, ReleasePrebuiltBinary::Irohad, &binary)
        .expect("initial resolution");

    set_mode(&binary, 0o700);
    fs::write(&binary, b"mutated release executable\n").expect("mutate cached binary");
    set_mode(&binary, RELEASE_BINARY_MODE);
    assert!(
        validate_release_program_candidate(&contract, ReleasePrebuiltBinary::Irohad, &binary)
            .is_err(),
        "fresh verification must reject mutation after an earlier cached resolution"
    );
}

#[cfg(unix)]
#[test]
fn release_prebuilt_binary_rejects_mode_drift_and_hard_links() {
    let _guard = lock_env_guard(&PROGRAM_BIN_ENV_GUARD);

    let mode_fixture = create_release_prebuilt_fixture();
    let binary = mode_fixture.target.join("release/irohad");
    set_mode(&binary, 0o700);
    {
        let _env = release_prebuilt_env(&mode_fixture, &mode_fixture.manifest_sha256, "0");
        let contract = release_program_contract(&mode_fixture.repo)
            .expect("parse release manifest")
            .expect("release contract active");
        assert!(
            validate_release_program_candidate(&contract, ReleasePrebuiltBinary::Irohad, &binary)
                .is_err(),
            "mode drift must fail"
        );
    }

    let link_fixture = create_release_prebuilt_fixture();
    let binary = link_fixture.target.join("release/irohad");
    let extra_link = link_fixture.repo.join("irohad-hard-link");
    fs::hard_link(&binary, &extra_link).expect("create adversarial hard link");
    let _env = release_prebuilt_env(&link_fixture, &link_fixture.manifest_sha256, "0");
    let contract = release_program_contract(&link_fixture.repo)
        .expect("parse release manifest")
        .expect("release contract active");
    assert!(
        validate_release_program_candidate(&contract, ReleasePrebuiltBinary::Irohad, &binary)
            .is_err(),
        "multiple hard links must fail"
    );
}

#[test]
fn release_prebuilt_contract_rejects_reentrant_one() {
    let _guard = lock_env_guard(&PROGRAM_BIN_ENV_GUARD);
    let fixture = create_release_prebuilt_fixture();
    let _env = release_prebuilt_env(&fixture, &fixture.manifest_sha256, "1");

    let err = release_program_contract(&fixture.repo).expect_err("reentrant=1 must be rejected");
    assert!(
        err.to_string()
            .contains(IROHA_TEST_ALLOW_REENTRANT_BUILD_ENV)
    );
}

#[test]
fn default_build_profile_respects_env_override() {
    let _guard = lock_env_guard(&PROGRAM_BIN_ENV_GUARD);
    let _clear_profile = EnvVarGuard::cleared("PROFILE");
    let _clear_override = EnvVarGuard::cleared(IROHA_TEST_BUILD_PROFILE_ENV);
    let default_profile = default_build_profile();
    assert_eq!(
        default_profile,
        current_exe_profile_hint().unwrap_or_else(|| "release".to_string())
    );

    let _override_guard = EnvVarRestore::set("PROFILE", "release");
    assert_eq!(default_build_profile(), "release");

    let _override_guard = EnvVarRestore::set(IROHA_TEST_BUILD_PROFILE_ENV, "debug");
    assert_eq!(default_build_profile(), "debug");
}

#[test]
fn profile_hint_from_exe_path_detects_profile_before_deps_dir() {
    let hint = profile_hint_from_exe_path(Path::new(
        "/tmp/iroha-target/debug/deps/integration_tests-abcdef",
    ));
    assert_eq!(hint.as_deref(), Some("debug"));
}

#[test]
fn profile_hint_from_exe_path_detects_non_deps_profile_dir() {
    let hint = profile_hint_from_exe_path(Path::new("/tmp/iroha-target/ci/irohad"));
    assert_eq!(hint.as_deref(), Some("ci"));
}

#[test]
fn build_stamp_version_does_not_wrap_to_supported_u32() {
    let temp = tempdir().expect("temporary directory");
    let stamp_path = temp.path().join("stamp.json");
    let wrapped_version = u64::from(BUILD_STAMP_VERSION) + (1_u64 << u32::BITS);
    fs::write(
        &stamp_path,
        format!(
            r#"{{"version":{wrapped_version},"fingerprint":7,"profile":"debug","binary":"irohad"}}"#
        ),
    )
    .expect("write wrapped-version stamp");

    assert!(
        read_build_stamp(&stamp_path)
            .expect("read wrapped-version stamp")
            .is_none(),
        "a u64 version that truncates to the supported u32 must be rejected"
    );

    fs::write(
        &stamp_path,
        format!(
            r#"{{"version":{BUILD_STAMP_VERSION},"fingerprint":7,"profile":"debug","binary":"irohad"}}"#
        ),
    )
    .expect("write supported-version stamp");
    let stamp = read_build_stamp(&stamp_path)
        .expect("read supported-version stamp")
        .expect("supported version should load");
    assert_eq!(stamp.fingerprint, 7);
    assert_eq!(stamp.profile, "debug");
    assert_eq!(stamp.binary, PathBuf::from("irohad"));
}

#[cfg(unix)]
#[test]
fn ensure_binary_fresh_skips_redundant_builds() {
    let _guard = lock_env_guard(&PROGRAM_BIN_ENV_GUARD);
    let temp = tempdir().expect("temporary workspace");
    let root = temp.path();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"member\"]\n",
    )
    .expect("write manifest");
    fs::create_dir_all(root.join("member/src")).expect("create member src directory");
    fs::write(root.join("member/src/lib.rs"), b"pub fn greet() {}\n").expect("write source file");

    let target_dir = root.join("target");
    fs::create_dir_all(target_dir.join("debug")).expect("create target debug directory");
    let binary_path = target_dir.join("debug/dummy");
    fs::write(&binary_path, b"binary").expect("create dummy binary");

    let script = root.join("fake-cargo.sh");
    let script_contents = r#"#!/bin/sh
set -eu
if [ -n "${TEST_NETWORK_CARGO_LOG:-}" ]; then
  printf '%s\n' "$*" >> "${TEST_NETWORK_CARGO_LOG}"
fi
exit 0
"#;
    fs::write(&script, script_contents).expect("write fake cargo script");
    fs::set_permissions(&script, PermissionsExt::from_mode(0o755)).expect("make script executable");

    let log_path = root.join("build.log");
    struct EnvRestore {
        key: &'static str,
        previous: Option<String>,
    }
    impl EnvRestore {
        fn set(key: &'static str, value: &str) -> Self {
            let previous = env::var(key).ok();
            unsafe { std::env::set_var(key, value) };
            Self { key, previous }
        }
    }
    impl Drop for EnvRestore {
        fn drop(&mut self) {
            if let Some(ref value) = self.previous {
                unsafe { std::env::set_var(self.key, value) };
            } else {
                unsafe { std::env::remove_var(self.key) };
            }
        }
    }
    let script_env = script.to_string_lossy().into_owned();
    let log_env = log_path.to_string_lossy().into_owned();
    let _cargo_guard = EnvRestore::set("TEST_NETWORK_CARGO", &script_env);
    let _log_guard = EnvRestore::set("TEST_NETWORK_CARGO_LOG", &log_env);

    ensure_binary_fresh(
        root,
        "dummy_pkg",
        "dummy",
        &target_dir,
        "debug",
        &binary_path,
        true,
        &[],
    )
    .expect("initial build invocation");

    let first_log = fs::read_to_string(&log_path).expect("read build log after first run");
    assert!(
        !first_log.is_empty(),
        "fake cargo script should log its invocation"
    );
    assert_eq!(
        first_log.trim(),
        "build --locked --offline -p dummy_pkg",
        "test-network child builds must preserve the workspace lockfile and stay offline"
    );

    ensure_binary_fresh(
        root,
        "dummy_pkg",
        "dummy",
        &target_dir,
        "debug",
        &binary_path,
        true,
        &[],
    )
    .expect("second build invocation should be skipped");

    let second_log = fs::read_to_string(&log_path).expect("read build log after second run");
    assert_eq!(
        first_log.lines().count(),
        second_log.lines().count(),
        "second resolve should not trigger an extra cargo invocation"
    );
}

#[cfg(unix)]
#[test]
fn ensure_binary_fresh_retries_after_e0460_by_cleaning_target_dir() {
    let _guard = lock_env_guard(&PROGRAM_BIN_ENV_GUARD);
    let temp = tempdir().expect("temporary workspace");
    let root = temp.path();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"member\"]\n",
    )
    .expect("write manifest");
    fs::create_dir_all(root.join("member/src")).expect("create member src directory");
    fs::write(root.join("member/src/lib.rs"), b"pub fn greet() {}\n").expect("write source file");

    let target_dir = root.join("target");
    let binary_path = target_dir.join("debug/dummy");

    let stale_path = target_dir.join("debug/deps/stale");
    fs::create_dir_all(stale_path.parent().expect("stale deps dir"))
        .expect("create stale deps directory");
    fs::write(&stale_path, b"stale").expect("write stale artifact");

    let script = root.join("fake-cargo-e0460.sh");
    let script_contents = r#"#!/bin/sh
set -eu
count_file="${TEST_NETWORK_CARGO_COUNT_FILE:?}"
bin_path="${TEST_NETWORK_DUMMY_BIN:?}"

count=0
if [ -f "$count_file" ]; then
  count="$(cat "$count_file")"
fi
count=$((count+1))
echo "$count" > "$count_file"

if [ "$count" -eq 1 ]; then
  echo "error[E0460]: found possibly newer version of crate \`norito\`" 1>&2
  echo "For more information about this error, try rustc --explain E0460." 1>&2
  exit 101
fi

mkdir -p "$(dirname "$bin_path")"
printf '%s\n' "binary" > "$bin_path"
exit 0
"#;
    fs::write(&script, script_contents).expect("write fake cargo script");
    fs::set_permissions(&script, PermissionsExt::from_mode(0o755)).expect("make script executable");

    let count_path = root.join("build-count.txt");

    struct EnvRestore {
        key: &'static str,
        previous: Option<String>,
    }
    impl EnvRestore {
        fn set(key: &'static str, value: &str) -> Self {
            let previous = env::var(key).ok();
            unsafe { std::env::set_var(key, value) };
            Self { key, previous }
        }
    }
    impl Drop for EnvRestore {
        fn drop(&mut self) {
            if let Some(ref value) = self.previous {
                unsafe { std::env::set_var(self.key, value) };
            } else {
                unsafe { std::env::remove_var(self.key) };
            }
        }
    }

    let script_env = script.to_string_lossy().into_owned();
    let count_env = count_path.to_string_lossy().into_owned();
    let bin_env = binary_path.to_string_lossy().into_owned();
    let _cargo_guard = EnvRestore::set("TEST_NETWORK_CARGO", &script_env);
    let _count_guard = EnvRestore::set("TEST_NETWORK_CARGO_COUNT_FILE", &count_env);
    let _bin_guard = EnvRestore::set("TEST_NETWORK_DUMMY_BIN", &bin_env);

    ensure_binary_fresh(
        root,
        "dummy_pkg",
        "dummy",
        &target_dir,
        "debug",
        &binary_path,
        true,
        &[],
    )
    .expect("retry build after E0460 should succeed");

    assert!(binary_path.exists(), "dummy binary should be created");
    assert!(
        !stale_path.exists(),
        "cleanup should remove stale build artifacts"
    );

    let count: u32 = fs::read_to_string(&count_path)
        .expect("read build count")
        .trim()
        .parse()
        .expect("parse build count");
    assert_eq!(
        count, 2,
        "fake cargo should be invoked twice (fail then retry)"
    );
}

#[cfg(unix)]
#[test]
fn ensure_binary_fresh_retries_after_e0463_by_cleaning_target_dir() {
    let _guard = lock_env_guard(&PROGRAM_BIN_ENV_GUARD);
    let temp = tempdir().expect("temporary workspace");
    let root = temp.path();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"member\"]\n",
    )
    .expect("write manifest");
    fs::create_dir_all(root.join("member/src")).expect("create member src directory");
    fs::write(root.join("member/src/lib.rs"), b"pub fn greet() {}\n").expect("write source file");

    let target_dir = root.join("target");
    let binary_path = target_dir.join("debug/dummy");

    let stale_path = target_dir.join("release/deps/stale");
    fs::create_dir_all(stale_path.parent().expect("stale deps dir"))
        .expect("create stale deps directory");
    fs::write(&stale_path, b"stale").expect("write stale artifact");

    let script = root.join("fake-cargo-e0463.sh");
    let script_contents = r#"#!/bin/sh
set -eu
count_file="${TEST_NETWORK_CARGO_COUNT_FILE:?}"
bin_path="${TEST_NETWORK_DUMMY_BIN:?}"

count=0
if [ -f "$count_file" ]; then
  count="$(cat "$count_file")"
fi
count=$((count+1))
echo "$count" > "$count_file"

if [ "$count" -eq 1 ]; then
  echo "error[E0463]: can't find crate for \`norito\`" 1>&2
  echo "For more information about this error, try \`rustc --explain E0463\`." 1>&2
  exit 101
fi

mkdir -p "$(dirname "$bin_path")"
printf '%s\n' "binary" > "$bin_path"
exit 0
"#;
    fs::write(&script, script_contents).expect("write fake cargo script");
    fs::set_permissions(&script, PermissionsExt::from_mode(0o755)).expect("make script executable");

    let count_path = root.join("build-count.txt");

    struct EnvRestore {
        key: &'static str,
        previous: Option<String>,
    }
    impl EnvRestore {
        fn set(key: &'static str, value: &str) -> Self {
            let previous = env::var(key).ok();
            unsafe { std::env::set_var(key, value) };
            Self { key, previous }
        }
    }
    impl Drop for EnvRestore {
        fn drop(&mut self) {
            if let Some(ref value) = self.previous {
                unsafe { std::env::set_var(self.key, value) };
            } else {
                unsafe { std::env::remove_var(self.key) };
            }
        }
    }

    let script_env = script.to_string_lossy().into_owned();
    let count_env = count_path.to_string_lossy().into_owned();
    let bin_env = binary_path.to_string_lossy().into_owned();
    let _cargo_guard = EnvRestore::set("TEST_NETWORK_CARGO", &script_env);
    let _count_guard = EnvRestore::set("TEST_NETWORK_CARGO_COUNT_FILE", &count_env);
    let _bin_guard = EnvRestore::set("TEST_NETWORK_DUMMY_BIN", &bin_env);

    ensure_binary_fresh(
        root,
        "dummy_pkg",
        "dummy",
        &target_dir,
        "debug",
        &binary_path,
        true,
        &[],
    )
    .expect("retry build after E0463 should succeed");

    assert!(binary_path.exists(), "dummy binary should be created");
    assert!(
        !stale_path.exists(),
        "cleanup should remove stale build artifacts"
    );

    let count: u32 = fs::read_to_string(&count_path)
        .expect("read build count")
        .trim()
        .parse()
        .expect("parse build count");
    assert_eq!(
        count, 2,
        "fake cargo should be invoked twice (fail then retry)"
    );
}

#[test]
fn ensure_binary_fresh_refuses_reentrant_builds() {
    let _guard = lock_env_guard(&PROGRAM_BIN_ENV_GUARD);
    let temp = tempdir().expect("temporary workspace");
    let root = temp.path();
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers = [\"member\"]\n",
    )
    .expect("write manifest");
    fs::create_dir_all(root.join("member/src")).expect("create member src directory");
    fs::write(root.join("member/src/lib.rs"), b"pub fn greet() {}\n").expect("write source file");

    let target_dir = root.join("target");
    let binary_path = target_dir.join("debug/dummy");

    let err = ensure_binary_fresh(
        root,
        "dummy_pkg",
        "dummy",
        &target_dir,
        "debug",
        &binary_path,
        false,
        &[],
    )
    .expect_err("re-entrant build should be rejected when building is disallowed");

    assert!(
        err.to_string().contains("cannot build `dummy`"),
        "unexpected error: {err}"
    );
    assert_eq!(
        cargo_or_rustc_processes(
            b"  PID ELAPSED COMMAND\n  17 00:02 /opt/rust/bin/cargo test\n  18 00:01 \
                  /opt/rust/bin/rustc --crate-name demo\n  19 00:01 /bin/sh build.sh\n"
        ),
        vec![
            "pid=17,etime=00:02,program=/opt/rust/bin/cargo".to_owned(),
            "pid=18,etime=00:01,program=/opt/rust/bin/rustc".to_owned(),
        ]
    );
}

#[test]
fn first_existing_candidate_prefers_earlier_existing_path() {
    let temp = tempdir().expect("temporary workspace");
    let primary = temp.path().join("primary-bin");
    let fallback = temp.path().join("fallback-bin");
    fs::write(&primary, b"primary").expect("write primary candidate");
    fs::write(&fallback, b"fallback").expect("write fallback candidate");

    let resolved = first_existing_candidate([
        Cow::Borrowed(primary.as_path()),
        Cow::Borrowed(fallback.as_path()),
    ])
    .expect("first existing candidate should resolve");

    assert_eq!(resolved, primary.canonicalize().expect("canonical primary"));
}

#[test]
fn first_existing_candidate_skips_missing_paths() {
    let temp = tempdir().expect("temporary workspace");
    let missing = temp.path().join("missing-bin");
    let fallback = temp.path().join("fallback-bin");
    fs::write(&fallback, b"fallback").expect("write fallback candidate");

    let resolved = first_existing_candidate([
        Cow::Borrowed(missing.as_path()),
        Cow::Borrowed(fallback.as_path()),
    ])
    .expect("fallback candidate should resolve");

    assert_eq!(
        resolved,
        fallback.canonicalize().expect("canonical fallback")
    );
}

#[test]
fn colocated_binary_candidate_for_resolves_sibling_binary() {
    let temp = tempdir().expect("temporary workspace");
    let current_exe = temp.path().join("release/izanami");
    let sibling = temp.path().join("release/irohad");
    fs::create_dir_all(current_exe.parent().expect("current exe parent"))
        .expect("create release dir");
    fs::write(&current_exe, b"izanami").expect("write current exe");
    fs::write(&sibling, b"irohad").expect("write sibling binary");

    let resolved = colocated_binary_candidate_for(&current_exe, "irohad")
        .expect("sibling binary should resolve");

    assert_eq!(resolved, sibling.canonicalize().expect("canonical sibling"));
}

#[test]
fn colocated_binary_candidate_for_ignores_missing_sibling_binary() {
    let temp = tempdir().expect("temporary workspace");
    let current_exe = temp.path().join("release/izanami");
    fs::create_dir_all(current_exe.parent().expect("current exe parent"))
        .expect("create release dir");
    fs::write(&current_exe, b"izanami").expect("write current exe");

    assert!(
        colocated_binary_candidate_for(&current_exe, "irohad").is_none(),
        "missing sibling binary should not resolve"
    );
}

#[test]
fn reentrant_builds_disabled_under_cargo_by_default() {
    let _guard = lock_env_guard(&PROGRAM_BIN_ENV_GUARD);
    let _override_guard = EnvVarGuard::cleared(IROHA_TEST_ALLOW_REENTRANT_BUILD_ENV);

    assert!(!allow_reentrant_build(true, false));
    assert!(allow_reentrant_build(false, false));
    assert!(!allow_reentrant_build(true, true));
    assert!(!allow_reentrant_build(false, true));
}

#[test]
fn freshness_validation_cannot_be_bypassed_by_existing_candidates() {
    assert!(must_validate_binary_freshness(false, false, false));
    assert!(must_validate_binary_freshness(false, true, true));
    assert!(!must_validate_binary_freshness(true, false, true));
    assert!(!must_validate_binary_freshness(false, true, false));
}

#[test]
fn reentrant_builds_can_be_enabled_via_env() {
    let _guard = lock_env_guard(&PROGRAM_BIN_ENV_GUARD);
    let _override_guard = EnvVarGuard::cleared(IROHA_TEST_ALLOW_REENTRANT_BUILD_ENV);
    set_env_var(IROHA_TEST_ALLOW_REENTRANT_BUILD_ENV, "true");

    assert!(allow_reentrant_build(true, false));
    assert!(!allow_reentrant_build(true, true));
}

#[test]
fn reentrant_builds_can_be_enabled_via_numeric_env() {
    let _guard = lock_env_guard(&PROGRAM_BIN_ENV_GUARD);
    let _override_guard = EnvVarGuard::cleared(IROHA_TEST_ALLOW_REENTRANT_BUILD_ENV);
    set_env_var(IROHA_TEST_ALLOW_REENTRANT_BUILD_ENV, "1");

    assert!(allow_reentrant_build(true, false));
    assert!(!allow_reentrant_build(true, true));
}

#[test]
fn reentrant_builds_can_be_disabled_via_env() {
    let _guard = lock_env_guard(&PROGRAM_BIN_ENV_GUARD);
    let _override_guard = EnvVarGuard::cleared(IROHA_TEST_ALLOW_REENTRANT_BUILD_ENV);
    set_env_var(IROHA_TEST_ALLOW_REENTRANT_BUILD_ENV, "false");

    assert!(!allow_reentrant_build(true, false));
}

#[test]
fn env_filter_defaults_to_warn() {
    let _guard = lock_env_guard(&LOG_ENV_GUARD);
    let original = env::var("RUST_LOG").ok();
    remove_env_var("RUST_LOG");

    let filter = env_filter_from_env_or_default();

    if let Some(value) = original {
        set_env_var("RUST_LOG", value);
    } else {
        remove_env_var("RUST_LOG");
    }

    assert_eq!(filter.to_string(), "warn");
}

#[test]
fn env_filter_honors_rust_log_override() {
    let _guard = lock_env_guard(&LOG_ENV_GUARD);
    let original = env::var("RUST_LOG").ok();
    set_env_var("RUST_LOG", "warn");

    let filter = env_filter_from_env_or_default();

    if let Some(value) = original {
        set_env_var("RUST_LOG", value);
    } else {
        remove_env_var("RUST_LOG");
    }

    assert_eq!(filter.to_string(), "warn");
}

#[test]
fn summarize_peer_stderr_ignores_empty_input() {
    assert!(summarize_peer_stderr("").is_none());
    assert!(summarize_peer_stderr("\n\n").is_none());
}

#[test]
fn summarize_peer_stderr_truncates_to_tail_lines() {
    let input = (0..100)
        .map(|idx| format!("line {idx}"))
        .collect::<Vec<_>>()
        .join("\n");

    let summary = summarize_peer_stderr(&input).expect("summary should exist");

    assert!(summary.truncated);
    assert_eq!(summary.total_lines, 100);
    assert!(summary.preview.lines().count() <= PEER_STDERR_PREVIEW_MAX_LINES);
    assert!(summary.preview.ends_with("line 99"));
}

#[test]
fn summarize_peer_stderr_limits_character_count() {
    let long_line = "x".repeat(PEER_STDERR_PREVIEW_MAX_CHARS + 10);
    let input = format!("first\n{long_line}");

    let summary = summarize_peer_stderr(&input).expect("summary should exist");

    assert!(summary.truncated);
    assert_eq!(summary.total_lines, 2);
    assert!(summary.preview.len() <= PEER_STDERR_PREVIEW_MAX_CHARS);
    assert!(summary.preview.ends_with('x'));
}

#[test]
fn summarize_peer_stdout_file_retains_bounded_failure_tail() {
    let directory = tempfile::tempdir().expect("temporary peer log directory");
    let path = directory.path().join("run-1-stdout.log");
    let mut input = (0..10_000)
        .map(|index| format!("ordinary startup line {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    input.push_str("\nSumeragi v2 effect services failed closed: exact ownership violation\n");
    for index in 0..100 {
        input.push_str(&format!("ordinary shutdown detail {index}\n"));
    }
    fs::write(&path, input).expect("write synthetic peer stdout");

    let summary = summarize_peer_stdout_file(&path).expect("stdout summary should exist");

    assert!(summary.truncated);
    assert!(summary.preview.len() <= PEER_STDERR_PREVIEW_MAX_CHARS);
    assert!(
        summary
            .preview
            .contains("Sumeragi v2 effect services failed closed: exact ownership violation")
    );
    assert!(summary.preview.contains("... decisive peer failure ..."));
}

#[test]
fn canonical_genesis_bytes_roundtrip_signed_block() {
    init_instruction_registry();
    let network = NetworkBuilder::new().build();
    let genesis = network.genesis();

    println!(
        "GENESIS contains {} transactions",
        network.genesis_isi().len()
    );
    for (tx_idx, tx) in network.genesis_isi().iter().enumerate() {
        println!("GENESIS tx {tx_idx} has {} instructions", tx.len());
        for (instr_idx, instr) in tx.iter().enumerate() {
            let type_name = Instruction::id(&**instr);
            println!("GENESIS instruction tx {tx_idx} idx {instr_idx}: {type_name}");
            let encoded = norito::to_bytes(instr).expect("encode genesis instruction");
            norito::from_bytes::<iroha_data_model::isi::InstructionBox>(&encoded)
                .unwrap_or_else(|error| {
                    panic!(
                        "genesis instruction decode failed at tx #{tx_idx} instr #{instr_idx}: {error}"
                    )
                });
        }
    }

    let wire = NetworkPeer::canonical_genesis_bytes(&genesis).expect("canonical genesis encoding");
    println!(
        "canonical wire header_flags_byte=0x{:02x}",
        wire[1 + norito::core::Header::SIZE - 1]
    );
    println!("wire prefix {:?}", &wire[..32.min(wire.len())]);
    let header_size = norito::core::Header::SIZE;
    println!(
        "payload prefix {:?}",
        &wire[header_size..(header_size + 32).min(wire.len())]
    );

    decode_framed_signed_block(&wire).expect("decode framed genesis block");
}

fn collect_set_parameters(block: &GenesisBlock) -> Vec<Parameter> {
    block
        .0
        .transactions_vec()
        .iter()
        .flat_map(|tx| match tx.instructions() {
            Executable::Instructions(instructions) => instructions
                .iter()
                .filter_map(|instruction| {
                    instruction
                        .as_any()
                        .downcast_ref::<SetParameter>()
                        .map(|set| set.inner().clone())
                })
                .collect::<Vec<_>>(),
            Executable::Batch(items) => items
                .iter()
                .filter_map(|item| match item {
                    ExecutableBatchItem::Instruction(instruction) => instruction
                        .as_any()
                        .downcast_ref::<SetParameter>()
                        .map(|set| set.inner().clone()),
                    ExecutableBatchItem::ContractCall(_) => None,
                })
                .collect(),
            Executable::ContractCall(_) => Vec::new(),
            Executable::Ivm(_) => Vec::new(),
            Executable::IvmProved(_) => Vec::new(),
        })
        .collect()
}

fn consensus_fingerprint_from_block(block: &GenesisBlock) -> Option<String> {
    consensus_handshake_metadata(block).map(|metadata| metadata.consensus_fingerprint.to_string())
}

fn consensus_handshake_metadata(block: &GenesisBlock) -> Option<ConsensusHandshakeMetadata> {
    let mut last = None;
    for parameter in collect_set_parameters(block) {
        if let Parameter::Custom(custom) = parameter
            && custom.id() == &consensus_metadata::handshake_meta_id()
            && let Ok(metadata) = norito::json::from_str(custom.payload().get())
        {
            last = Some(metadata);
        }
    }
    last
}

fn assert_exactly_one_consensus_handshake(block: &GenesisBlock, expected: &Parameter) {
    let handshakes = collect_set_parameters(block)
        .into_iter()
        .filter(|parameter| {
            matches!(
                parameter,
                Parameter::Custom(custom)
                    if custom.id() == &consensus_metadata::handshake_meta_id()
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        handshakes,
        vec![expected.clone()],
        "genesis must contain exactly one handshake metadata entry equal to the runtime profile"
    );
}

fn collect_non_handshake_instructions(block: &GenesisBlock) -> Vec<InstructionBox> {
    block
        .0
        .transactions_vec()
        .iter()
        .flat_map(|transaction| match transaction.instructions() {
            Executable::Instructions(instructions) => instructions
                .iter()
                .filter(|instruction| {
                    !instruction
                        .as_any()
                        .downcast_ref::<SetParameter>()
                        .is_some_and(|set_param| {
                            matches!(
                                set_param.inner(),
                                Parameter::Custom(custom)
                                    if custom.id()
                                        == &consensus_metadata::handshake_meta_id()
                            )
                        })
                })
                .cloned()
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        })
        .collect()
}

fn reconstructed_consensus_params(block: &GenesisBlock) -> ConsensusGenesisParams {
    let mut state = iroha_data_model::parameter::Parameters::default();
    for parameter in collect_set_parameters(block) {
        state.set_parameter(parameter);
    }
    let metadata = consensus_handshake_metadata(block)
        .expect("genesis must contain canonical consensus metadata");
    state.sumeragi.block_cadence_ms = metadata.block_cadence_ms;
    let mode = match metadata.mode {
        SumeragiConsensusMode::Permissioned => ConsensusMode::Permissioned,
        SumeragiConsensusMode::Npos => ConsensusMode::Npos,
    };
    iroha_core::sumeragi::consensus::consensus_genesis_params_from_parameters(
        mode,
        &state,
        metadata.sumeragi_v2,
    )
    .expect("genesis must reconstruct one canonical consensus carrier")
}
