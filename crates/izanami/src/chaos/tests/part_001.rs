use std::{env, io};

use color_eyre::eyre::{WrapErr, eyre};
use iroha_crypto::Hash;
use iroha_data_model::isi::SetParameter;
use iroha_test_network::init_instruction_registry;
use tokio::time::timeout;

use super::*;
use crate::config::{
    DEFAULT_PROGRESS_INTERVAL, DEFAULT_PROGRESS_TIMEOUT, DEFAULT_SHUTDOWN_DRAIN_TIMEOUT,
    DEFAULT_SUMERAGI_BLOCK_MAX_TRANSACTIONS, DEFAULT_SUMERAGI_PROPOSAL_QUEUE_SCAN_MULTIPLIER,
    FaultArgs, FaultToggles, IzanamiArgs, NexusProfile, WorkloadProfile,
};
use crate::faults::DEFAULT_NETWORK_PACKET_LOSS_PERCENT;

fn allow_net_for_tests() -> bool {
    std::env::var("IZANAMI_ALLOW_NET")
        .or_else(|_| std::env::var("IROHA_ALLOW_NET"))
        .ok()
        .map(|val| {
            matches!(
                val.to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on" | "y"
            )
        })
        .unwrap_or(false)
}

fn checked_izanami_ed25519_key_fixture() -> KeyPair {
    KeyPair::try_random_with_algorithm(iroha_crypto::Algorithm::Ed25519)
        .expect("generate checked Izanami Ed25519 key fixture")
}

#[test]
fn izanami_fixture_uses_checked_ed25519_key_generation() {
    let key_pair = checked_izanami_ed25519_key_fixture();
    let algorithm = key_pair
        .public_key()
        .try_algorithm()
        .expect("Izanami fixture key advertises a valid algorithm");

    assert_eq!(algorithm, iroha_crypto::Algorithm::Ed25519);
}

fn synthetic_audit_candidate(byte: u8) -> SubmissionAuditCandidate {
    let key_pair = checked_izanami_ed25519_key_fixture();
    SubmissionAuditCandidate {
        endpoint_idx: 0,
        signer: AccountRecord {
            id: AccountId::new(key_pair.public_key().clone()),
            key_pair,
            uaid: None,
        },
        hash: HashOf::from_untyped_unchecked(Hash::prehashed([byte; Hash::LENGTH])),
        plan_label: "synthetic_audit",
    }
}

struct EnvGuard {
    key: &'static str,
    original: Option<String>,
}

impl EnvGuard {
    #[allow(unsafe_code)]
    fn set(key: &'static str, value: &str) -> Self {
        let original = env::var(key).ok();
        // Safety: test-only environment changes are scoped to the guard.
        unsafe {
            env::set_var(key, value);
        }
        Self { key, original }
    }
}

impl Drop for EnvGuard {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if let Some(value) = &self.original {
            // Safety: test-only environment changes are scoped to the guard.
            unsafe {
                env::set_var(self.key, value);
            }
        } else {
            // Safety: test-only environment changes are scoped to the guard.
            unsafe {
                env::remove_var(self.key);
            }
        }
    }
}

fn synthetic_npos_preflight_instructions(
    peer_count: usize,
    bootstrap_public_lanes: &[LaneId],
    include_pop: bool,
    include_activation: bool,
    stake_values: &[Quantity],
) -> Vec<InstructionBox> {
    let mut instructions = Vec::new();
    let fallback_stake = SumeragiNposParameters::default().min_self_bond().clone();
    for idx in 0..peer_count {
        let key_pair = checked_izanami_ed25519_key_fixture();
        let validator = AccountId::new(key_pair.public_key().clone());
        let stake = stake_values
            .get(idx)
            .cloned()
            .unwrap_or_else(|| fallback_stake.clone());
        if include_pop {
            instructions.push(InstructionBox::from(RegisterPeerWithPop::new(
                PeerId::new(key_pair.public_key().clone()),
                vec![u8::try_from(idx).unwrap_or(u8::MAX)],
            )));
        }
        for &lane_id in bootstrap_public_lanes {
            instructions.push(
                <RegisterPublicLaneValidator as iroha_data_model::isi::Instruction>::into_instruction_box(
                    Box::new(RegisterPublicLaneValidator {
                        lane_id,
                        validator: validator.clone(),
                        peer_id: PeerId::new(key_pair.public_key().clone()),
                        stake_account: validator.clone(),
                        initial_stake: stake.clone(),
                        metadata: Metadata::default(),
                    }),
                ),
            );
            if include_activation {
                instructions.push(
                    <ActivatePublicLaneValidator as iroha_data_model::isi::Instruction>::into_instruction_box(
                        Box::new(ActivatePublicLaneValidator {
                            lane_id,
                            validator: validator.clone(),
                        }),
                    ),
                );
            }
        }
    }
    instructions
}

fn stable_chaos_config(peer_count: usize, seed: u64, nexus: Option<NexusProfile>) -> ChaosConfig {
    ChaosConfig {
        allow_net: true,
        peer_count,
        faulty_peers: 0,
        duration: Duration::from_secs(1),
        pipeline_time: None,
        target_blocks: None,
        progress_interval: DEFAULT_PROGRESS_INTERVAL,
        progress_timeout: DEFAULT_PROGRESS_TIMEOUT,
        shutdown_drain_timeout: DEFAULT_SHUTDOWN_DRAIN_TIMEOUT,
        latency_p95_threshold: None,
        fault_window_start: None,
        fault_window_end: None,
        seed: Some(seed),
        tps: 1.0,
        max_inflight: 4,
        submitters: 1,
        prebuild_tx_buffer: 0,
        prebuild_tx_workers: 0,
        sumeragi_block_max_transactions: DEFAULT_SUMERAGI_BLOCK_MAX_TRANSACTIONS,
        sumeragi_proposal_queue_scan_multiplier: DEFAULT_SUMERAGI_PROPOSAL_QUEUE_SCAN_MULTIPLIER,
        workload_profile: WorkloadProfile::Stable,
        allow_contract_deploy_in_stable: false,
        fault_interval: Duration::from_secs(1)..=Duration::from_secs(1),
        packet_loss_percent: DEFAULT_NETWORK_PACKET_LOSS_PERCENT,
        log_filter: "warn".to_string(),
        faults: FaultToggles::from_array([false, false, false, false]),
        nexus,
        diagnostic_dir: None,
    }
}

fn shared_host_config(
    seed: u64,
    target_blocks: u64,
    tps: f64,
    max_inflight: usize,
    nexus: Option<NexusProfile>,
) -> ChaosConfig {
    ChaosConfig {
        duration: Duration::from_secs(3_600),
        target_blocks: Some(target_blocks),
        progress_timeout: Duration::from_secs(300),
        tps,
        max_inflight,
        faults: FaultToggles::from_array([true, true, true, true]),
        ..stable_chaos_config(4, seed, nexus)
    }
}

fn fault_targeting_config(
    peers: Option<usize>,
    faulty: usize,
    network_partition: bool,
    network_packet_loss: bool,
    packet_loss_percent: Option<u8>,
    expectation: &str,
) -> ChaosConfig {
    let mut args = IzanamiArgs::defaults();
    args.allow_net = true;
    if let Some(peers) = peers {
        args.peers = peers;
    }
    args.faulty = faulty;
    args.faults = FaultArgs {
        crash_restart: false,
        wipe_storage: false,
        spam_invalid_transactions: false,
        network_latency: false,
        network_partition,
        network_packet_loss,
        cpu_stress: false,
        disk_saturation: false,
    };
    if let Some(percent) = packet_loss_percent {
        args.packet_loss_percent = percent;
    }
    ChaosConfig::try_from(args).expect(expectation)
}

fn endpoint_health_pool(endpoints: &[&str]) -> (EndpointHealthPool, Arc<IngressStats>) {
    endpoint_health_pool_with_config(
        endpoints,
        3,
        1,
        Duration::from_secs(5),
        Duration::from_millis(500),
    )
}

fn endpoint_health_pool_with_config(
    endpoints: &[&str],
    max_attempts: usize,
    unhealthy_failure_threshold: u32,
    unhealthy_cooldown: Duration,
    reprobe_interval: Duration,
) -> (EndpointHealthPool, Arc<IngressStats>) {
    let stats = Arc::new(IngressStats::default());
    let pool = EndpointHealthPool::new(
        endpoints
            .iter()
            .map(|endpoint| (*endpoint).to_owned())
            .collect(),
        IngressEndpointPoolConfig {
            max_attempts,
            unhealthy_failure_threshold,
            unhealthy_cooldown,
            reprobe_interval,
        },
        Arc::clone(&stats),
    );
    (pool, stats)
}

fn prepared_network_builder(config: &ChaosConfig) -> Result<NetworkBuilder> {
    let account_qty = config.peer_count.saturating_mul(3).max(6);
    let PreparedChaos { genesis, .. } = instructions::prepare_state(
        account_qty,
        Some(config.peer_count),
        config.nexus.as_ref(),
        config.workload_profile,
        config.allow_contract_deploy_in_stable,
    )?;
    make_network_builder(config, genesis)
}

async fn start_network_for_test(builder: NetworkBuilder) -> Result<Option<Network>> {
    match builder.start().await {
        Ok(network) => Ok(Some(network)),
        Err(err) => {
            let permission_denied = err
                .downcast_ref::<io::Error>()
                .is_some_and(|io_err| io_err.kind() == io::ErrorKind::PermissionDenied)
                || err.to_string().contains("Operation not permitted");
            if permission_denied {
                Ok(None)
            } else {
                Err(err)
            }
        }
    }
}

fn build_network_for_test(builder: NetworkBuilder) -> Result<Option<Network>> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| builder.build())) {
        Ok(network) => Ok(Some(network)),
        Err(payload) => {
            let message = payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(ToString::to_string))
                .unwrap_or_default();
            if message.contains("Operation not permitted") || message.contains("permission denied")
            {
                Ok(None)
            } else {
                std::panic::resume_unwind(payload)
            }
        }
    }
}

fn latest_config_string(layers: &[Table], path: &[&str]) -> Option<String> {
    layers.iter().rev().find_map(|layer| {
        let mut current = layer;
        for (index, key) in path.iter().enumerate() {
            let value = current.get(*key)?;
            if index + 1 == path.len() {
                return value.as_str().map(ToString::to_string);
            }
            current = value.as_table()?;
        }
        None
    })
}

#[test]
fn repetitions_from_repeats_exactly_returns_value() {
    assert_eq!(repetitions_from_repeats(Repeats::Exactly(7)), Some(7));
}

#[test]
fn repetitions_from_repeats_indefinitely_returns_none() {
    assert_eq!(repetitions_from_repeats(Repeats::Indefinitely), None);
}

#[test]
fn evaluate_mint_precheck_handles_trigger_states() {
    assert_eq!(
        evaluate_mint_precheck::<color_eyre::eyre::Report>(Ok(Some(3))),
        MintPrecheck::Proceed { on_chain: 3 }
    );
    assert_eq!(
        evaluate_mint_precheck::<color_eyre::eyre::Report>(Ok(Some(0))),
        MintPrecheck::SkipMissing
    );
    assert_eq!(
        evaluate_mint_precheck::<color_eyre::eyre::Report>(Ok(None)),
        MintPrecheck::SkipMissing
    );
    assert_eq!(
        evaluate_mint_precheck::<&'static str>(Err("boom")),
        MintPrecheck::SkipQueryFailed
    );
}

#[test]
fn evaluate_burn_precheck_handles_trigger_states() {
    assert_eq!(
        evaluate_burn_precheck::<color_eyre::eyre::Report>(Ok(Some(5)), 3),
        BurnPrecheck::Proceed { on_chain: 5 }
    );
    assert_eq!(
        evaluate_burn_precheck::<color_eyre::eyre::Report>(Ok(Some(3)), 3),
        BurnPrecheck::SkipInsufficient { on_chain: 3 }
    );
    assert_eq!(
        evaluate_burn_precheck::<color_eyre::eyre::Report>(Ok(Some(1)), 2),
        BurnPrecheck::SkipInsufficient { on_chain: 1 }
    );
    assert_eq!(
        evaluate_burn_precheck::<color_eyre::eyre::Report>(Ok(None), 1),
        BurnPrecheck::SkipMissing
    );
    assert_eq!(
        evaluate_burn_precheck::<&'static str>(Err("boom"), 1),
        BurnPrecheck::SkipQueryFailed
    );
}

#[test]
fn progress_state_update_reports_advanced_blocks_and_elapsed() {
    let start = Instant::now();
    let mut progress = ProgressState::new(start);
    assert_eq!(progress.update(start, 0), None);
    let advanced = progress
        .update(start + Duration::from_millis(120), 3)
        .expect("height increase should report progress");
    assert_eq!(advanced.0, 3);
    assert!(advanced.1 >= Duration::from_millis(120));
}

#[test]
fn block_interval_tracker_reports_weighted_quantiles() {
    let mut tracker = BlockIntervalTracker::default();
    assert_eq!(tracker.summary(), None);
    assert_eq!(tracker.record(1, Duration::from_millis(100)), Some(100));
    assert_eq!(tracker.record(4, Duration::from_millis(2_000)), Some(500));
    let summary = tracker.summary().expect("tracker should have samples");
    assert_eq!(
        summary,
        BlockIntervalSummary {
            p50_ms: 500,
            p95_ms: 500,
            samples: 5,
        }
    );
}

#[test]
fn target_progress_result_records_block_interval_summaries() {
    let mut quorum_tracker = BlockIntervalTracker::default();
    let mut strict_tracker = BlockIntervalTracker::default();
    assert_eq!(
        quorum_tracker.record(2, Duration::from_millis(4_000)),
        Some(2_000)
    );
    assert_eq!(
        strict_tracker.record(1, Duration::from_millis(2_500)),
        Some(2_500)
    );

    let mut result = TargetProgressResult::default();
    result.attach_block_interval_summaries(quorum_tracker.summary(), strict_tracker.summary());

    assert_eq!(result.quorum_block_interval_p50_ms, Some(2_000));
    assert_eq!(result.quorum_block_interval_p95_ms, Some(2_000));
    assert_eq!(result.quorum_block_interval_samples, Some(2));
    assert_eq!(result.strict_block_interval_p50_ms, Some(2_500));
    assert_eq!(result.strict_block_interval_p95_ms, Some(2_500));
    assert_eq!(result.strict_block_interval_samples, Some(1));
}

#[test]
fn latency_gate_soft_target_blocks_rounds_duration_up_to_threshold() {
    assert_eq!(
        latency_gate_soft_target_blocks(Duration::from_secs(120), Duration::from_secs(3)),
        40
    );
    assert_eq!(
        latency_gate_soft_target_blocks(Duration::from_millis(120_001), Duration::from_secs(3)),
        41
    );
}

#[test]
fn latency_p95_gate_requires_duration_deadline_samples() {
    let err = enforce_latency_p95_gate(
        &BlockIntervalTracker::default(),
        &BlockIntervalTracker::default(),
        Some(Duration::from_secs(3)),
        40,
        Duration::from_secs(120),
        "duration_deadline",
    )
    .expect_err("duration cadence gate should fail when no block intervals were sampled");
    assert!(
        err.to_string().contains("p95 block interval")
            && err.to_string().contains("checkpoint duration_deadline"),
        "unexpected latency gate error: {err}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn npos_network_progresses() -> Result<()> {
    if !allow_net_for_tests() {
        // Restricted sandboxes may forbid binding loopback ports; treat this as a skipped check.
        return Ok(());
    }
    crate::config::init_tracing_with_filter("warn");
    init_instruction_registry();
    let nexus = NexusProfile::sora_defaults()?;

    let config = ChaosConfig {
        duration: Duration::from_secs(2),
        fault_interval: Duration::from_secs(5)..=Duration::from_secs(5),
        faults: FaultToggles::from_array([true, true, true, true]),
        ..stable_chaos_config(4, 42, Some(nexus))
    };

    let Some(network) = start_network_for_test(prepared_network_builder(&config)?).await? else {
        // CI sandboxes may block binding loopback ports, so skip only that failure mode.
        return Ok(());
    };
    network
        .ensure_blocks_with(|height| height.total >= 4)
        .await
        .wrap_err("NPoS network failed to reach expected height")?;
    network.shutdown().await;

    Ok(())
}

#[test]
fn npos_preflight_audit_passes_for_generated_genesis() -> Result<()> {
    init_instruction_registry();
    let profile = crate::config::NexusProfile::sora_defaults()?;
    let config = ChaosConfig {
        tps: 2.0,
        ..stable_chaos_config(4, 23, Some(profile))
    };

    let network = prepared_network_builder(&config)?.build();
    let summary = audit_npos_genesis_preflight(
        &network.genesis(),
        config.peer_count,
        config
            .nexus
            .as_ref()
            .map(|profile| profile.bootstrap_public_lanes.as_slice())
            .unwrap_or(&[]),
    )?;
    let expected_bootstrap_bindings = config.nexus.as_ref().map_or(0, |profile| {
        config
            .peer_count
            .saturating_mul(profile.bootstrap_public_lanes.len())
    });
    assert_eq!(summary.peer_with_pop_count, config.peer_count);
    assert_eq!(
        summary.register_validator_count,
        expected_bootstrap_bindings
    );
    assert_eq!(
        summary.activate_validator_count,
        expected_bootstrap_bindings
    );
    assert_eq!(
        summary.stake_distribution.len(),
        1,
        "generated NPoS genesis should have a uniform validator self-bond distribution"
    );
    Ok(())
}

#[test]
fn generated_npos_genesis_bootstraps_stake_assets_before_validator_activation() -> Result<()> {
    init_instruction_registry();
    let profile = crate::config::NexusProfile::sora_defaults()?;
    let config = ChaosConfig {
        tps: 2.0,
        ..stable_chaos_config(4, 31, Some(profile.clone()))
    };

    let network = prepared_network_builder(&config)?.build();

    let mut bootstrap_tx_index = None;
    let mut validator_tx_index = None;
    let mut tx_index = 0usize;
    for tx in network.genesis().0.transactions_vec() {
        let Executable::Instructions(instructions) = tx.instructions() else {
            tx_index = tx_index.saturating_add(1);
            continue;
        };
        let has_bootstrap_assets = instructions.iter().any(|instruction| {
            instruction
                .as_any()
                .downcast_ref::<RegisterBox>()
                .is_some_and(|register| match register {
                    RegisterBox::AssetDefinition(definition) => {
                        definition.object.id == profile.stake_asset_id
                            || definition.object.id == profile.fee_asset_id
                    }
                    _ => false,
                })
        });
        if has_bootstrap_assets && bootstrap_tx_index.is_none() {
            bootstrap_tx_index = Some(tx_index);
        }
        let has_validator_activation = instructions.iter().any(|instruction| {
            instruction
                .as_any()
                .downcast_ref::<RegisterPublicLaneValidator>()
                .is_some()
        });
        if has_validator_activation && validator_tx_index.is_none() {
            validator_tx_index = Some(tx_index);
        }
        tx_index = tx_index.saturating_add(1);
    }

    let bootstrap_tx_index = bootstrap_tx_index.expect("bootstrap asset tx should exist");
    let validator_tx_index = validator_tx_index.expect("validator bootstrap tx should exist");
    assert!(
        bootstrap_tx_index < validator_tx_index,
        "stake/fee asset bootstrap must execute before validator registration"
    );
    Ok(())
}

#[test]
fn generated_npos_genesis_registers_each_bootstrap_asset_definition_once() -> Result<()> {
    init_instruction_registry();
    let profile = crate::config::NexusProfile::sora_defaults()?;
    let config = ChaosConfig {
        tps: 2.0,
        ..stable_chaos_config(4, 41, Some(profile.clone()))
    };

    let network = prepared_network_builder(&config)?.build();

    let mut registrations = BTreeMap::<AssetDefinitionId, Vec<usize>>::new();
    let mut tx_asset_registrations = BTreeMap::<usize, Vec<AssetDefinitionId>>::new();
    for (tx_index, tx) in network
        .genesis()
        .0
        .transactions_vec()
        .into_iter()
        .enumerate()
    {
        let Executable::Instructions(instructions) = tx.instructions() else {
            continue;
        };
        for instruction in instructions {
            let Some(register) = instruction.as_any().downcast_ref::<RegisterBox>() else {
                continue;
            };
            let RegisterBox::AssetDefinition(definition) = register else {
                continue;
            };
            registrations
                .entry(definition.object.id.clone())
                .or_default()
                .push(tx_index);
            tx_asset_registrations
                .entry(tx_index)
                .or_default()
                .push(definition.object.id.clone());
        }
    }

    for asset_id in [&profile.stake_asset_id, &profile.fee_asset_id] {
        let txs = registrations.get(asset_id).cloned().unwrap_or_default();
        let tx_details: Vec<_> = txs
            .iter()
            .map(|tx_index| {
                let asset_ids: Vec<_> = tx_asset_registrations
                    .get(tx_index)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|id| id.to_string())
                    .collect();
                (*tx_index, asset_ids)
            })
            .collect();
        assert_eq!(
            txs,
            vec![
                *txs.first()
                    .expect("bootstrap asset definition should exist")
            ],
            "bootstrap asset definition {asset_id} must be registered exactly once; found txs {txs:?} with asset registrations {tx_details:?}"
        );
    }
    Ok(())
}

#[test]
fn npos_preflight_audit_fails_on_missing_activation() {
    init_instruction_registry();
    let min_self_bond = SumeragiNposParameters::default().min_self_bond().clone();
    let instructions = synthetic_npos_preflight_instructions(
        4,
        &[LaneId::SINGLE],
        true,
        false,
        &vec![min_self_bond.clone(); 4],
    );
    let err = audit_npos_preflight_instructions(
        instructions.iter(),
        4,
        &[LaneId::SINGLE],
        &min_self_bond,
    )
    .expect_err("missing activation should fail preflight");
    let message = err.to_string();
    assert!(
        message.contains("ActivatePublicLaneValidator count="),
        "unexpected error message: {message}"
    );
}

#[test]
fn npos_preflight_audit_fails_on_missing_pop() {
    init_instruction_registry();
    let min_self_bond = SumeragiNposParameters::default().min_self_bond().clone();
    let instructions = synthetic_npos_preflight_instructions(
        4,
        &[LaneId::SINGLE],
        false,
        true,
        &vec![min_self_bond.clone(); 4],
    );
    let err = audit_npos_preflight_instructions(
        instructions.iter(),
        4,
        &[LaneId::SINGLE],
        &min_self_bond,
    )
    .expect_err("missing pop should fail preflight");
    let message = err.to_string();
    assert!(
        message.contains("RegisterPeerWithPop count="),
        "unexpected error message: {message}"
    );
}

#[test]
fn npos_preflight_audit_fails_on_unequal_initial_stake() {
    init_instruction_registry();
    let min_self_bond = SumeragiNposParameters::default().min_self_bond().clone();
    let larger_bond = min_self_bond
        .try_add(&Quantity::from(1_u64))
        .expect("test bond increment must remain representable");
    let instructions = synthetic_npos_preflight_instructions(
        4,
        &[LaneId::SINGLE],
        true,
        true,
        &[
            min_self_bond.clone(),
            larger_bond,
            min_self_bond.clone(),
            min_self_bond.clone(),
        ],
    );
    let err = audit_npos_preflight_instructions(
        instructions.iter(),
        4,
        &[LaneId::SINGLE],
        &min_self_bond,
    )
    .expect_err("unequal initial stake should fail preflight");
    let message = err.to_string();
    assert!(
        message.contains("non-uniform"),
        "unexpected error message: {message}"
    );
}

#[test]
fn shared_host_stable_soak_profile_caps_load_and_timeout() {
    let mut config = shared_host_config(
        7,
        3_600,
        5.0,
        8,
        Some(NexusProfile::sora_defaults().expect("nexus profile")),
    );

    assert!(is_shared_host_stable_soak(&config));
    apply_shared_host_stable_soak_profile(&mut config);

    assert_eq!(
        config.tps, 5.0,
        "shared-host soak should preserve canonical 5 TPS pacing"
    );
    assert!(
        config.max_inflight >= IZANAMI_SHARED_HOST_SOAK_MAX_INFLIGHT_FLOOR,
        "shared-host soak should enforce max-inflight floor"
    );
    assert!(
        config.progress_timeout
            >= Duration::from_secs(IZANAMI_SHARED_HOST_SOAK_PROGRESS_TIMEOUT_FLOOR_SECS),
        "shared-host soak should raise progress-timeout floor"
    );
    assert_eq!(
        config.pipeline_time,
        Some(Duration::from_millis(
            IZANAMI_SHARED_HOST_SOAK_PIPELINE_TIME_MS
        )),
        "shared-host soak should enforce a conservative pipeline-time floor"
    );
    assert_eq!(
        config.latency_p95_threshold,
        Some(Duration::from_secs(
            IZANAMI_SHARED_HOST_SOAK_LATENCY_P95_THRESHOLD_SECS
        )),
        "shared-host soak should default the quorum latency gate to the DA steady-state envelope when unset"
    );
}

#[test]
fn shared_host_stable_soak_profile_applies_to_permissioned_long_run() {
    let mut config = shared_host_config(21, 2_000, 7.0, 13, None);

    assert!(is_shared_host_stable_soak(&config));
    apply_shared_host_stable_soak_profile(&mut config);
    assert_eq!(
        config.pipeline_time,
        Some(Duration::from_millis(
            IZANAMI_SHARED_HOST_SOAK_PIPELINE_TIME_MS
        )),
        "permissioned long-run soak should use the same conservative pipeline floor"
    );
    assert_eq!(
        config.latency_p95_threshold,
        Some(Duration::from_secs(
            IZANAMI_SHARED_HOST_SOAK_LATENCY_P95_THRESHOLD_SECS
        )),
        "permissioned shared-host soak should use the same DA steady-state latency gate default"
    );
    assert_eq!(config.tps, 7.0);
    assert_eq!(config.max_inflight, 14);
    assert!(
        config.progress_timeout
            >= Duration::from_secs(IZANAMI_SHARED_HOST_SOAK_PROGRESS_TIMEOUT_FLOOR_SECS)
    );
}

#[test]
fn shared_host_stable_soak_profile_pins_canonical_load_shape() {
    let mut config = shared_host_config(
        17,
        3_600,
        3.0,
        6,
        Some(NexusProfile::sora_defaults().expect("nexus profile")),
    );

    assert!(is_shared_host_stable_soak(&config));
    apply_shared_host_stable_soak_profile(&mut config);

    assert_eq!(
        config.tps, IZANAMI_SHARED_HOST_SOAK_TPS_FLOOR,
        "shared-host soak should enforce canonical minimum TPS for deterministic pilots"
    );
    assert_eq!(
        config.max_inflight, 10,
        "shared-host soak should enforce max_inflight floor derived from canonical TPS floor"
    );
}

#[test]
fn shared_host_stable_soak_profile_does_not_touch_non_soak_runs() {
    let mut config = shared_host_config(
        9,
        600,
        5.0,
        8,
        Some(NexusProfile::sora_defaults().expect("nexus profile")),
    );
    config.duration = Duration::from_secs(600);

    assert!(!is_shared_host_stable_soak(&config));
    apply_shared_host_stable_soak_profile(&mut config);

    assert!((config.tps - 5.0).abs() <= f64::EPSILON);
    assert_eq!(config.max_inflight, 8);
    assert_eq!(config.progress_timeout, Duration::from_secs(300));
    assert_eq!(config.pipeline_time, None);
}

#[test]
fn shared_host_stable_soak_profile_applies_with_single_frozen_peer() {
    let mut config = shared_host_config(
        29,
        2_000,
        4.0,
        6,
        Some(NexusProfile::sora_defaults().expect("nexus profile")),
    );
    config.faulty_peers = 1;

    assert!(
        is_shared_host_stable_soak(&config),
        "single frozen peer should still use shared-host stable soak policy"
    );
    apply_shared_host_stable_soak_profile(&mut config);

    assert_eq!(config.tps, IZANAMI_SHARED_HOST_SOAK_TPS_FLOOR);
    assert_eq!(
        config.pipeline_time,
        Some(Duration::from_millis(
            IZANAMI_SHARED_HOST_SOAK_PIPELINE_TIME_MS
        ))
    );
    assert_eq!(
        config.latency_p95_threshold,
        Some(Duration::from_secs(
            IZANAMI_SHARED_HOST_SOAK_LATENCY_P95_THRESHOLD_SECS
        ))
    );
}

#[test]
fn submission_confirmation_mode_uses_ingress_acceptance_for_stable_no_faults() {
    let mut config = shared_host_config(5, 200, 5.0, 8, None);
    config.duration = Duration::from_secs(600);

    assert_eq!(
        submission_confirmation_mode(&config),
        SubmissionConfirmationMode::AcceptedByIngress
    );
}

#[test]
fn submission_confirmation_mode_uses_ingress_acceptance_for_stable_fault_runs() {
    let mut config = shared_host_config(5, 200, 5.0, 8, None);
    config.duration = Duration::from_secs(600);
    config.faulty_peers = 1;

    assert_eq!(
        submission_confirmation_mode(&config),
        SubmissionConfirmationMode::AcceptedByIngress
    );
    config.faulty_peers = 0;
    config.workload_profile = WorkloadProfile::Chaos;
    assert_eq!(
        submission_confirmation_mode(&config),
        SubmissionConfirmationMode::BlockingApplied
    );
}

#[test]
fn stable_ingress_effective_max_inflight_is_capped() {
    let mut config = shared_host_config(
        5,
        200,
        5.0,
        IZANAMI_STABLE_INGRESS_MAX_INFLIGHT_CAP * 8,
        None,
    );
    config.duration = Duration::from_secs(600);

    assert_eq!(
        effective_submission_max_inflight(&config),
        IZANAMI_STABLE_INGRESS_MAX_INFLIGHT_CAP
    );

    config.max_inflight = IZANAMI_STABLE_INGRESS_MAX_INFLIGHT_CAP / 2;
    assert_eq!(
        effective_submission_max_inflight(&config),
        IZANAMI_STABLE_INGRESS_MAX_INFLIGHT_CAP / 2
    );

    config.max_inflight = 0;
    assert_eq!(effective_submission_max_inflight(&config), 1);
}

#[test]
fn severe_stopping_stable_ingress_pacing_is_capped() {
    let mut config = ChaosConfig {
        faulty_peers: 18,
        duration: Duration::from_secs(800),
        progress_timeout: Duration::from_secs(300),
        tps: 200.0,
        max_inflight: 512,
        submitters: 20,
        faults: FaultToggles::from_explicit_array([true, false, false, false, false, false, false]),
        ..stable_chaos_config(20, 7, None)
    };

    assert!(is_severe_stopping_recovery_run(&config));
    assert_eq!(
        effective_submission_max_inflight(&config),
        IZANAMI_STABLE_SEVERE_STOPPING_MAX_INFLIGHT_CAP
    );
    assert!(
        (effective_submission_tps(&config) - IZANAMI_STABLE_SEVERE_STOPPING_TPS_CAP).abs()
            <= f64::EPSILON
    );

    config.tps = 0.5;
    config.max_inflight = 4;
    assert_eq!(effective_submission_max_inflight(&config), 4);
    assert!((effective_submission_tps(&config) - 0.5).abs() <= f64::EPSILON);
}

#[test]
fn non_stopping_stable_ingress_pacing_keeps_configured_rate() {
    let mut config = ChaosConfig {
        faulty_peers: 5,
        duration: Duration::from_secs(800),
        progress_timeout: Duration::from_secs(300),
        tps: 200.0,
        max_inflight: 512,
        submitters: 20,
        faults: FaultToggles::from_explicit_array([false, false, false, true, true, false, false]),
        ..stable_chaos_config(20, 7, None)
    };

    assert!(!is_severe_stopping_recovery_run(&config));
    assert_eq!(
        effective_submission_max_inflight(&config),
        IZANAMI_STABLE_INGRESS_MAX_INFLIGHT_CAP
    );
    assert!((effective_submission_tps(&config) - 200.0).abs() <= f64::EPSILON);

    config.tps = 400.0;
    assert_eq!(effective_submission_max_inflight(&config), 512);
    assert!((effective_submission_tps(&config) - 400.0).abs() <= f64::EPSILON);

    config.workload_profile = WorkloadProfile::Chaos;
    assert_eq!(effective_submission_max_inflight(&config), 512);
    assert!((effective_submission_tps(&config) - 400.0).abs() <= f64::EPSILON);
}

#[test]
fn prebuilt_stress_queue_capacity_scales_to_buffer() {
    let mut config = ChaosConfig {
        duration: Duration::from_secs(120),
        progress_timeout: Duration::from_secs(300),
        tps: 20_000.0,
        max_inflight: 2_400_000,
        submitters: 4096,
        prebuild_tx_buffer: 2_400_000,
        prebuild_tx_workers: 20,
        faults: FaultToggles::default(),
        ..stable_chaos_config(4, 7, None)
    };

    assert_eq!(effective_network_queue_capacity(&config), 2_400_000);
    assert_eq!(
        workload_account_count(&config),
        IZANAMI_HIGH_TPS_STABLE_ACCOUNT_COUNT
    );
    config.workload_profile = WorkloadProfile::Chaos;
    assert_eq!(
        workload_account_count(&config),
        IZANAMI_HIGH_TPS_ACCOUNT_COUNT
    );
    config.workload_profile = WorkloadProfile::Stable;
    config.shutdown_drain_timeout = Duration::from_secs(120);
    assert_eq!(
        effective_ingress_request_timeout(&config),
        Duration::from_secs(120)
    );

    config.tps = 100.0;
    assert_eq!(
        effective_network_queue_capacity(&config),
        IZANAMI_QUEUE_CAPACITY
    );
    assert_eq!(
        effective_ingress_request_timeout(&config),
        Duration::from_millis(IZANAMI_INGRESS_REQUEST_TIMEOUT_MS)
    );

    config.prebuild_tx_buffer = 0;
    config.tps = 20_000.0;
    assert_eq!(
        effective_network_queue_capacity(&config),
        IZANAMI_QUEUE_CAPACITY
    );
    assert_eq!(
        workload_account_count(&config),
        IZANAMI_HIGH_TPS_STABLE_ACCOUNT_COUNT
    );
    assert_eq!(
        effective_ingress_request_timeout(&config),
        Duration::from_millis(IZANAMI_INGRESS_REQUEST_TIMEOUT_MS)
    );

    config.tps = 100.0;
    assert_eq!(workload_account_count(&config), config.peer_count * 3);
}

#[test]
fn status_sample_request_timeout_is_short_and_bounded() {
    let sample_timeout = Duration::from_millis(IZANAMI_STATUS_SAMPLE_REQUEST_TIMEOUT_MS);

    assert_eq!(
        bounded_sumeragi_status_sample_request_timeout(Duration::ZERO),
        sample_timeout
    );
    assert_eq!(
        bounded_sumeragi_status_sample_request_timeout(Duration::from_secs(70)),
        sample_timeout
    );
    assert_eq!(
        bounded_sumeragi_status_sample_request_timeout(Duration::from_millis(250)),
        Duration::from_millis(250)
    );
}

#[test]
fn blocking_ingress_effective_max_inflight_preserves_configured_limit() {
    let mut config = shared_host_config(
        5,
        200,
        5.0,
        IZANAMI_STABLE_INGRESS_MAX_INFLIGHT_CAP * 8,
        None,
    );
    config.duration = Duration::from_secs(600);
    config.workload_profile = WorkloadProfile::Chaos;

    assert_eq!(
        effective_submission_max_inflight(&config),
        IZANAMI_STABLE_INGRESS_MAX_INFLIGHT_CAP * 8
    );
}

#[test]
fn trigger_precheck_runs_only_for_blocking_confirmation() {
    assert!(should_run_trigger_precheck(
        SubmissionConfirmationMode::BlockingApplied
    ));
    assert!(!should_run_trigger_precheck(
        SubmissionConfirmationMode::AcceptedByIngress
    ));
}

#[test]
fn trigger_state_updates_force_blocking_confirmation() {
    let updates = vec![PlanUpdate::TrackRepeatableTrigger(
        "repeat_trigger_test".parse().expect("valid trigger id"),
    )];
    assert_eq!(
        effective_submission_confirmation(SubmissionConfirmationMode::AcceptedByIngress, &updates,),
        SubmissionConfirmationMode::BlockingApplied
    );
}

#[test]
fn asset_and_account_state_updates_force_blocking_confirmation() {
    let key_pair = checked_izanami_ed25519_key_fixture();
    let account = AccountRecord {
        id: AccountId::new(key_pair.public_key().clone()),
        key_pair,
        uaid: None,
    };
    let asset = AssetId::new(
        AssetDefinitionId::new(
            DomainId::parse_fully_qualified("chaosnet.universal").expect("domain id"),
            "chaos_coin".parse().expect("asset name"),
        ),
        account.id.clone(),
    );
    for updates in [
        vec![PlanUpdate::TrackAccount(account)],
        vec![PlanUpdate::TrackAssetInstance(asset)],
    ] {
        assert_eq!(
            effective_submission_confirmation(
                SubmissionConfirmationMode::AcceptedByIngress,
                &updates,
            ),
            SubmissionConfirmationMode::BlockingApplied
        );
    }
}

#[test]
fn non_trigger_state_updates_keep_ingress_confirmation() {
    let updates = Vec::<PlanUpdate>::new();
    assert_eq!(
        effective_submission_confirmation(SubmissionConfirmationMode::AcceptedByIngress, &updates,),
        SubmissionConfirmationMode::AcceptedByIngress
    );
}

#[test]
fn stable_transfer_plan_never_escalates_to_blocking_applied() {
    let PreparedChaos { mut state, .. } =
        instructions::prepare_state(3, None, None, WorkloadProfile::Stable, false)
            .expect("state prepared");
    let mut rng = StdRng::seed_from_u64(17);
    let plan = state
        .produce_plan_for_test(instructions::RecipeKind::TransferAsset, &mut rng)
        .expect("transfer plan");
    assert_eq!(
        effective_submission_confirmation(
            SubmissionConfirmationMode::AcceptedByIngress,
            &plan.state_updates,
        ),
        SubmissionConfirmationMode::AcceptedByIngress
    );
}

#[test]
fn stable_transfer_plan_is_prebuild_safe() {
    let PreparedChaos { mut state, .. } =
        instructions::prepare_state(3, None, None, WorkloadProfile::Stable, false)
            .expect("state prepared");
    let mut rng = StdRng::seed_from_u64(19);
    let plan = state
        .produce_plan_for_test(instructions::RecipeKind::TransferAsset, &mut rng)
        .expect("transfer plan");

    assert!(plan_is_prebuild_safe(
        &plan,
        SubmissionConfirmationMode::AcceptedByIngress
    ));
}

#[test]
fn stateful_plans_are_not_prebuild_safe() {
    let PreparedChaos { mut state, .. } =
        instructions::prepare_state(3, None, None, WorkloadProfile::Chaos, false)
            .expect("state prepared");
    let mut rng = StdRng::seed_from_u64(23);
    let plan = state
        .produce_plan_for_test(instructions::RecipeKind::RegisterAccount, &mut rng)
        .expect("register account plan");

    assert!(!plan_is_prebuild_safe(
        &plan,
        SubmissionConfirmationMode::AcceptedByIngress
    ));
}

#[test]
fn prebuild_worker_count_uses_auto_parallelism_when_enabled() {
    let mut config = ChaosConfig {
        progress_timeout: Duration::from_secs(2),
        shutdown_drain_timeout: Duration::from_secs(1),
        seed: None,
        max_inflight: 1,
        submitters: 7,
        prebuild_tx_buffer: 128,
        packet_loss_percent: 0,
        log_filter: "info".to_string(),
        ..stable_chaos_config(4, 0, None)
    };

    let workers = effective_prebuild_tx_workers(&config);
    assert!(workers >= 1);
    assert!(workers <= config.submitters);

    config.prebuild_tx_workers = 11;
    assert_eq!(effective_prebuild_tx_workers(&config), 11);

    config.prebuild_tx_buffer = 0;
    assert_eq!(effective_prebuild_tx_workers(&config), 0);
}

#[test]
fn prebuild_attempt_limit_allows_skips_without_unbounded_warmup() {
    assert_eq!(
        prebuild_attempt_limit(10, 4),
        (10 * IZANAMI_PREBUILD_ATTEMPT_MULTIPLIER) as u64
    );
    assert_eq!(prebuild_attempt_limit(0, 8), 8);
}

#[test]
fn tracked_repeatable_trigger_extracts_registration_target() {
    let trigger_id: TriggerId = "repeat_trigger_test".parse().expect("valid trigger id");
    let updates = vec![PlanUpdate::TrackRepeatableTrigger(trigger_id.clone())];
    assert_eq!(tracked_repeatable_trigger(&updates), Some(trigger_id));
}

#[test]
fn trigger_not_found_error_is_detected() {
    let err = eyre!("Trigger with id repeat_trigger_7 not found");
    assert!(
        is_trigger_not_found_error(&err),
        "repeatable trigger drift should classify missing-trigger errors"
    );
}

#[test]
fn endpoint_pool_can_pin_and_reuse_same_endpoint() {
    let (pool, _) = endpoint_health_pool_with_config(
        &["http://127.0.0.1:101", "http://127.0.0.1:102"],
        2,
        1,
        Duration::from_secs(5),
        Duration::from_millis(500),
    );
    let now = Instant::now();
    let endpoint_idx = pool
        .select_endpoint_at("repeatable_trigger_plan", now)
        .expect("an endpoint should be selectable");
    let mut attempts = Vec::new();
    let precheck: Result<()> = pool.run_on_endpoint_at(
        "repeatable_trigger_precheck",
        endpoint_idx,
        now,
        |idx, _| {
            attempts.push(idx);
            Ok(())
        },
    );
    assert!(precheck.is_ok(), "pinned precheck should succeed");
    let submit: Result<()> =
        pool.run_on_endpoint_at("repeatable_trigger_submit", endpoint_idx, now, |idx, _| {
            attempts.push(idx);
            Ok(())
        });
    assert!(
        submit.is_ok(),
        "pinned submit should reuse the same endpoint"
    );
    assert_eq!(
        attempts,
        vec![endpoint_idx, endpoint_idx],
        "repeatable trigger precheck and submit must stay on the pinned endpoint"
    );
}

#[test]
fn endpoint_pool_failover_excluding_skips_pinned_endpoint() {
    let (pool, _) = endpoint_health_pool_with_config(
        &[
            "http://127.0.0.1:201",
            "http://127.0.0.1:202",
            "http://127.0.0.1:203",
        ],
        3,
        2,
        Duration::from_secs(5),
        Duration::from_millis(500),
    );
    let now = Instant::now();
    let mut attempts = Vec::new();
    let result: Result<&'static str> = pool.run_with_failover_excluding_at(
        "repeatable_trigger_route_failover",
        0,
        now,
        |idx, _| {
            attempts.push(idx);
            Ok("ok")
        },
    );
    assert_eq!(
        result.expect("alternate endpoint should satisfy route failover"),
        "ok"
    );
    assert_eq!(
        attempts,
        vec![1],
        "alternate failover should skip the pinned endpoint that just returned route_unavailable"
    );
}

#[test]
fn route_unavailable_error_is_detected() {
    let err = eyre!(
        "Unexpected query response; status: 503 Service Unavailable; reject code: route_unavailable; response body: route_unavailable: no reachable authoritative peers are available for lane 1 dataspace 1"
    );
    assert!(
        is_route_unavailable_error(&err),
        "route_unavailable should trigger repeatable-trigger repinning"
    );
}

#[test]
fn shared_host_stable_soak_profile_keeps_higher_pipeline_time() {
    let mut config = ChaosConfig {
        duration: Duration::from_secs(3_600),
        pipeline_time: Some(Duration::from_millis(1_200)),
        target_blocks: Some(3_600),
        progress_timeout: Duration::from_secs(300),
        latency_p95_threshold: Some(Duration::from_secs(2)),
        tps: 5.0,
        max_inflight: 8,
        faults: FaultToggles::from_array([true, true, true, true]),
        ..stable_chaos_config(
            4,
            11,
            Some(NexusProfile::sora_defaults().expect("nexus profile")),
        )
    };

    assert!(is_shared_host_stable_soak(&config));
    apply_shared_host_stable_soak_profile(&mut config);
    assert_eq!(config.pipeline_time, Some(Duration::from_millis(1_200)));
    assert_eq!(config.latency_p95_threshold, Some(Duration::from_secs(2)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nexus_status_reports_teu_metrics() -> Result<()> {
    if !allow_net_for_tests() {
        return Ok(());
    }
    crate::config::init_tracing_with_filter("warn");
    init_instruction_registry();

    let nexus = NexusProfile::sora_defaults().expect("nexus profile");
    let config = ChaosConfig {
        duration: Duration::from_secs(2),
        fault_interval: Duration::from_secs(5)..=Duration::from_secs(5),
        faults: FaultToggles::from_array([true, true, true, true]),
        ..stable_chaos_config(4, 7, Some(nexus.clone()))
    };

    let Some(network) = start_network_for_test(prepared_network_builder(&config)?).await? else {
        return Ok(());
    };

    let status = match network.peer().status().await {
        Ok(status) => status,
        Err(err) => {
            let looks_like_permission_denied = err
                .downcast_ref::<io::Error>()
                .is_some_and(|io_err| io_err.kind() == io::ErrorKind::PermissionDenied)
                || err.to_string().contains("Operation not permitted");
            if looks_like_permission_denied {
                return Ok(());
            }
            return Err(err);
        }
    };

    let expected_lanes = nexus.lane_catalog.lane_count().get() as usize;
    assert!(
        status.teu_lane_commit.len() >= expected_lanes,
        "expected at least {expected_lanes} lane TEU snapshots"
    );
    assert!(
        status.teu_dataspace_backlog.len() >= nexus.dataspace_catalog.entries().len(),
        "dataspace backlog telemetry should be populated"
    );

    network.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn run_submission_records_success() {
    let metrics = Arc::new(Metrics::default());
    let succeeded = run_submission("success", true, Arc::clone(&metrics), || Ok(())).await;
    assert!(succeeded);

    let snapshot = metrics.snapshot();
    assert_eq!(snapshot.successes, 1);
    assert_eq!(snapshot.failures, 0);
    assert_eq!(snapshot.expected_failures, 0);
    assert_eq!(snapshot.unexpected_successes, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn run_submission_records_failure() {
    let metrics = Arc::new(Metrics::default());
    let succeeded = run_submission("failure", true, Arc::clone(&metrics), || {
        Err(eyre!("submission failed"))
    })
    .await;
    assert!(!succeeded);

    let snapshot = metrics.snapshot();
    assert_eq!(snapshot.successes, 0);
    assert_eq!(snapshot.failures, 1);
    assert_eq!(snapshot.expected_failures, 0);
    assert_eq!(snapshot.unexpected_successes, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn run_submission_records_expected_failure() {
    let metrics = Arc::new(Metrics::default());
    let succeeded = run_submission("expected_failure", false, Arc::clone(&metrics), || {
        Err(eyre!("submission failed"))
    })
    .await;
    assert!(!succeeded);

    let snapshot = metrics.snapshot();
    assert_eq!(snapshot.successes, 0);
    assert_eq!(snapshot.failures, 0);
    assert_eq!(snapshot.expected_failures, 1);
    assert_eq!(snapshot.unexpected_successes, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn run_submission_records_unexpected_success() {
    let metrics = Arc::new(Metrics::default());
    let succeeded =
        run_submission("unexpected_success", false, Arc::clone(&metrics), || Ok(())).await;
    assert!(succeeded);

    let snapshot = metrics.snapshot();
    assert_eq!(snapshot.successes, 0);
    assert_eq!(snapshot.failures, 0);
    assert_eq!(snapshot.expected_failures, 0);
    assert_eq!(snapshot.unexpected_successes, 1);
}

#[test]
fn run_with_queue_timeout_retry_retries_and_succeeds() {
    let attempts = AtomicU64::new(0);
    let result =
        run_with_queue_timeout_retry_with_policy("retry_success", 2, Duration::ZERO, || {
            let attempt = attempts.fetch_add(1, Ordering::Relaxed);
            if attempt == 0 {
                Err(eyre!("transaction queued for too long"))
            } else {
                Ok(())
            }
        });
    assert!(result.is_ok(), "queue-timeout retries should recover");
    assert_eq!(
        attempts.load(Ordering::Relaxed),
        2,
        "helper should perform one retry before succeeding"
    );
}

#[tokio::test]
async fn async_queue_timeout_retry_retries_and_succeeds() {
    let attempts = Arc::new(AtomicU64::new(0));
    let attempts_for_submit = Arc::clone(&attempts);
    let result = run_with_queue_timeout_retry_with_policy_and_delay_result_async(
        "retry_success_async",
        2,
        Duration::ZERO,
        || None,
        move || {
            let attempts_for_submit = Arc::clone(&attempts_for_submit);
            async move {
                let attempt = attempts_for_submit.fetch_add(1, Ordering::Relaxed);
                if attempt == 0 {
                    Err(eyre!("transaction queued for too long"))
                } else {
                    Ok("accepted")
                }
            }
        },
    )
    .await;

    assert_eq!(
        result.expect("async queue-timeout retry should recover"),
        "accepted"
    );
    assert_eq!(
        attempts.load(Ordering::Relaxed),
        2,
        "async helper should perform one retry before succeeding"
    );
}

#[test]
fn run_with_queue_timeout_retry_retries_on_no_endpoint_backpressure() {
    let attempts = AtomicU64::new(0);
    let result = run_with_queue_timeout_retry_with_policy(
        "retry_no_endpoint_backpressure",
        2,
        Duration::ZERO,
        || {
            let attempt = attempts.fetch_add(1, Ordering::Relaxed);
            if attempt == 0 {
                Err(eyre!(
                    "no ingress endpoints available for operation `submit_all_blocking_with_metadata`"
                ))
            } else {
                Ok(())
            }
        },
    );
    assert!(
        result.is_ok(),
        "temporary no-endpoint backpressure should be retried"
    );
    assert_eq!(
        attempts.load(Ordering::Relaxed),
        2,
        "helper should perform one retry before succeeding after no-endpoint backpressure"
    );
}

#[test]
fn queue_timeout_retry_delay_uses_dynamic_floor_for_no_endpoint_backpressure() {
    let backoff = Duration::from_millis(250);
    let dynamic = Duration::from_secs(3);
    assert_eq!(
        queue_timeout_retry_delay(backoff, true, Some(dynamic)),
        dynamic,
        "no-endpoint backpressure should honor the pool-derived cooldown floor"
    );
    assert_eq!(
        queue_timeout_retry_delay(backoff, true, None),
        Duration::from_millis(IZANAMI_INGRESS_REPROBE_INTERVAL_MS),
        "no-endpoint backpressure without a pool delay should fall back to reprobe floor"
    );
    assert_eq!(
        queue_timeout_retry_delay(backoff, false, Some(dynamic)),
        backoff,
        "non-endpoint retryable failures should keep exponential backoff pacing"
    );
}

#[test]
fn run_with_queue_timeout_retry_stops_on_non_retryable_error() {
    let attempts = AtomicU64::new(0);
    let result =
        run_with_queue_timeout_retry_with_policy("retry_non_retryable", 2, Duration::ZERO, || {
            attempts.fetch_add(1, Ordering::Relaxed);
            Err(eyre!("permission denied"))
        });
    assert!(result.is_err(), "non-retryable errors should bubble up");
    assert_eq!(
        attempts.load(Ordering::Relaxed),
        1,
        "non-retryable failures must not be retried"
    );
}

#[test]
fn run_with_queue_timeout_retry_treats_duplicate_rejection_as_success() {
    let attempts = AtomicU64::new(0);
    let result = run_with_queue_timeout_retry_with_policy(
        "retry_duplicate_idempotent",
        2,
        Duration::ZERO,
        || {
            attempts.fetch_add(1, Ordering::Relaxed);
            Err(eyre!(
                "Transaction rejected: Repetition of `Register` for id `chaos_nft_4$chaosnet`"
            ))
        },
    );
    assert!(
        result.is_ok(),
        "duplicate register rejections should be treated as idempotent success"
    );
    assert_eq!(
        attempts.load(Ordering::Relaxed),
        1,
        "idempotent duplicate should not trigger extra retries"
    );
}

#[test]
fn ingress_failover_marks_queue_timeout_retryable() {
    let err = eyre!("transaction queued for too long");
    assert!(
        is_ingress_failover_retryable(&err),
        "queue timeout errors should trigger endpoint failover"
    );
}

#[test]
fn ingress_failover_marks_transaction_wait_timeout_retryable() {
    let err = eyre!("transaction did not reach Applied within 20000 ms");
    assert!(
        is_ingress_failover_retryable(&err),
        "transaction wait timeouts should trigger endpoint failover"
    );
}

#[test]
fn ingress_failover_marks_http_429_retryable() {
    let err = eyre!("Failed to get pipeline transaction status: 429 Too Many Requests");
    assert!(
        is_ingress_failover_retryable(&err),
        "HTTP 429 should be treated as queue-pressure backpressure"
    );
}

#[test]
fn ingress_failover_marks_closed_send_request_retryable() {
    let err = eyre!("client error (SendRequest): connection closed before message completed");
    assert!(
        is_ingress_failover_retryable(&err),
        "closed transport sends should trigger endpoint failover"
    );
}

#[test]
fn ingress_failover_marks_local_port_exhaustion_retryable() {
    let err = eyre!("tcp connect error: Can't assign requested address (os error 49)");
    assert!(
        is_ingress_failover_retryable(&err),
        "local port exhaustion is transient driver pressure, not a payload failure"
    );
}

#[test]
fn retryable_status_and_queue_pressure_failures_log_at_debug() {
    assert!(should_log_ingress_retry_at_debug(
        "query_confirmation",
        IngressFailureClass::QueuePressure,
        true,
    ));
    assert!(should_log_ingress_retry_at_debug(
        "submit_transaction_plan",
        IngressFailureClass::QueuePressure,
        true,
    ));
    assert!(!should_log_ingress_retry_at_debug(
        "submit_transaction_plan",
        IngressFailureClass::NonRetryable,
        false,
    ));
}

#[test]
fn ingress_queue_timeout_retryable_for_no_endpoint_backpressure() {
    let err =
        eyre!("no ingress endpoints available for operation `submit_all_blocking_with_metadata`");
    assert!(
        is_ingress_queue_timeout_retryable(&err),
        "no-endpoint ingress backpressure should be retryable for submit helper"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn await_worker_shutdown_returns_for_completed_tasks() {
    let handle = tokio::spawn(async {});
    await_worker_shutdown_with_timeout(vec![handle], "test", Duration::from_millis(100)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn await_worker_shutdown_aborts_hung_tasks() {
    let handle = tokio::spawn(async {
        loop {
            time::sleep(Duration::from_secs(60)).await;
        }
    });

    timeout(
        Duration::from_secs(1),
        await_worker_shutdown_with_timeout(vec![handle], "test", Duration::from_millis(10)),
    )
    .await
    .expect("worker shutdown should return after aborting hung tasks");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_submission_drain_counts_aborted_tasks() {
    let mut submissions = JoinSet::new();
    submissions.spawn(async {});
    submissions.spawn(async {
        loop {
            time::sleep(Duration::from_secs(60)).await;
        }
    });

    let aborted = timeout(
        Duration::from_secs(1),
        drain_submissions_for_shutdown(&mut submissions, Duration::from_millis(10)),
    )
    .await
    .expect("submission drain should return after aborting hung submissions");

    assert_eq!(aborted, 1);
    assert!(submissions.is_empty());
}

#[test]
fn endpoint_pool_rotates_on_retryable_failure() {
    let (pool, ingress_stats) = endpoint_health_pool(&["http://127.0.0.1:1", "http://127.0.0.1:2"]);
    let now = Instant::now();
    let mut attempts = Vec::new();
    let result: Result<&'static str> = pool.run_with_failover_at("submit", now, |idx, _| {
        attempts.push(idx);
        if idx == 0 {
            Err(eyre!("connection refused"))
        } else {
            Ok("ok")
        }
    });
    assert_eq!(result.expect("alternate endpoint should succeed"), "ok");
    assert_eq!(attempts, vec![0, 1]);
    assert_eq!(
        ingress_stats.snapshot(),
        IngressStatsSnapshot {
            failover_total: 1,
            endpoint_unhealthy_total: 1
        }
    );
}

#[test]
fn endpoint_pool_query_confirmation_fails_over() {
    let (pool, _) = endpoint_health_pool(&["http://127.0.0.1:11", "http://127.0.0.1:12"]);
    let now = Instant::now();
    let mut attempts = Vec::new();
    let result: Result<Option<u32>> =
        pool.run_with_failover_at("query_confirmation", now, |idx, _| {
            attempts.push(idx);
            if idx == 0 {
                Err(eyre!("request timed out"))
            } else {
                Ok(Some(9))
            }
        });
    assert_eq!(
        result.expect("query should fail over to alternate endpoint"),
        Some(9)
    );
    assert_eq!(attempts, vec![0, 1]);
}

#[test]
fn endpoint_pool_status_read_prefers_hint_then_fails_over() {
    let (pool, _) = endpoint_health_pool(&[
        "http://127.0.0.1:21",
        "http://127.0.0.1:22",
        "http://127.0.0.1:23",
    ]);
    let now = Instant::now();
    let mut attempts = Vec::new();
    let result: Result<usize> =
        pool.run_with_failover_at_with_preference("audit_confirmation", Some(1), now, |idx, _| {
            attempts.push(idx);
            if idx == 1 {
                Err(eyre!("connection refused"))
            } else {
                Ok(idx)
            }
        });
    assert_eq!(result.expect("status read should fail over"), 2);
    assert_eq!(attempts, vec![1, 2]);
}

#[test]
fn endpoint_pool_status_fanout_continues_after_empty_response() {
    let (pool, _) = endpoint_health_pool(&[
        "http://127.0.0.1:24",
        "http://127.0.0.1:25",
        "http://127.0.0.1:26",
    ]);
    let now = Instant::now();
    let mut attempts = Vec::new();
    let result: Result<Option<(usize, &'static str)>> = pool
        .run_with_failover_until_some_at_with_preference_and_limit(
            "audit_confirmation",
            Some(0),
            now,
            3,
            |idx, _| {
                attempts.push(idx);
                if idx == 0 {
                    Ok(None)
                } else {
                    Ok(Some("applied"))
                }
            },
        );
    assert_eq!(
        result.expect("status fanout should succeed"),
        Some((1, "applied"))
    );
    assert_eq!(attempts, vec![0, 1]);
}

#[test]
fn endpoint_pool_status_fanout_can_override_submit_attempt_cap() {
    let (pool, _) = endpoint_health_pool_with_config(
        &[
            "http://127.0.0.1:34",
            "http://127.0.0.1:35",
            "http://127.0.0.1:36",
            "http://127.0.0.1:37",
        ],
        1,
        1,
        Duration::from_secs(5),
        Duration::from_millis(500),
    );
    let now = Instant::now();
    let mut attempts = Vec::new();
    let result: Result<Option<(usize, &'static str)>> = pool
        .run_with_failover_until_some_at_with_preference_and_limit(
            "audit_confirmation",
            Some(0),
            now,
            4,
            |idx, _| {
                attempts.push(idx);
                if idx < 3 {
                    Ok(None)
                } else {
                    Ok(Some("applied"))
                }
            },
        );
    assert_eq!(
        result.expect("status fanout should honor override"),
        Some((3, "applied"))
    );
    assert_eq!(attempts, vec![0, 1, 2, 3]);
}

#[test]
fn endpoint_pool_status_query_429_does_not_mark_endpoint_unhealthy() {
    let (pool, ingress_stats) =
        endpoint_health_pool(&["http://127.0.0.1:31", "http://127.0.0.1:32"]);
    let now = Instant::now();
    let mut attempts = Vec::new();
    let result: Result<Option<u32>> =
        pool.run_with_failover_at("query_confirmation", now, |idx, _| {
            attempts.push(idx);
            if idx == 0 {
                Err(eyre!(
                    "Failed to get pipeline transaction status: 429 Too Many Requests"
                ))
            } else {
                Ok(Some(7))
            }
        });
    assert_eq!(result.expect("status query should fail over"), Some(7));
    assert_eq!(attempts, vec![0, 1]);
    assert_eq!(
        ingress_stats.snapshot(),
        IngressStatsSnapshot {
            failover_total: 1,
            endpoint_unhealthy_total: 0,
        }
    );
}

#[test]
fn endpoint_pool_submit_queue_pressure_marks_endpoint_unhealthy() {
    let (pool, ingress_stats) =
        endpoint_health_pool(&["http://127.0.0.1:41", "http://127.0.0.1:42"]);
    let now = Instant::now();
    let mut attempts = Vec::new();
    let result: Result<&'static str> =
        pool.run_with_failover_at("submit_transaction_plan", now, |idx, _| {
            attempts.push(idx);
            if idx == 0 {
                Err(eyre!("transaction queued for too long"))
            } else {
                Ok("ok")
            }
        });
    assert_eq!(result.expect("submit should fail over"), "ok");
    assert_eq!(attempts, vec![0, 1]);
    assert_eq!(
        ingress_stats.snapshot(),
        IngressStatsSnapshot {
            failover_total: 1,
            endpoint_unhealthy_total: 1,
        }
    );
}

#[test]
fn endpoint_pool_respects_cooldown_then_reprobes() {
    let (pool, _) = endpoint_health_pool_with_config(
        &["http://127.0.0.1:21", "http://127.0.0.1:22"],
        3,
        1,
        Duration::from_secs(10),
        Duration::from_secs(2),
    );
    let start = Instant::now();
    let first: Result<&'static str> = pool.run_with_failover_at("submit", start, |idx, _| {
        if idx == 0 {
            Err(eyre!("connection refused"))
        } else {
            Ok("ok")
        }
    });
    assert_eq!(first.expect("second endpoint should succeed"), "ok");
    assert!(
        pool.endpoint_state(0).unhealthy_until.is_some(),
        "first endpoint should enter cooldown after retryable failure"
    );

    let mut attempts_before_reprobe = Vec::new();
    let second: Result<&'static str> =
        pool.run_with_failover_at("submit", start + Duration::from_secs(1), |idx, _| {
            attempts_before_reprobe.push(idx);
            Ok("ok")
        });
    assert_eq!(
        second.expect("healthy endpoint should continue serving"),
        "ok"
    );
    assert_eq!(
        attempts_before_reprobe,
        vec![1],
        "cooldown should suppress early reprobes"
    );

    let mut attempts_after_reprobe = Vec::new();
    let third: Result<&'static str> =
        pool.run_with_failover_at("submit", start + Duration::from_secs(3), |idx, _| {
            attempts_after_reprobe.push(idx);
            if idx == 1 {
                Err(eyre!("timed out"))
            } else {
                Ok("recovered")
            }
        });
    assert_eq!(
        third.expect("pool should reprobe cooled endpoint and recover"),
        "recovered"
    );
    assert_eq!(
        attempts_after_reprobe,
        vec![1, 0],
        "reprobe should include the unhealthy endpoint after the interval"
    );
}

#[test]
fn ingress_pool_excludes_lagging_endpoint_when_healthy_alternatives_exist() {
    let (pool, _) = endpoint_health_pool_with_config(
        &[
            "http://127.0.0.1:61",
            "http://127.0.0.1:62",
            "http://127.0.0.1:63",
        ],
        3,
        1,
        Duration::from_secs(10),
        Duration::from_secs(5),
    );
    let now = Instant::now();
    pool.update_lag_snapshot(IngressLagSnapshot {
        quorum_min_height: 220,
        peer_heights: vec![Some(180), Some(220), Some(221)],
        observed_at: now,
    });

    let mut attempts = Vec::new();
    let result: Result<&'static str> = pool.run_with_failover_at("submit", now, |idx, _| {
        attempts.push(idx);
        Ok("ok")
    });
    assert_eq!(
        result.expect("healthy non-lagging endpoint should succeed"),
        "ok"
    );
    assert_eq!(
        attempts,
        vec![1],
        "lagging endpoint should be excluded while healthy non-lagging alternatives exist"
    );
}

#[test]
fn ingress_pool_forced_probe_when_all_endpoints_excluded_or_unhealthy() {
    let (pool, _) = endpoint_health_pool_with_config(
        &[
            "http://127.0.0.1:71",
            "http://127.0.0.1:72",
            "http://127.0.0.1:73",
        ],
        3,
        1,
        Duration::from_secs(30),
        Duration::from_secs(30),
    );
    let start = Instant::now();
    assert!(pool.mark_failure_at(1, start, IngressFailureClass::Retryable));
    assert!(pool.mark_failure_at(2, start, IngressFailureClass::Retryable));
    {
        let mut guard = pool
            .state
            .lock()
            .expect("endpoint health state mutex should not be poisoned");
        if let Some(state) = guard.get_mut(1) {
            state.last_probe_at = Some(start);
        }
        if let Some(state) = guard.get_mut(2) {
            state.last_probe_at = Some(start);
        }
    }
    pool.update_lag_snapshot(IngressLagSnapshot {
        quorum_min_height: 300,
        peer_heights: vec![Some(250), Some(300), Some(301)],
        observed_at: start,
    });

    let mut attempts = Vec::new();
    let result: Result<&'static str> =
        pool.run_with_failover_at("submit", start + Duration::from_secs(1), |idx, _| {
            attempts.push(idx);
            Ok("forced")
        });
    assert_eq!(
        result.expect("forced probe should avoid a dead-end"),
        "forced"
    );
    assert_eq!(
        attempts,
        vec![0],
        "when all non-lagging endpoints are unavailable, forced probe should use the excluded lagging endpoint"
    );
}

#[test]
fn queue_pressure_sticky_cooldown_blocks_early_reprobe_after_threshold() {
    let (pool, _) = endpoint_health_pool_with_config(
        &["http://127.0.0.1:81", "http://127.0.0.1:82"],
        2,
        3,
        Duration::from_secs(5),
        Duration::from_millis(500),
    );
    let start = Instant::now();
    let first: Result<&'static str> = pool.run_with_failover_at("submit", start, |idx, _| {
        if idx == 0 {
            Err(eyre!("transaction queued for too long"))
        } else {
            Ok("ok")
        }
    });
    assert_eq!(
        first.expect("healthy alternate endpoint should succeed"),
        "ok"
    );
    assert!(
        pool.endpoint_state(0).unhealthy_until.is_none(),
        "first queue-pressure failure should not quarantine endpoint before threshold"
    );
    assert!(
        !pool.mark_failure_at(
            0,
            start + Duration::from_millis(10),
            IngressFailureClass::QueuePressure
        ),
        "second queue-pressure failure should still remain below threshold"
    );
    assert!(
        pool.mark_failure_at(
            0,
            start + Duration::from_millis(20),
            IngressFailureClass::QueuePressure
        ),
        "queue-pressure endpoint should become unhealthy once threshold is reached"
    );

    let mut attempts = Vec::new();
    let second: Result<&'static str> =
        pool.run_with_failover_at("submit", start + Duration::from_secs(1), |idx, _| {
            attempts.push(idx);
            Ok("ok")
        });
    assert_eq!(second.expect("submission should still succeed"), "ok");
    assert_eq!(
        attempts,
        vec![1],
        "sticky queue-pressure endpoint should not be reprobed early while healthy alternatives exist"
    );
}

#[test]
fn ingress_fsm_excludes_lagging_when_healthy_alternative_exists() {
    ingress_pool_excludes_lagging_endpoint_when_healthy_alternatives_exist();
}

#[test]
fn ingress_fsm_forced_probe_when_all_excluded_or_unhealthy() {
    ingress_pool_forced_probe_when_all_endpoints_excluded_or_unhealthy();
}

#[test]
fn ingress_queue_pressure_cooldown_blocks_early_reprobe_once_threshold_reached() {
    queue_pressure_sticky_cooldown_blocks_early_reprobe_after_threshold();
}

#[test]
fn ingress_submission_backpressure_defers_when_all_endpoints_recently_probed_and_unhealthy() {
    let (pool, _) = endpoint_health_pool_with_config(
        &["http://127.0.0.1:91", "http://127.0.0.1:92"],
        2,
        1,
        Duration::from_secs(10),
        Duration::from_secs(2),
    );
    let start = Instant::now();
    assert!(pool.mark_failure_at(0, start, IngressFailureClass::QueuePressure));
    assert!(pool.mark_failure_at(1, start, IngressFailureClass::Retryable));
    {
        let mut guard = pool
            .state
            .lock()
            .expect("endpoint health state mutex should not be poisoned");
        for endpoint_state in guard.iter_mut() {
            endpoint_state.last_probe_at = Some(start);
        }
    }

    let now = start + Duration::from_millis(100);
    let attempt_order = pool.attempt_order_at(now);
    assert!(
        attempt_order.is_empty(),
        "no endpoint should be reprobed before reprobe interval elapses"
    );
    let backpressure = pool
        .submission_backpressure_delay_at(now)
        .expect("backpressure should be active while all endpoints are cooling down");
    assert!(
        backpressure >= Duration::from_millis(1),
        "backpressure delay should be bounded and positive"
    );
    assert!(
        backpressure <= Duration::from_secs(2),
        "backpressure should be bounded by reprobe interval under cooldown saturation"
    );
}

#[test]
fn all_unhealthy_pool_promotes_successful_probe_to_healthy_endpoint() {
    let (pool, _) = endpoint_health_pool_with_config(
        &[
            "http://127.0.0.1:111",
            "http://127.0.0.1:112",
            "http://127.0.0.1:113",
        ],
        3,
        1,
        Duration::from_secs(30),
        Duration::from_secs(2),
    );
    let start = Instant::now();
    assert!(pool.mark_failure_at(0, start, IngressFailureClass::QueuePressure));
    assert!(pool.mark_failure_at(1, start, IngressFailureClass::QueuePressure));
    assert!(pool.mark_failure_at(2, start, IngressFailureClass::QueuePressure));

    let mut first_attempts = Vec::new();
    let first: Result<&'static str> =
        pool.run_with_failover_at("submit", start + Duration::from_secs(1), |idx, _| {
            first_attempts.push(idx);
            Ok("probe")
        });
    assert_eq!(first.expect("first unhealthy probe should run"), "probe");
    assert_eq!(
        first_attempts.len(),
        1,
        "all-unhealthy path should probe only one endpoint per interval"
    );

    let mut second_attempts = Vec::new();
    let second: Result<&'static str> =
        pool.run_with_failover_at("submit", start + Duration::from_secs(1), |idx, _| {
            second_attempts.push(idx);
            Ok("recovered")
        });
    assert_eq!(
        second.expect("successful probe should recover one endpoint immediately"),
        "recovered"
    );
    assert_eq!(
        second_attempts.len(),
        1,
        "after successful probe promotion, a single healthy endpoint should serve follow-up requests"
    );

    let mut third_attempts = Vec::new();
    let third: Result<&'static str> =
        pool.run_with_failover_at("submit", start + Duration::from_secs(3), |idx, _| {
            third_attempts.push(idx);
            Ok("probe")
        });
    assert_eq!(
        third.expect("probe should reopen after reprobe interval"),
        "probe"
    );
    assert_eq!(
        third_attempts.len(),
        1,
        "reopened all-unhealthy interval should still probe exactly one endpoint"
    );
}

#[test]
fn ingress_submission_backpressure_is_disabled_when_endpoint_is_ready() {
    let (pool, _) = endpoint_health_pool_with_config(
        &["http://127.0.0.1:93", "http://127.0.0.1:94"],
        2,
        1,
        Duration::from_secs(10),
        Duration::from_secs(2),
    );
    let now = Instant::now();
    assert!(pool.mark_failure_at(0, now, IngressFailureClass::QueuePressure));
    assert!(
        pool.submission_backpressure_delay_at(now + Duration::from_millis(100))
            .is_none(),
        "healthy endpoint availability should disable submit backpressure"
    );
}

#[test]
fn endpoint_pool_queue_timeout_respects_unhealthy_failure_threshold() {
    let (pool, _) = endpoint_health_pool_with_config(
        &["http://127.0.0.1:31"],
        1,
        3,
        Duration::from_secs(5),
        Duration::from_millis(500),
    );
    let now = Instant::now();
    let result: Result<()> = pool.run_with_failover_at("submit", now, |_idx, _| {
        Err(eyre!("transaction queued for too long"))
    });
    assert!(result.is_err(), "queue-timeout failure should bubble up");
    let state_after_first_failure = pool.endpoint_state(0);
    assert!(
        state_after_first_failure.unhealthy_until.is_none(),
        "first queue-timeout failure should stay below unhealthy threshold"
    );

    let second_result: Result<()> =
        pool.run_with_failover_at("submit", now + Duration::from_millis(10), |_idx, _| {
            Err(eyre!("transaction queued for too long"))
        });
    assert!(
        second_result.is_err(),
        "second queue-timeout failure should still bubble up"
    );
    let state_after_second_failure = pool.endpoint_state(0);
    assert!(
        state_after_second_failure.unhealthy_until.is_none(),
        "second queue-timeout failure should stay below unhealthy threshold"
    );

    let third_result: Result<()> =
        pool.run_with_failover_at("submit", now + Duration::from_millis(20), |_idx, _| {
            Err(eyre!("transaction queued for too long"))
        });
    assert!(
        third_result.is_err(),
        "third queue-timeout failure should bubble up"
    );
    let state = pool.endpoint_state(0);
    assert!(
        state.unhealthy_until.is_some(),
        "queue-timeout endpoint should become unhealthy after threshold failures"
    );
    assert_eq!(
        state.sticky_unhealthy_until, state.unhealthy_until,
        "queue-timeout unhealthy state should use sticky cooldown tracking"
    );
}
