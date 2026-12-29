#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
//! Bounded-latency localnet smoke and throughput tests for permissioned and `NPoS` Sumeragi.

use std::{
    cmp::Ordering,
    fs,
    path::{Path, PathBuf},
    str::FromStr,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicU64, Ordering as AtomicOrdering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use blake3::Hasher as Blake3Hasher;
use eyre::{Result, WrapErr, bail, ensure, eyre};
use futures_util::{
    StreamExt, TryStreamExt,
    future::{join_all, try_join_all},
    stream::{self, FuturesUnordered},
};
use integration_tests::sandbox;
use iroha::{
    client::{Client, Status},
    crypto::{Algorithm, KeyPair},
    data_model::{
        Level,
        account::{Account, AccountId, OpaqueAccountId},
        asset::{AssetDefinition, AssetDefinitionId, AssetId},
        block::consensus::SumeragiDiagnosticsStatus,
        da::commitment::DaProofPolicyBundle,
        domain::{Domain, DomainId},
        identifier::{
            IdentifierNormalization, IdentifierPolicy, IdentifierPolicyId,
            IdentifierResolutionReceipt, IdentifierResolutionReceiptPayload,
        },
        isi::{
            Instruction, InstructionBox, Log, Mint, Register, SetParameter, Transfer,
            identifier::{ActivateIdentifierPolicy, ClaimIdentifier, RegisterIdentifierPolicy},
            ram_lfe::{ActivateRamLfeProgramPolicy, RegisterRamLfeProgramPolicy},
            staking::{ActivatePublicLaneValidator, RegisterPublicLaneValidator},
        },
        metadata::Metadata,
        name::Name,
        nexus::{
            DataSpaceId, LaneCatalog, LaneConfig as ModelLaneConfig, LaneId, LaneVisibility,
            UniversalAccountId,
        },
        parameter::{BlockParameter, Parameter, system::SumeragiNposParameters},
        peer::PeerId,
        prelude::{FindAccountById, FindAssetById, Quantity},
        ram_lfe::{
            RamLfeExecutionReceiptPayload, RamLfeOutputOpening, RamLfeOutputOpeningPayload,
            RamLfeProgramId, RamLfeProgramPolicy, RamLfeReceiptAttestation,
        },
        transaction::FeePaymentIntent,
    },
};
use iroha_config::parameters::actual::LaneConfig as ActualLaneConfig;
use iroha_config_base::toml::{WriteExt as _, Writer as TomlWriter};
use iroha_core::{da::proof_policy_bundle, sumeragi::network_topology::commit_quorum_from_len};
use iroha_crypto::{
    BfvEvaluationKeyBundle, BfvParameters, Hash, RamLfeBackend, RamLfeVerificationMode, Signature,
    SignatureOf, bfv_programmed_policy_commitment_with_program,
    decode_bfv_programmed_public_parameters, default_bfv_programmed_hidden_program,
    derive_identifier_key_material_from_seed, identifier_hashes_from_output_hash,
    ram_lfe_bfv_parameters_v1, ram_lfe_output_hash,
    try_bfv_programmed_public_parameters_with_program,
};
use iroha_test_network::{
    Network, NetworkBuilder, NetworkPeer, genesis_factory_with_post_topology,
    init_instruction_registry,
};
use iroha_test_samples::{
    ALICE_ID, ALICE_KEYPAIR, BOB_ID, BOB_KEYPAIR, REAL_GENESIS_ACCOUNT_ID,
    REAL_GENESIS_ACCOUNT_KEYPAIR,
};
use nonzero_ext::nonzero;
use norito::json::{Map, Value};
use rand::{RngCore, SeedableRng};
use rand_chacha::ChaCha8Rng;
use reqwest::Client as HttpClient;
use tempfile::tempdir;
use tokio::{
    sync::{Mutex, MutexGuard},
    task,
    time::sleep,
};
use toml::{Table, Value as TomlValue};

static LOCALNET_SMOKE_GUARD: OnceLock<Mutex<()>> = OnceLock::new();

async fn localnet_smoke_guard() -> MutexGuard<'static, ()> {
    init_instruction_registry();
    LOCALNET_SMOKE_GUARD
        .get_or_init(|| Mutex::new(()))
        .lock()
        .await
}
const SMOKE_PIPELINE_TIME: Duration = Duration::from_secs(2);
const STATUS_POLL_TIMEOUT: Duration = Duration::from_secs(15);
const STATUS_LOG_INTERVAL: Duration = Duration::from_secs(2);
const SOAK_BLOCK_TIME_MS: u64 = 100;
const SOAK_COMMIT_TIME_MS: u64 = 100;
const SOAK_STATUS_POLL_TIMEOUT: Duration = Duration::from_secs(20);
const SOAK_TARGET_BLOCKS: u64 = 2_000;
const SOAK_SUBMIT_BATCH: u64 = 200;
const SOAK_QUEUE_SOFT_LIMIT: u64 = 2_000;
const SOAK_QUEUE_PROGRESS_TIMEOUT: Duration = Duration::from_secs(3 * 60);
const SOAK_STATUS_POLL_INTERVAL: Duration = Duration::from_secs(1);
const SOAK_PROGRESS_LOG_INTERVAL: Duration = Duration::from_secs(5);
const SOAK_STALL_THRESHOLD: Duration = Duration::from_secs(90);
const SOAK_CLIENT_TTL: Duration = Duration::from_secs(2 * 60 * 60);
const THROUGHPUT_PIPELINE_TIME: Duration = Duration::from_secs(2);
const THROUGHPUT_BLOCK_TIME_MS: u64 = 1_000;
const THROUGHPUT_COMMIT_TIME_MS: u64 = 1_000;
const THROUGHPUT_BLOCK_MAX_TXS: u64 = 10_000;
const THROUGHPUT_LANE_TEU_FLOOR: i64 = 1;
const THROUGHPUT_LANE_TEU_CAPACITY: i64 = 1_000_000_000;
const THROUGHPUT_SUBMIT_BATCH: u64 = 512;
const THROUGHPUT_SUBMIT_PARALLELISM: u64 = 128;
const THROUGHPUT_QUEUE_SOFT_LIMIT: u64 = 20_000;
const THROUGHPUT_STALL_THRESHOLD: Duration = Duration::from_secs(60);
const THROUGHPUT_COMMIT_TIME_MAX_MULTIPLIER: u64 = 2;
const THROUGHPUT_CLIENT_TTL: Duration = Duration::from_secs(2 * 60 * 60);
const THROUGHPUT_WARMUP_BLOCKS: u64 = 10;
const THROUGHPUT_STEADY_BLOCKS: u64 = 30;
const THROUGHPUT_SAMPLE_INTERVAL: Duration = Duration::from_secs(2);
const THROUGHPUT_PROGRESS_LOG_INTERVAL: Duration = Duration::from_secs(10);
const THROUGHPUT_METRICS_TIMEOUT: Duration = Duration::from_secs(5);
const THROUGHPUT_PAYLOAD_BYTES: usize = 512;
const THROUGHPUT_RNG_SEED: u64 = 0x0049_524f_4841;
const THROUGHPUT_SLO_P95_MS: u64 = 1_500;
const THROUGHPUT_SLO_P99_MS: u64 = 2_000;
const THROUGHPUT_SLO_VIEW_CHANGE_RATE_MAX: f64 = 0.1;
const THROUGHPUT_SLO_BACKPRESSURE_RATE_MAX: f64 = 2.0;
const THROUGHPUT_SLO_QUEUE_SAT_FRAC_MAX: f64 = 0.2;
const THROUGHPUT_NPOS_SLO_P95_MS: u64 = 2_000;
const THROUGHPUT_NPOS_SLO_P99_MS: u64 = 3_000;
const THROUGHPUT_NPOS_SLO_VIEW_CHANGE_RATE_MAX: f64 = 0.2;
const THROUGHPUT_NPOS_SLO_BACKPRESSURE_RATE_MAX: f64 = 3.0;
const THROUGHPUT_NPOS_SLO_QUEUE_SAT_FRAC_MAX: f64 = 0.3;
const THROUGHPUT_QUEUE_PROGRESS_TIMEOUT_ENV: &str = "IROHA_THROUGHPUT_QUEUE_PROGRESS_TIMEOUT_SECS";
const REALISTIC_30TPS_PEERS: usize = 4;
const REALISTIC_30TPS_DURATION_SECS: u64 = 7_200;
// Default to the transaction-capacity floor; env can raise this for stricter
// block-cadence checks.
const REALISTIC_30TPS_TARGET_BLOCKS: u64 = 0;
const REALISTIC_30TPS_TARGET_TPS: u64 = 30;
const REALISTIC_30TPS_BLOCK_TIME_MS: u64 = 400;
const REALISTIC_30TPS_COMMIT_TIME_MS: u64 = 500;
const REALISTIC_30TPS_BLOCK_MAX_TXS: u64 = 128;
const REALISTIC_30TPS_SUBMIT_PARALLELISM: usize = 64;
const REALISTIC_30TPS_QUEUE_SOFT_LIMIT: u64 = 3_000;
const REALISTIC_30TPS_ROTATING_FAULT_QUEUE_SOFT_LIMIT: u64 = 64_000;
const REALISTIC_30TPS_STALL_THRESHOLD: Duration = Duration::from_secs(20);
const REALISTIC_30TPS_STALL_SECS_ENV: &str = "IROHA_REALISTIC_30TPS_STALL_SECS";
const REALISTIC_30TPS_SAMPLE_INTERVAL: Duration = Duration::from_secs(2);
const REALISTIC_30TPS_PROGRESS_LOG_INTERVAL: Duration = Duration::from_secs(10);
const REALISTIC_30TPS_STATUS_RECOVERY_POLL_TIMEOUT: Duration = Duration::from_secs(2);
const REALISTIC_30TPS_BAD_PEER_ROTATE_SECS: u64 = 60;
const REALISTIC_30TPS_BAD_PEER_ROTATE_SECS_ENV: &str = "IROHA_REALISTIC_30TPS_BAD_PEER_ROTATE_SECS";
const REALISTIC_30TPS_BAD_PEER_RECOVERY_SECS: u64 = 900;
const REALISTIC_30TPS_BAD_PEER_RECOVERY_SECS_ENV: &str =
    "IROHA_REALISTIC_30TPS_BAD_PEER_RECOVERY_SECS";
const REALISTIC_30TPS_FAULT_KINDS_ENV: &str = "IROHA_REALISTIC_30TPS_FAULT_KINDS";
const REALISTIC_30TPS_RECOVERY_BOUND_SECS_ENV: &str = "IROHA_REALISTIC_30TPS_RECOVERY_BOUND_SECS";
const REALISTIC_30TPS_STRICT_ROTATION_CONVERGENCE_ENV: &str =
    "IROHA_REALISTIC_30TPS_STRICT_ROTATION_CONVERGENCE";
const REALISTIC_30TPS_CONVERGENCE_BOUND_SECS_ENV: &str =
    "IROHA_REALISTIC_30TPS_CONVERGENCE_BOUND_SECS";
const REALISTIC_30TPS_CONVERGENCE_BOUND_SECS: u64 = 120;
const REALISTIC_30TPS_ROTATING_FAULT_TOLERATED_PEERS: usize = 1;
const REALISTIC_30TPS_ROTATING_FAULT_BLOCK_MAX_TXS: u64 = 512;
const REALISTIC_30TPS_ROTATING_FAULT_SNAPSHOT_MODE: &str = "read_write";
const REALISTIC_30TPS_ROTATING_FAULT_SNAPSHOT_CREATE_EVERY_MS: u64 = 30_000;
const REALISTIC_30TPS_SNAPSHOT_DATA_FILE: &str = "snapshot.data";
const REALISTIC_30TPS_SNAPSHOT_DIGEST_FILE: &str = "snapshot.sha256";
const REALISTIC_30TPS_SNAPSHOT_SIGNATURE_FILE: &str = "snapshot.sig";
const REALISTIC_30TPS_SNAPSHOT_MERKLE_FILE: &str = "snapshot.merkle.json";
const REALISTIC_30TPS_ROTATING_FAULT_MAX_HEALTHY_BLOCK_LAG: u64 = 1;
const REALISTIC_30TPS_ROTATING_FAULT_MAX_HEALTHY_APPROVED_LAG: u64 =
    REALISTIC_30TPS_ROTATING_FAULT_BLOCK_MAX_TXS;
const REALISTIC_30TPS_MAX_AVG_SECS_PER_BLOCK_ENV: &str =
    "IROHA_REALISTIC_30TPS_MAX_AVG_SECS_PER_BLOCK";
const REALISTIC_30TPS_MAX_AVG_SECS_PER_BLOCK: f64 = 3.0;
const REALISTIC_30TPS_ROTATING_FAULT_MAX_AVG_SECS_PER_BLOCK: f64 = 18.0;
const REALISTIC_30TPS_RESTART_GRACE: Duration = Duration::from_secs(2);
const REALISTIC_30TPS_TRANSFER_ACCOUNTS: usize = 640;
const REALISTIC_30TPS_TRANSFER_MAX_AMOUNT: u64 = 5;
const REALISTIC_30TPS_NPOS_FEE_FUNDING_CHUNK: usize = 128;
const REALISTIC_30TPS_RAM_LFE_EMAIL_POLICY_ID: &str = "email#realistic";
const REALISTIC_30TPS_RAM_LFE_EMAIL_PROGRAM_ID: &str = "email_realistic";
const FAIL_ON_SANDBOX_SKIP_ENV: &str = "IROHA_FAIL_ON_SANDBOX_SKIP";

fn write_local_throughput_torii_limits(layer: &mut TomlWriter<'_>) {
    let loopback_cidrs = TomlValue::Array(vec![
        TomlValue::String("127.0.0.0/8".into()),
        TomlValue::String("::1/128".into()),
    ]);
    layer
        .write(["torii", "preauth_allow_cidrs"], loopback_cidrs.clone())
        .write(["torii", "api_allow_cidrs"], loopback_cidrs)
        .write(["torii", "preauth_rate_per_ip_per_sec"], 1_000_000_i64)
        .write(["torii", "preauth_burst_per_ip"], 2_000_000_i64)
        .write(["torii", "query_rate_per_authority_per_sec"], 0_i64)
        .write(["torii", "query_burst_per_authority"], 0_i64)
        .write(["torii", "tx_rate_per_authority_per_sec"], 0_i64)
        .write(["torii", "tx_burst_per_authority"], 0_i64)
        .write(["torii", "api_high_load_tx_threshold"], 262_144_i64);
}

fn write_public_gossip_fallback(layer: &mut TomlWriter<'_>) {
    layer
        .write(
            ["network", "transaction_gossip_restricted_fallback"],
            "public_overlay",
        )
        .write(
            ["network", "transaction_gossip_restricted_public_payload"],
            "forward",
        );
}

fn write_local_queue_caps(layer: &mut TomlWriter<'_>) {
    layer
        .write(["network", "p2p_post_queue_cap"], 8192_i64)
        .write(["network", "p2p_queue_cap_high"], 16384_i64)
        .write(["network", "p2p_queue_cap_low"], 65536_i64)
        .write(["network", "disconnect_on_post_overflow"], false);
}

fn write_da_timeouts(
    layer: &mut TomlWriter<'_>,
    quorum_multiplier: i64,
    availability_multiplier: i64,
    availability_floor_ms: Option<i64>,
) {
    layer
        .write(
            ["sumeragi", "advanced", "da", "quorum_timeout_multiplier"],
            quorum_multiplier,
        )
        .write(
            [
                "sumeragi",
                "advanced",
                "da",
                "availability_timeout_multiplier",
            ],
            availability_multiplier,
        );
    if let Some(floor_ms) = availability_floor_ms {
        layer.write(
            [
                "sumeragi",
                "advanced",
                "da",
                "availability_timeout_floor_ms",
            ],
            floor_ms,
        );
    }
}

fn write_pacemaker_limits(layer: &mut TomlWriter<'_>, max_backoff_ms: i64) {
    layer
        .write(
            ["sumeragi", "advanced", "pacemaker", "max_backoff_ms"],
            max_backoff_ms,
        )
        .write(
            ["sumeragi", "advanced", "pacemaker", "rtt_floor_multiplier"],
            1_i64,
        );
}

fn permissioned_smoke_builder(cadence: Duration) -> NetworkBuilder {
    NetworkBuilder::new()
        .with_peers(4)
        .with_auto_populated_trusted_peers()
        .with_real_genesis_keypair()
        .with_block_cadence(cadence)
        .with_genesis_instruction(SetParameter::new(Parameter::Block(
            BlockParameter::MaxTransactions(nonzero!(1_u64)),
        )))
        .with_permissioned_consensus()
}

async fn warmup_localnet(
    network: &Network,
    status_timeout: Duration,
) -> Result<(u64, Vec<Status>)> {
    wait_for_status_responses(network, Duration::from_secs(30)).await?;
    let baseline = collect_statuses(network, status_timeout).await?;
    let warmup_height = baseline
        .iter()
        .map(|status| status.blocks)
        .min()
        .unwrap_or_default()
        .saturating_add(1);
    for peer in network.peers() {
        let message = format!("localnet warmup block {}", peer.mnemonic());
        peer.client()
            .submit::<InstructionBox>(
                Log::new(Level::INFO, message).into(),
                FeePaymentIntent::authority(Vec::new(), None),
            )
            .wrap_err_with(|| {
                format!(
                    "failed to submit warmup log instruction to {}",
                    peer.mnemonic()
                )
            })?;
    }
    wait_for_converged_height(network, warmup_height, Duration::from_secs(45)).await?;
    let statuses = collect_statuses(network, status_timeout).await?;
    let baseline_height = statuses
        .iter()
        .map(|status| status.blocks)
        .min()
        .unwrap_or_default();
    Ok((baseline_height, statuses))
}
// Grouped localnet runs can take longer to publish authoritative Nexus bindings
// than the earlier exact-test-only timeout budget.
const ROUTE_BINDING_TIMEOUT: Duration = Duration::from_secs(120);
const ROUTE_BINDING_POLL: Duration = Duration::from_millis(200);
const ROUTE_VALIDATOR_STAKE: u32 = 2_000;
const ROUTE_VALIDATOR_FEE_SEED_AMOUNT: u32 = 1_000_000;
const ROUTE_STAKE_ASSET_NAME: &str = "Route Stake";
const ROUTE_FEE_ASSET_NAME: &str = "Route Fee";

#[allow(unsafe_code)]
fn set_env_var(key: &str, value: impl AsRef<std::ffi::OsStr>) {
    // Safety: tests serialize env mutation with LOCALNET_SMOKE_GUARD.
    unsafe {
        std::env::set_var(key, value);
    }
}

#[allow(unsafe_code)]
fn remove_env_var(key: &str) {
    // Safety: tests serialize env mutation with LOCALNET_SMOKE_GUARD.
    unsafe {
        std::env::remove_var(key);
    }
}

fn finish_client_ttl_run(
    result: Result<()>,
    previous_ttl: Option<std::ffi::OsString>,
    test_name: &str,
) -> Result<()> {
    if let Some(previous_ttl) = previous_ttl {
        set_env_var("IROHA_TEST_CLIENT_TTL_MS", previous_ttl);
    } else {
        remove_env_var("IROHA_TEST_CLIENT_TTL_MS");
    }
    sandbox::handle_result(result, test_name)?;
    Ok(())
}

fn env_or_default(key: &str, default: u64) -> u64 {
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

fn env_or_default_usize(key: &str, default: usize) -> usize {
    let default_u64 = u64::try_from(default).unwrap_or(u64::MAX);
    let value = env_or_default(key, default_u64);
    usize::try_from(value).unwrap_or(usize::MAX)
}

fn env_or_default_f64(key: &str, default: f64) -> f64 {
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value >= 0.0)
        .unwrap_or(default)
}

fn realistic_max_avg_secs_per_block(rotating_fault: bool) -> f64 {
    let default = if rotating_fault {
        REALISTIC_30TPS_ROTATING_FAULT_MAX_AVG_SECS_PER_BLOCK
    } else {
        REALISTIC_30TPS_MAX_AVG_SECS_PER_BLOCK
    };
    env_or_default_f64(REALISTIC_30TPS_MAX_AVG_SECS_PER_BLOCK_ENV, default)
}

fn realistic_default_block_max_txs(rotating_fault: bool) -> u64 {
    if rotating_fault {
        REALISTIC_30TPS_ROTATING_FAULT_BLOCK_MAX_TXS
    } else {
        REALISTIC_30TPS_BLOCK_MAX_TXS
    }
}

fn realistic_default_queue_soft_limit(rotating_fault: bool) -> u64 {
    if rotating_fault {
        REALISTIC_30TPS_ROTATING_FAULT_QUEUE_SOFT_LIMIT
    } else {
        REALISTIC_30TPS_QUEUE_SOFT_LIMIT
    }
}

fn realistic_30tps_snapshot_settings(rotating_fault: bool) -> (&'static str, u64) {
    if rotating_fault {
        (
            REALISTIC_30TPS_ROTATING_FAULT_SNAPSHOT_MODE,
            REALISTIC_30TPS_ROTATING_FAULT_SNAPSHOT_CREATE_EVERY_MS,
        )
    } else {
        ("disabled", 0)
    }
}

async fn submit_route_probe_with_retry(
    client: &Client,
    message: &str,
    timeout: Duration,
    context: &str,
) -> Result<bool> {
    let deadline = Instant::now() + timeout;
    loop {
        match client.submit::<InstructionBox>(
            Log::new(Level::INFO, message.to_owned()).into(),
            FeePaymentIntent::authority(Vec::new(), None),
        ) {
            Ok(_) => return Ok(true),
            Err(err)
                if Instant::now() < deadline && err.to_string().contains("route_unavailable") =>
            {
                sleep(ROUTE_BINDING_POLL).await;
            }
            Err(err) if err.to_string().contains("route_unavailable") => return Ok(false),
            Err(err) => return Err(err).wrap_err(context.to_owned()),
        }
    }
}

fn route_lane_validator_account(index: usize) -> AccountId {
    let key_pair = checked_localnet_smoke_keypair(
        format!("integration_tests::sumeragi_localnet_smoke::route-validator::{index}")
            .into_bytes(),
        Algorithm::Ed25519,
    );
    AccountId::new(key_pair.public_key().clone())
}

fn route_bootstrap_gas_account_id() -> AccountId {
    let key_pair = checked_localnet_smoke_keypair(
        b"integration_tests::sumeragi_localnet_smoke::route-bootstrap-gas".to_vec(),
        Algorithm::Ed25519,
    );
    AccountId::new(key_pair.public_key().clone())
}

fn checked_localnet_smoke_keypair(seed: Vec<u8>, algorithm: Algorithm) -> KeyPair {
    KeyPair::try_from_seed(seed, algorithm).expect("derive localnet smoke fixture key")
}

fn route_stake_asset_definition_id() -> AssetDefinitionId {
    AssetDefinitionId::new(
        DomainId::try_new("nexus", "universal").expect("nexus domain"),
        "xor".parse().expect("stake asset name"),
    )
}

fn route_fee_asset_definition_id() -> AssetDefinitionId {
    AssetDefinitionId::new(
        DomainId::try_new("universal", "universal").expect("fee asset domain"),
        "xor".parse().expect("fee asset name"),
    )
}

fn route_multilane_da_proof_policy_bundle() -> DaProofPolicyBundle {
    let lane_count = std::num::NonZeroU32::new(3).expect("lane count");
    let lanes = vec![
        ModelLaneConfig {
            id: LaneId::new(0),
            dataspace_id: DataSpaceId::UNIVERSAL,
            alias: "lane-universal".to_owned(),
            visibility: LaneVisibility::Public,
            ..ModelLaneConfig::default()
        },
        ModelLaneConfig {
            id: LaneId::new(1),
            dataspace_id: DataSpaceId::new(1),
            alias: "lane-alice".to_owned(),
            visibility: LaneVisibility::Public,
            ..ModelLaneConfig::default()
        },
        ModelLaneConfig {
            id: LaneId::new(2),
            dataspace_id: DataSpaceId::new(2),
            alias: "lane-bob".to_owned(),
            visibility: LaneVisibility::Public,
            ..ModelLaneConfig::default()
        },
    ];
    let catalog = LaneCatalog::new(lane_count, lanes).expect("route lane catalog");
    let lane_config = ActualLaneConfig::from_catalog(&catalog);
    proof_policy_bundle(&lane_config)
}

fn route_multilane_genesis_post_topology_transactions(
    topology: &[PeerId],
) -> Vec<Vec<InstructionBox>> {
    let stake_asset_id = route_stake_asset_definition_id();
    let fee_asset_id = route_fee_asset_definition_id();
    let gas_account_id = route_bootstrap_gas_account_id();
    let lane_ids = [LaneId::new(0), LaneId::new(1), LaneId::new(2)];
    let mint_amount = ROUTE_VALIDATOR_STAKE
        .saturating_mul(u32::try_from(lane_ids.len()).expect("lane count fits into u32"));
    let mut bootstrap_tx = vec![
        Register::domain(Domain::new(
            DomainId::try_new("nexus", "universal").expect("nexus domain"),
        ))
        .into(),
        Register::domain(Domain::new(
            DomainId::try_new("universal", "universal").expect("universal domain"),
        ))
        .into(),
        Register::account(Account::new(gas_account_id.clone())).into(),
        Register::asset_definition(
            AssetDefinition::new(stake_asset_id.clone(), Default::default())
                .with_name(ROUTE_STAKE_ASSET_NAME.to_owned())
                .with_metadata(Metadata::default()),
        )
        .into(),
        Register::asset_definition(
            AssetDefinition::new(fee_asset_id.clone(), Default::default())
                .with_name(ROUTE_FEE_ASSET_NAME.to_owned())
                .with_metadata(Metadata::default()),
        )
        .into(),
        Mint::asset_quantity(
            ROUTE_VALIDATOR_FEE_SEED_AMOUNT,
            AssetId::new(fee_asset_id.clone(), ALICE_ID.clone()),
        )
        .into(),
        Mint::asset_quantity(
            ROUTE_VALIDATOR_FEE_SEED_AMOUNT,
            AssetId::new(fee_asset_id.clone(), BOB_ID.clone()),
        )
        .into(),
        Mint::asset_quantity(
            ROUTE_VALIDATOR_FEE_SEED_AMOUNT,
            AssetId::new(fee_asset_id.clone(), gas_account_id),
        )
        .into(),
    ];
    let mut validator_tx = Vec::with_capacity(topology.len() * 2);

    for (index, peer_id) in topology.iter().enumerate() {
        let validator_id = route_lane_validator_account(index);
        bootstrap_tx.push(Register::account(Account::new(validator_id.clone())).into());
        bootstrap_tx.push(
            Mint::asset_quantity(
                mint_amount,
                AssetId::new(stake_asset_id.clone(), validator_id.clone()),
            )
            .into(),
        );
        bootstrap_tx.push(
            Mint::asset_quantity(
                ROUTE_VALIDATOR_FEE_SEED_AMOUNT,
                AssetId::new(fee_asset_id.clone(), validator_id.clone()),
            )
            .into(),
        );
        for lane_id in lane_ids {
            validator_tx.push(
                RegisterPublicLaneValidator::new(
                    lane_id,
                    validator_id.clone(),
                    peer_id.clone(),
                    validator_id.clone(),
                    Quantity::from(ROUTE_VALIDATOR_STAKE),
                    Metadata::default(),
                )
                .into(),
            );
            validator_tx
                .push(ActivatePublicLaneValidator::new(lane_id, validator_id.clone()).into());
        }
    }

    vec![bootstrap_tx, validator_tx]
}

fn queue_progress_timeout() -> Duration {
    let default_secs = SOAK_QUEUE_PROGRESS_TIMEOUT.as_secs();
    let secs = env_or_default(THROUGHPUT_QUEUE_PROGRESS_TIMEOUT_ENV, default_secs);
    Duration::from_secs(secs)
}

fn fail_on_sandbox_skip() -> bool {
    let Ok(raw) = std::env::var(FAIL_ON_SANDBOX_SKIP_ENV) else {
        return false;
    };
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

#[allow(clippy::too_many_arguments)]
async fn submit_logs(
    start_idx: u64,
    tx_count: u64,
    network: &Network,
    submit_clients: &[Client],
    submit_batch: u64,
    submit_parallelism: usize,
    queue_soft_limit: u64,
    payload_bytes: usize,
    rng_seed: u64,
) -> Result<Duration> {
    let submit_clients = std::sync::Arc::new(submit_clients.to_vec());
    ensure!(
        !submit_clients.is_empty(),
        "submit_logs requires at least one client"
    );
    let client_count = u64::try_from(submit_clients.len()).unwrap_or(1);
    let submit_start = Instant::now();
    let mut submitted = 0_u64;
    while submitted < tx_count {
        let remaining = tx_count.saturating_sub(submitted);
        let batch_count = remaining.min(submit_batch);
        let batch_start = start_idx.saturating_add(submitted);
        stream::iter(batch_start..batch_start.saturating_add(batch_count))
            .map(|idx| {
                let submit_clients = std::sync::Arc::clone(&submit_clients);
                async move {
                    if let Ok(delay) = std::env::var("IROHA_THROUGHPUT_DELAY_MS") {
                        if let Ok(ms) = delay.parse::<u64>() {
                            tokio::time::sleep(Duration::from_millis(ms)).await;
                        }
                    }
                    let payload = throughput_payload(idx, payload_bytes, rng_seed);
                    let client_idx = usize::try_from(idx % client_count).unwrap_or_default();
                    let client = submit_clients[client_idx].clone();
                    let handle = task::spawn_blocking(move || {
                        client
                            .submit::<InstructionBox>(
                                Log::new(Level::INFO, payload).into(),
                                FeePaymentIntent::authority(Vec::new(), None),
                            )
                            .wrap_err_with(|| format!("failed to submit log instruction {idx}"))
                    });
                    handle.await.wrap_err("submit task join failed")?
                }
            })
            .buffer_unordered(submit_parallelism)
            .try_for_each(|_| async { Ok(()) })
            .await?;
        submitted = submitted.saturating_add(batch_count);
        wait_for_queue_depth(network, queue_soft_limit, SOAK_STATUS_POLL_TIMEOUT).await?;
    }
    Ok(submit_start.elapsed())
}

#[derive(Clone)]
struct TransferLoadAccount {
    id: AccountId,
    key_pair: KeyPair,
}

#[derive(Clone)]
struct TransferSubmitAccount {
    id: AccountId,
    clients: Vec<Client>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Realistic30TpsLoadKind {
    Transfer,
    RamLfeEmail,
}

impl Realistic30TpsLoadKind {
    fn from_env() -> Result<Self> {
        let Some(raw) = std::env::var("IROHA_REALISTIC_30TPS_LOAD_KIND")
            .ok()
            .map(|value| value.trim().to_ascii_lowercase())
            .filter(|value| !value.is_empty())
        else {
            return Ok(Self::Transfer);
        };
        match raw.as_str() {
            "transfer" | "transfers" => Ok(Self::Transfer),
            "ram-lfe-email" | "ram_lfe_email" | "ram-lfe-emails" | "ram_lfe_emails" | "email"
            | "emails" => Ok(Self::RamLfeEmail),
            _ => bail!(
                "unsupported IROHA_REALISTIC_30TPS_LOAD_KIND={raw}; expected transfer or ram-lfe-email"
            ),
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::Transfer => "transfer",
            Self::RamLfeEmail => "ram-lfe-email",
        }
    }
}

#[derive(Clone)]
struct RamLfeEmailLoadAccount {
    id: AccountId,
    uaid: UniversalAccountId,
}

#[derive(Clone)]
struct RamLfeEmailSubmitAccount {
    id: AccountId,
    clients: Vec<Client>,
    uaid: UniversalAccountId,
}

#[derive(Clone)]
struct RamLfeEmailPolicyContext {
    policy_id: IdentifierPolicyId,
    program_id: RamLfeProgramId,
    program_id_bytes: Vec<u8>,
    program_digest: Hash,
    parameter_digest: Hash,
    evaluation_key_digest: Hash,
    backend: RamLfeBackend,
    verification_mode: RamLfeVerificationMode,
}

fn realistic_transfer_domain_id() -> DomainId {
    DomainId::try_new("realistic", "universal").expect("realistic transfer domain")
}

fn realistic_transfer_asset_definition_id() -> AssetDefinitionId {
    AssetDefinitionId::new(
        realistic_transfer_domain_id(),
        "transfer_coin".parse().expect("transfer asset name"),
    )
}

fn realistic_transfer_accounts(account_count: usize, rng_seed: u64) -> Vec<TransferLoadAccount> {
    (0..account_count)
        .map(|index| {
            let key_pair = checked_localnet_smoke_keypair(
                format!("integration_tests::realistic-transfer::{rng_seed}::{index}").into_bytes(),
                Algorithm::Ed25519,
            );
            let id = AccountId::new(key_pair.public_key().clone());
            TransferLoadAccount { id, key_pair }
        })
        .collect()
}

fn realistic_npos_fee_funding_instruction_chunks(
    accounts: &[TransferLoadAccount],
) -> Vec<Vec<InstructionBox>> {
    let fee_asset_definition_id = route_fee_asset_definition_id();
    accounts
        .chunks(REALISTIC_30TPS_NPOS_FEE_FUNDING_CHUNK)
        .map(|chunk| {
            chunk
                .iter()
                .map(|account| {
                    Mint::asset_quantity(
                        ROUTE_VALIDATOR_FEE_SEED_AMOUNT,
                        AssetId::new(fee_asset_definition_id.clone(), account.id.clone()),
                    )
                    .into()
                })
                .collect()
        })
        .collect()
}

async fn fund_realistic_npos_transfer_fee_accounts(
    network: &Network,
    accounts: &[TransferLoadAccount],
) -> Result<()> {
    if accounts.is_empty() {
        return Ok(());
    }

    let before_statuses = collect_statuses(network, STATUS_POLL_TIMEOUT)
        .await
        .wrap_err("failed to collect baseline status before NPoS fee funding")?;
    let baseline_approved =
        ThroughputStatusSummary::from_live_statuses(&before_statuses).min_txs_approved;
    let instruction_chunks = realistic_npos_fee_funding_instruction_chunks(accounts);
    let target_approved = baseline_approved.saturating_add(
        u64::try_from(instruction_chunks.len()).expect("funding chunk count fits u64"),
    );
    let client = network.client();

    task::spawn_blocking(move || -> Result<()> {
        for (chunk_index, instructions) in instruction_chunks.into_iter().enumerate() {
            client
                .submit_all_blocking(
                    instructions,
                    iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
                )
                .wrap_err_with(|| {
                    format!(
                        "failed to fund NPoS fee assets for transfer account chunk {chunk_index}"
                    )
                })?;
        }
        Ok(())
    })
    .await
    .wrap_err("NPoS fee funding task join failed")??;

    wait_for_min_txs_approved(network, target_approved, Duration::from_secs(60)).await?;
    Ok(())
}

fn realistic_ram_lfe_email_policy_id() -> IdentifierPolicyId {
    REALISTIC_30TPS_RAM_LFE_EMAIL_POLICY_ID
        .parse()
        .expect("realistic RAM-LFE email policy id")
}

fn realistic_ram_lfe_email_program_id() -> RamLfeProgramId {
    REALISTIC_30TPS_RAM_LFE_EMAIL_PROGRAM_ID
        .parse()
        .expect("realistic RAM-LFE email program id")
}

fn realistic_ram_lfe_email_bfv_parameters() -> BfvParameters {
    ram_lfe_bfv_parameters_v1()
}

fn realistic_ram_lfe_email_policy_bundle(
    owner: &AccountId,
    resolver: &KeyPair,
) -> (IdentifierPolicy, RamLfeProgramPolicy) {
    let policy_id = realistic_ram_lfe_email_policy_id();
    let program_id = realistic_ram_lfe_email_program_id();
    let secret = b"realistic-email-resolver-secret";
    let hidden_program = default_bfv_programmed_hidden_program();
    let program_id_bytes = norito::to_bytes(&program_id).expect("encode RAM-LFE program id");
    let (public_parameters, _, relinearization_key) = derive_identifier_key_material_from_seed(
        &realistic_ram_lfe_email_bfv_parameters(),
        63,
        secret,
        &program_id_bytes,
    )
    .expect("derive RAM-LFE email public parameters");
    let evaluation_keys = BfvEvaluationKeyBundle {
        relinearization_key,
        rotation_keys: Vec::new(),
        galois_keys: Vec::new(),
        bootstrap_key: None,
    };
    let programmed_public_parameters = try_bfv_programmed_public_parameters_with_program(
        public_parameters,
        evaluation_keys,
        &hidden_program,
        RamLfeVerificationMode::Signed,
        None,
    )
    .expect("build programmed BFV public parameters");
    let encoded_public_parameters =
        norito::to_bytes(&programmed_public_parameters).expect("encode public parameters");
    let commitment = bfv_programmed_policy_commitment_with_program(
        secret,
        &encoded_public_parameters,
        &hidden_program,
    )
    .expect("build RAM-LFE email policy commitment");
    let program_policy = RamLfeProgramPolicy::new(
        program_id.clone(),
        owner.clone(),
        RamLfeBackend::BfvProgrammedSha3_256V1,
        RamLfeVerificationMode::Signed,
        commitment,
        resolver.public_key().clone(),
    )
    .with_note("realistic RAM-LFE email identifier resolver");
    let policy = IdentifierPolicy::new(
        policy_id,
        owner.clone(),
        IdentifierNormalization::EmailAddress,
        program_id,
    )
    .with_note("realistic RAM-LFE email identifier policy");
    (policy, program_policy)
}

fn realistic_ram_lfe_email_policy_context(
    policy_id: IdentifierPolicyId,
    program_policy: &RamLfeProgramPolicy,
) -> Result<RamLfeEmailPolicyContext> {
    let programmed =
        decode_bfv_programmed_public_parameters(&program_policy.commitment.public_parameters)
            .wrap_err("decode realistic RAM-LFE email public parameters")?;
    let program_id_bytes = norito::to_bytes(&program_policy.program_id)
        .wrap_err("encode realistic RAM-LFE email program id")?;
    Ok(RamLfeEmailPolicyContext {
        policy_id,
        program_id: program_policy.program_id.clone(),
        program_id_bytes,
        program_digest: programmed.hidden_program_digest,
        parameter_digest: programmed.parameter_digest,
        evaluation_key_digest: programmed.evaluation_key_digest,
        backend: program_policy.backend,
        verification_mode: program_policy.verification_mode,
    })
}

fn realistic_ram_lfe_email_accounts(
    account_count: usize,
    rng_seed: u64,
) -> Vec<RamLfeEmailLoadAccount> {
    (0..account_count)
        .map(|index| {
            let key_pair = checked_localnet_smoke_keypair(
                format!("integration_tests::realistic-ram-lfe-email::{rng_seed}::{index}")
                    .into_bytes(),
                Algorithm::Ed25519,
            );
            let id = AccountId::new(key_pair.public_key().clone());
            let uaid = UniversalAccountId::from_hash(Hash::new(
                format!("integration_tests::realistic-ram-lfe-email-uaid::{rng_seed}::{index}")
                    .as_bytes(),
            ));
            RamLfeEmailLoadAccount { id, uaid }
        })
        .collect()
}

fn realistic_transfer_route(
    index: u64,
    account_count: usize,
    max_amount: u64,
    rng_seed: u64,
) -> (usize, usize, u64) {
    debug_assert!(account_count >= 2);
    let mut rng = ChaCha8Rng::seed_from_u64(
        rng_seed ^ index.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x5452_414e_5346_4552,
    );
    let source = usize::try_from(rng.next_u64() % account_count as u64).unwrap_or_default();
    let mut destination = usize::try_from(rng.next_u64() % account_count.saturating_sub(1) as u64)
        .unwrap_or_default();
    if destination >= source {
        destination = destination.saturating_add(1);
    }
    let amount = 1 + rng.next_u64() % max_amount.max(1);
    (source, destination, amount)
}

fn expected_realistic_transfer_balances(
    account_count: usize,
    tx_count: u64,
    initial_balance: u64,
    max_amount: u64,
    rng_seed: u64,
) -> Vec<u64> {
    let mut balances = vec![i128::from(initial_balance); account_count];
    for index in 0..tx_count {
        let (source, destination, amount) =
            realistic_transfer_route(index, account_count, max_amount, rng_seed);
        let amount = i128::from(amount);
        balances[source] -= amount;
        balances[destination] += amount;
    }
    balances
        .into_iter()
        .map(|balance| u64::try_from(balance).expect("transfer load balance should stay positive"))
        .collect()
}

fn realistic_ram_lfe_email_account_index(index: u64, account_count: usize, rng_seed: u64) -> usize {
    debug_assert!(account_count > 0);
    let mut rng = ChaCha8Rng::seed_from_u64(
        rng_seed ^ index.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x454d_4149_4c5f_4c46,
    );
    usize::try_from(rng.next_u64() % account_count as u64).unwrap_or_default()
}

fn realistic_ram_lfe_email_address(index: u64, rng_seed: u64) -> String {
    const DOMAINS: [&str; 8] = [
        "retail.example",
        "payments.example",
        "wallet.example",
        "merchant.example",
        "support.example",
        "identity.example",
        "ops.example",
        "settlement.example",
    ];
    let mut rng = ChaCha8Rng::seed_from_u64(
        rng_seed ^ index.wrapping_mul(0xA076_1D64_78BD_642F) ^ 0x454d_4149_4c5f_4944,
    );
    let domain =
        DOMAINS[usize::try_from(rng.next_u64() % DOMAINS.len() as u64).unwrap_or_default()];
    format!(
        "notice.{:08x}.{:08x}+{:08}@{domain}",
        (index >> 32) as u32,
        index as u32,
        rng.next_u64() as u32,
    )
}

fn realistic_ram_lfe_email_receipt(
    context: &RamLfeEmailPolicyContext,
    resolver: &KeyPair,
    account_id: &AccountId,
    uaid: UniversalAccountId,
    index: u64,
    rng_seed: u64,
) -> IdentifierResolutionReceipt {
    let normalized_email = IdentifierNormalization::EmailAddress
        .normalize(&realistic_ram_lfe_email_address(index, rng_seed))
        .expect("generated email address should normalize");
    let opened_output_hash = ram_lfe_output_hash(normalized_email.as_bytes());
    let (opaque_id, receipt_hash) =
        identifier_hashes_from_output_hash(&context.program_id_bytes, &opened_output_hash);
    let input_ciphertext_hash =
        Hash::new(format!("{normalized_email}:encrypted-input:{index}").as_bytes());
    let output_ciphertext_hash =
        Hash::new(format!("{normalized_email}:encrypted-output:{index}").as_bytes());
    let execution = RamLfeExecutionReceiptPayload {
        program_id: context.program_id.clone(),
        program_digest: context.program_digest,
        backend: context.backend,
        verification_mode: context.verification_mode,
        input_ciphertext_hash,
        output_ciphertext_hash,
        parameter_digest: context.parameter_digest,
        evaluation_key_digest: context.evaluation_key_digest,
        output_hash: output_ciphertext_hash,
        associated_data_hash: Hash::new(&context.program_id_bytes),
        executed_at_ms: 0,
        expires_at_ms: None,
    };
    let opening_payload = RamLfeOutputOpeningPayload {
        program_id: context.program_id.clone(),
        input_ciphertext_hash,
        output_ciphertext_hash,
        parameter_digest: context.parameter_digest,
        evaluation_key_digest: context.evaluation_key_digest,
        opened_output_hash,
        opened_at_ms: 0,
        expires_at_ms: None,
    };
    let opening = RamLfeOutputOpening {
        signature: SignatureOf::try_new(resolver.private_key(), &opening_payload)
            .expect("sign RAM-LFE output opening fixture")
            .into(),
        payload: opening_payload,
    };
    let payload = IdentifierResolutionReceiptPayload {
        policy_id: context.policy_id.clone(),
        execution,
        opening,
        opaque_id: OpaqueAccountId::from(opaque_id),
        receipt_hash,
        uaid,
        account_id: account_id.clone(),
    };
    let signature: Signature = SignatureOf::try_new(resolver.private_key(), &payload)
        .expect("sign RAM-LFE identifier receipt fixture")
        .into();
    IdentifierResolutionReceipt {
        payload,
        attestation: RamLfeReceiptAttestation::Signed(signature),
    }
}

fn expected_realistic_ram_lfe_email_claim_counts(
    account_count: usize,
    tx_count: u64,
    rng_seed: u64,
) -> Vec<usize> {
    let mut counts = vec![0_usize; account_count];
    for index in 0..tx_count {
        let account_index = realistic_ram_lfe_email_account_index(index, account_count, rng_seed);
        counts[account_index] = counts[account_index].saturating_add(1);
    }
    counts
}

fn realistic_load_metadata(index: u64) -> Metadata {
    let mut metadata = Metadata::default();
    metadata.insert(
        Name::from_str("tx_sequence").expect("tx_sequence metadata key"),
        index,
    );
    metadata
}

fn realistic_submit_error_is_retryable_message(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    message.contains("connection refused")
        || message.contains("connection reset")
        || message.contains("connection closed")
        || message.contains("tcp connect")
}

fn realistic_submit_error_is_already_known_message(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    message.contains("already_enqueued")
        || message.contains("already enqueued")
        || message.contains("already present in the queue")
        || message.contains("already_committed")
        || message.contains("already committed")
        || message.contains("already in blockchain")
        || message.contains("already in the blockchain")
}

fn realistic_submit_accept_quorum(client_count: usize, tolerated_faults: usize) -> usize {
    tolerated_faults.saturating_add(1).min(client_count).max(1)
}

fn submit_prepared_to_accept_quorum(
    clients: &[Client],
    payload: &iroha::client::PreparedTransactionPayload,
    required_accepts: usize,
) -> Result<()> {
    ensure!(
        !clients.is_empty(),
        "prepared transaction broadcast requires at least one client"
    );
    let required_accepts = required_accepts.clamp(1, clients.len());
    let mut accepts = 0_usize;
    let mut errors = Vec::new();

    for client in clients {
        match client.submit_prepared_transaction_payload(payload) {
            Ok(_) => accepts = accepts.saturating_add(1),
            Err(err) => {
                let error_message = format!("{err:?}");
                if realistic_submit_error_is_already_known_message(&error_message) {
                    accepts = accepts.saturating_add(1);
                } else {
                    errors.push(error_message);
                }
            }
        }

        if accepts >= required_accepts {
            return Ok(());
        }
    }

    bail!(
        "prepared transaction {:?} accepted by {accepts}/{required_accepts} required Torii endpoints; errors={errors:?}",
        payload.hash()
    )
}

#[allow(clippy::too_many_arguments)]
async fn submit_ram_lfe_emails_paced(
    tx_count: u64,
    target_tps: u64,
    submit_accounts: Vec<RamLfeEmailSubmitAccount>,
    policy_context: RamLfeEmailPolicyContext,
    resolver: KeyPair,
    rng_seed: u64,
    submit_parallelism: usize,
    submit_accept_quorum: usize,
    submitted_counter: Arc<AtomicU64>,
) -> Result<Duration> {
    ensure!(
        !submit_accounts.is_empty(),
        "submit_ram_lfe_emails_paced requires at least one account"
    );
    let submit_accounts = Arc::new(submit_accounts);
    let account_count = submit_accounts.len();
    let submit_parallelism = submit_parallelism.max(1);
    let nanos_per_tx = 1_000_000_000_u64 / target_tps.max(1);
    let submit_start = Instant::now();
    let mut pending: FuturesUnordered<task::JoinHandle<Result<()>>> = FuturesUnordered::new();

    for index in 0..tx_count {
        let target_elapsed = Duration::from_nanos(nanos_per_tx.saturating_mul(index));
        if let Some(target_instant) = submit_start.checked_add(target_elapsed) {
            let now = Instant::now();
            if target_instant > now {
                sleep(target_instant.duration_since(now)).await;
            }
        }

        let account_index = realistic_ram_lfe_email_account_index(index, account_count, rng_seed);
        let submit_account = submit_accounts[account_index].clone();
        let policy_context = policy_context.clone();
        let resolver = resolver.clone();
        let submitted_counter = Arc::clone(&submitted_counter);
        pending.push(task::spawn_blocking(move || {
            ensure!(
                !submit_account.clients.is_empty(),
                "RAM-LFE email submit account has no clients"
            );
            let receipt = realistic_ram_lfe_email_receipt(
                &policy_context,
                &resolver,
                &submit_account.id,
                submit_account.uaid,
                index,
                rng_seed,
            );
            let instruction: InstructionBox = ClaimIdentifier {
                account: submit_account.id.clone(),
                receipt,
            }
            .into();
            let transaction = submit_account.clients[0]
                .build_transaction_from_items([instruction], iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None), realistic_load_metadata(index));
            let payload = submit_account.clients[0].prepare_transaction_payload(&transaction);
            submit_prepared_to_accept_quorum(
                &submit_account.clients,
                &payload,
                submit_accept_quorum,
            )
            .wrap_err_with(|| {
                format!(
                    "failed to submit paced RAM-LFE email claim instruction {index} from account index {account_index}"
                )
            })?;
            submitted_counter.fetch_add(1, AtomicOrdering::Relaxed);
            Ok(())
        }));

        if pending.len() >= submit_parallelism {
            let result = pending
                .next()
                .await
                .ok_or_else(|| eyre!("paced RAM-LFE email worker set unexpectedly empty"))?;
            result.wrap_err("paced RAM-LFE email task join failed")??;
        }
    }

    while let Some(result) = pending.next().await {
        result.wrap_err("paced RAM-LFE email task join failed")??;
    }
    Ok(submit_start.elapsed())
}

#[allow(clippy::too_many_arguments)]
async fn submit_transfers_paced(
    tx_count: u64,
    target_tps: u64,
    submit_accounts: Vec<TransferSubmitAccount>,
    asset_definition_id: AssetDefinitionId,
    transfer_max_amount: u64,
    rng_seed: u64,
    submit_parallelism: usize,
    submit_accept_quorum: usize,
    submitted_counter: Arc<AtomicU64>,
) -> Result<Duration> {
    ensure!(
        submit_accounts.len() >= 2,
        "submit_transfers_paced requires at least two funded accounts"
    );
    let submit_accounts = Arc::new(submit_accounts);
    let account_count = submit_accounts.len();
    let submit_parallelism = submit_parallelism.max(1);
    let nanos_per_tx = 1_000_000_000_u64 / target_tps.max(1);
    let submit_start = Instant::now();
    let mut pending: FuturesUnordered<task::JoinHandle<Result<()>>> = FuturesUnordered::new();

    for index in 0..tx_count {
        let target_elapsed = Duration::from_nanos(nanos_per_tx.saturating_mul(index));
        if let Some(target_instant) = submit_start.checked_add(target_elapsed) {
            let now = Instant::now();
            if target_instant > now {
                sleep(target_instant.duration_since(now)).await;
            }
        }

        let (source, destination, amount) =
            realistic_transfer_route(index, account_count, transfer_max_amount, rng_seed);
        let source_account = submit_accounts[source].clone();
        let destination_id = submit_accounts[destination].id.clone();
        let asset_definition_id = asset_definition_id.clone();
        let submitted_counter = Arc::clone(&submitted_counter);
        pending.push(task::spawn_blocking(move || {
            ensure!(
                !source_account.clients.is_empty(),
                "transfer submit account has no clients"
            );
            let source_asset_id =
                AssetId::new(asset_definition_id.clone(), source_account.id.clone());
            let instruction: InstructionBox = Transfer::asset_quantity(
                source_asset_id,
                amount,
                destination_id.clone(),
            )
            .into();
            let transaction = source_account.clients[0]
                .build_transaction_from_items([instruction], iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None), realistic_load_metadata(index));
            let payload = source_account.clients[0].prepare_transaction_payload(&transaction);
            submit_prepared_to_accept_quorum(
                &source_account.clients,
                &payload,
                submit_accept_quorum,
            )
            .wrap_err_with(|| {
                format!(
                    "failed to submit paced transfer instruction {index} from account index {source} to {destination}"
                )
            })?;
            submitted_counter.fetch_add(1, AtomicOrdering::Relaxed);
            Ok(())
        }));

        if pending.len() >= submit_parallelism {
            let result = pending
                .next()
                .await
                .ok_or_else(|| eyre!("paced transfer worker set unexpectedly empty"))?;
            result.wrap_err("paced transfer task join failed")??;
        }
    }

    while let Some(result) = pending.next().await {
        result.wrap_err("paced transfer task join failed")??;
    }
    Ok(submit_start.elapsed())
}

fn verify_realistic_transfer_balances(
    client: &Client,
    asset_definition_id: &AssetDefinitionId,
    accounts: &[TransferLoadAccount],
    tx_count: u64,
    initial_balance: u64,
    max_amount: u64,
    rng_seed: u64,
) -> Result<()> {
    let expected = expected_realistic_transfer_balances(
        accounts.len(),
        tx_count,
        initial_balance,
        max_amount,
        rng_seed,
    );
    for (account, expected_balance) in accounts.iter().zip(expected) {
        let asset = client.query_single(FindAssetById::new(AssetId::new(
            asset_definition_id.clone(),
            account.id.clone(),
        )))?;
        ensure!(
            *asset.value() == Quantity::from(expected_balance),
            "unexpected final transfer balance for {}: expected {}, got {:?}",
            account.id,
            expected_balance,
            asset.value()
        );
    }
    Ok(())
}

fn verify_realistic_ram_lfe_email_claim_counts(
    client: &Client,
    accounts: &[RamLfeEmailLoadAccount],
    tx_count: u64,
    rng_seed: u64,
) -> Result<()> {
    let expected =
        expected_realistic_ram_lfe_email_claim_counts(accounts.len(), tx_count, rng_seed);
    for (account, expected_count) in accounts.iter().zip(expected) {
        let stored_account = client.query_single(FindAccountById::new(account.id.clone()))?;
        ensure!(
            stored_account.uaid() == Some(&account.uaid),
            "unexpected UAID for RAM-LFE email account {}",
            account.id
        );
        ensure!(
            stored_account.opaque_ids().len() == expected_count,
            "unexpected RAM-LFE email claim count for {}: expected {}, got {}",
            account.id,
            expected_count,
            stored_account.opaque_ids().len()
        );
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "long-running 4-peer localnet regression (30 TPS for 2 hours)"]
#[allow(clippy::too_many_lines, clippy::cast_precision_loss)]
async fn permissioned_localnet_realistic_30tps_2h() -> Result<()> {
    run_realistic_30tps_localnet(
        Realistic30TpsConsensusMode::Permissioned,
        stringify!(permissioned_localnet_realistic_30tps_2h),
        None,
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "long-running 4-peer localnet regression (30 TPS for 2 hours, NPoS)"]
#[allow(clippy::too_many_lines, clippy::cast_precision_loss)]
async fn npos_localnet_realistic_30tps_2h() -> Result<()> {
    run_realistic_30tps_localnet(
        Realistic30TpsConsensusMode::Npos,
        stringify!(npos_localnet_realistic_30tps_2h),
        None,
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "long-running 4-peer NPoS localnet regression (30 TPS for 2 hours, rotating Byzantine peer)"]
#[allow(clippy::too_many_lines, clippy::cast_precision_loss)]
async fn npos_localnet_realistic_30tps_2h_rotating_byzantine_peer() -> Result<()> {
    run_realistic_30tps_localnet(
        Realistic30TpsConsensusMode::Npos,
        stringify!(npos_localnet_realistic_30tps_2h_rotating_byzantine_peer),
        Some(Realistic30TpsRotatingFaultConfig::from_env()?),
    )
    .await
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Realistic30TpsConsensusMode {
    Permissioned,
    Npos,
}

impl Realistic30TpsConsensusMode {
    fn select_in_genesis(self, builder: NetworkBuilder) -> NetworkBuilder {
        match self {
            Self::Permissioned => builder.with_permissioned_consensus(),
            Self::Npos => builder.with_npos_consensus(),
        }
    }

    fn is_npos(self) -> bool {
        matches!(self, Self::Npos)
    }
}

#[derive(Clone, Debug)]
struct ConfigLayer(Table);

impl AsRef<Table> for ConfigLayer {
    fn as_ref(&self) -> &Table {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Realistic30TpsFaultKind {
    ConflictingReady,
    DuplicateInits,
    DropValidatorChunks,
}

const REALISTIC_30TPS_DEFAULT_FAULT_KINDS: [Realistic30TpsFaultKind; 3] = [
    Realistic30TpsFaultKind::ConflictingReady,
    Realistic30TpsFaultKind::DuplicateInits,
    Realistic30TpsFaultKind::DropValidatorChunks,
];

impl Realistic30TpsFaultKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::ConflictingReady => "conflicting-ready",
            Self::DuplicateInits => "duplicate-inits",
            Self::DropValidatorChunks => "drop-validator-chunks",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "conflicting-ready"
            | "conflicting_ready"
            | "rbc-conflicting-ready"
            | "rbc_conflicting_ready" => Some(Self::ConflictingReady),
            "duplicate-inits"
            | "duplicate_inits"
            | "rbc-duplicate-inits"
            | "rbc_duplicate_inits" => Some(Self::DuplicateInits),
            "drop-validator-chunks"
            | "drop_validator_chunks"
            | "rbc-drop-validator-chunks"
            | "rbc_drop_validator_chunks" => Some(Self::DropValidatorChunks),
            _ => None,
        }
    }

    fn layer(self, peer_count: usize) -> ConfigLayer {
        let mut layer = Table::new();
        let mut rbc = Table::new();
        match self {
            Self::ConflictingReady => {
                rbc.insert(
                    "conflicting_ready_mask".to_string(),
                    TomlValue::Integer(realistic_30tps_validator_mask(peer_count)),
                );
            }
            Self::DuplicateInits => {
                rbc.insert("duplicate_inits".to_string(), TomlValue::Boolean(true));
            }
            Self::DropValidatorChunks => {
                rbc.insert(
                    "drop_validator_mask".to_string(),
                    TomlValue::Integer(realistic_30tps_validator_mask(peer_count)),
                );
            }
        }
        let mut debug = Table::new();
        debug.insert("rbc".to_string(), TomlValue::Table(rbc));
        let mut sumeragi = Table::new();
        sumeragi.insert("debug".to_string(), TomlValue::Table(debug));
        layer.insert("sumeragi".to_string(), TomlValue::Table(sumeragi));
        ConfigLayer(layer)
    }
}

fn default_realistic_30tps_fault_kinds() -> Vec<Realistic30TpsFaultKind> {
    REALISTIC_30TPS_DEFAULT_FAULT_KINDS.to_vec()
}

fn parse_realistic_30tps_fault_kinds(raw: &str) -> Result<Vec<Realistic30TpsFaultKind>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("default") {
        return Ok(default_realistic_30tps_fault_kinds());
    }

    let mut kinds = Vec::new();
    for name in trimmed
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        let kind = Realistic30TpsFaultKind::parse(name).ok_or_else(|| {
            eyre!(
                "unsupported {REALISTIC_30TPS_FAULT_KINDS_ENV} entry `{name}`; expected one of conflicting-ready, duplicate-inits, drop-validator-chunks"
            )
        })?;
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    ensure!(
        !kinds.is_empty(),
        "{REALISTIC_30TPS_FAULT_KINDS_ENV} must configure at least one fault kind"
    );
    Ok(kinds)
}

fn realistic_30tps_fault_kinds_from_env() -> Result<Vec<Realistic30TpsFaultKind>> {
    match std::env::var(REALISTIC_30TPS_FAULT_KINDS_ENV) {
        Ok(raw) => parse_realistic_30tps_fault_kinds(&raw),
        Err(std::env::VarError::NotPresent) => Ok(default_realistic_30tps_fault_kinds()),
        Err(err) => Err(eyre!(
            "failed to read {REALISTIC_30TPS_FAULT_KINDS_ENV}: {err}"
        )),
    }
}

fn realistic_30tps_fault_kind_at(
    fault_kinds: &[Realistic30TpsFaultKind],
    window_index: usize,
) -> Option<Realistic30TpsFaultKind> {
    fault_kinds
        .get(window_index % fault_kinds.len().max(1))
        .copied()
}

fn realistic_30tps_peer_index_at(peer_count: usize, window_index: usize) -> Option<usize> {
    (peer_count > 0).then_some(window_index % peer_count)
}

fn realistic_30tps_recovery_bound_from_env() -> Result<Option<Duration>> {
    match std::env::var(REALISTIC_30TPS_RECOVERY_BOUND_SECS_ENV) {
        Ok(raw) => {
            let seconds = raw.trim().parse::<u64>().map_err(|err| {
                eyre!("failed to parse {REALISTIC_30TPS_RECOVERY_BOUND_SECS_ENV}={raw:?}: {err}")
            })?;
            ensure!(
                seconds > 0,
                "{REALISTIC_30TPS_RECOVERY_BOUND_SECS_ENV} must be positive when set"
            );
            Ok(Some(Duration::from_secs(seconds)))
        }
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(err) => Err(eyre!(
            "failed to read {REALISTIC_30TPS_RECOVERY_BOUND_SECS_ENV}: {err}"
        )),
    }
}

fn env_bool(key: &str) -> Result<bool> {
    match std::env::var(key) {
        Ok(raw) => match raw.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => Ok(true),
            "0" | "false" | "no" | "off" => Ok(false),
            _ => Err(eyre!(
                "{key} must be one of 1/0, true/false, yes/no, or on/off when set"
            )),
        },
        Err(std::env::VarError::NotPresent) => Ok(false),
        Err(err) => Err(eyre!("failed to read {key}: {err}")),
    }
}

fn realistic_30tps_convergence_total_bound_from_env(
    recovery_bound: Option<Duration>,
) -> Result<Option<Duration>> {
    match std::env::var(REALISTIC_30TPS_CONVERGENCE_BOUND_SECS_ENV) {
        Ok(raw) => {
            let seconds = raw.trim().parse::<u64>().map_err(|err| {
                eyre!("failed to parse {REALISTIC_30TPS_CONVERGENCE_BOUND_SECS_ENV}={raw:?}: {err}")
            })?;
            ensure!(
                seconds > 0,
                "{REALISTIC_30TPS_CONVERGENCE_BOUND_SECS_ENV} must be positive when set"
            );
            Ok(Some(Duration::from_secs(seconds)))
        }
        Err(std::env::VarError::NotPresent) => Ok(recovery_bound),
        Err(err) => Err(eyre!(
            "failed to read {REALISTIC_30TPS_CONVERGENCE_BOUND_SECS_ENV}: {err}"
        )),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Realistic30TpsRotatingFaultConfig {
    rotate_interval: Duration,
    recovery_timeout: Duration,
    recovery_bound: Option<Duration>,
    strict_rotation_convergence: bool,
    convergence_total_bound: Option<Duration>,
    fault_kinds: Vec<Realistic30TpsFaultKind>,
}

impl Realistic30TpsRotatingFaultConfig {
    fn from_env() -> Result<Self> {
        let recovery_bound = realistic_30tps_recovery_bound_from_env()?;
        let strict_rotation_convergence =
            env_bool(REALISTIC_30TPS_STRICT_ROTATION_CONVERGENCE_ENV)?;
        Ok(Self {
            rotate_interval: Duration::from_secs(
                env_or_default(
                    REALISTIC_30TPS_BAD_PEER_ROTATE_SECS_ENV,
                    REALISTIC_30TPS_BAD_PEER_ROTATE_SECS,
                )
                .max(1),
            ),
            recovery_timeout: Duration::from_secs(
                env_or_default(
                    REALISTIC_30TPS_BAD_PEER_RECOVERY_SECS_ENV,
                    REALISTIC_30TPS_BAD_PEER_RECOVERY_SECS,
                )
                .max(1),
            ),
            recovery_bound,
            strict_rotation_convergence,
            convergence_total_bound: realistic_30tps_convergence_total_bound_from_env(
                recovery_bound,
            )?,
            fault_kinds: realistic_30tps_fault_kinds_from_env()?,
        })
    }

    fn recovery_wait_timeout(&self) -> Duration {
        self.recovery_bound.unwrap_or(self.recovery_timeout)
    }

    fn requires_bounded_convergence(&self) -> bool {
        self.strict_rotation_convergence
    }

    fn convergence_progress_timeout(&self) -> Duration {
        Duration::from_secs(REALISTIC_30TPS_CONVERGENCE_BOUND_SECS)
    }

    fn convergence_total_bound(&self) -> Option<Duration> {
        self.convergence_total_bound
    }
}

fn realistic_30tps_stall_threshold(
    rotating_fault: Option<&Realistic30TpsRotatingFaultConfig>,
) -> Duration {
    if let Ok(raw) = std::env::var(REALISTIC_30TPS_STALL_SECS_ENV)
        && let Ok(secs) = raw.parse::<u64>()
        && secs > 0
    {
        return Duration::from_secs(secs);
    }

    if let Some(config) = rotating_fault {
        return REALISTIC_30TPS_STALL_THRESHOLD.max(config.rotate_interval.saturating_mul(2));
    }

    REALISTIC_30TPS_STALL_THRESHOLD
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Realistic30TpsFaultWindow {
    peer_index: usize,
    mnemonic: String,
    fault: &'static str,
    started_ms: u64,
    ended_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Realistic30TpsSnapshotObservation {
    store_dir: String,
    data_bytes: Option<u64>,
    digest_bytes: Option<u64>,
    signature_bytes: Option<u64>,
    merkle_bytes: Option<u64>,
    data_modified_ms: Option<u64>,
    errors: Vec<String>,
}

impl Realistic30TpsSnapshotObservation {
    fn data_present(&self) -> bool {
        self.data_bytes.is_some()
    }

    fn bundle_complete(&self) -> bool {
        self.data_bytes.is_some()
            && self.digest_bytes.is_some()
            && self.signature_bytes.is_some()
            && self.merkle_bytes.is_some()
    }
}

#[derive(Clone, Debug)]
struct Realistic30TpsStatusRecoverySample {
    peer_index: usize,
    mnemonic: String,
    context: String,
    restart_started_ms: u64,
    status_wait_started_ms: u64,
    ended_ms: u64,
    bound_ms: u64,
    recovered: bool,
    poll_attempts: u64,
    last_error: Option<String>,
    snapshot_before_shutdown: Realistic30TpsSnapshotObservation,
    snapshot_after_shutdown: Realistic30TpsSnapshotObservation,
    snapshot_after_status: Realistic30TpsSnapshotObservation,
}

impl Realistic30TpsStatusRecoverySample {
    fn total_duration_ms(&self) -> u64 {
        self.ended_ms.saturating_sub(self.restart_started_ms)
    }

    fn status_wait_ms(&self) -> u64 {
        self.ended_ms.saturating_sub(self.status_wait_started_ms)
    }

    fn recovered_within_bound(&self) -> bool {
        self.recovered && self.status_wait_ms() <= self.bound_ms
    }
}

fn realistic_30tps_peer_snapshot_observation(
    peer: &NetworkPeer,
) -> Realistic30TpsSnapshotObservation {
    let store_dir = peer.kura_store_dir().join("snapshot");
    let (data_bytes, data_modified_ms, mut errors) =
        realistic_30tps_snapshot_file_metadata(&store_dir.join(REALISTIC_30TPS_SNAPSHOT_DATA_FILE));
    let (digest_bytes, _, digest_errors) = realistic_30tps_snapshot_file_metadata(
        &store_dir.join(REALISTIC_30TPS_SNAPSHOT_DIGEST_FILE),
    );
    let (signature_bytes, _, signature_errors) = realistic_30tps_snapshot_file_metadata(
        &store_dir.join(REALISTIC_30TPS_SNAPSHOT_SIGNATURE_FILE),
    );
    let (merkle_bytes, _, merkle_errors) = realistic_30tps_snapshot_file_metadata(
        &store_dir.join(REALISTIC_30TPS_SNAPSHOT_MERKLE_FILE),
    );
    errors.extend(digest_errors);
    errors.extend(signature_errors);
    errors.extend(merkle_errors);
    Realistic30TpsSnapshotObservation {
        store_dir: store_dir.to_string_lossy().to_string(),
        data_bytes,
        digest_bytes,
        signature_bytes,
        merkle_bytes,
        data_modified_ms,
        errors,
    }
}

fn realistic_30tps_snapshot_file_metadata(path: &Path) -> (Option<u64>, Option<u64>, Vec<String>) {
    match fs::metadata(path) {
        Ok(metadata) => {
            let modified_ms = metadata.modified().ok().and_then(system_time_ms);
            (Some(metadata.len()), modified_ms, Vec::new())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => (None, None, Vec::new()),
        Err(err) => (
            None,
            None,
            vec![format!("{}: {err}", path.to_string_lossy())],
        ),
    }
}

fn system_time_ms(time: SystemTime) -> Option<u64> {
    time.duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| u64::try_from(duration.as_millis()).ok())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Realistic30TpsCatchUpTarget {
    blocks_non_empty: u64,
    txs_approved: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Realistic30TpsConvergenceSpan {
    min_blocks_non_empty: u64,
    max_blocks_non_empty: u64,
    min_txs_approved: u64,
    max_txs_approved: u64,
}

impl Realistic30TpsConvergenceSpan {
    fn block_gap(self) -> u64 {
        self.max_blocks_non_empty
            .saturating_sub(self.min_blocks_non_empty)
    }

    fn approved_gap(self) -> u64 {
        self.max_txs_approved.saturating_sub(self.min_txs_approved)
    }
}

#[derive(Clone, Debug)]
struct Realistic30TpsCatchUpSample {
    timestamp_ms: u64,
    recovering_peer_index: usize,
    target: Realistic30TpsCatchUpTarget,
    recovering_status: Option<StatusSnapshot>,
    healthy_statuses: Vec<StatusSnapshot>,
    healthy_status_error: Option<String>,
    recovering_no_progress_ms: u64,
}

#[derive(Clone, Debug)]
struct Realistic30TpsConvergenceWindow {
    healed_peer_index: usize,
    healed_fault: &'static str,
    started_ms: u64,
    ended_ms: u64,
    start_span: Option<Realistic30TpsConvergenceSpan>,
    end_span: Realistic30TpsConvergenceSpan,
}

#[derive(Debug)]
struct Realistic30TpsRotatingFaultController {
    config: Realistic30TpsRotatingFaultConfig,
    base_layers: Vec<ConfigLayer>,
    final_target_approved: u64,
    current_peer: Option<usize>,
    next_peer: usize,
    next_fault_index: usize,
    next_rotation_at: Option<Instant>,
    fault_windows: Vec<Realistic30TpsFaultWindow>,
    status_recovery_samples: Vec<Realistic30TpsStatusRecoverySample>,
    catch_up_samples: Vec<Realistic30TpsCatchUpSample>,
    convergence_windows: Vec<Realistic30TpsConvergenceWindow>,
}

impl Realistic30TpsRotatingFaultController {
    fn new(
        network: &Network,
        config: Realistic30TpsRotatingFaultConfig,
        final_target_approved: u64,
    ) -> Self {
        Self {
            config,
            base_layers: network
                .config_layers()
                .map(|layer| ConfigLayer(layer.into_owned()))
                .collect(),
            final_target_approved,
            current_peer: None,
            next_peer: 0,
            next_fault_index: 0,
            next_rotation_at: None,
            fault_windows: Vec::new(),
            status_recovery_samples: Vec::new(),
            catch_up_samples: Vec::new(),
            convergence_windows: Vec::new(),
        }
    }

    async fn start(&mut self, network: &Network) -> Result<()> {
        ensure!(
            network.peers().len() >= REALISTIC_30TPS_PEERS,
            "rotating Byzantine 30 TPS soak requires at least {REALISTIC_30TPS_PEERS} peers"
        );
        ensure!(
            !self.config.fault_kinds.is_empty(),
            "rotating Byzantine 30 TPS soak requires at least one fault kind"
        );
        let fault_kind = self.next_fault_kind();
        self.poison_peer(network, 0, fault_kind, "initial rotating Byzantine peer")
            .await?;
        self.next_peer = 1 % network.peers().len();
        self.next_rotation_at = Instant::now().checked_add(self.config.rotate_interval);
        Ok(())
    }

    async fn rotate_if_due(&mut self, network: &Network) -> Result<bool> {
        let Some(next_rotation_at) = self.next_rotation_at else {
            return Ok(false);
        };
        if Instant::now() < next_rotation_at {
            return Ok(false);
        }
        self.rotate(network).await?;
        Ok(true)
    }

    async fn rotate(&mut self, network: &Network) -> Result<()> {
        if let Some(current_peer) = self.current_peer {
            self.heal_peer(network, current_peer, "heal rotating Byzantine peer", true)
                .await?;
        }
        let next_peer = self.next_peer % network.peers().len();
        let fault_kind = self.next_fault_kind();
        self.poison_peer(network, next_peer, fault_kind, "rotate Byzantine peer")
            .await?;
        self.next_peer = (next_peer + 1) % network.peers().len();
        self.next_rotation_at = Instant::now().checked_add(self.config.rotate_interval);
        Ok(())
    }

    async fn stop_and_heal(&mut self, network: &Network) -> Result<()> {
        self.next_rotation_at = None;
        if let Some(current_peer) = self.current_peer {
            let current_fault = self.current_fault_for_peer(current_peer);
            self.heal_peer(
                network,
                current_peer,
                "heal final rotating Byzantine peer",
                false,
            )
            .await?;
            if self.config.requires_bounded_convergence() {
                let convergence_window = wait_for_realistic_all_peer_convergence(
                    network,
                    current_peer,
                    current_fault,
                    self.config.convergence_progress_timeout(),
                    self.config.convergence_total_bound(),
                )
                .await
                .wrap_err_with(|| {
                    format!("heal final rotating Byzantine peer: peer {current_peer} bounded convergence")
                })?;
                self.convergence_windows.push(convergence_window);
            }
        }
        ensure!(
            realistic_fault_windows_have_no_overlap(&self.fault_windows),
            "rotating Byzantine fault windows overlapped: {:?}",
            self.fault_windows
        );
        if self.config.requires_bounded_convergence() {
            ensure!(
                realistic_strict_fault_windows_start_after_convergence(
                    &self.fault_windows,
                    &self.convergence_windows
                ),
                "strict rotating Byzantine fault windows started before healed peers converged: windows={:?}, convergence={:?}",
                self.fault_windows,
                self.convergence_windows
            );
        }
        if self.fault_windows.len() >= self.config.fault_kinds.len() {
            ensure!(
                realistic_fault_windows_observed_all_kinds(
                    &self.fault_windows,
                    &self.config.fault_kinds
                ),
                "rotating Byzantine fault windows did not observe every configured fault kind: windows={:?}, configured={:?}",
                &self.fault_windows,
                &self.config.fault_kinds
            );
        }
        Ok(())
    }

    fn fault_windows(&self) -> &[Realistic30TpsFaultWindow] {
        &self.fault_windows
    }

    fn drain_status_recovery_samples(&mut self) -> Vec<Realistic30TpsStatusRecoverySample> {
        self.status_recovery_samples.drain(..).collect()
    }

    fn drain_catch_up_samples(&mut self) -> Vec<Realistic30TpsCatchUpSample> {
        self.catch_up_samples.drain(..).collect()
    }

    fn convergence_windows(&self) -> &[Realistic30TpsConvergenceWindow] {
        &self.convergence_windows
    }

    fn current_fault_for_peer(&self, peer_index: usize) -> &'static str {
        self.fault_windows
            .iter()
            .rev()
            .find(|window| window.peer_index == peer_index && window.ended_ms.is_none())
            .map_or("unknown", |window| window.fault)
    }

    fn next_fault_kind(&mut self) -> Realistic30TpsFaultKind {
        let kind = realistic_30tps_fault_kind_at(&self.config.fault_kinds, self.next_fault_index)
            .expect("fault kind list checked before rotation starts");
        self.next_fault_index = self.next_fault_index.saturating_add(1);
        kind
    }

    async fn poison_peer(
        &mut self,
        network: &Network,
        peer_index: usize,
        fault_kind: Realistic30TpsFaultKind,
        context: &str,
    ) -> Result<()> {
        let peer_count = network.peers().len();
        let fault_layer = fault_kind.layer(peer_count);
        let mut layers = self.base_layers.clone();
        layers.push(fault_layer);
        let peer = network
            .peers()
            .get(peer_index)
            .ok_or_else(|| eyre!("bad peer index {peer_index} missing"))?;
        self.fault_windows.push(Realistic30TpsFaultWindow {
            peer_index,
            mnemonic: peer.mnemonic().to_owned(),
            fault: fault_kind.as_str(),
            started_ms: unix_timestamp_ms(),
            ended_ms: None,
        });
        restart_realistic_30tps_peer(
            network,
            peer_index,
            &layers,
            false,
            self.config.recovery_wait_timeout(),
            context,
            None,
        )
        .await?;
        self.current_peer = Some(peer_index);
        Ok(())
    }

    async fn heal_peer(
        &mut self,
        network: &Network,
        peer_index: usize,
        context: &str,
        require_post_heal_progress: bool,
    ) -> Result<()> {
        let catch_up_target = realistic_30tps_catch_up_target(network, peer_index).await?;
        restart_realistic_30tps_peer(
            network,
            peer_index,
            &self.base_layers,
            true,
            self.config.recovery_wait_timeout(),
            context,
            Some(&mut self.status_recovery_samples),
        )
        .await?;
        wait_for_realistic_peer_catch_up(
            network,
            peer_index,
            catch_up_target,
            self.config.recovery_wait_timeout(),
            Some(&mut self.catch_up_samples),
        )
        .await
        .wrap_err_with(|| format!("{context}: peer {peer_index} catch-up after healing"))?;
        if require_post_heal_progress {
            let healed_fault = self.current_fault_for_peer(peer_index);
            wait_for_realistic_post_heal_consensus_progress(
                network,
                peer_index,
                self.config.recovery_wait_timeout(),
                self.final_target_approved,
            )
            .await
            .wrap_err_with(|| {
                format!("{context}: peer {peer_index} post-heal consensus progress")
            })?;
            if self.config.requires_bounded_convergence() {
                let convergence_window = wait_for_realistic_all_peer_convergence(
                    network,
                    peer_index,
                    healed_fault,
                    self.config.convergence_progress_timeout(),
                    self.config.convergence_total_bound(),
                )
                .await
                .wrap_err_with(|| {
                    format!("{context}: peer {peer_index} post-heal all-peer convergence")
                })?;
                self.convergence_windows.push(convergence_window);
            }
        }
        if let Some(window) = self
            .fault_windows
            .iter_mut()
            .rev()
            .find(|window| window.peer_index == peer_index && window.ended_ms.is_none())
        {
            window.ended_ms = Some(unix_timestamp_ms());
        }
        self.current_peer = None;
        Ok(())
    }
}

fn sync_realistic_fault_artifacts(
    controller: &mut Realistic30TpsRotatingFaultController,
    artifacts: &mut ThroughputArtifacts,
) {
    artifacts
        .status_recovery_samples
        .extend(controller.drain_status_recovery_samples());
    artifacts
        .catch_up_samples
        .extend(controller.drain_catch_up_samples());
    let synced_convergence_windows = artifacts.convergence_windows.len();
    if synced_convergence_windows < controller.convergence_windows().len() {
        artifacts.convergence_windows.extend(
            controller.convergence_windows()[synced_convergence_windows..]
                .iter()
                .cloned(),
        );
    }
    artifacts.fault_windows = controller.fault_windows().to_vec();
}

async fn restart_realistic_30tps_peer(
    network: &Network,
    peer_index: usize,
    layers: &[ConfigLayer],
    wait_for_status: bool,
    status_timeout: Duration,
    context: &str,
    mut status_samples: Option<&mut Vec<Realistic30TpsStatusRecoverySample>>,
) -> Result<()> {
    let peer = network
        .peers()
        .get(peer_index)
        .ok_or_else(|| eyre!("peer index {peer_index} missing during {context}"))?;
    let mnemonic = peer.mnemonic().to_owned();
    eprintln!("realistic localnet {context}: restarting peer {peer_index} ({mnemonic})");
    let restart_started_ms = unix_timestamp_ms();
    let snapshot_before_shutdown = realistic_30tps_peer_snapshot_observation(peer);
    let _ = peer.shutdown_if_started().await;
    let snapshot_after_shutdown = realistic_30tps_peer_snapshot_observation(peer);
    peer.start(layers.iter().cloned(), None)
        .await
        .wrap_err_with(|| format!("{context}: restart peer {peer_index} ({mnemonic})"))?;
    sleep(REALISTIC_30TPS_RESTART_GRACE).await;
    if !peer.is_running() {
        let last_error = "peer exited during restart grace".to_string();
        if let Some(status_samples) = status_samples.as_mut() {
            status_samples.push(Realistic30TpsStatusRecoverySample {
                peer_index,
                mnemonic: mnemonic.clone(),
                context: context.to_string(),
                restart_started_ms,
                status_wait_started_ms: unix_timestamp_ms(),
                ended_ms: unix_timestamp_ms(),
                bound_ms: duration_millis_u64(status_timeout),
                recovered: false,
                poll_attempts: 0,
                last_error: Some(last_error.clone()),
                snapshot_before_shutdown,
                snapshot_after_shutdown,
                snapshot_after_status: realistic_30tps_peer_snapshot_observation(peer),
            });
        }
        return Err(eyre!(
            "{context}: peer {peer_index} ({mnemonic}) {last_error}"
        ));
    }
    if wait_for_status {
        let sample = wait_for_realistic_peer_status(
            peer_index,
            peer,
            context,
            restart_started_ms,
            status_timeout,
            snapshot_before_shutdown,
            snapshot_after_shutdown,
        )
        .await;
        let recovered = sample.recovered;
        let status_wait_ms = sample.status_wait_ms();
        let last_error = sample.last_error.clone();
        if let Some(status_samples) = status_samples.as_mut() {
            status_samples.push(sample);
        }
        ensure!(
            recovered,
            "{context}: peer {peer_index} ({mnemonic}) status did not recover within {:?}: {}",
            status_timeout,
            last_error.unwrap_or_else(|| "status endpoint unavailable".to_string())
        );
        eprintln!(
            "realistic localnet {context}: peer {peer_index} ({mnemonic}) status recovered in {status_wait_ms}ms"
        );
    }
    Ok(())
}

async fn wait_for_realistic_peer_status(
    peer_index: usize,
    peer: &NetworkPeer,
    context: &str,
    restart_started_ms: u64,
    timeout: Duration,
    snapshot_before_shutdown: Realistic30TpsSnapshotObservation,
    snapshot_after_shutdown: Realistic30TpsSnapshotObservation,
) -> Realistic30TpsStatusRecoverySample {
    let status_wait_started_ms = unix_timestamp_ms();
    let deadline = Instant::now() + timeout;
    let bound_ms = duration_millis_u64(timeout);
    let mut poll_attempts = 0_u64;
    let mut last_error = None;
    let mut last_log = Instant::now()
        .checked_sub(STATUS_LOG_INTERVAL)
        .unwrap_or_else(Instant::now);
    let make_sample =
        |ended_ms: u64, recovered: bool, poll_attempts: u64, last_error: Option<String>| {
            Realistic30TpsStatusRecoverySample {
                peer_index,
                mnemonic: peer.mnemonic().to_owned(),
                context: context.to_string(),
                restart_started_ms,
                status_wait_started_ms,
                ended_ms,
                bound_ms,
                recovered,
                poll_attempts,
                last_error,
                snapshot_before_shutdown: snapshot_before_shutdown.clone(),
                snapshot_after_shutdown: snapshot_after_shutdown.clone(),
                snapshot_after_status: realistic_30tps_peer_snapshot_observation(peer),
            }
        };
    loop {
        if !peer.is_running() {
            last_error = Some(format!(
                "{context}: peer {} exited before status recovery",
                peer.mnemonic()
            ));
            return make_sample(unix_timestamp_ms(), false, poll_attempts, last_error);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            if last_error.is_none() {
                last_error = Some(format!("status did not recover within {timeout:?}"));
            }
            return make_sample(unix_timestamp_ms(), false, poll_attempts, last_error);
        }
        let poll_timeout = std::cmp::min(remaining, REALISTIC_30TPS_STATUS_RECOVERY_POLL_TIMEOUT);
        poll_attempts = poll_attempts.saturating_add(1);
        match tokio::time::timeout(poll_timeout, peer.status()).await {
            Ok(Ok(_)) => {
                return make_sample(unix_timestamp_ms(), true, poll_attempts, last_error);
            }
            Ok(Err(err)) => {
                last_error = Some(format!("{err:?}"));
                if last_log.elapsed() >= STATUS_LOG_INTERVAL {
                    eprintln!(
                        "waiting for restarted peer {} status recovery: {err:?}",
                        peer.mnemonic()
                    );
                    last_log = Instant::now();
                }
            }
            Err(_) => {
                last_error = Some(format!("status poll timed out after {poll_timeout:?}"));
                if last_log.elapsed() >= STATUS_LOG_INTERVAL {
                    eprintln!(
                        "waiting for restarted peer {} status recovery timed out",
                        peer.mnemonic()
                    );
                    last_log = Instant::now();
                }
            }
        }
        if Instant::now() >= deadline {
            if last_error.is_none() {
                last_error = Some(format!("status did not recover within {timeout:?}"));
            }
            return make_sample(unix_timestamp_ms(), false, poll_attempts, last_error);
        }
        let sleep_for = std::cmp::min(
            Duration::from_millis(200),
            deadline.saturating_duration_since(Instant::now()),
        );
        if !sleep_for.is_zero() {
            sleep(sleep_for).await;
        }
    }
}

async fn realistic_30tps_catch_up_target(
    network: &Network,
    recovering_peer_index: usize,
) -> Result<Realistic30TpsCatchUpTarget> {
    let statuses = try_join_all(
        network
            .peers()
            .iter()
            .enumerate()
            .filter(|(peer_index, _)| *peer_index != recovering_peer_index)
            .map(|(peer_index, peer)| async move {
                tokio::time::timeout(STATUS_POLL_TIMEOUT, peer.status())
                    .await
                    .map_err(|_| {
                        eyre!(
                            "status request timed out while computing recovery target for peer {peer_index}"
                        )
                    })?
                    .wrap_err_with(|| {
                        format!(
                            "status request failed while computing recovery target for peer {peer_index}"
                        )
                    })
            }),
    )
    .await?;
    realistic_30tps_catch_up_target_from_statuses(&statuses)
}

fn realistic_30tps_catch_up_target_from_statuses(
    statuses: &[Status],
) -> Result<Realistic30TpsCatchUpTarget> {
    ensure!(
        !statuses.is_empty(),
        "cannot compute recovery target without any healthy peer status"
    );
    let summary = ThroughputStatusSummary::from_live_statuses(statuses);
    Ok(Realistic30TpsCatchUpTarget {
        blocks_non_empty: summary.max_blocks_non_empty,
        txs_approved: summary.max_txs_approved,
    })
}

fn realistic_30tps_strict_progress_target_from_statuses(
    statuses: &[Status],
) -> Result<Realistic30TpsCatchUpTarget> {
    ensure!(
        !statuses.is_empty(),
        "cannot compute strict progress target without any peer status"
    );
    let summary = ThroughputStatusSummary::from_live_statuses(statuses);
    Ok(Realistic30TpsCatchUpTarget {
        blocks_non_empty: summary.min_blocks_non_empty,
        txs_approved: summary.min_txs_approved,
    })
}

fn realistic_30tps_statuses_exceed_strict_progress_target(
    statuses: &[Status],
    target: Realistic30TpsCatchUpTarget,
) -> bool {
    realistic_30tps_strict_progress_target_from_statuses(statuses).is_ok_and(|current| {
        current.blocks_non_empty > target.blocks_non_empty
            || current.txs_approved > target.txs_approved
    })
}

fn realistic_30tps_statuses_satisfy_post_heal_progress(
    statuses: &[Status],
    target: Realistic30TpsCatchUpTarget,
    final_target_approved: u64,
) -> bool {
    realistic_30tps_strict_progress_target_from_statuses(statuses).is_ok_and(|current| {
        current.blocks_non_empty > target.blocks_non_empty
            || current.txs_approved > target.txs_approved
            || current.txs_approved >= final_target_approved
    })
}

fn realistic_30tps_convergence_span_from_statuses(
    statuses: &[Status],
) -> Result<Realistic30TpsConvergenceSpan> {
    ensure!(
        !statuses.is_empty(),
        "cannot compute all-peer convergence without any peer status"
    );
    let summary = ThroughputStatusSummary::from_live_statuses(statuses);
    Ok(Realistic30TpsConvergenceSpan {
        min_blocks_non_empty: summary.min_blocks_non_empty,
        max_blocks_non_empty: summary.max_blocks_non_empty,
        min_txs_approved: summary.min_txs_approved,
        max_txs_approved: summary.max_txs_approved,
    })
}

fn realistic_30tps_statuses_are_converged(statuses: &[Status]) -> Result<bool> {
    let span = realistic_30tps_convergence_span_from_statuses(statuses)?;
    Ok(span
        .max_blocks_non_empty
        .saturating_sub(span.min_blocks_non_empty)
        <= REALISTIC_30TPS_ROTATING_FAULT_MAX_HEALTHY_BLOCK_LAG
        && span.max_txs_approved.saturating_sub(span.min_txs_approved)
            <= REALISTIC_30TPS_ROTATING_FAULT_MAX_HEALTHY_APPROVED_LAG)
}

fn realistic_30tps_convergence_progress_since(
    current: Realistic30TpsConvergenceSpan,
    last_seen: Realistic30TpsConvergenceSpan,
) -> Option<Realistic30TpsConvergenceSpan> {
    let current_block_lag = current
        .max_blocks_non_empty
        .saturating_sub(current.min_blocks_non_empty);
    let last_block_lag = last_seen
        .max_blocks_non_empty
        .saturating_sub(last_seen.min_blocks_non_empty);
    let current_approved_lag = current
        .max_txs_approved
        .saturating_sub(current.min_txs_approved);
    let last_approved_lag = last_seen
        .max_txs_approved
        .saturating_sub(last_seen.min_txs_approved);

    (current.min_blocks_non_empty > last_seen.min_blocks_non_empty
        || current.min_txs_approved > last_seen.min_txs_approved
        || current_block_lag < last_block_lag
        || current_approved_lag < last_approved_lag)
        .then_some(current)
}

fn realistic_30tps_catch_up_progress_since(
    status: &Status,
    last_seen: Realistic30TpsCatchUpTarget,
) -> Option<Realistic30TpsCatchUpTarget> {
    let current = Realistic30TpsCatchUpTarget {
        blocks_non_empty: status.blocks_non_empty,
        txs_approved: status.txs_approved,
    };
    (current.blocks_non_empty > last_seen.blocks_non_empty
        || current.txs_approved > last_seen.txs_approved)
        .then_some(current)
}

async fn realistic_30tps_healthy_status_snapshots(
    network: &Network,
    recovering_peer_index: usize,
    status_timeout: Duration,
) -> Result<Vec<StatusSnapshot>> {
    let statuses = try_join_all(
        network
            .peers()
            .iter()
            .enumerate()
            .filter(|(peer_index, _)| *peer_index != recovering_peer_index)
            .map(|(peer_index, peer)| async move {
                tokio::time::timeout(status_timeout, peer.status())
                    .await
                    .map_err(|_| {
                        eyre!("healthy peer {peer_index} status timed out during catch-up sample")
                    })?
                    .wrap_err_with(|| {
                        format!("healthy peer {peer_index} status failed during catch-up sample")
                    })
            }),
    )
    .await?;
    Ok(status_snapshots(&statuses))
}

async fn realistic_30tps_catch_up_sample(
    network: &Network,
    recovering_peer_index: usize,
    target: Realistic30TpsCatchUpTarget,
    recovering_status: Option<StatusSnapshot>,
    recovering_no_progress: Duration,
) -> Realistic30TpsCatchUpSample {
    let (healthy_statuses, healthy_status_error) = match realistic_30tps_healthy_status_snapshots(
        network,
        recovering_peer_index,
        STATUS_POLL_TIMEOUT,
    )
    .await
    {
        Ok(statuses) => (statuses, None),
        Err(err) => (Vec::new(), Some(format!("{err:?}"))),
    };
    Realistic30TpsCatchUpSample {
        timestamp_ms: unix_timestamp_ms(),
        recovering_peer_index,
        target,
        recovering_status,
        healthy_statuses,
        healthy_status_error,
        recovering_no_progress_ms: u64::try_from(recovering_no_progress.as_millis())
            .unwrap_or(u64::MAX),
    }
}

async fn wait_for_realistic_peer_catch_up(
    network: &Network,
    peer_index: usize,
    target: Realistic30TpsCatchUpTarget,
    no_progress_timeout: Duration,
    mut catch_up_samples: Option<&mut Vec<Realistic30TpsCatchUpSample>>,
) -> Result<()> {
    let peer = network
        .peers()
        .get(peer_index)
        .ok_or_else(|| eyre!("peer index {peer_index} missing during catch-up wait"))?;
    let mut last_seen = Realistic30TpsCatchUpTarget::default();
    let mut last_progress = Instant::now();
    let mut last_log = Instant::now()
        .checked_sub(STATUS_LOG_INTERVAL)
        .unwrap_or_else(Instant::now);
    loop {
        if !peer.is_running() {
            return Err(eyre!(
                "peer {} exited before catch-up to {:?}",
                peer.mnemonic(),
                target
            ));
        }
        let mut recovering_status = None;
        if let Ok(Ok(status)) = tokio::time::timeout(STATUS_POLL_TIMEOUT, peer.status()).await {
            if status.blocks_non_empty >= target.blocks_non_empty
                && status.txs_approved >= target.txs_approved
            {
                return Ok(());
            }
            if let Some(current) = realistic_30tps_catch_up_progress_since(&status, last_seen) {
                last_seen = current;
                last_progress = Instant::now();
            }
            recovering_status = Some(StatusSnapshot::from_status(&status));
            if last_log.elapsed() >= STATUS_LOG_INTERVAL {
                let sample = realistic_30tps_catch_up_sample(
                    network,
                    peer_index,
                    target,
                    recovering_status.clone(),
                    last_progress.elapsed(),
                )
                .await;
                let healthy_summary =
                    ThroughputStatusSummary::from_statuses(&sample.healthy_statuses);
                if let Some(samples) = catch_up_samples.as_mut() {
                    samples.push(sample);
                }
                eprintln!(
                    "waiting for restarted peer {} catch-up: current_non_empty={}, target_non_empty={}, current_approved={}, target_approved={}, healthy_min_non_empty={}, healthy_max_non_empty={}, healthy_min_approved={}, healthy_max_approved={}, no_progress_for={:?}",
                    peer.mnemonic(),
                    status.blocks_non_empty,
                    target.blocks_non_empty,
                    status.txs_approved,
                    target.txs_approved,
                    healthy_summary.min_blocks_non_empty,
                    healthy_summary.max_blocks_non_empty,
                    healthy_summary.min_txs_approved,
                    healthy_summary.max_txs_approved,
                    last_progress.elapsed()
                );
                last_log = Instant::now();
            }
        } else if last_log.elapsed() >= STATUS_LOG_INTERVAL {
            let sample = realistic_30tps_catch_up_sample(
                network,
                peer_index,
                target,
                recovering_status,
                last_progress.elapsed(),
            )
            .await;
            let healthy_summary = ThroughputStatusSummary::from_statuses(&sample.healthy_statuses);
            let healthy_status_error = sample.healthy_status_error.clone();
            if let Some(samples) = catch_up_samples.as_mut() {
                samples.push(sample);
            }
            eprintln!(
                "waiting for restarted peer {} catch-up status sample: healthy_min_non_empty={}, healthy_max_non_empty={}, healthy_min_approved={}, healthy_max_approved={}, healthy_status_error={:?}",
                peer.mnemonic(),
                healthy_summary.min_blocks_non_empty,
                healthy_summary.max_blocks_non_empty,
                healthy_summary.min_txs_approved,
                healthy_summary.max_txs_approved,
                healthy_status_error
            );
            last_log = Instant::now();
        }
        if last_progress.elapsed() >= no_progress_timeout {
            return Err(eyre!(
                "peer {} did not make catch-up progress toward {:?} for {:?}: last_seen={:?}",
                peer.mnemonic(),
                target,
                no_progress_timeout,
                last_seen
            ));
        }
        sleep(Duration::from_millis(200)).await;
    }
}

async fn wait_for_realistic_all_peer_convergence(
    network: &Network,
    peer_index: usize,
    healed_fault: &'static str,
    no_progress_timeout: Duration,
    total_timeout: Option<Duration>,
) -> Result<Realistic30TpsConvergenceWindow> {
    let peer = network
        .peers()
        .get(peer_index)
        .ok_or_else(|| eyre!("peer index {peer_index} missing during all-peer convergence wait"))?;
    let started_at = Instant::now();
    let started_ms = unix_timestamp_ms();
    let mut start_span: Option<Realistic30TpsConvergenceSpan> = None;
    let mut last_seen: Option<Realistic30TpsConvergenceSpan> = None;
    let mut last_progress = Instant::now();
    let mut last_log = Instant::now()
        .checked_sub(STATUS_LOG_INTERVAL)
        .unwrap_or_else(Instant::now);
    loop {
        for (running_peer_index, running_peer) in network.peers().iter().enumerate() {
            if !running_peer.is_running() {
                return Err(eyre!(
                    "peer {} exited before all-peer convergence after healing peer {}",
                    running_peer_index,
                    peer.mnemonic()
                ));
            }
        }
        match collect_statuses(network, STATUS_POLL_TIMEOUT).await {
            Ok(statuses) => {
                let span = realistic_30tps_convergence_span_from_statuses(&statuses)?;
                if start_span.is_none() {
                    start_span = Some(span);
                }
                if realistic_30tps_statuses_are_converged(&statuses)? {
                    eprintln!(
                        "healed peer {} all-peer convergence: min_non_empty={}, max_non_empty={}, min_approved={}, max_approved={}",
                        peer.mnemonic(),
                        span.min_blocks_non_empty,
                        span.max_blocks_non_empty,
                        span.min_txs_approved,
                        span.max_txs_approved
                    );
                    return Ok(Realistic30TpsConvergenceWindow {
                        healed_peer_index: peer_index,
                        healed_fault,
                        started_ms,
                        ended_ms: unix_timestamp_ms(),
                        start_span,
                        end_span: span,
                    });
                }
                match last_seen {
                    Some(previous) => {
                        if let Some(current) =
                            realistic_30tps_convergence_progress_since(span, previous)
                        {
                            last_seen = Some(current);
                            last_progress = Instant::now();
                        }
                    }
                    None => {
                        last_seen = Some(span);
                        last_progress = Instant::now();
                    }
                }
                if last_log.elapsed() >= STATUS_LOG_INTERVAL {
                    eprintln!(
                        "waiting for healed peer {} all-peer convergence: min_non_empty={}, max_non_empty={}, min_approved={}, max_approved={}, max_block_lag={}, max_approved_lag={}, no_progress_for={:?}",
                        peer.mnemonic(),
                        span.min_blocks_non_empty,
                        span.max_blocks_non_empty,
                        span.min_txs_approved,
                        span.max_txs_approved,
                        REALISTIC_30TPS_ROTATING_FAULT_MAX_HEALTHY_BLOCK_LAG,
                        REALISTIC_30TPS_ROTATING_FAULT_MAX_HEALTHY_APPROVED_LAG,
                        last_progress.elapsed()
                    );
                    last_log = Instant::now();
                }
            }
            Err(err) => {
                if last_log.elapsed() >= STATUS_LOG_INTERVAL {
                    eprintln!(
                        "waiting for healed peer {} all-peer convergence status sample: {err:?}",
                        peer.mnemonic()
                    );
                    last_log = Instant::now();
                }
            }
        }
        if last_progress.elapsed() >= no_progress_timeout {
            return Err(eyre!(
                "peers did not make all-peer convergence progress for {:?} after healing peer {}: last_seen={:?}",
                no_progress_timeout,
                peer.mnemonic(),
                last_seen
            ));
        }
        if let Some(total_timeout) = total_timeout
            && started_at.elapsed() >= total_timeout
        {
            return Err(eyre!(
                "peers did not converge within {:?} after healing peer {}: last_seen={:?}",
                total_timeout,
                peer.mnemonic(),
                last_seen
            ));
        }
        sleep(Duration::from_millis(200)).await;
    }
}

async fn wait_for_realistic_post_heal_consensus_progress(
    network: &Network,
    peer_index: usize,
    timeout: Duration,
    final_target_approved: u64,
) -> Result<()> {
    let peer = network
        .peers()
        .get(peer_index)
        .ok_or_else(|| eyre!("peer index {peer_index} missing during post-heal progress wait"))?;
    let baseline_statuses = collect_statuses(network, STATUS_POLL_TIMEOUT)
        .await
        .wrap_err_with(|| {
            format!(
                "failed to collect all peer statuses before post-heal progress wait for peer {}",
                peer.mnemonic()
            )
        })?;
    let target = realistic_30tps_strict_progress_target_from_statuses(&baseline_statuses)?;
    let deadline = Instant::now() + timeout;
    let mut last_log = Instant::now()
        .checked_sub(STATUS_LOG_INTERVAL)
        .unwrap_or_else(Instant::now);
    loop {
        for (running_peer_index, running_peer) in network.peers().iter().enumerate() {
            if !running_peer.is_running() {
                return Err(eyre!(
                    "peer {} exited before post-heal consensus progress for peer {}",
                    running_peer_index,
                    peer.mnemonic()
                ));
            }
        }
        match collect_statuses(network, STATUS_POLL_TIMEOUT).await {
            Ok(statuses) => {
                let current = realistic_30tps_strict_progress_target_from_statuses(&statuses)?;
                if realistic_30tps_statuses_satisfy_post_heal_progress(
                    &statuses,
                    target,
                    final_target_approved,
                ) {
                    eprintln!(
                        "healed peer {} post-heal consensus progress: baseline_non_empty={}, current_min_non_empty={}, baseline_approved={}, current_min_approved={}",
                        peer.mnemonic(),
                        target.blocks_non_empty,
                        current.blocks_non_empty,
                        target.txs_approved,
                        current.txs_approved
                    );
                    return Ok(());
                }
                if last_log.elapsed() >= STATUS_LOG_INTERVAL {
                    eprintln!(
                        "waiting for healed peer {} post-heal consensus progress: current_min_non_empty={}, target_min_non_empty_gt={}, current_min_approved={}, target_min_approved_gt={}",
                        peer.mnemonic(),
                        current.blocks_non_empty,
                        target.blocks_non_empty,
                        current.txs_approved,
                        target.txs_approved
                    );
                    last_log = Instant::now();
                }
            }
            Err(err) => {
                if last_log.elapsed() >= STATUS_LOG_INTERVAL {
                    eprintln!(
                        "waiting for healed peer {} post-heal all-peer status sample: {err:?}",
                        peer.mnemonic()
                    );
                    last_log = Instant::now();
                }
            }
        }
        if Instant::now() >= deadline {
            return Err(eyre!(
                "peer {} did not reach post-heal consensus progress from {:?} within {:?}",
                peer.mnemonic(),
                target,
                timeout
            ));
        }
        sleep(Duration::from_millis(200)).await;
    }
}

fn realistic_30tps_validator_mask(peer_count: usize) -> i64 {
    if peer_count == 0 {
        0
    } else if peer_count >= 63 {
        i64::MAX
    } else {
        (1_i64 << peer_count) - 1
    }
}

fn realistic_fault_windows_have_no_overlap(windows: &[Realistic30TpsFaultWindow]) -> bool {
    let mut sorted: Vec<_> = windows.iter().collect();
    sorted.sort_by_key(|window| window.started_ms);
    let mut last_end = 0_u64;
    for window in sorted {
        if window.started_ms < last_end {
            return false;
        }
        last_end = window.ended_ms.unwrap_or(u64::MAX);
    }
    true
}

fn realistic_fault_windows_observed_all_kinds(
    windows: &[Realistic30TpsFaultWindow],
    fault_kinds: &[Realistic30TpsFaultKind],
) -> bool {
    fault_kinds
        .iter()
        .all(|kind| windows.iter().any(|window| window.fault == kind.as_str()))
}

fn realistic_strict_fault_windows_start_after_convergence(
    windows: &[Realistic30TpsFaultWindow],
    convergence_windows: &[Realistic30TpsConvergenceWindow],
) -> bool {
    if windows.len() <= 1 {
        return true;
    }
    windows.windows(2).all(|pair| {
        let previous = &pair[0];
        let next = &pair[1];
        convergence_windows
            .iter()
            .find(|window| {
                window.healed_peer_index == previous.peer_index
                    && window.healed_fault == previous.fault
                    && window.started_ms >= previous.started_ms
            })
            .is_some_and(|convergence| next.started_ms >= convergence.ended_ms)
    })
}

fn unix_timestamp_ms() -> u64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    u64::try_from(millis).unwrap_or(u64::MAX)
}

async fn run_realistic_30tps_localnet(
    consensus_mode: Realistic30TpsConsensusMode,
    test_name: &'static str,
    rotating_fault: Option<Realistic30TpsRotatingFaultConfig>,
) -> Result<()> {
    let _guard = localnet_smoke_guard().await;

    let duration_secs = env_or_default(
        "IROHA_REALISTIC_30TPS_DURATION_SECS",
        REALISTIC_30TPS_DURATION_SECS,
    );
    let target_tps = env_or_default(
        "IROHA_REALISTIC_30TPS_TARGET_TPS",
        REALISTIC_30TPS_TARGET_TPS,
    );
    let configured_target_blocks = env_or_default(
        "IROHA_REALISTIC_30TPS_TARGET_BLOCKS",
        REALISTIC_30TPS_TARGET_BLOCKS,
    );
    let block_time_ms = env_or_default(
        "IROHA_REALISTIC_30TPS_BLOCK_TIME_MS",
        REALISTIC_30TPS_BLOCK_TIME_MS,
    )
    .max(1);
    let commit_time_ms = env_or_default(
        "IROHA_REALISTIC_30TPS_COMMIT_TIME_MS",
        REALISTIC_30TPS_COMMIT_TIME_MS,
    )
    .max(block_time_ms);
    let stall_threshold = realistic_30tps_stall_threshold(rotating_fault.as_ref());
    let max_avg_secs_per_block = realistic_max_avg_secs_per_block(rotating_fault.is_some());
    let submit_parallelism = env_or_default_usize(
        "IROHA_REALISTIC_30TPS_PARALLELISM",
        REALISTIC_30TPS_SUBMIT_PARALLELISM,
    )
    .max(1);
    let queue_soft_limit = env_or_default(
        "IROHA_REALISTIC_30TPS_QUEUE_SOFT_LIMIT",
        realistic_default_queue_soft_limit(rotating_fault.is_some()),
    );
    let configured_transfer_accounts = env_or_default_usize(
        "IROHA_REALISTIC_30TPS_TRANSFER_ACCOUNTS",
        REALISTIC_30TPS_TRANSFER_ACCOUNTS,
    );
    let transfer_accounts = configured_transfer_accounts.max(2);
    let ram_lfe_email_accounts = env_or_default_usize(
        "IROHA_REALISTIC_30TPS_RAM_LFE_EMAIL_ACCOUNTS",
        configured_transfer_accounts,
    )
    .max(1);
    let transfer_max_amount = env_or_default(
        "IROHA_REALISTIC_30TPS_TRANSFER_MAX_AMOUNT",
        REALISTIC_30TPS_TRANSFER_MAX_AMOUNT,
    )
    .max(1);
    let block_max_txs = env_or_default(
        "IROHA_REALISTIC_30TPS_BLOCK_MAX_TXS",
        realistic_default_block_max_txs(rotating_fault.is_some()),
    );
    let rng_seed = env_or_default("IROHA_REALISTIC_30TPS_RNG_SEED", THROUGHPUT_RNG_SEED);
    let total_txs = duration_secs.saturating_mul(target_tps);
    let minimum_initial_balance = total_txs
        .saturating_mul(transfer_max_amount)
        .saturating_add(1);
    let transfer_initial_balance = env_or_default(
        "IROHA_REALISTIC_30TPS_TRANSFER_INITIAL_BALANCE",
        minimum_initial_balance,
    )
    .max(minimum_initial_balance);
    ensure!(
        total_txs > 0 && block_max_txs > 0,
        "realistic 30 TPS run requires a positive duration and TPS"
    );
    let target_blocks = realistic_target_blocks(configured_target_blocks, total_txs, block_max_txs);
    let load_kind = Realistic30TpsLoadKind::from_env()?;
    let rotating_fault_snapshots_enabled = rotating_fault.is_some();
    let (snapshot_mode, snapshot_create_every_ms) =
        realistic_30tps_snapshot_settings(rotating_fault_snapshots_enabled);
    let snapshot_create_every_config_ms = if rotating_fault_snapshots_enabled {
        snapshot_create_every_ms
    } else {
        600_000
    };
    let transfer_asset_definition_id = realistic_transfer_asset_definition_id();
    let transfer_load_accounts = if load_kind == Realistic30TpsLoadKind::Transfer {
        realistic_transfer_accounts(transfer_accounts, rng_seed)
    } else {
        Vec::new()
    };
    let ram_lfe_email_load_accounts = if load_kind == Realistic30TpsLoadKind::RamLfeEmail {
        realistic_ram_lfe_email_accounts(ram_lfe_email_accounts, rng_seed)
    } else {
        Vec::new()
    };
    let ram_lfe_email_resolver = checked_localnet_smoke_keypair(
        format!("integration_tests::realistic-ram-lfe-email-resolver::{rng_seed}").into_bytes(),
        Algorithm::Ed25519,
    );
    let ram_lfe_email_owner = (*REAL_GENESIS_ACCOUNT_ID).clone();
    let (ram_lfe_email_policy, ram_lfe_email_program_policy) =
        realistic_ram_lfe_email_policy_bundle(&ram_lfe_email_owner, &ram_lfe_email_resolver);
    let ram_lfe_email_policy_context = realistic_ram_lfe_email_policy_context(
        ram_lfe_email_policy.id.clone(),
        &ram_lfe_email_program_policy,
    )?;

    let previous_ttl = std::env::var_os("IROHA_TEST_CLIENT_TTL_MS");
    let client_ttl = Duration::from_secs(duration_secs.saturating_add(120));
    set_env_var(
        "IROHA_TEST_CLIENT_TTL_MS",
        client_ttl.as_millis().to_string(),
    );

    let builder = NetworkBuilder::new()
        .with_peers(REALISTIC_30TPS_PEERS)
        .with_auto_populated_trusted_peers()
        .with_real_genesis_keypair()
        .with_block_cadence(Duration::from_millis(block_time_ms))
        .with_genesis_instruction(SetParameter::new(Parameter::Block(
            BlockParameter::MaxTransactions(
                std::num::NonZeroU64::new(block_max_txs).expect("checked non-zero"),
            ),
        )));
    let mut builder = consensus_mode
        .select_in_genesis(builder)
        .with_config_layer(|layer| {
            let logger_level =
                std::env::var("IROHA_REALISTIC_30TPS_LOG_LEVEL").unwrap_or_else(|_| "WARN".into());
            let layer = layer
                .write(["logger", "level"], logger_level)
                .write(["network", "transaction_gossip_period_ms"], 20_i64)
                .write(["network", "transaction_gossip_size"], 64_i64)
                .write(["network", "max_frame_bytes_tx_gossip"], 65_536_i64)
                .write(["network", "transaction_gossip_public_target_cap"], 8_i64)
                .write(
                    ["network", "transaction_gossip_restricted_target_cap"],
                    8_i64,
                );
            write_public_gossip_fallback(layer);
            write_local_queue_caps(layer);
            layer
                .write(
                    ["sumeragi", "advanced", "worker", "parallel_ingress"],
                    false,
                )
                .write(
                    [
                        "sumeragi",
                        "advanced",
                        "worker",
                        "vote_burst_cap_with_payload_backlog",
                    ],
                    1_i64,
                );
            write_da_timeouts(layer, 1_i64, 1_i64, Some(100_i64));
            layer
                .write(
                    ["sumeragi", "block", "fast_finality_max_transactions"],
                    i64::try_from(block_max_txs).expect("realistic block max txs fits i64"),
                )
                .write(
                    ["sumeragi", "advanced", "pacing_governor", "min_factor_bps"],
                    10_000_i64,
                )
                .write(
                    ["sumeragi", "advanced", "pacing_governor", "max_factor_bps"],
                    10_000_i64,
                )
                .write(["nexus", "fusion", "floor_teu"], THROUGHPUT_LANE_TEU_FLOOR)
                .write(
                    ["nexus", "fusion", "exit_teu"],
                    THROUGHPUT_LANE_TEU_CAPACITY,
                );
            layer.write(["snapshot", "mode"], snapshot_mode).write(
                ["snapshot", "create_every_ms"],
                i64::try_from(snapshot_create_every_config_ms)
                    .expect("snapshot create interval fits i64"),
            );
            write_local_throughput_torii_limits(layer);
        });
    if consensus_mode.is_npos() {
        let mut npos = SumeragiNposParameters::default();
        npos.max_validators = 4;
        npos.epoch_length_blocks = std::num::NonZeroU64::new(3_600).unwrap();
        builder = builder.with_genesis_instruction(SetParameter::new(Parameter::Custom(
            npos.into_custom_parameter(),
        )));
    }
    match load_kind {
        Realistic30TpsLoadKind::Transfer => {
            builder = builder
                .with_genesis_instruction(Register::domain(Domain::new(
                    realistic_transfer_domain_id(),
                )))
                .with_genesis_instruction(Register::asset_definition(
                    AssetDefinition::numeric(transfer_asset_definition_id.clone())
                        .with_name("Realistic Transfer Coin".to_owned()),
                ));
            for account in &transfer_load_accounts {
                builder = builder
                    .with_genesis_instruction(Register::account(Account::new(account.id.clone())))
                    .with_genesis_instruction(Mint::asset_quantity(
                        transfer_initial_balance,
                        AssetId::new(transfer_asset_definition_id.clone(), account.id.clone()),
                    ));
            }
        }
        Realistic30TpsLoadKind::RamLfeEmail => {
            builder = builder
                .with_genesis_instruction(
                    Box::new(RegisterRamLfeProgramPolicy {
                        policy: ram_lfe_email_program_policy.clone(),
                    })
                    .into_instruction_box(),
                )
                .with_genesis_instruction(
                    Box::new(ActivateRamLfeProgramPolicy {
                        program_id: ram_lfe_email_program_policy.program_id.clone(),
                    })
                    .into_instruction_box(),
                )
                .with_genesis_instruction(RegisterIdentifierPolicy {
                    policy: ram_lfe_email_policy.clone(),
                })
                .with_genesis_instruction(ActivateIdentifierPolicy {
                    policy_id: ram_lfe_email_policy.id.clone(),
                });
            for account in &ram_lfe_email_load_accounts {
                builder = builder.with_genesis_instruction(Register::account(
                    Account::new(account.id.clone()).with_uaid(Some(account.uaid)),
                ));
            }
        }
    }

    let result: Result<()> = async {
        let Some(network) = sandbox::start_network_async_or_skip(builder, test_name).await?
        else {
            return Ok(());
        };

        let network_dir = network.env_dir().to_path_buf();
        let http = HttpClient::builder()
            .tls_built_in_root_certs(false)
            .build()
            .wrap_err("build local HTTP client for realistic throughput soak")?;
        let mut artifacts = ThroughputArtifacts::default();

        let run_result: Result<()> = async {
            wait_for_status_responses(&network, Duration::from_secs(30)).await?;
            if consensus_mode.is_npos() && load_kind == Realistic30TpsLoadKind::Transfer {
                fund_realistic_npos_transfer_fee_accounts(&network, &transfer_load_accounts)
                    .await
                    .wrap_err("failed to fund realistic NPoS transfer fee accounts")?;
            }
            let baseline_statuses = collect_statuses(&network, STATUS_POLL_TIMEOUT).await?;
            let baseline_summary =
                ThroughputStatusSummary::from_live_statuses(&baseline_statuses);
            let baseline_non_empty = baseline_summary.min_blocks_non_empty;
            let baseline_approved = baseline_summary.min_txs_approved;
            let target_non_empty = baseline_non_empty.saturating_add(target_blocks);
            let target_approved = baseline_approved.saturating_add(total_txs);
            artifacts.recipe = Some(ThroughputArtifactRecipe {
                peers: network.peers().len() as u64,
                block_time_ms,
                commit_time_ms,
                block_max_txs,
                warmup_blocks: 0,
                steady_blocks: target_blocks,
                total_blocks: target_blocks,
                warmup_txs: 0,
                steady_txs: total_txs,
                total_txs,
                submit_batch: target_tps,
                submit_parallelism: submit_parallelism as u64,
                queue_soft_limit,
                payload_bytes: if load_kind == Realistic30TpsLoadKind::RamLfeEmail {
                    realistic_ram_lfe_email_address(0, rng_seed).len() as u64
                } else {
                    0
                },
                load_kind: load_kind.as_str().to_owned(),
                transfer_accounts: if load_kind == Realistic30TpsLoadKind::Transfer {
                    transfer_accounts as u64
                } else {
                    0
                },
                transfer_initial_balance: if load_kind == Realistic30TpsLoadKind::Transfer {
                    transfer_initial_balance
                } else {
                    0
                },
                transfer_max_amount: if load_kind == Realistic30TpsLoadKind::Transfer {
                    transfer_max_amount
                } else {
                    0
                },
                ram_lfe_email_accounts: if load_kind == Realistic30TpsLoadKind::RamLfeEmail {
                    ram_lfe_email_accounts as u64
                } else {
                    0
                },
                ram_lfe_email_policy: if load_kind == Realistic30TpsLoadKind::RamLfeEmail {
                    ram_lfe_email_policy.id.to_string()
                } else {
                    String::new()
                },
                ram_lfe_program: if load_kind == Realistic30TpsLoadKind::RamLfeEmail {
                    ram_lfe_email_program_policy.program_id.to_string()
                } else {
                    String::new()
                },
                rng_seed,
                snapshot_mode: snapshot_mode.to_owned(),
                snapshot_create_every_ms,
                rbc_encoding: "plain".to_owned(),
                rbc_data_shards: 0,
                rbc_parity_shards: 0,
            });

            let mut fault_controller = if let Some(config) = rotating_fault {
                let mut controller = Realistic30TpsRotatingFaultController::new(
                    &network,
                    config,
                    target_approved,
                );
                controller
                    .start(&network)
                    .await
                    .wrap_err("failed to start rotating Byzantine peer controller")?;
                artifacts.fault_windows = controller.fault_windows().to_vec();
                Some(controller)
            } else {
                None
            };

            let submitted_counter = Arc::new(AtomicU64::new(0));
            let submitted_for_task = Arc::clone(&submitted_counter);
            let submit_accept_quorum = realistic_submit_accept_quorum(
                network.peers().len(),
                if fault_controller.is_some() {
                    REALISTIC_30TPS_ROTATING_FAULT_TOLERATED_PEERS
                } else {
                    0
                },
            );
            let submit_handle = match load_kind {
                Realistic30TpsLoadKind::Transfer => {
                    let submit_accounts: Vec<_> = transfer_load_accounts
                        .iter()
                        .enumerate()
                        .map(|(index, account)| {
                            let peer_count = network.peers().len();
                            TransferSubmitAccount {
                                id: account.id.clone(),
                                clients: (0..peer_count)
                                    .map(|offset| {
                                        let peer = &network.peers()[(index + offset) % peer_count];
                                        peer.client_for(
                                            &account.id,
                                            account.key_pair.private_key().clone(),
                                        )
                                    })
                                    .collect(),
                            }
                        })
                        .collect();
                    tokio::spawn(submit_transfers_paced(
                        total_txs,
                        target_tps,
                        submit_accounts,
                        transfer_asset_definition_id.clone(),
                        transfer_max_amount,
                        rng_seed,
                        submit_parallelism,
                        submit_accept_quorum,
                        submitted_for_task,
                    ))
                }
                Realistic30TpsLoadKind::RamLfeEmail => {
                    // ClaimIdentifier accepts the policy owner as authority; using it here keeps
                    // the generated UAID-bearing accounts from needing space-directory lane
                    // bindings in this local soak harness.
                    let policy_owner_private_key =
                        REAL_GENESIS_ACCOUNT_KEYPAIR.private_key().clone();
                    let submit_accounts: Vec<_> = ram_lfe_email_load_accounts
                        .iter()
                        .enumerate()
                        .map(|(index, account)| {
                            let peer_count = network.peers().len();
                            RamLfeEmailSubmitAccount {
                                id: account.id.clone(),
                                clients: (0..peer_count)
                                    .map(|offset| {
                                        let peer = &network.peers()[(index + offset) % peer_count];
                                        peer.client_for(
                                            &ram_lfe_email_owner,
                                            policy_owner_private_key.clone(),
                                        )
                                    })
                                    .collect(),
                                uaid: account.uaid,
                            }
                        })
                        .collect();
                    tokio::spawn(submit_ram_lfe_emails_paced(
                        total_txs,
                        target_tps,
                        submit_accounts,
                        ram_lfe_email_policy_context.clone(),
                        ram_lfe_email_resolver.clone(),
                        rng_seed,
                        submit_parallelism,
                        submit_accept_quorum,
                        submitted_for_task,
                    ))
                }
            };

            eprintln!(
                "realistic localnet recipe: peers={}, target_tps={}, duration_secs={}, total_txs={}, target_non_empty_delta={}, block_time_ms={}, commit_time_ms={}, block_max_txs={}, load_kind={}, transfer_accounts={}, transfer_initial_balance={}, transfer_max_amount={}, ram_lfe_email_accounts={}, ram_lfe_email_policy={}, ram_lfe_program={}, submit_parallelism={}, submit_accept_quorum={}, queue_soft_limit={}, snapshot_mode={}, snapshot_create_every_ms={}, stall_threshold={:?}, max_avg_secs_per_block={max_avg_secs_per_block:.3}, baseline_non_empty={}, baseline_approved={}",
                network.peers().len(),
                target_tps,
                duration_secs,
                total_txs,
                target_blocks,
                block_time_ms,
                commit_time_ms,
                block_max_txs,
                load_kind.as_str(),
                if load_kind == Realistic30TpsLoadKind::Transfer {
                    transfer_accounts
                } else {
                    0
                },
                if load_kind == Realistic30TpsLoadKind::Transfer {
                    transfer_initial_balance
                } else {
                    0
                },
                if load_kind == Realistic30TpsLoadKind::Transfer {
                    transfer_max_amount
                } else {
                    0
                },
                if load_kind == Realistic30TpsLoadKind::RamLfeEmail {
                    ram_lfe_email_accounts
                } else {
                    0
                },
                ram_lfe_email_policy.id,
                ram_lfe_email_program_policy.program_id,
                submit_parallelism,
                submit_accept_quorum,
                queue_soft_limit,
                snapshot_mode,
                snapshot_create_every_ms,
                stall_threshold,
                baseline_non_empty,
                baseline_approved,
            );
            if let Some(controller) = fault_controller.as_ref() {
                eprintln!(
                    "realistic localnet rotating Byzantine recipe: rotate_interval={:?}, recovery_bound={:?}, strict_rotation_convergence={}, convergence_total_bound={:?}, fault_kinds={:?}, initial_fault_windows={:?}",
                    controller.config.rotate_interval,
                    controller.config.recovery_bound,
                    controller.config.strict_rotation_convergence,
                    controller.config.convergence_total_bound,
                    controller.config.fault_kinds,
                    controller.fault_windows()
                );
            }

            artifacts.samples.clear();
            let mut last_progress = Instant::now();
            let mut last_min_non_empty = baseline_non_empty;
            let mut last_min_approved = baseline_approved;
            let mut last_snapshot: Vec<StatusSnapshot> = Vec::new();
            let mut last_log = Instant::now()
                .checked_sub(REALISTIC_30TPS_PROGRESS_LOG_INTERVAL)
                .unwrap_or_else(Instant::now);
            let run_start = Instant::now();
            let tolerated_progress_lagging = usize::from(fault_controller.is_some());

            loop {
                if let Some(controller) = fault_controller.as_mut() {
                    match controller.rotate_if_due(&network).await {
                        Ok(_) => {
                            sync_realistic_fault_artifacts(controller, &mut artifacts);
                        }
                        Err(err) => {
                            sync_realistic_fault_artifacts(controller, &mut artifacts);
                            submit_handle.abort();
                            let _ = submit_handle.await;
                            if let Err(heal_err) = controller.stop_and_heal(&network).await {
                                eprintln!(
                                    "failed to heal rotating Byzantine peer after load rotation error: {heal_err:?}"
                                );
                            }
                            sync_realistic_fault_artifacts(controller, &mut artifacts);
                            return Err(err.wrap_err(
                                "rotating Byzantine peer controller failed during load",
                            ));
                        }
                    };
                    sync_realistic_fault_artifacts(controller, &mut artifacts);
                }
                match collect_realistic_statuses(
                    &network,
                    STATUS_POLL_TIMEOUT,
                    fault_controller.is_some(),
                )
                .await
                {
                    Ok(statuses) => {
                        let status_snapshots: Vec<StatusSnapshot> =
                            status_snapshots(&statuses);
                        let progress_summary =
                            ThroughputStatusSummary::from_statuses_tolerating_lagging(
                                &status_snapshots,
                                tolerated_progress_lagging,
                            );
                        let min_non_empty = progress_summary.min_blocks_non_empty;
                        let max_non_empty = progress_summary.max_blocks_non_empty;
                        let min_approved = progress_summary.min_txs_approved;
                        let max_queue = progress_summary.max_queue_size;
                        if min_non_empty > last_min_non_empty || min_approved > last_min_approved {
                            last_min_non_empty = min_non_empty;
                            last_min_approved = min_approved;
                            last_progress = Instant::now();
                        }
                        let sumeragi_snapshots = match collect_sumeragi_statuses(
                            &network,
                            STATUS_POLL_TIMEOUT,
                        )
                        .await
                        {
                            Ok(sumeragi) => sumeragi_snapshots(&sumeragi),
                            Err(err) => {
                                eprintln!("sumeragi status sample failed: {err:?}");
                                Vec::new()
                            }
                        };
                        let timestamp_ms = unix_timestamp_ms();
                        artifacts.samples.push(ThroughputSample {
                            phase: Some("load".to_owned()),
                            timestamp_ms,
                            statuses: status_snapshots.clone(),
                            sumeragi: sumeragi_snapshots,
                        });
                        last_snapshot = status_snapshots;

                        if last_log.elapsed() >= REALISTIC_30TPS_PROGRESS_LOG_INTERVAL {
                            eprintln!(
                                "realistic localnet progress elapsed={:?} submitted={} target_non_empty={} min_non_empty={} max_non_empty={} min_approved={} target_approved={} max_queue={}: {:?}",
                                run_start.elapsed(),
                                submitted_counter.load(AtomicOrdering::Relaxed),
                                target_non_empty,
                                min_non_empty,
                                max_non_empty,
                                min_approved,
                                target_approved,
                                max_queue,
                                last_snapshot,
                            );
                            last_log = Instant::now();
                        }
                    }
                    Err(err) => {
                        if last_log.elapsed() >= REALISTIC_30TPS_PROGRESS_LOG_INTERVAL {
                            eprintln!("realistic localnet status poll failed: {err:?}");
                            last_log = Instant::now();
                        }
                    }
                }

                if submit_handle.is_finished() {
                    break;
                }
                if last_progress.elapsed() >= stall_threshold {
                    submit_handle.abort();
                    let _ = submit_handle.await;
                    if let Some(controller) = fault_controller.as_mut() {
                        if let Err(err) = controller.stop_and_heal(&network).await {
                            eprintln!(
                                "failed to heal rotating Byzantine peer after load stall: {err:?}"
                            );
                        }
                        sync_realistic_fault_artifacts(controller, &mut artifacts);
                    }
                    let elapsed = run_start.elapsed();
                    let submitted = submitted_counter.load(AtomicOrdering::Relaxed);
                    let produced_blocks = last_min_non_empty.saturating_sub(baseline_non_empty);
                    let status_summary =
                        ThroughputStatusSummary::from_statuses_tolerating_lagging(
                            &last_snapshot,
                            tolerated_progress_lagging,
                        );
                    artifacts.realistic = Some(realistic_artifact_summary(
                        baseline_non_empty,
                        baseline_approved,
                        target_non_empty,
                        target_approved,
                        submitted,
                        elapsed,
                        elapsed,
                        elapsed,
                        status_summary.clone(),
                        status_summary,
                        produced_blocks,
                        produced_blocks,
                        &artifacts.samples,
                    ));
                    return Err(eyre!(
                        "realistic localnet stalled for {:?}: elapsed={:?}, submitted={}, last_min_non_empty={}, last_min_approved={}, last_snapshot={last_snapshot:?}",
                        stall_threshold,
                        run_start.elapsed(),
                        submitted_counter.load(AtomicOrdering::Relaxed),
                        last_min_non_empty,
                        last_min_approved,
                    ));
                }
                sleep(REALISTIC_30TPS_SAMPLE_INTERVAL).await;
            }

            let submit_elapsed = submit_handle
                .await
                .wrap_err("paced submit task join failed")??;
            let load_end_elapsed = run_start.elapsed();
            let load_end_statuses =
                collect_realistic_statuses(&network, STATUS_POLL_TIMEOUT, fault_controller.is_some())
                    .await?;
            let load_end_snapshots: Vec<StatusSnapshot> = status_snapshots(&load_end_statuses);
            let load_end_summary = ThroughputStatusSummary::from_statuses_tolerating_lagging(
                &load_end_snapshots,
                tolerated_progress_lagging,
            );
            let load_end_min_non_empty = load_end_summary.min_blocks_non_empty;
            let load_end_produced_blocks =
                load_end_min_non_empty.saturating_sub(baseline_non_empty);
            let max_load_queue_size = max_queue_size_for_phase(&artifacts.samples, "load");
            let mut after_statuses = load_end_statuses;
            let mut drain_last_progress = Instant::now();
            let mut drain_progress_summary = load_end_summary.clone();
            let mut drain_last_min_approved = drain_progress_summary.min_txs_approved;
            let mut drain_last_max_queue = drain_progress_summary.max_queue_size;
            while drain_last_min_approved < target_approved {
                if let Some(controller) = fault_controller.as_mut() {
                    match controller.rotate_if_due(&network).await {
                        Ok(_) => {
                            sync_realistic_fault_artifacts(controller, &mut artifacts);
                        }
                        Err(err) => {
                            sync_realistic_fault_artifacts(controller, &mut artifacts);
                            if let Err(heal_err) = controller.stop_and_heal(&network).await {
                                eprintln!(
                                    "failed to heal rotating Byzantine peer after drain rotation error: {heal_err:?}"
                                );
                            }
                            sync_realistic_fault_artifacts(controller, &mut artifacts);
                            return Err(err.wrap_err(
                                "rotating Byzantine peer controller failed during drain",
                            ));
                        }
                    };
                    sync_realistic_fault_artifacts(controller, &mut artifacts);
                }
                sleep(REALISTIC_30TPS_SAMPLE_INTERVAL).await;
                after_statuses = collect_realistic_statuses(
                    &network,
                    STATUS_POLL_TIMEOUT,
                    fault_controller.is_some(),
                )
                .await?;
                let status_snapshots: Vec<StatusSnapshot> =
                    status_snapshots(&after_statuses);
                drain_progress_summary =
                    ThroughputStatusSummary::from_statuses_tolerating_lagging(
                        &status_snapshots,
                        tolerated_progress_lagging,
                    );
                let sumeragi_snapshots = match collect_sumeragi_statuses(
                    &network,
                    STATUS_POLL_TIMEOUT,
                )
                .await
                {
                    Ok(sumeragi) => sumeragi_snapshots(&sumeragi),
                    Err(err) => {
                        eprintln!("sumeragi status drain sample failed: {err:?}");
                        Vec::new()
                    }
                };
                let timestamp_ms = unix_timestamp_ms();
                artifacts.samples.push(ThroughputSample {
                    phase: Some("drain".to_owned()),
                    timestamp_ms,
                    statuses: status_snapshots.clone(),
                    sumeragi: sumeragi_snapshots,
                });
                let min_approved = drain_progress_summary.min_txs_approved;
                let max_queue = drain_progress_summary.max_queue_size;
                if min_approved > drain_last_min_approved || max_queue < drain_last_max_queue {
                    drain_last_min_approved = min_approved;
                    drain_last_max_queue = max_queue;
                    drain_last_progress = Instant::now();
                }
                if drain_last_progress.elapsed() >= stall_threshold {
                    let final_summary =
                        ThroughputStatusSummary::from_statuses_tolerating_lagging(
                            &status_snapshots,
                            tolerated_progress_lagging,
                        );
                    let produced_blocks = final_summary
                        .min_blocks_non_empty
                        .saturating_sub(baseline_non_empty);
                    artifacts.realistic = Some(realistic_artifact_summary(
                        baseline_non_empty,
                        baseline_approved,
                        target_non_empty,
                        target_approved,
                        submitted_counter.load(AtomicOrdering::Relaxed),
                        submit_elapsed,
                        load_end_elapsed,
                        run_start.elapsed(),
                        load_end_summary.clone(),
                        final_summary,
                        load_end_produced_blocks,
                        produced_blocks,
                        &artifacts.samples,
                    ));
                    if let Some(controller) = fault_controller.as_mut() {
                        if let Err(err) = controller.stop_and_heal(&network).await {
                            eprintln!(
                                "failed to heal rotating Byzantine peer after drain stall: {err:?}"
                            );
                        }
                        sync_realistic_fault_artifacts(controller, &mut artifacts);
                    }
                    return Err(eyre!(
                        "realistic localnet stalled while draining after load for {:?}: load_elapsed={:?}, submitted={}, min_approved={}, target_approved={}, max_queue={}, last_statuses={after_statuses:?}",
                        stall_threshold,
                        load_end_elapsed,
                        submitted_counter.load(AtomicOrdering::Relaxed),
                        drain_last_min_approved,
                        target_approved,
                        drain_last_max_queue,
                    ));
                }
            }
            if let Some(controller) = fault_controller.as_mut() {
                controller
                    .stop_and_heal(&network)
                    .await
                    .wrap_err("failed to heal final rotating Byzantine peer")?;
                sync_realistic_fault_artifacts(controller, &mut artifacts);
                wait_for_min_txs_approved(&network, target_approved, Duration::from_secs(60))
                    .await
                    .wrap_err("healed network did not preserve approved transaction convergence")?;
                after_statuses = collect_statuses(&network, STATUS_POLL_TIMEOUT).await?;
            }
            let after_summary = ThroughputStatusSummary::from_live_statuses(&after_statuses);
            let min_non_empty = after_summary.min_blocks_non_empty;
            let min_approved = after_summary.min_txs_approved;
            let max_rejected = after_summary.max_txs_rejected;
            let produced_blocks = min_non_empty.saturating_sub(baseline_non_empty);
            let load_avg_secs_per_block =
                seconds_per_block(load_end_elapsed, load_end_produced_blocks);
            let avg_secs_per_block = seconds_per_block(run_start.elapsed(), produced_blocks);

            if let Ok(after_metrics) =
                collect_metrics_snapshots(&network, &http, THROUGHPUT_METRICS_TIMEOUT).await
            {
                artifacts.after_metrics = after_metrics;
            }
            let final_snapshots: Vec<StatusSnapshot> =
                status_snapshots(&after_statuses);
            let final_summary = ThroughputStatusSummary::from_statuses(&final_snapshots);
            let total_elapsed = run_start.elapsed();
            let submitted = submitted_counter.load(AtomicOrdering::Relaxed);
            artifacts.realistic = Some(realistic_artifact_summary(
                baseline_non_empty,
                baseline_approved,
                target_non_empty,
                target_approved,
                submitted,
                submit_elapsed,
                load_end_elapsed,
                total_elapsed,
                load_end_summary.clone(),
                final_summary.clone(),
                load_end_produced_blocks,
                produced_blocks,
                &artifacts.samples,
            ));
            eprintln!(
                "realistic localnet summary: load_elapsed={:?}, elapsed={:?}, submit_elapsed={:?}, submitted={}, load_end_produced_blocks={}, produced_blocks={}, min_non_empty={}, target_non_empty={}, final_min_non_empty={}, min_approved={}, target_approved={}, max_rejected={}, load_avg_secs_per_block={load_avg_secs_per_block:.3}, avg_secs_per_block={avg_secs_per_block:.3}",
                load_end_elapsed,
                run_start.elapsed(),
                submit_elapsed,
                submitted_counter.load(AtomicOrdering::Relaxed),
                load_end_produced_blocks,
                produced_blocks,
                load_end_min_non_empty,
                target_non_empty,
                min_non_empty,
                min_approved,
                target_approved,
                max_rejected,
            );
            ensure!(
                load_end_produced_blocks >= target_blocks,
                "realistic 30 TPS load did not keep up with submitted TPS: produced {load_end_produced_blocks} non-empty blocks during load, target {target_blocks}, block_max_txs={block_max_txs}, load_elapsed={load_end_elapsed:?}"
            );
            ensure!(
                max_load_queue_size <= queue_soft_limit,
                "realistic 30 TPS queue exceeded soft limit during load: max_queue_size={max_load_queue_size}, queue_soft_limit={queue_soft_limit}, load_committed_tps={:.3}, submitted_tps={:.3}",
                rate_per_second(
                    load_end_summary
                        .min_txs_approved
                        .saturating_sub(baseline_approved),
                    load_end_elapsed,
                ),
                rate_per_second(submitted, submit_elapsed),
            );
            ensure!(
                min_non_empty >= target_non_empty,
                "expected at least {target_blocks} final non-empty blocks for {duration_secs}s at {target_tps} TPS; produced {produced_blocks} (baseline={baseline_non_empty}, load_end_min_non_empty={load_end_min_non_empty}, final_min_non_empty={min_non_empty})"
            );
            ensure!(
                load_avg_secs_per_block <= max_avg_secs_per_block,
                "average block interval during load exceeded {max_avg_secs_per_block:.3}s: load_avg_secs_per_block={load_avg_secs_per_block:.3}, load_end_produced_blocks={load_end_produced_blocks}, load_elapsed={load_end_elapsed:?}"
            );
            ensure!(
                min_approved >= target_approved,
                "not all submitted transactions were approved: min_approved={min_approved}, target_approved={target_approved}, submitted={}",
                submitted_counter.load(AtomicOrdering::Relaxed)
            );
            ensure!(
                max_rejected == 0,
                "transactions were rejected during realistic localnet run: max_rejected={max_rejected}"
            );
            match load_kind {
                Realistic30TpsLoadKind::Transfer => {
                    verify_realistic_transfer_balances(
                        &network.client(),
                        &transfer_asset_definition_id,
                        &transfer_load_accounts,
                        total_txs,
                        transfer_initial_balance,
                        transfer_max_amount,
                        rng_seed,
                    )
                    .wrap_err("realistic transfer balances did not match submitted random graph")?;
                }
                Realistic30TpsLoadKind::RamLfeEmail => {
                    verify_realistic_ram_lfe_email_claim_counts(
                        &network.client(),
                        &ram_lfe_email_load_accounts,
                        total_txs,
                        rng_seed,
                    )
                    .wrap_err("realistic RAM-LFE email claim counts did not match submitted route")?;
                }
            }
            Ok(())
        }
        .await;

        if let Err(err) = &run_result {
            artifacts.error = Some(err.to_string());
        }
        persist_throughput_artifacts(&network, &network_dir, &artifacts);

        network.shutdown().await;
        run_result
    }
    .await;

    finish_client_ttl_run(result, previous_ttl, test_name)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[allow(clippy::too_many_lines)]
async fn permissioned_localnet_produces_blocks_within_bound() -> Result<()> {
    let _guard = localnet_smoke_guard().await;

    let builder = permissioned_smoke_builder(SMOKE_PIPELINE_TIME).with_config_layer(|layer| {
        let layer = layer.write(["network", "transaction_gossip_period_ms"], 200_i64);
        write_public_gossip_fallback(layer);
        write_pacemaker_limits(layer, 2_000_i64);
    });

    let Some(network) = sandbox::start_network_async_or_skip(
        builder,
        stringify!(permissioned_localnet_produces_blocks_within_bound),
    )
    .await?
    else {
        ensure!(
            !fail_on_sandbox_skip(),
            "sandboxed skip surfaced and {} is enabled",
            FAIL_ON_SANDBOX_SKIP_ENV
        );
        return Ok(());
    };

    let result: Result<()> = async {
        let (baseline_height, warmup_statuses) =
            warmup_localnet(&network, SOAK_STATUS_POLL_TIMEOUT).await?;
        let baseline_view_changes: Vec<u64> = warmup_statuses
            .iter()
            .map(|status| status.view_changes.into())
            .collect();
        let peer_count = network.peers().len();
        let fault_tolerance = peer_count.saturating_sub(1) / 3;
        let max_extra_view_changes = u64::try_from(fault_tolerance.saturating_add(2))
            .unwrap_or(u64::MAX);

        ensure!(!network.peers().is_empty(), "network must have at least one peer");
        for peer in network.peers() {
            let message = format!("localnet bounded block {}", peer.mnemonic());
            peer.client()
                .submit::<InstructionBox>(Log::new(Level::INFO, message).into(), FeePaymentIntent::authority(Vec::new(), None))
                .wrap_err_with(|| {
                    format!("failed to submit log instruction to {}", peer.mnemonic())
                })?;
        }

        let target_height = baseline_height.saturating_add(1);
        let start = Instant::now();
        wait_for_converged_height(&network, target_height, Duration::from_secs(45)).await?;
        let elapsed = start.elapsed();
        ensure!(
            elapsed <= Duration::from_secs(15),
            "block production exceeded bound: elapsed={:?}",
            elapsed
        );

        let after_statuses = collect_statuses(&network, STATUS_POLL_TIMEOUT).await?;
        ensure!(
            after_statuses
                .iter()
                .all(|status| status.blocks >= target_height),
            "not all peers reached target height {target_height}: {after_statuses:?}"
        );
        for (idx, status) in after_statuses.iter().enumerate() {
            let before = baseline_view_changes.get(idx).copied().unwrap_or_default();
            ensure!(
                u64::from(status.view_changes) <= before.saturating_add(max_extra_view_changes),
                "peer {idx} experienced repeated view changes: before={before}, after={}, max_extra={max_extra_view_changes}",
                status.view_changes,
            );
        }
        let min_view_changes = after_statuses
            .iter()
            .map(|status| u64::from(status.view_changes))
            .min()
            .unwrap_or_default();
        let max_view_changes = after_statuses
            .iter()
            .map(|status| u64::from(status.view_changes))
            .max()
            .unwrap_or_default();
        ensure!(
            max_view_changes.saturating_sub(min_view_changes) <= max_extra_view_changes,
            "view_change counters diverged across peers: {after_statuses:?}"
        );

        network.shutdown().await;
        Ok(())
    }
    .await;

    if sandbox::handle_result(
        result,
        stringify!(permissioned_localnet_produces_blocks_within_bound),
    )?
    .is_none()
    {
        return Ok(());
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sumeragi_status_json_endpoint_decodes_to_wire_end_to_end() -> Result<()> {
    let _guard = localnet_smoke_guard().await;

    let mut lane_universal = Table::new();
    lane_universal.insert("index".into(), TomlValue::Integer(0));
    lane_universal.insert(
        "alias".into(),
        TomlValue::String("lane-universal".to_owned()),
    );
    lane_universal.insert(
        "dataspace".into(),
        TomlValue::String("universal".to_owned()),
    );
    lane_universal.insert("visibility".into(), TomlValue::String("public".to_owned()));
    lane_universal.insert("metadata".into(), TomlValue::Table(Table::new()));

    let mut lane_alice = Table::new();
    lane_alice.insert("index".into(), TomlValue::Integer(1));
    lane_alice.insert("alias".into(), TomlValue::String("lane-alice".to_owned()));
    lane_alice.insert("dataspace".into(), TomlValue::String("ds1".to_owned()));
    lane_alice.insert("visibility".into(), TomlValue::String("public".to_owned()));
    lane_alice.insert("metadata".into(), TomlValue::Table(Table::new()));

    let mut lane_bob = Table::new();
    lane_bob.insert("index".into(), TomlValue::Integer(2));
    lane_bob.insert("alias".into(), TomlValue::String("lane-bob".to_owned()));
    lane_bob.insert("dataspace".into(), TomlValue::String("ds2".to_owned()));
    lane_bob.insert("visibility".into(), TomlValue::String("public".to_owned()));
    lane_bob.insert("metadata".into(), TomlValue::Table(Table::new()));

    let mut ds_universal = Table::new();
    ds_universal.insert("alias".into(), TomlValue::String("universal".to_owned()));
    ds_universal.insert("id".into(), TomlValue::Integer(0));
    ds_universal.insert(
        "description".into(),
        TomlValue::String("default dataspace".to_owned()),
    );
    ds_universal.insert("fault_tolerance".into(), TomlValue::Integer(1));

    let mut ds1 = Table::new();
    ds1.insert("alias".into(), TomlValue::String("ds1".to_owned()));
    ds1.insert("id".into(), TomlValue::Integer(1));
    ds1.insert(
        "manifest_hash".into(),
        TomlValue::String(
            "0100000000000000000000000000000000000000000000000000000000000000".to_owned(),
        ),
    );
    ds1.insert(
        "description".into(),
        TomlValue::String("alice route dataspace".to_owned()),
    );
    ds1.insert("fault_tolerance".into(), TomlValue::Integer(1));

    let mut ds2 = Table::new();
    ds2.insert("alias".into(), TomlValue::String("ds2".to_owned()));
    ds2.insert("id".into(), TomlValue::Integer(2));
    ds2.insert(
        "manifest_hash".into(),
        TomlValue::String(
            "0200000000000000000000000000000000000000000000000000000000000000".to_owned(),
        ),
    );
    ds2.insert(
        "description".into(),
        TomlValue::String("bob route dataspace".to_owned()),
    );
    ds2.insert("fault_tolerance".into(), TomlValue::Integer(1));

    let mut matcher_alice = Table::new();
    matcher_alice.insert("account".into(), TomlValue::String(ALICE_ID.to_string()));
    let mut rule_alice = Table::new();
    rule_alice.insert("lane".into(), TomlValue::Integer(1));
    rule_alice.insert("dataspace".into(), TomlValue::String("ds1".to_owned()));
    rule_alice.insert("matcher".into(), TomlValue::Table(matcher_alice));

    let mut matcher_bob = Table::new();
    matcher_bob.insert("account".into(), TomlValue::String(BOB_ID.to_string()));
    let mut rule_bob = Table::new();
    rule_bob.insert("lane".into(), TomlValue::Integer(2));
    rule_bob.insert("dataspace".into(), TomlValue::String("ds2".to_owned()));
    rule_bob.insert("matcher".into(), TomlValue::Table(matcher_bob));

    let mut policy = Table::new();
    policy.insert("default_lane".into(), TomlValue::Integer(0));
    policy.insert(
        "default_dataspace".into(),
        TomlValue::String("universal".to_owned()),
    );
    policy.insert(
        "rules".into(),
        TomlValue::Array(vec![
            TomlValue::Table(rule_alice),
            TomlValue::Table(rule_bob),
        ]),
    );
    let gas_account_str = route_bootstrap_gas_account_id()
        .canonical_i105()
        .expect("canonical I105 bootstrap gas account literal");
    let stake_asset_id_literal = route_stake_asset_definition_id().to_string();
    let fee_asset_id_literal = route_fee_asset_definition_id().to_string();

    let mut npos = SumeragiNposParameters::default();
    npos.max_validators = 4;
    npos.epoch_length_blocks = std::num::NonZeroU64::new(3_600).unwrap();
    npos.vrf_commit_window_blocks = 100;
    npos.vrf_reveal_window_blocks = 40;
    let builder = NetworkBuilder::new()
        .with_peers(4)
        .with_auto_populated_trusted_peers()
        .without_npos_genesis_bootstrap()
        .with_genesis_block(|topology, topology_entries| {
            let post_topology =
                route_multilane_genesis_post_topology_transactions(topology.as_ref());
            let mut genesis = genesis_factory_with_post_topology(
                Vec::new(),
                post_topology,
                topology,
                topology_entries,
            );
            genesis
                .0
                .set_da_proof_policies(Some(route_multilane_da_proof_policy_bundle()));
            genesis
        })
        .with_block_cadence(SMOKE_PIPELINE_TIME)
        .with_npos_consensus()
        .with_genesis_instruction(SetParameter::new(Parameter::Custom(
            npos.into_custom_parameter(),
        )))
        .with_config_layer(move |layer| {
            layer
                .write(["nexus", "enabled"], true)
                .write(["nexus", "lane_count"], 3_i64)
                .write(
                    ["nexus", "lane_catalog"],
                    TomlValue::Array(vec![
                        TomlValue::Table(lane_universal.clone()),
                        TomlValue::Table(lane_alice.clone()),
                        TomlValue::Table(lane_bob.clone()),
                    ]),
                )
                .write(
                    ["nexus", "dataspace_catalog"],
                    TomlValue::Array(vec![
                        TomlValue::Table(ds_universal.clone()),
                        TomlValue::Table(ds1.clone()),
                        TomlValue::Table(ds2.clone()),
                    ]),
                )
                .write(
                    ["nexus", "routing_policy"],
                    TomlValue::Table(policy.clone()),
                )
                .write(
                    ["nexus", "fees", "fee_asset_id"],
                    fee_asset_id_literal.clone(),
                )
                .write(
                    ["nexus", "staking", "stake_asset_id"],
                    stake_asset_id_literal.clone(),
                )
                .write(
                    ["nexus", "staking", "stake_escrow_account_id"],
                    gas_account_str.clone(),
                )
                .write(
                    ["nexus", "staking", "slash_sink_account_id"],
                    gas_account_str.clone(),
                )
                .write(
                    ["nexus", "staking", "restricted_validator_mode"],
                    "stake_elected",
                )
                .write(
                    ["nexus", "staking", "public_validator_mode"],
                    "stake_elected",
                )
                .write(["nexus", "staking", "max_validators"], 4_i64);
        });

    let Some(network) = sandbox::start_network_async_or_skip(
        builder,
        stringify!(sumeragi_status_json_endpoint_decodes_to_wire_end_to_end),
    )
    .await?
    else {
        ensure!(
            !fail_on_sandbox_skip(),
            "sandbox denied localnet startup and {} is enabled",
            FAIL_ON_SANDBOX_SKIP_ENV
        );
        return Ok(());
    };

    let result: Result<()> = async {
        wait_for_status_responses(&network, Duration::from_secs(30)).await?;
        network.client().submit::<InstructionBox>(
            Log::new(Level::INFO, "status endpoint bootstrap tick".to_owned()).into(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )?;
        let warmup_statuses =
            wait_for_height_quorum_with_bounded_lag(&network, 2, Duration::from_secs(45)).await?;
        let peer = network
            .peers()
            .first()
            .cloned()
            .ok_or_else(|| eyre!("network started without peers"))?;

        let before_height = quorum_low_watermark_height(
            &warmup_statuses,
            tolerated_lagging_peers(network.peers().len()),
        );
        let alice_client = peer.client_for(&ALICE_ID, ALICE_KEYPAIR.private_key().clone());
        let bob_client = peer.client_for(&BOB_ID, BOB_KEYPAIR.private_key().clone());
        let alice_probe_submitted = submit_route_probe_with_retry(
            &alice_client,
            "cross-lane route probe alice",
            ROUTE_BINDING_TIMEOUT,
            "submit cross-lane route probe from alice",
        )
        .await?;
        let bob_probe_submitted = submit_route_probe_with_retry(
            &bob_client,
            "cross-lane route probe bob",
            ROUTE_BINDING_TIMEOUT,
            "submit cross-lane route probe from bob",
        )
        .await?;
        if alice_probe_submitted || bob_probe_submitted {
            wait_for_height_quorum_with_bounded_lag(
                &network,
                before_height.saturating_add(1),
                Duration::from_secs(45),
            )
            .await?;

            let routing_deadline = Instant::now() + Duration::from_secs(45);
            let mut observed_cross_lane_routing = false;
            while Instant::now() < routing_deadline {
                let statuses = collect_sumeragi_statuses(&network, STATUS_POLL_TIMEOUT).await?;
                observed_cross_lane_routing = statuses.iter().any(|status| {
                    status
                        .lane_commitments
                        .iter()
                        .any(|commitment| commitment.lane_id.as_u32() != 0)
                        || status
                            .dataspace_commitments
                            .iter()
                            .any(|commitment| commitment.dataspace_id.as_u64() != 0)
                        || status.lane_relay_envelopes.iter().any(|relay| {
                            relay.lane_id.as_u32() != 0 || relay.dataspace_id.as_u64() != 0
                        })
                });
                if observed_cross_lane_routing {
                    break;
                }
                sleep(Duration::from_millis(200)).await;
            }
            if !observed_cross_lane_routing {
                eprintln!(
                    "cross-lane probes were accepted but no lane commitments or relay envelopes appeared within {:?}; continuing with status-endpoint decode coverage only",
                    Duration::from_secs(45)
                );
            }
        } else {
            eprintln!(
                "cross-lane route bindings stayed unavailable within {:?}; continuing with status-endpoint decode coverage only",
                ROUTE_BINDING_TIMEOUT
            );
        }

        let url = format!(
            "{}/v1/sumeragi/status",
            peer.torii_url().trim_end_matches('/')
        );
        let response = HttpClient::new()
            .get(url)
            .header("Accept", "application/json")
            .send()
            .await
            .wrap_err("fetch sumeragi status endpoint as JSON")?;
        let status = response.status();
        ensure!(
            status.is_success(),
            "sumeragi status endpoint returned {status}"
        );

        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        ensure!(
            content_type.starts_with("application/json"),
            "expected JSON status payload, got content-type={content_type}"
        );

        let body = response
            .bytes()
            .await
            .wrap_err("read sumeragi status JSON body")?;
        let payload: Value =
            norito::json::from_slice(&body).wrap_err("parse sumeragi status JSON payload")?;
        let mode_tag = payload
            .get("mode_tag")
            .and_then(Value::as_str)
            .unwrap_or_default();
        ensure!(
            !mode_tag.is_empty(),
            "decoded sumeragi status JSON payload has empty mode_tag"
        );
        network.shutdown().await;
        Ok(())
    }
    .await;

    if sandbox::handle_result(
        result,
        stringify!(sumeragi_status_json_endpoint_decodes_to_wire_end_to_end),
    )?
    .is_none()
    {
        ensure!(
            !fail_on_sandbox_skip(),
            "sandboxed skip surfaced in result handling and {} is enabled",
            FAIL_ON_SANDBOX_SKIP_ENV
        );
        return Ok(());
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[allow(clippy::too_many_lines)]
async fn permissioned_localnet_reaches_100_blocks() -> Result<()> {
    let _guard = localnet_smoke_guard().await;

    let previous_ttl = std::env::var_os("IROHA_TEST_CLIENT_TTL_MS");
    set_env_var(
        "IROHA_TEST_CLIENT_TTL_MS",
        SOAK_CLIENT_TTL.as_millis().to_string(),
    );

    let builder = permissioned_smoke_builder(SMOKE_PIPELINE_TIME).with_config_layer(|layer| {
        let layer = layer
            .write(["network", "transaction_gossip_period_ms"], 200_i64)
            .write(["network", "transaction_gossip_public_target_cap"], 3_i64)
            .write(
                ["network", "transaction_gossip_restricted_target_cap"],
                3_i64,
            );
        write_public_gossip_fallback(layer);
        write_local_queue_caps(layer);
        write_pacemaker_limits(layer, 2_000_i64);
    });

    let result: Result<()> = async {
        let Some(network) = sandbox::start_network_async_or_skip(
            builder,
            stringify!(permissioned_localnet_reaches_100_blocks),
        )
        .await?
        else {
            return Ok(());
        };

        let (baseline_height, _) = warmup_localnet(&network, STATUS_POLL_TIMEOUT).await?;

        let target_blocks = if cfg!(debug_assertions) { 30_u64 } else { 100_u64 };
        let target_height = baseline_height.saturating_add(target_blocks);
        let peers = network.peers();
        ensure!(!peers.is_empty(), "network must have at least one peer");
        let peer_count = peers.len();
        let sequence_key = Name::from_str("tx_sequence").expect("tx_sequence metadata key");
        let debug_multiplier = if cfg!(debug_assertions) { 3 } else { 1 };
        let timeout = scale_duration(
            scale_duration(network.block_cadence(), target_blocks.saturating_mul(3))
                .saturating_add(Duration::from_secs(30)),
            debug_multiplier,
        );
        let per_block_timeout = scale_duration(
            scale_duration(network.block_cadence(), 8).saturating_add(Duration::from_secs(4)),
            debug_multiplier,
        );
        let start = Instant::now();
        let mut next_height = baseline_height;
        for idx in 0..target_blocks {
            let peer = &peers[usize::try_from(idx).unwrap_or(0) % peer_count];
            let message = format!("localnet block {idx} via {}", peer.mnemonic());
            let mut metadata = Metadata::default();
            metadata.insert(sequence_key.clone(), idx.saturating_add(1));
            peer.client()
                .submit_with_metadata::<InstructionBox>(
                    Log::new(Level::INFO, message).into(),
                    iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
                    metadata,
                )
                .wrap_err_with(|| {
                    format!(
                        "failed to submit log instruction {idx} to {}",
                        peer.mnemonic()
                    )
                })?;
            next_height = next_height.saturating_add(1);
            let remaining = timeout.saturating_sub(start.elapsed());
            let block_timeout = if remaining < per_block_timeout {
                remaining
            } else {
                per_block_timeout
            };
            let deadline = Instant::now() + block_timeout;
            let mut last_snapshot: Vec<StatusSnapshot> = Vec::new();
            let mut last_log = Instant::now()
                .checked_sub(STATUS_LOG_INTERVAL)
                .unwrap_or_else(Instant::now);
            loop {
                match collect_statuses(&network, STATUS_POLL_TIMEOUT).await {
                    Ok(statuses) => {
                        let snapshot: Vec<StatusSnapshot> =
                            status_snapshots(&statuses);
                        if snapshot != last_snapshot || last_log.elapsed() >= STATUS_LOG_INTERVAL {
                            eprintln!(
                                "localnet status snapshot (target_height={next_height}): {snapshot:?}"
                            );
                            last_log = Instant::now();
                        }
                        last_snapshot = snapshot;
                        let max_height = statuses
                            .iter()
                            .map(|status| status.blocks)
                            .max()
                            .unwrap_or_default();
                        if max_height >= next_height {
                            break;
                        }
                        if Instant::now() >= deadline {
                            return Err(eyre!(
                                "height failed to reach {next_height} within {:?}: last_snapshot={last_snapshot:?}",
                                block_timeout
                            ));
                        }
                    }
                    Err(err) => {
                        if Instant::now() >= deadline {
                            return Err(eyre!(
                                "height failed to reach {next_height} within {:?}: last_snapshot={last_snapshot:?}, last_error={err:?}",
                                block_timeout
                            ));
                        }
                    }
                }
                sleep(Duration::from_millis(200)).await;
            }
        }

        let remaining = timeout.saturating_sub(start.elapsed());
        let catch_up_timeout = per_block_timeout.min(remaining);
        if catch_up_timeout > Duration::ZERO {
            let deadline = Instant::now() + catch_up_timeout;
            let mut last_snapshot: Vec<StatusSnapshot> = Vec::new();
            let mut last_log = Instant::now()
                .checked_sub(STATUS_LOG_INTERVAL)
                .unwrap_or_else(Instant::now);
            loop {
                match collect_statuses(&network, STATUS_POLL_TIMEOUT).await {
                    Ok(statuses) => {
                        let snapshot: Vec<StatusSnapshot> =
                            status_snapshots(&statuses);
                        if snapshot != last_snapshot || last_log.elapsed() >= STATUS_LOG_INTERVAL {
                            eprintln!(
                                "localnet catch-up snapshot (target_height={target_height}): {snapshot:?}"
                            );
                            last_log = Instant::now();
                        }
                        last_snapshot = snapshot;
                        if statuses
                            .iter()
                            .all(|status| status.blocks >= target_height)
                        {
                            break;
                        }
                        if Instant::now() >= deadline {
                            return Err(eyre!(
                                "peers failed to catch up to {target_height} within {:?}: last_snapshot={last_snapshot:?}",
                                catch_up_timeout
                            ));
                        }
                    }
                    Err(err) => {
                        if Instant::now() >= deadline {
                            return Err(eyre!(
                                "peers failed to catch up to {target_height} within {:?}: last_snapshot={last_snapshot:?}, last_error={err:?}",
                                catch_up_timeout
                            ));
                        }
                    }
                }
                sleep(Duration::from_millis(200)).await;
            }
        }

        let elapsed = start.elapsed();
        ensure!(
            elapsed <= timeout,
            "block production exceeded bound: elapsed={:?}",
            elapsed
        );

        let after_statuses = collect_statuses(&network, STATUS_POLL_TIMEOUT).await?;
        ensure!(
            after_statuses
                .iter()
                .all(|status| status.blocks >= target_height),
            "not all peers reached target height {target_height}: {after_statuses:?}"
        );

        network.shutdown().await;
        Ok(())
    }
    .await;

    finish_client_ttl_run(
        result,
        previous_ttl,
        stringify!(permissioned_localnet_reaches_100_blocks),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "long-running localnet soak (thousands of blocks/tx)"]
#[allow(clippy::too_many_lines)]
async fn permissioned_localnet_soak_thousands() -> Result<()> {
    let _guard = localnet_smoke_guard().await;

    let soak_block_time_ms = env_or_default("IROHA_SOAK_BLOCK_TIME_MS", SOAK_BLOCK_TIME_MS);
    let soak_commit_time_ms =
        env_or_default("IROHA_SOAK_COMMIT_TIME_MS", SOAK_COMMIT_TIME_MS).max(soak_block_time_ms);
    let soak_max_secs_per_block = env_or_default_f64("IROHA_SOAK_MAX_SEC_PER_BLOCK", 1.0);

    let previous_ttl = std::env::var_os("IROHA_TEST_CLIENT_TTL_MS");
    // Extend TTL so early transactions do not expire during the soak run.
    set_env_var(
        "IROHA_TEST_CLIENT_TTL_MS",
        SOAK_CLIENT_TTL.as_millis().to_string(),
    );

    let builder = permissioned_smoke_builder(Duration::from_millis(soak_block_time_ms))
        .with_config_layer(|layer| {
            let layer = layer
                .write(["logger", "level"], "WARN")
                .write(["telemetry_profile"], "full")
                .write(["network", "transaction_gossip_period_ms"], 20_i64)
                .write(["network", "transaction_gossip_public_target_cap"], 8_i64)
                .write(
                    ["network", "transaction_gossip_restricted_target_cap"],
                    8_i64,
                );
            write_public_gossip_fallback(layer);
            write_local_queue_caps(layer);
            // Match the sustained-load DA quorum profile used by the other soak cases.
            write_da_timeouts(layer, 7_i64, 3_i64, Some(100_i64));
            write_pacemaker_limits(layer, 1_000_i64);
            layer
                // Keep soak timing deterministic for perf assertions by pinning pacing at 1.0x.
                .write(
                    ["sumeragi", "advanced", "pacing_governor", "min_factor_bps"],
                    10_000_i64,
                )
                .write(
                    ["sumeragi", "advanced", "pacing_governor", "max_factor_bps"],
                    10_000_i64,
                );
        });

    let result: Result<()> = async {
        let Some(network) = sandbox::start_network_async_or_skip(
            builder,
            stringify!(permissioned_localnet_soak_thousands),
        )
        .await?
        else {
            return Ok(());
        };

        eprintln!(
            "localnet soak timing profile: block_time_ms={soak_block_time_ms}, commit_time_ms={soak_commit_time_ms}"
        );

        wait_for_status_responses(&network, Duration::from_secs(30)).await?;
        let baseline_statuses = collect_statuses(&network, STATUS_POLL_TIMEOUT).await?;
        let baseline_non_empty =
            ThroughputStatusSummary::from_live_statuses(&baseline_statuses).min_blocks_non_empty;
        let soak_start = Instant::now();

        // Allow shorter local runs via IROHA_SOAK_TARGET_BLOCKS while keeping the default.
        let target_blocks = env_or_default("IROHA_SOAK_TARGET_BLOCKS", SOAK_TARGET_BLOCKS);
        let submit_batch = env_or_default("IROHA_SOAK_SUBMIT_BATCH", SOAK_SUBMIT_BATCH);
        let queue_soft_limit =
            env_or_default("IROHA_SOAK_QUEUE_SOFT_LIMIT", SOAK_QUEUE_SOFT_LIMIT);
        let target_height = baseline_non_empty.saturating_add(target_blocks);
        let submit_peer = network
            .peers()
            .first()
            .cloned()
            .ok_or_else(|| eyre!("network must have at least one peer"))?;
        let client = submit_peer.client();
        for idx in 0..target_blocks {
            client
                .submit::<InstructionBox>(
                    Log::new(Level::INFO, format!("localnet soak {idx}")).into(),
                    iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
                )
                .wrap_err_with(|| format!("failed to submit log instruction {idx}"))?;
            if (idx + 1) % submit_batch == 0 {
                wait_for_queue_depth(&network, queue_soft_limit, SOAK_STATUS_POLL_TIMEOUT).await?;
            }
        }

        let mut last_progress = Instant::now();
        let mut last_min_non_empty = baseline_non_empty;
        let mut last_log = Instant::now()
            .checked_sub(SOAK_PROGRESS_LOG_INTERVAL)
            .unwrap_or_else(Instant::now);
        let mut last_snapshot: Vec<StatusSnapshot> = Vec::new();
        let mut last_phase_snapshot: Option<SoakPhaseSnapshot> = None;
        let mut phase_poll_enabled = true;

        loop {
            if let Ok(statuses) = collect_statuses(&network, SOAK_STATUS_POLL_TIMEOUT).await {
                let summary = ThroughputStatusSummary::from_live_statuses(&statuses);
                let min_non_empty = summary.min_blocks_non_empty;
                let max_non_empty = summary.max_blocks_non_empty;
                if min_non_empty > last_min_non_empty {
                    last_min_non_empty = min_non_empty;
                    last_progress = Instant::now();
                }
                last_snapshot = status_snapshots(&statuses);
                if last_log.elapsed() >= SOAK_PROGRESS_LOG_INTERVAL {
                    if phase_poll_enabled {
                        match collect_sumeragi_phase_snapshot(&network, SOAK_STATUS_POLL_TIMEOUT)
                            .await
                        {
                            Ok(phase_snapshot) => {
                                last_phase_snapshot = Some(phase_snapshot);
                            }
                            Err(err) => {
                                phase_poll_enabled = false;
                                eprintln!(
                                    "localnet soak phase snapshot unavailable; disabling phase polling: {err:?}"
                                );
                            }
                        }
                    }
                    eprintln!(
                        "localnet soak progress (target_non_empty={target_height}, min_non_empty={min_non_empty}, max_non_empty={max_non_empty}): {last_snapshot:?}"
                    );
                    if let Some(phases) = last_phase_snapshot {
                        eprintln!(
                            "localnet soak phases avg_ms: propose={}, availability={}, prevote={}, precommit={}, commit={}, total={}, ema_total={}",
                            phases.propose_ms,
                            phases.availability_ms,
                            phases.prevote_ms,
                            phases.precommit_ms,
                            phases.commit_ms,
                            phases.pipeline_total_ms,
                            phases.pipeline_total_ema_ms,
                        );
                    }
                    last_log = Instant::now();
                }
                if statuses
                    .iter()
                    .all(|status| status.blocks_non_empty >= target_height)
                {
                    break;
                }
            }

            if last_progress.elapsed() >= SOAK_STALL_THRESHOLD {
                return Err(eyre!(
                    "localnet soak stalled for {:?} (min_non_empty={last_min_non_empty}, target_non_empty={target_height}): last_snapshot={last_snapshot:?}, last_phases={last_phase_snapshot:?}",
                    SOAK_STALL_THRESHOLD,
                ));
            }

            sleep(SOAK_STATUS_POLL_INTERVAL).await;
        }

        let after_statuses = collect_statuses(&network, SOAK_STATUS_POLL_TIMEOUT).await?;
        ensure!(
            after_statuses
                .iter()
                .all(|status| status.blocks_non_empty >= target_height),
            "not all peers reached target non-empty height {target_height}: {after_statuses:?}"
        );
        let phase_summary = if phase_poll_enabled {
            collect_sumeragi_phase_snapshot(&network, SOAK_STATUS_POLL_TIMEOUT)
                .await
                .ok()
        } else {
            None
        };
        let elapsed = soak_start.elapsed();
        let secs_per_block = if target_blocks == 0 {
            0.0
        } else {
            elapsed.as_secs_f64() / target_blocks as f64
        };
        eprintln!(
            "localnet soak summary: target_blocks={}, elapsed={:?}, secs_per_block={:.3}",
            target_blocks, elapsed, secs_per_block
        );
        if let Some(phases) = phase_summary {
            eprintln!(
                "localnet soak phase summary avg_ms: propose={}, availability={}, prevote={}, precommit={}, commit={}, total={}, ema_total={}",
                phases.propose_ms,
                phases.availability_ms,
                phases.prevote_ms,
                phases.precommit_ms,
                phases.commit_ms,
                phases.pipeline_total_ms,
                phases.pipeline_total_ema_ms,
            );
        }
        ensure!(
            secs_per_block <= soak_max_secs_per_block,
            "localnet soak too slow: secs_per_block={secs_per_block:.3}, target<={soak_max_secs_per_block:.3}"
        );

        network.shutdown().await;
        Ok(())
    }
    .await;

    finish_client_ttl_run(
        result,
        previous_ttl,
        stringify!(permissioned_localnet_soak_thousands),
    )
}

enum Throughput10kMode {
    Permissioned,
    Npos,
}

struct ThroughputRbcSettings {
    encoding: String,
    data_shards: u64,
    parity_shards: u64,
}

impl Throughput10kMode {
    fn rbc_settings(&self) -> ThroughputRbcSettings {
        match self {
            Self::Permissioned => ThroughputRbcSettings {
                encoding: std::env::var("IROHA_THROUGHPUT_RBC_ENCODING")
                    .unwrap_or_else(|_| "plain".to_owned()),
                data_shards: env_or_default("IROHA_THROUGHPUT_RBC_DATA_SHARDS", 4),
                parity_shards: env_or_default("IROHA_THROUGHPUT_RBC_PARITY_SHARDS", 2),
            },
            Self::Npos => ThroughputRbcSettings {
                encoding: "plain".to_owned(),
                data_shards: 4,
                parity_shards: 2,
            },
        }
    }

    fn slo_defaults(&self) -> (u64, u64, f64, f64, f64) {
        match self {
            Self::Permissioned => (
                THROUGHPUT_SLO_P95_MS,
                THROUGHPUT_SLO_P99_MS,
                THROUGHPUT_SLO_VIEW_CHANGE_RATE_MAX,
                THROUGHPUT_SLO_BACKPRESSURE_RATE_MAX,
                THROUGHPUT_SLO_QUEUE_SAT_FRAC_MAX,
            ),
            Self::Npos => (
                THROUGHPUT_NPOS_SLO_P95_MS,
                THROUGHPUT_NPOS_SLO_P99_MS,
                THROUGHPUT_NPOS_SLO_VIEW_CHANGE_RATE_MAX,
                THROUGHPUT_NPOS_SLO_BACKPRESSURE_RATE_MAX,
                THROUGHPUT_NPOS_SLO_QUEUE_SAT_FRAC_MAX,
            ),
        }
    }

    fn is_permissioned(&self) -> bool {
        matches!(self, Self::Permissioned)
    }
}

fn throughput_10k_config_table(permissioned_rbc: Option<&ThroughputRbcSettings>) -> Table {
    let mut layer = Table::new();
    if let Some(rbc) = permissioned_rbc {
        layer = layer.write(
            ["sumeragi", "advanced", "rbc", "encoding"],
            rbc.encoding.as_str(),
        );
    }
    layer = layer
        .write(["network", "transaction_gossip_period_ms"], 200_i64)
        .write(["network", "transaction_gossip_public_target_cap"], 3_i64)
        .write(
            ["network", "transaction_gossip_restricted_target_cap"],
            3_i64,
        );
    {
        let mut writer = TomlWriter::new(&mut layer);
        write_public_gossip_fallback(&mut writer);
        write_local_queue_caps(&mut writer);
        // Keep the generated-load run focused on consensus/network stability. The
        // default Nexus lane TEU cap is sized for live economic scheduling, not
        // synthetic 10k-log blocks.
        writer
            .write(["nexus", "fusion", "floor_teu"], THROUGHPUT_LANE_TEU_FLOOR)
            .write(
                ["nexus", "fusion", "exit_teu"],
                THROUGHPUT_LANE_TEU_CAPACITY,
            );
        // Give DA quorum extra breathing room under sustained load.
        write_da_timeouts(&mut writer, 7_i64, 3_i64, None);
        write_pacemaker_limits(&mut writer, 5_000_i64);
        // Lift Torii limits for sustained local throughput runs.
        write_local_throughput_torii_limits(&mut writer);
    }
    if let Some(rbc) = permissioned_rbc.filter(|rbc| rbc.encoding == "rs16") {
        layer = layer
            .write(
                ["sumeragi", "advanced", "rbc", "data_shards"],
                i64::try_from(rbc.data_shards).unwrap_or(i64::MAX),
            )
            .write(
                ["sumeragi", "advanced", "rbc", "parity_shards"],
                i64::try_from(rbc.parity_shards).unwrap_or(i64::MAX),
            );
    }
    layer
}

fn throughput_10k_network_builder(
    mode: &Throughput10kMode,
    rbc: &ThroughputRbcSettings,
) -> NetworkBuilder {
    let builder = NetworkBuilder::new()
        .with_peers(7)
        .with_auto_populated_trusted_peers()
        .with_real_genesis_keypair()
        .with_block_cadence(THROUGHPUT_PIPELINE_TIME)
        .with_genesis_instruction(SetParameter::new(Parameter::Block(
            BlockParameter::MaxTransactions(nonzero!(THROUGHPUT_BLOCK_MAX_TXS)),
        )));
    let builder = match mode {
        Throughput10kMode::Permissioned => builder.with_permissioned_consensus(),
        Throughput10kMode::Npos => builder
            .with_genesis_instruction(SetParameter::new(Parameter::Custom(
                SumeragiNposParameters::default().into_custom_parameter(),
            )))
            .with_npos_consensus(),
    };
    builder.with_config_table(throughput_10k_config_table(
        mode.is_permissioned().then_some(rbc),
    ))
}

fn throughput_sample(
    statuses: &[Status],
    sumeragi_statuses: &[SumeragiDiagnosticsStatus],
) -> ThroughputSample {
    let statuses = status_snapshots(&statuses);
    let sumeragi = sumeragi_snapshots(&sumeragi_statuses);
    let timestamp_ms = unix_timestamp_ms();
    ThroughputSample {
        phase: None,
        timestamp_ms,
        statuses,
        sumeragi,
    }
}

async fn wait_for_throughput_warmup(
    network: &Network,
    baseline_non_empty: u64,
    warmup_target_height: u64,
    poll_interval: Duration,
) -> Result<()> {
    let mut last_progress = Instant::now();
    let mut last_min_non_empty = baseline_non_empty;
    let mut last_log = Instant::now()
        .checked_sub(THROUGHPUT_PROGRESS_LOG_INTERVAL)
        .unwrap_or_else(Instant::now);
    let mut last_snapshot: Vec<StatusSnapshot> = Vec::new();
    loop {
        if let Ok(statuses) = collect_statuses(network, SOAK_STATUS_POLL_TIMEOUT).await {
            let summary = ThroughputStatusSummary::from_live_statuses(&statuses);
            let min_non_empty = summary.min_blocks_non_empty;
            let max_non_empty = summary.max_blocks_non_empty;
            if min_non_empty > last_min_non_empty {
                last_min_non_empty = min_non_empty;
                last_progress = Instant::now();
            }
            last_snapshot = status_snapshots(&statuses);
            if last_log.elapsed() >= THROUGHPUT_PROGRESS_LOG_INTERVAL {
                eprintln!(
                    "localnet throughput warmup progress (target_non_empty={warmup_target_height}, min_non_empty={min_non_empty}, max_non_empty={max_non_empty}): {last_snapshot:?}"
                );
                last_log = Instant::now();
            }
            if min_non_empty >= warmup_target_height {
                break;
            }
        }

        if last_progress.elapsed() >= THROUGHPUT_STALL_THRESHOLD {
            return Err(eyre!(
                "localnet throughput warmup stalled for {:?} (min_non_empty={last_min_non_empty}, target_non_empty={warmup_target_height}): last_snapshot={last_snapshot:?}",
                THROUGHPUT_STALL_THRESHOLD
            ));
        }

        sleep(poll_interval).await;
    }
    Ok(())
}

async fn collect_throughput_samples(
    network: &Network,
    warmup_target_height: u64,
    steady_target_height: u64,
    mode: &Throughput10kMode,
) -> Result<Vec<ThroughputSample>> {
    let permissioned = mode.is_permissioned();
    let mut samples = Vec::new();
    let mut last_progress = Instant::now();
    let mut last_min_non_empty = warmup_target_height;
    let mut last_log = Instant::now()
        .checked_sub(THROUGHPUT_PROGRESS_LOG_INTERVAL)
        .unwrap_or_else(Instant::now);
    let mut last_snapshot: Vec<StatusSnapshot> = Vec::new();
    loop {
        if let Ok(statuses) = collect_statuses(network, SOAK_STATUS_POLL_TIMEOUT).await {
            let summary = ThroughputStatusSummary::from_live_statuses(&statuses);
            let min_non_empty = summary.min_blocks_non_empty;
            let max_non_empty = summary.max_blocks_non_empty;
            if !permissioned {
                last_snapshot = status_snapshots(&statuses);
                if min_non_empty >= steady_target_height {
                    break;
                }
            }
            if min_non_empty > last_min_non_empty {
                last_min_non_empty = min_non_empty;
                last_progress = Instant::now();
            }
            if permissioned {
                let sumeragi = collect_sumeragi_statuses(network, SOAK_STATUS_POLL_TIMEOUT).await?;
                let sample = throughput_sample(&statuses, &sumeragi);
                last_snapshot = sample.statuses.clone();
                samples.push(sample);
            }
            if last_log.elapsed() >= THROUGHPUT_PROGRESS_LOG_INTERVAL {
                eprintln!(
                    "localnet throughput steady progress (target_non_empty={steady_target_height}, min_non_empty={min_non_empty}, max_non_empty={max_non_empty}): {last_snapshot:?}"
                );
                last_log = Instant::now();
            }
            if permissioned
                && statuses
                    .iter()
                    .all(|status| status.blocks_non_empty >= steady_target_height)
            {
                break;
            }
        }

        if last_progress.elapsed() >= THROUGHPUT_STALL_THRESHOLD {
            return Err(eyre!(
                "localnet throughput stalled for {:?} (min_non_empty={last_min_non_empty}, target_non_empty={steady_target_height}): last_snapshot={last_snapshot:?}",
                THROUGHPUT_STALL_THRESHOLD
            ));
        }
        if !permissioned {
            let statuses = collect_statuses(network, STATUS_POLL_TIMEOUT).await?;
            let sumeragi = collect_sumeragi_statuses(network, STATUS_POLL_TIMEOUT).await?;
            samples.push(throughput_sample(&statuses, &sumeragi));
        }
        sleep(THROUGHPUT_SAMPLE_INTERVAL).await;
    }
    Ok(samples)
}

#[allow(clippy::too_many_lines)]
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
async fn run_throughput_10k_workload(
    network: &Network,
    http: &HttpClient,
    artifacts: &mut ThroughputArtifacts,
    mode: &Throughput10kMode,
    rbc: &ThroughputRbcSettings,
) -> Result<()> {
    wait_for_status_responses(network, Duration::from_secs(30)).await?;
    let baseline_statuses = collect_statuses(network, STATUS_POLL_TIMEOUT).await?;
    let baseline_summary = ThroughputStatusSummary::from_live_statuses(&baseline_statuses);
    let baseline_non_empty = baseline_summary.min_blocks_non_empty;
    let baseline_approved = baseline_summary.min_txs_approved;

    let total_blocks_default = THROUGHPUT_WARMUP_BLOCKS.saturating_add(THROUGHPUT_STEADY_BLOCKS);
    let total_blocks =
        env_or_default("IROHA_THROUGHPUT_TARGET_BLOCKS", total_blocks_default).max(1);
    let warmup_blocks = env_or_default("IROHA_THROUGHPUT_WARMUP_BLOCKS", THROUGHPUT_WARMUP_BLOCKS)
        .min(total_blocks.saturating_sub(1).max(1));
    let steady_blocks_default = total_blocks.saturating_sub(warmup_blocks).max(1);
    let steady_blocks =
        env_or_default("IROHA_THROUGHPUT_STEADY_BLOCKS", steady_blocks_default).max(1);
    let total_blocks = warmup_blocks.saturating_add(steady_blocks);
    let submit_batch =
        env_or_default("IROHA_THROUGHPUT_SUBMIT_BATCH", THROUGHPUT_SUBMIT_BATCH).max(1);
    let submit_parallelism = env_or_default(
        "IROHA_THROUGHPUT_PARALLELISM",
        THROUGHPUT_SUBMIT_PARALLELISM,
    )
    .max(1)
    .min(submit_batch);
    let submit_parallelism =
        usize::try_from(submit_parallelism).wrap_err("submit parallelism exceeds host limits")?;
    let queue_soft_limit = env_or_default(
        "IROHA_THROUGHPUT_QUEUE_SOFT_LIMIT",
        THROUGHPUT_QUEUE_SOFT_LIMIT,
    );
    let payload_bytes =
        env_or_default_usize("IROHA_THROUGHPUT_PAYLOAD_BYTES", THROUGHPUT_PAYLOAD_BYTES).max(32);
    let rng_seed = env_or_default("IROHA_THROUGHPUT_RNG_SEED", THROUGHPUT_RNG_SEED);
    let warmup_target_height = baseline_non_empty.saturating_add(warmup_blocks);
    let steady_target_height = warmup_target_height.saturating_add(steady_blocks);
    let warmup_txs = warmup_blocks.saturating_mul(THROUGHPUT_BLOCK_MAX_TXS);
    let steady_txs = steady_blocks.saturating_mul(THROUGHPUT_BLOCK_MAX_TXS);
    let total_txs = warmup_txs.saturating_add(steady_txs);

    artifacts.recipe = Some(ThroughputArtifactRecipe {
        peers: network.peers().len() as u64,
        block_time_ms: THROUGHPUT_BLOCK_TIME_MS,
        commit_time_ms: THROUGHPUT_COMMIT_TIME_MS,
        block_max_txs: THROUGHPUT_BLOCK_MAX_TXS,
        warmup_blocks,
        steady_blocks,
        total_blocks,
        warmup_txs,
        steady_txs,
        total_txs,
        submit_batch,
        submit_parallelism: submit_parallelism as u64,
        queue_soft_limit,
        payload_bytes: payload_bytes as u64,
        load_kind: "log".to_owned(),
        transfer_accounts: 0,
        transfer_initial_balance: 0,
        transfer_max_amount: 0,
        ram_lfe_email_accounts: 0,
        ram_lfe_email_policy: String::new(),
        ram_lfe_program: String::new(),
        rng_seed,
        snapshot_mode: "disabled".to_owned(),
        snapshot_create_every_ms: 0,
        rbc_encoding: rbc.encoding.clone(),
        rbc_data_shards: rbc.data_shards,
        rbc_parity_shards: rbc.parity_shards,
    });

    let (
        default_p95_ms,
        default_p99_ms,
        default_view_change_rate,
        default_backpressure_rate,
        default_queue_saturation,
    ) = mode.slo_defaults();
    let slo_p95_ms = env_or_default("IROHA_THROUGHPUT_SLO_P95_MS", default_p95_ms);
    let slo_p99_ms = env_or_default("IROHA_THROUGHPUT_SLO_P99_MS", default_p99_ms);
    let slo_view_change_rate = env_or_default_f64(
        "IROHA_THROUGHPUT_SLO_VIEW_CHANGE_RATE",
        default_view_change_rate,
    );
    let slo_backpressure_rate = env_or_default_f64(
        "IROHA_THROUGHPUT_SLO_BACKPRESSURE_RATE",
        default_backpressure_rate,
    );
    let slo_queue_saturation = env_or_default_f64(
        "IROHA_THROUGHPUT_SLO_QUEUE_SAT_FRAC",
        default_queue_saturation,
    );
    artifacts.slo = Some(ThroughputArtifactSlo {
        commit_p95_ms: slo_p95_ms,
        commit_p99_ms: slo_p99_ms,
        view_change_rate_max: slo_view_change_rate,
        backpressure_rate_max: slo_backpressure_rate,
        queue_saturation_max: slo_queue_saturation,
    });

    let submit_clients: Vec<_> = network.peers().iter().map(|peer| peer.client()).collect();
    ensure!(
        !submit_clients.is_empty(),
        "network must have at least one peer"
    );
    match mode {
        Throughput10kMode::Permissioned => eprintln!(
            "localnet throughput recipe: peers={}, block_time_ms={}, commit_time_ms={}, block_max_txs={}, warmup_blocks={}, steady_blocks={}, total_blocks={}, payload_bytes={}, submit_batch={}, submit_parallelism={}, queue_soft_limit={}, rng_seed={}, rbc_encoding={}, rbc_data_shards={}, rbc_parity_shards={}, baseline_non_empty={}, baseline_approved={}",
            network.peers().len(),
            THROUGHPUT_BLOCK_TIME_MS,
            THROUGHPUT_COMMIT_TIME_MS,
            THROUGHPUT_BLOCK_MAX_TXS,
            warmup_blocks,
            steady_blocks,
            total_blocks,
            payload_bytes,
            submit_batch,
            submit_parallelism,
            queue_soft_limit,
            rng_seed,
            rbc.encoding,
            rbc.data_shards,
            rbc.parity_shards,
            baseline_non_empty,
            baseline_approved,
        ),
        Throughput10kMode::Npos => eprintln!(
            "localnet throughput recipe: peers={}, block_time_ms={}, commit_time_ms={}, block_max_txs={}, warmup_blocks={}, steady_blocks={}, total_blocks={}, payload_bytes={}, submit_batch={}, submit_parallelism={}, queue_soft_limit={}, rng_seed={}, baseline_non_empty={}, baseline_approved={}",
            network.peers().len(),
            THROUGHPUT_BLOCK_TIME_MS,
            THROUGHPUT_COMMIT_TIME_MS,
            THROUGHPUT_BLOCK_MAX_TXS,
            warmup_blocks,
            steady_blocks,
            total_blocks,
            payload_bytes,
            submit_batch,
            submit_parallelism,
            queue_soft_limit,
            rng_seed,
            baseline_non_empty,
            baseline_approved,
        ),
    }

    let warmup_submit_elapsed = submit_logs(
        0,
        warmup_txs,
        network,
        &submit_clients,
        submit_batch,
        submit_parallelism,
        queue_soft_limit,
        payload_bytes,
        rng_seed,
    )
    .await?;

    let warmup_poll_interval = if mode.is_permissioned() {
        SOAK_STATUS_POLL_INTERVAL
    } else {
        THROUGHPUT_SAMPLE_INTERVAL
    };
    wait_for_throughput_warmup(
        network,
        baseline_non_empty,
        warmup_target_height,
        warmup_poll_interval,
    )
    .await?;

    let warmup_metrics =
        collect_metrics_snapshots(network, http, THROUGHPUT_METRICS_TIMEOUT).await?;
    let steady_status_timeout = match mode {
        Throughput10kMode::Permissioned => SOAK_STATUS_POLL_TIMEOUT,
        Throughput10kMode::Npos => STATUS_POLL_TIMEOUT,
    };
    let steady_start_statuses = collect_statuses(network, steady_status_timeout).await?;
    let steady_start_summary = ThroughputStatusSummary::from_live_statuses(&steady_start_statuses);
    let permissioned_start_approved = mode.is_permissioned().then(|| {
        steady_start_statuses
            .first()
            .map_or(baseline_approved, |_| steady_start_summary.min_txs_approved)
    });
    let steady_start = mode.is_permissioned().then(Instant::now);

    let steady_submit_elapsed = submit_logs(
        warmup_txs,
        steady_txs,
        network,
        &submit_clients,
        submit_batch,
        submit_parallelism,
        queue_soft_limit,
        payload_bytes,
        rng_seed,
    )
    .await?;

    let steady_start = steady_start.unwrap_or_else(Instant::now);
    let samples =
        collect_throughput_samples(network, warmup_target_height, steady_target_height, mode)
            .await?;
    let steady_elapsed = steady_start.elapsed();

    let after_statuses = collect_statuses(network, steady_status_timeout).await?;
    let after_summary = ThroughputStatusSummary::from_live_statuses(&after_statuses);
    let after_metrics =
        collect_metrics_snapshots(network, http, THROUGHPUT_METRICS_TIMEOUT).await?;
    if mode.is_permissioned() {
        ensure!(
            after_statuses
                .iter()
                .all(|status| status.blocks_non_empty >= steady_target_height),
            "not all peers reached target non-empty height {steady_target_height}: {after_statuses:?}"
        );
    }
    let committed_approved = match mode {
        Throughput10kMode::Permissioned => {
            let steady_start_approved =
                permissioned_start_approved.expect("permissioned start approval recorded");
            after_statuses
                .first()
                .map_or(steady_start_approved, |_| after_summary.min_txs_approved)
                .saturating_sub(steady_start_approved)
        }
        Throughput10kMode::Npos => {
            let steady_approved = after_summary
                .min_txs_approved
                .saturating_sub(steady_start_summary.min_txs_approved);
            steady_approved.saturating_sub(baseline_approved)
        }
    };
    record_throughput_metrics(
        artifacts,
        ThroughputMetricInputs {
            steady_start_statuses: &steady_start_statuses,
            after_statuses: &after_statuses,
            warmup_metrics,
            after_metrics,
            samples,
            committed_approved,
            warmup_submit_elapsed,
            steady_submit_elapsed,
            steady_elapsed,
        },
    )?;

    Ok(())
}

async fn run_localnet_throughput_10k(
    mode: Throughput10kMode,
    test_name: &'static str,
) -> Result<()> {
    let _guard = localnet_smoke_guard().await;

    let previous_ttl = std::env::var_os("IROHA_TEST_CLIENT_TTL_MS");
    set_env_var(
        "IROHA_TEST_CLIENT_TTL_MS",
        THROUGHPUT_CLIENT_TTL.as_millis().to_string(),
    );
    let rbc = mode.rbc_settings();
    let builder = throughput_10k_network_builder(&mode, &rbc);

    let result: Result<()> = async {
        let Some(network) = sandbox::start_network_async_or_skip(builder, test_name).await? else {
            return Ok(());
        };

        let network_dir = network.env_dir().to_path_buf();
        let http = HttpClient::new();
        let mut artifacts = ThroughputArtifacts::default();
        let run_result =
            run_throughput_10k_workload(&network, &http, &mut artifacts, &mode, &rbc).await;

        if let Err(err) = &run_result {
            artifacts.error = Some(err.to_string());
        }
        persist_throughput_artifacts(&network, &network_dir, &artifacts);

        network.shutdown().await;
        run_result
    }
    .await;

    finish_client_ttl_run(result, previous_ttl, test_name)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "long-running 7-peer localnet throughput regression (10k tps target)"]
#[allow(clippy::too_many_lines)]
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
async fn permissioned_localnet_throughput_10k_tps() -> Result<()> {
    run_localnet_throughput_10k(
        Throughput10kMode::Permissioned,
        stringify!(permissioned_localnet_throughput_10k_tps),
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "long-running 7-peer localnet throughput regression (10k tps target, NPoS)"]
#[allow(clippy::too_many_lines)]
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
async fn npos_localnet_throughput_10k_tps() -> Result<()> {
    run_localnet_throughput_10k(
        Throughput10kMode::Npos,
        stringify!(npos_localnet_throughput_10k_tps),
    )
    .await
}

async fn collect_statuses(network: &Network, status_timeout: Duration) -> Result<Vec<Status>> {
    try_join_all(network.peers().iter().map(|peer| async move {
        tokio::time::timeout(status_timeout, peer.status())
            .await
            .map_or_else(
                |_| {
                    eprintln!(
                        "status request timed out for peer {} after {:?} (best_effort={:?}, last_known_peers={:?}, stdout={:?})",
                        peer.mnemonic(),
                        status_timeout,
                        peer.best_effort_block_height(),
                        peer.last_known_peers(),
                        peer.latest_stdout_log_path()
                    );
                    Err(eyre!(
                        "status request timed out after {:?} for peer {}",
                        status_timeout,
                        peer.mnemonic()
                    ))
                },
                |result| {
                    result
                        .map_err(|err| {
                            eprintln!(
                                "status request failed for peer {}: {err:?} (best_effort={:?}, last_known_peers={:?}, stdout={:?})",
                                peer.mnemonic(),
                                peer.best_effort_block_height(),
                                peer.last_known_peers(),
                                peer.latest_stdout_log_path()
                            );
                            err
                        })
                        .wrap_err_with(|| format!("status request failed for peer {}", peer.mnemonic()))
                },
            )
    }))
    .await
}

async fn collect_realistic_statuses(
    network: &Network,
    status_timeout: Duration,
    tolerate_one_fault: bool,
) -> Result<Vec<Status>> {
    if tolerate_one_fault {
        collect_statuses_allowing_missing(network, status_timeout, 1).await
    } else {
        collect_statuses(network, status_timeout).await
    }
}

async fn collect_statuses_allowing_missing(
    network: &Network,
    status_timeout: Duration,
    max_missing: usize,
) -> Result<Vec<Status>> {
    let results = join_all(network.peers().iter().map(|peer| async move {
        tokio::time::timeout(status_timeout, peer.status())
            .await
            .map_or_else(
                |_| {
                    Err(eyre!(
                        "status request timed out after {:?} for peer {}",
                        status_timeout,
                        peer.mnemonic()
                    ))
                },
                |result| {
                    result.wrap_err_with(|| {
                        format!("status request failed for peer {}", peer.mnemonic())
                    })
                },
            )
            .map_err(|err| {
                eprintln!(
                    "tolerating realistic localnet status failure for peer {}: {err:?} (best_effort={:?}, stdout={:?})",
                    peer.mnemonic(),
                    peer.best_effort_block_height(),
                    peer.latest_stdout_log_path()
                );
                err
            })
    }))
    .await;
    let mut statuses = Vec::with_capacity(results.len());
    let mut failures = Vec::new();
    for result in results {
        match result {
            Ok(status) => statuses.push(status),
            Err(err) => failures.push(err.to_string()),
        }
    }
    ensure!(
        !statuses.is_empty(),
        "all peer status requests failed while tolerating at most {max_missing} missing peers: {failures:?}"
    );
    ensure!(
        failures.len() <= max_missing,
        "too many peer status requests failed while tolerating at most {max_missing} missing peers: {failures:?}"
    );
    Ok(statuses)
}

async fn collect_sumeragi_statuses(
    network: &Network,
    status_timeout: Duration,
) -> Result<Vec<SumeragiDiagnosticsStatus>> {
    try_join_all(network.peers().iter().map(|peer| async move {
        let client = peer.client();
        let handle = task::spawn_blocking(move || client.get_sumeragi_diagnostics());
        if let Ok(joined) = tokio::time::timeout(status_timeout, handle).await {
            joined
                .map_err(|err| {
                    eyre!(
                        "sumeragi status join failed for peer {}: {err:?}",
                        peer.mnemonic()
                    )
                })?
                .map_err(|err| {
                    eprintln!(
                        "sumeragi status request failed for peer {}: {err:?} (best_effort={:?}, stdout={:?})",
                        peer.mnemonic(),
                        peer.best_effort_block_height(),
                        peer.latest_stdout_log_path()
                    );
                    err
                })
                .wrap_err_with(|| format!("sumeragi status request failed for peer {}", peer.mnemonic()))
        } else {
            eprintln!(
                "sumeragi status request timed out for peer {} after {:?} (best_effort={:?}, stdout={:?})",
                peer.mnemonic(),
                status_timeout,
                peer.best_effort_block_height(),
                peer.latest_stdout_log_path()
            );
            Err(eyre!(
                "sumeragi status request timed out after {:?} for peer {}",
                status_timeout,
                peer.mnemonic()
            ))
        }
    }))
    .await
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SoakPhaseSnapshot {
    propose_ms: u64,
    availability_ms: u64,
    prevote_ms: u64,
    precommit_ms: u64,
    commit_ms: u64,
    pipeline_total_ms: u64,
    propose_ema_ms: u64,
    availability_ema_ms: u64,
    prevote_ema_ms: u64,
    precommit_ema_ms: u64,
    commit_ema_ms: u64,
    pipeline_total_ema_ms: u64,
}

impl SoakPhaseSnapshot {
    fn from_json(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        let ema = object.get("ema_ms").and_then(Value::as_object);
        Some(Self {
            propose_ms: json_object_u64(object, "propose_ms"),
            availability_ms: json_object_u64(object, "collect_da_ms"),
            prevote_ms: json_object_u64(object, "collect_prevote_ms"),
            precommit_ms: json_object_u64(object, "collect_precommit_ms"),
            commit_ms: json_object_u64(object, "commit_ms"),
            pipeline_total_ms: json_object_u64(object, "pipeline_total_ms"),
            propose_ema_ms: ema.map_or(0, |obj| json_object_u64(obj, "propose_ms")),
            availability_ema_ms: ema.map_or(0, |obj| json_object_u64(obj, "collect_da_ms")),
            prevote_ema_ms: ema.map_or(0, |obj| json_object_u64(obj, "collect_prevote_ms")),
            precommit_ema_ms: ema.map_or(0, |obj| json_object_u64(obj, "collect_precommit_ms")),
            commit_ema_ms: ema.map_or(0, |obj| json_object_u64(obj, "commit_ms")),
            pipeline_total_ema_ms: ema.map_or(0, |obj| json_object_u64(obj, "pipeline_total_ms")),
        })
    }
}

fn json_object_u64(map: &Map, key: &str) -> u64 {
    map.get(key).and_then(Value::as_u64).unwrap_or_default()
}

async fn collect_sumeragi_phase_snapshot(
    network: &Network,
    status_timeout: Duration,
) -> Result<SoakPhaseSnapshot> {
    let client = network.client();
    let handle = task::spawn_blocking(move || client.get_sumeragi_phases_json());
    let value = if let Ok(joined) = tokio::time::timeout(status_timeout, handle).await {
        joined
            .map_err(|err| eyre!("sumeragi phase join failed: {err:?}"))?
            .wrap_err("sumeragi phase request failed")?
    } else {
        return Err(eyre!(
            "sumeragi phase request timed out after {:?}",
            status_timeout
        ));
    };
    SoakPhaseSnapshot::from_json(&value)
        .ok_or_else(|| eyre!("sumeragi phase payload malformed: {:?}", value))
}

async fn collect_metrics_snapshots(
    network: &Network,
    http: &HttpClient,
    timeout: Duration,
) -> Result<Vec<PeerMetricsSnapshot>> {
    try_join_all(network.peers().iter().map(|peer| async move {
        let url = metrics_url(&peer.torii_url());
        let response = http
            .get(url.clone())
            .timeout(timeout)
            .send()
            .await
            .wrap_err_with(|| format!("metrics request failed for peer {}", peer.mnemonic()))?;
        let response = response.error_for_status().wrap_err_with(|| {
            format!(
                "metrics request returned error for peer {}",
                peer.mnemonic()
            )
        })?;
        let payload = response
            .text()
            .await
            .wrap_err_with(|| format!("metrics body decode failed for peer {}", peer.mnemonic()))?;
        let commit_time_hist = parse_prom_histogram(&payload, "commit_time_ms");
        Ok(PeerMetricsSnapshot {
            peer: peer.mnemonic().to_string(),
            payload,
            commit_time_hist,
        })
    }))
    .await
}

async fn wait_for_status_responses(network: &Network, timeout: Duration) -> Result<()> {
    let deadline = Instant::now() + timeout;
    let mut last_log = Instant::now()
        .checked_sub(STATUS_LOG_INTERVAL)
        .unwrap_or_else(Instant::now);
    loop {
        match collect_statuses(network, STATUS_POLL_TIMEOUT).await {
            Ok(_) => return Ok(()),
            Err(err) => {
                if last_log.elapsed() >= STATUS_LOG_INTERVAL {
                    eprintln!(
                        "waiting for status responses (timeout={timeout:?}): last_error={err:?}"
                    );
                    last_log = Instant::now();
                }
                if Instant::now() >= deadline {
                    return Err(eyre!(
                        "status responses did not converge within {:?}; last_error={err:?}",
                        timeout,
                    ));
                }
            }
        }
        sleep(Duration::from_millis(200)).await;
    }
}

async fn wait_for_min_txs_approved(
    network: &Network,
    target_approved: u64,
    timeout: Duration,
) -> Result<()> {
    let deadline = Instant::now() + timeout;
    let mut last_min_approved = 0;
    let mut last_snapshot: Vec<StatusSnapshot> = Vec::new();
    let mut last_log = Instant::now()
        .checked_sub(STATUS_LOG_INTERVAL)
        .unwrap_or_else(Instant::now);
    loop {
        match collect_statuses(network, STATUS_POLL_TIMEOUT).await {
            Ok(statuses) => {
                let min_approved =
                    ThroughputStatusSummary::from_live_statuses(&statuses).min_txs_approved;
                let snapshot: Vec<StatusSnapshot> = status_snapshots(&statuses);
                if min_approved > last_min_approved
                    || snapshot != last_snapshot
                    || last_log.elapsed() >= STATUS_LOG_INTERVAL
                {
                    eprintln!(
                        "waiting for approved transactions: min_approved={min_approved}, target_approved={target_approved}, snapshot={snapshot:?}"
                    );
                    last_min_approved = min_approved;
                    last_snapshot = snapshot;
                    last_log = Instant::now();
                }
                if min_approved >= target_approved {
                    return Ok(());
                }
                if Instant::now() >= deadline {
                    return Err(eyre!(
                        "approved transactions did not reach {target_approved} within {:?}: min_approved={min_approved}, last_snapshot={last_snapshot:?}",
                        timeout
                    ));
                }
            }
            Err(err) => {
                if Instant::now() >= deadline {
                    return Err(eyre!(
                        "approved transaction status did not converge within {:?}: target_approved={target_approved}, last_snapshot={last_snapshot:?}, last_error={err:?}",
                        timeout
                    ));
                }
            }
        }
        sleep(Duration::from_millis(200)).await;
    }
}

async fn wait_for_queue_depth(
    network: &Network,
    max_queue: u64,
    status_timeout: Duration,
) -> Result<()> {
    let progress_timeout = queue_progress_timeout();
    let mut last_progress = Instant::now();
    let mut last_queue: Option<u64> = None;
    let mut last_blocks_non_empty: Option<u64> = None;
    let mut last_log = Instant::now()
        .checked_sub(STATUS_LOG_INTERVAL)
        .unwrap_or_else(Instant::now);
    loop {
        match collect_statuses(network, status_timeout).await {
            Ok(statuses) => {
                let summary = ThroughputStatusSummary::from_live_statuses(&statuses);
                let submitter_queue = summary.max_queue_size;
                let min_non_empty = summary.min_blocks_non_empty;
                if submitter_queue <= max_queue {
                    return Ok(());
                }
                let progressed = last_queue.is_some_and(|prev| submitter_queue < prev)
                    || last_blocks_non_empty.is_some_and(|prev| min_non_empty > prev);
                if progressed {
                    last_progress = Instant::now();
                }
                last_queue = Some(submitter_queue);
                last_blocks_non_empty = Some(min_non_empty);
                if last_log.elapsed() >= STATUS_LOG_INTERVAL {
                    eprintln!(
                        "waiting for submit queue to drain (queue_size={submitter_queue}, limit={max_queue}, min_non_empty={min_non_empty})"
                    );
                    last_log = Instant::now();
                }
            }
            Err(err) => {
                if last_log.elapsed() >= STATUS_LOG_INTERVAL {
                    eprintln!("waiting for submit queue to drain: status poll failed: {err:?}");
                    last_log = Instant::now();
                }
            }
        }

        if last_progress.elapsed() >= progress_timeout {
            return Err(eyre!(
                "submit queue did not drain below {max_queue} within {:?}",
                progress_timeout
            ));
        }

        sleep(SOAK_STATUS_POLL_INTERVAL).await;
    }
}

#[cfg(test)]
#[path = "sumeragi_localnet_smoke/tests.rs"]
mod tests;

async fn wait_for_converged_height(
    network: &Network,
    target_height: u64,
    timeout: Duration,
) -> Result<()> {
    let deadline = Instant::now() + timeout;
    let mut last_snapshot: Vec<StatusSnapshot> = Vec::new();
    let mut last_log = Instant::now()
        .checked_sub(STATUS_LOG_INTERVAL)
        .unwrap_or_else(Instant::now);
    loop {
        match collect_statuses(network, STATUS_POLL_TIMEOUT).await {
            Ok(statuses) => {
                let snapshot: Vec<StatusSnapshot> = status_snapshots(&statuses);
                if snapshot != last_snapshot || last_log.elapsed() >= STATUS_LOG_INTERVAL {
                    eprintln!(
                        "localnet status snapshot (target_height={target_height}): {snapshot:?}"
                    );
                    last_log = Instant::now();
                }
                last_snapshot = snapshot;
                if statuses.iter().all(|status| status.blocks >= target_height) {
                    let first_height = statuses.first().map(|s| s.blocks);
                    if statuses
                        .iter()
                        .all(|status| Some(status.blocks) == first_height)
                    {
                        return Ok(());
                    }
                }
                if Instant::now() >= deadline {
                    return Err(eyre!(
                        "heights failed to converge to {target_height} within {:?}: last_snapshot={last_snapshot:?}",
                        timeout
                    ));
                }
            }
            Err(err) => {
                if Instant::now() >= deadline {
                    return Err(eyre!(
                        "heights failed to converge to {target_height} within {:?}: last_snapshot={last_snapshot:?}, last_error={err:?}",
                        timeout
                    ));
                }
            }
        }
        sleep(Duration::from_millis(200)).await;
    }
}

async fn wait_for_height_quorum_with_bounded_lag(
    network: &Network,
    target_height: u64,
    timeout: Duration,
) -> Result<Vec<Status>> {
    let deadline = Instant::now() + timeout;
    let peer_count = network.peers().len();
    let quorum = commit_quorum_from_len(peer_count).max(1);
    let tolerated_lagging = tolerated_lagging_peers(peer_count);
    let mut last_snapshot: Vec<StatusSnapshot> = Vec::new();
    let mut last_log = Instant::now()
        .checked_sub(STATUS_LOG_INTERVAL)
        .unwrap_or_else(Instant::now);
    loop {
        match collect_statuses(network, STATUS_POLL_TIMEOUT).await {
            Ok(statuses) => {
                let snapshot: Vec<StatusSnapshot> = status_snapshots(&statuses);
                if snapshot != last_snapshot || last_log.elapsed() >= STATUS_LOG_INTERVAL {
                    eprintln!(
                        "localnet status quorum snapshot (target_height={target_height}, quorum={quorum}, tolerated_lagging={tolerated_lagging}): {snapshot:?}"
                    );
                    last_log = Instant::now();
                }
                last_snapshot = snapshot;
                if height_quorum_with_bounded_lag(&statuses, target_height, quorum) {
                    return Ok(statuses);
                }
                if Instant::now() >= deadline {
                    return Err(eyre!(
                        "height quorum failed to reach {target_height} within {:?}: quorum={quorum}, tolerated_lagging={tolerated_lagging}, last_snapshot={last_snapshot:?}",
                        timeout
                    ));
                }
            }
            Err(err) => {
                if Instant::now() >= deadline {
                    return Err(eyre!(
                        "height quorum failed to reach {target_height} within {:?}: quorum={quorum}, tolerated_lagging={tolerated_lagging}, last_snapshot={last_snapshot:?}, last_error={err:?}",
                        timeout
                    ));
                }
            }
        }
        sleep(Duration::from_millis(200)).await;
    }
}

fn height_quorum_with_bounded_lag(statuses: &[Status], target_height: u64, quorum: usize) -> bool {
    if statuses.is_empty() {
        return false;
    }
    if statuses
        .iter()
        .filter(|status| status.blocks >= target_height)
        .count()
        < quorum
    {
        return false;
    }
    let Some((_min_height, max_height)) = status_height_span(statuses) else {
        return false;
    };
    if max_height < target_height {
        return false;
    }
    let tolerated_lagging = statuses.len().saturating_sub(quorum);
    let low_watermark = quorum_low_watermark_height(statuses, tolerated_lagging);
    max_height.saturating_sub(low_watermark) <= 1
}

fn status_height_span(statuses: &[Status]) -> Option<(u64, u64)> {
    let min_height = statuses.iter().map(|status| status.blocks).min()?;
    let max_height = statuses.iter().map(|status| status.blocks).max()?;
    Some((min_height, max_height))
}

fn tolerated_lagging_peers(peer_count: usize) -> usize {
    peer_count.saturating_sub(commit_quorum_from_len(peer_count).max(1))
}

fn quorum_low_watermark_height(statuses: &[Status], tolerated_lagging: usize) -> u64 {
    let mut heights: Vec<_> = statuses.iter().map(|status| status.blocks).collect();
    if heights.is_empty() {
        return 0;
    }
    heights.sort_unstable();
    heights[tolerated_lagging.min(heights.len().saturating_sub(1))]
}

fn scale_duration(duration: Duration, factor: u64) -> Duration {
    let total_ms = duration.as_millis().saturating_mul(u128::from(factor));
    Duration::from_millis(u64::try_from(total_ms).unwrap_or(u64::MAX))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[allow(dead_code)]
struct StatusSnapshot {
    blocks: u64,
    blocks_non_empty: u64,
    queue_size: u64,
    txs_approved: u64,
    txs_rejected: u64,
    view_changes: u32,
}

impl StatusSnapshot {
    fn from_status(status: &Status) -> Self {
        Self {
            blocks: status.blocks,
            blocks_non_empty: status.blocks_non_empty,
            queue_size: status.queue_size,
            txs_approved: status.txs_approved,
            txs_rejected: status.txs_rejected,
            view_changes: status.view_changes,
        }
    }
}

#[derive(Debug)]
struct ThroughputSample {
    phase: Option<String>,
    timestamp_ms: u64,
    statuses: Vec<StatusSnapshot>,
    sumeragi: Vec<SumeragiStatusSnapshot>,
}

#[derive(Clone, Debug, Default)]
struct ThroughputStatusSummary {
    min_blocks: u64,
    max_blocks: u64,
    min_blocks_non_empty: u64,
    max_blocks_non_empty: u64,
    min_txs_approved: u64,
    max_txs_approved: u64,
    max_txs_rejected: u64,
    max_queue_size: u64,
}

impl ThroughputStatusSummary {
    fn from_live_statuses(statuses: &[Status]) -> Self {
        let mut statuses = statuses.iter().map(StatusSnapshot::from_status);
        let Some(first) = statuses.next() else {
            return Self::default();
        };
        let mut summary = Self::from_status(&first);
        for status in statuses {
            summary.include_status(&status);
        }
        summary
    }

    fn from_statuses(statuses: &[StatusSnapshot]) -> Self {
        let Some(first) = statuses.first() else {
            return Self::default();
        };
        let mut summary = Self::from_status(first);
        for status in &statuses[1..] {
            summary.include_status(status);
        }
        summary
    }

    fn from_status(status: &StatusSnapshot) -> Self {
        Self {
            min_blocks: status.blocks,
            max_blocks: status.blocks,
            min_blocks_non_empty: status.blocks_non_empty,
            max_blocks_non_empty: status.blocks_non_empty,
            min_txs_approved: status.txs_approved,
            max_txs_approved: status.txs_approved,
            max_txs_rejected: status.txs_rejected,
            max_queue_size: status.queue_size,
        }
    }

    fn include_status(&mut self, status: &StatusSnapshot) {
        self.min_blocks = self.min_blocks.min(status.blocks);
        self.max_blocks = self.max_blocks.max(status.blocks);
        self.min_blocks_non_empty = self.min_blocks_non_empty.min(status.blocks_non_empty);
        self.max_blocks_non_empty = self.max_blocks_non_empty.max(status.blocks_non_empty);
        self.min_txs_approved = self.min_txs_approved.min(status.txs_approved);
        self.max_txs_approved = self.max_txs_approved.max(status.txs_approved);
        self.max_txs_rejected = self.max_txs_rejected.max(status.txs_rejected);
        self.max_queue_size = self.max_queue_size.max(status.queue_size);
    }

    fn from_statuses_tolerating_lagging(
        statuses: &[StatusSnapshot],
        tolerated_lagging: usize,
    ) -> Self {
        if statuses.is_empty() || tolerated_lagging == 0 {
            return Self::from_statuses(statuses);
        }

        fn low_watermark_after_lagging<I>(values: I, tolerated_lagging: usize) -> u64
        where
            I: IntoIterator<Item = u64>,
        {
            let mut values: Vec<_> = values.into_iter().collect();
            if values.is_empty() {
                return 0;
            }
            values.sort_unstable();
            values[tolerated_lagging.min(values.len().saturating_sub(1))]
        }

        let mut summary = Self::from_statuses(statuses);
        summary.min_blocks = low_watermark_after_lagging(
            statuses.iter().map(|status| status.blocks),
            tolerated_lagging,
        );
        summary.min_blocks_non_empty = low_watermark_after_lagging(
            statuses.iter().map(|status| status.blocks_non_empty),
            tolerated_lagging,
        );
        summary.min_txs_approved = low_watermark_after_lagging(
            statuses.iter().map(|status| status.txs_approved),
            tolerated_lagging,
        );
        summary
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SumeragiStatusSnapshot {
    tx_queue_depth: u64,
    tx_queue_capacity: u64,
    tx_queue_retained_bytes: u64,
    tx_queue_max_retained_bytes: u64,
    tx_queue_saturated: bool,
    tx_queue_saturated_by_count: bool,
    tx_queue_saturated_by_bytes: bool,
    tx_queue_saturated_by_age: bool,
    tx_queue_oldest_queued_age_ms: u64,
}

impl SumeragiStatusSnapshot {
    fn from_status(status: &SumeragiDiagnosticsStatus) -> Self {
        Self {
            tx_queue_depth: status.tx_queue_depth,
            tx_queue_capacity: status.tx_queue_capacity,
            tx_queue_retained_bytes: status.tx_queue_retained_bytes,
            tx_queue_max_retained_bytes: status.tx_queue_max_retained_bytes,
            tx_queue_saturated: status.tx_queue_saturated,
            tx_queue_saturated_by_count: status.tx_queue_saturated_by_count,
            tx_queue_saturated_by_bytes: status.tx_queue_saturated_by_bytes,
            tx_queue_saturated_by_age: status.tx_queue_saturated_by_age,
            tx_queue_oldest_queued_age_ms: status.tx_queue_oldest_queued_age_ms,
        }
    }
}

struct JsonObject(Map);

impl JsonObject {
    fn new() -> Self {
        Self(Map::new())
    }

    fn put(&mut self, key: &'static str, value: Value) {
        self.0.insert(key.to_string(), value);
    }

    fn put_u64(&mut self, key: &'static str, value: u64) {
        self.put(key, value.into());
    }

    fn put_f64(&mut self, key: &'static str, value: f64) {
        self.put(key, value.into());
    }

    fn put_bool(&mut self, key: &'static str, value: bool) {
        self.put(key, value.into());
    }

    fn put_text(&mut self, key: &'static str, value: String) {
        self.put(key, Value::String(value));
    }

    fn put_optional_text(&mut self, key: &'static str, value: Option<String>) {
        self.put(key, value.map_or(Value::Null, Value::String));
    }

    fn put_optional_u64(&mut self, key: &'static str, value: Option<u64>) {
        self.put(key, value.map_or(Value::Null, Value::from));
    }

    fn put_optional(&mut self, key: &'static str, value: Option<Value>) {
        self.put(key, value.unwrap_or(Value::Null));
    }

    fn put_array(&mut self, key: &'static str, values: Vec<Value>) {
        self.put(key, Value::Array(values));
    }

    fn finish(self) -> Value {
        Value::Object(self.0)
    }
}

fn status_snapshot_value(snapshot: &StatusSnapshot) -> Value {
    let mut map = JsonObject::new();

    map.put("blocks", snapshot.blocks.into());
    map.put("blocks_non_empty", snapshot.blocks_non_empty.into());
    map.put("queue_size", snapshot.queue_size.into());
    map.put("txs_approved", snapshot.txs_approved.into());
    map.put("txs_rejected", snapshot.txs_rejected.into());
    map.put("view_changes", (u64::from(snapshot.view_changes)).into());
    map.finish()
}

fn throughput_status_summary_value(summary: &ThroughputStatusSummary) -> Value {
    let mut map = JsonObject::new();
    map.put("min_blocks", summary.min_blocks.into());
    map.put("max_blocks", summary.max_blocks.into());
    map.put("min_blocks_non_empty", summary.min_blocks_non_empty.into());
    map.put("max_blocks_non_empty", summary.max_blocks_non_empty.into());
    map.put("min_txs_approved", summary.min_txs_approved.into());
    map.put("max_txs_approved", summary.max_txs_approved.into());
    map.put("max_txs_rejected", summary.max_txs_rejected.into());
    map.put("max_queue_size", summary.max_queue_size.into());
    map.finish()
}

fn catch_up_target_value(target: Realistic30TpsCatchUpTarget) -> Value {
    let mut map = JsonObject::new();
    map.put("blocks_non_empty", target.blocks_non_empty.into());
    map.put("txs_approved", target.txs_approved.into());
    map.finish()
}

fn convergence_span_value(span: Realistic30TpsConvergenceSpan) -> Value {
    let mut map = JsonObject::new();
    map.put("min_blocks_non_empty", span.min_blocks_non_empty.into());
    map.put("max_blocks_non_empty", span.max_blocks_non_empty.into());
    map.put("min_txs_approved", span.min_txs_approved.into());
    map.put("max_txs_approved", span.max_txs_approved.into());
    map.put("block_gap", (span.block_gap()).into());
    map.put("approved_gap", (span.approved_gap()).into());
    map.finish()
}

fn convergence_window_value(window: &Realistic30TpsConvergenceWindow) -> Value {
    let mut map = JsonObject::new();
    map.put_u64(
        "healed_peer_index",
        u64::try_from(window.healed_peer_index).unwrap_or(u64::MAX),
    );
    map.put_text("healed_fault", window.healed_fault.to_owned());
    map.put("started_ms", window.started_ms.into());
    map.put("ended_ms", window.ended_ms.into());
    map.put_u64(
        "duration_ms",
        window.ended_ms.saturating_sub(window.started_ms),
    );
    map.put_optional("start_span", window.start_span.map(convergence_span_value));
    map.put("end_span", convergence_span_value(window.end_span));
    map.finish()
}

fn catch_up_sample_value(sample: &Realistic30TpsCatchUpSample) -> Value {
    let mut map = JsonObject::new();
    map.put("timestamp_ms", sample.timestamp_ms.into());
    map.put_u64(
        "recovering_peer_index",
        u64::try_from(sample.recovering_peer_index).unwrap_or(u64::MAX),
    );
    map.put("target", catch_up_target_value(sample.target));
    map.put_optional(
        "recovering_status",
        sample.recovering_status.as_ref().map(status_snapshot_value),
    );
    map.put_array(
        "healthy_statuses",
        sample
            .healthy_statuses
            .iter()
            .map(status_snapshot_value)
            .collect(),
    );
    map.put(
        "healthy_summary",
        throughput_status_summary_value(&ThroughputStatusSummary::from_statuses(
            &sample.healthy_statuses,
        )),
    );
    map.put_optional_text("healthy_status_error", sample.healthy_status_error.clone());
    map.put_u64(
        "recovering_no_progress_ms",
        sample.recovering_no_progress_ms,
    );
    map.finish()
}

fn snapshot_observation_value(snapshot: &Realistic30TpsSnapshotObservation) -> Value {
    let mut map = JsonObject::new();
    map.put("store_dir", Value::String(snapshot.store_dir.clone()));
    map.put("data_present", (snapshot.data_present()).into());
    map.put("bundle_complete", (snapshot.bundle_complete()).into());
    map.put_optional_u64("data_bytes", snapshot.data_bytes);
    map.put_optional_u64("digest_bytes", snapshot.digest_bytes);
    map.put_optional_u64("signature_bytes", snapshot.signature_bytes);
    map.put_optional_u64("merkle_bytes", snapshot.merkle_bytes);
    map.put_optional_u64("data_modified_ms", snapshot.data_modified_ms);
    map.put_array(
        "errors",
        snapshot.errors.iter().cloned().map(Value::String).collect(),
    );
    map.finish()
}

fn status_recovery_sample_value(sample: &Realistic30TpsStatusRecoverySample) -> Value {
    let mut map = JsonObject::new();
    map.put_u64(
        "peer_index",
        u64::try_from(sample.peer_index).unwrap_or(u64::MAX),
    );
    map.put("mnemonic", Value::String(sample.mnemonic.clone()));
    map.put("context", Value::String(sample.context.clone()));
    map.put("restart_started_ms", sample.restart_started_ms.into());
    map.put_u64("status_wait_started_ms", sample.status_wait_started_ms);
    map.put("ended_ms", sample.ended_ms.into());
    map.put("total_duration_ms", (sample.total_duration_ms()).into());
    map.put("status_wait_ms", (sample.status_wait_ms()).into());
    map.put("bound_ms", sample.bound_ms.into());
    map.put("recovered", sample.recovered.into());
    map.put_bool("recovered_within_bound", sample.recovered_within_bound());
    map.put("poll_attempts", sample.poll_attempts.into());
    map.put_optional_text("last_error", sample.last_error.clone());
    map.put(
        "snapshot_before_shutdown",
        snapshot_observation_value(&sample.snapshot_before_shutdown),
    );
    map.put(
        "snapshot_after_shutdown",
        snapshot_observation_value(&sample.snapshot_after_shutdown),
    );
    map.put(
        "snapshot_after_status",
        snapshot_observation_value(&sample.snapshot_after_status),
    );
    map.finish()
}

fn fault_window_value(window: &Realistic30TpsFaultWindow) -> Value {
    let mut map = JsonObject::new();
    map.put_u64(
        "peer_index",
        u64::try_from(window.peer_index).unwrap_or(u64::MAX),
    );
    map.put("mnemonic", Value::String(window.mnemonic.clone()));
    map.put("fault", Value::String(window.fault.to_owned()));
    map.put("started_ms", window.started_ms.into());
    map.put("ended_ms", window.ended_ms.map_or(Value::Null, Value::from));
    map.put_optional(
        "duration_ms",
        window
            .ended_ms
            .map(|ended_ms| ended_ms.saturating_sub(window.started_ms).into()),
    );
    map.finish()
}

fn convergence_summary_value(
    windows: &[Realistic30TpsFaultWindow],
    convergence_windows: &[Realistic30TpsConvergenceWindow],
) -> Value {
    let mut map = JsonObject::new();
    let strict_fault_starts_after_convergence =
        realistic_strict_fault_windows_start_after_convergence(windows, convergence_windows);
    let post_heal_lag_windows = convergence_windows
        .iter()
        .filter(|window| {
            window
                .start_span
                .is_some_and(|span| span.block_gap() > 0 || span.approved_gap() > 0)
        })
        .count();
    let max_start_block_gap = convergence_windows
        .iter()
        .filter_map(|window| {
            window
                .start_span
                .map(Realistic30TpsConvergenceSpan::block_gap)
        })
        .max()
        .unwrap_or_default();
    let max_start_approved_gap = convergence_windows
        .iter()
        .filter_map(|window| {
            window
                .start_span
                .map(Realistic30TpsConvergenceSpan::approved_gap)
        })
        .max()
        .unwrap_or_default();
    let max_end_block_gap = convergence_windows
        .iter()
        .map(|window| window.end_span.block_gap())
        .max()
        .unwrap_or_default();
    let max_end_approved_gap = convergence_windows
        .iter()
        .map(|window| window.end_span.approved_gap())
        .max()
        .unwrap_or_default();
    let max_wait_ms = convergence_windows
        .iter()
        .map(|window| window.ended_ms.saturating_sub(window.started_ms))
        .max()
        .unwrap_or_default();

    map.put_bool(
        "strict_fault_starts_after_convergence",
        strict_fault_starts_after_convergence,
    );
    map.put_u64(
        "convergence_windows",
        u64::try_from(convergence_windows.len()).unwrap_or(u64::MAX),
    );
    map.put_u64(
        "post_heal_lag_windows",
        u64::try_from(post_heal_lag_windows).unwrap_or(u64::MAX),
    );
    map.put("max_start_block_gap", max_start_block_gap.into());
    map.put("max_start_approved_gap", max_start_approved_gap.into());
    map.put("max_end_block_gap", max_end_block_gap.into());
    map.put("max_end_approved_gap", max_end_approved_gap.into());
    map.put("max_wait_ms", max_wait_ms.into());
    map.finish()
}

fn status_recovery_summary_value(samples: &[Realistic30TpsStatusRecoverySample]) -> Value {
    let mut map = JsonObject::new();
    let recoveries = samples.len();
    let failures = samples.iter().filter(|sample| !sample.recovered).count();
    let outside_bound = samples
        .iter()
        .filter(|sample| !sample.recovered_within_bound())
        .count();
    let data_present_after_shutdown = samples
        .iter()
        .filter(|sample| sample.snapshot_after_shutdown.data_present())
        .count();
    let complete_bundle_after_shutdown = samples
        .iter()
        .filter(|sample| sample.snapshot_after_shutdown.bundle_complete())
        .count();
    let complete_bundle_after_status = samples
        .iter()
        .filter(|sample| sample.snapshot_after_status.bundle_complete())
        .count();
    let max_total_duration_ms = samples
        .iter()
        .map(Realistic30TpsStatusRecoverySample::total_duration_ms)
        .max()
        .unwrap_or_default();
    let max_status_wait_ms = samples
        .iter()
        .map(Realistic30TpsStatusRecoverySample::status_wait_ms)
        .max()
        .unwrap_or_default();
    let max_bound_ms = samples
        .iter()
        .map(|sample| sample.bound_ms)
        .max()
        .unwrap_or_default();
    map.put_u64("recoveries", u64::try_from(recoveries).unwrap_or(u64::MAX));
    map.put_u64("failures", u64::try_from(failures).unwrap_or(u64::MAX));
    map.put_u64(
        "outside_bound",
        u64::try_from(outside_bound).unwrap_or(u64::MAX),
    );
    map.put_u64(
        "data_present_after_shutdown",
        u64::try_from(data_present_after_shutdown).unwrap_or(u64::MAX),
    );
    map.put_u64(
        "complete_bundle_after_shutdown",
        u64::try_from(complete_bundle_after_shutdown).unwrap_or(u64::MAX),
    );
    map.put_u64(
        "complete_bundle_after_status",
        u64::try_from(complete_bundle_after_status).unwrap_or(u64::MAX),
    );
    map.put("all_recovered", (failures == 0).into());
    map.put("all_recovered_within_bound", (outside_bound == 0).into());
    map.put_bool(
        "all_complete_bundle_after_shutdown",
        complete_bundle_after_shutdown == recoveries,
    );
    map.put_bool(
        "all_complete_bundle_after_status",
        complete_bundle_after_status == recoveries,
    );
    map.put("max_total_duration_ms", max_total_duration_ms.into());
    map.put("max_status_wait_ms", max_status_wait_ms.into());
    map.put("max_bound_ms", max_bound_ms.into());
    map.finish()
}

fn sumeragi_snapshot_value(snapshot: &SumeragiStatusSnapshot) -> Value {
    let mut map = JsonObject::new();
    map.put("tx_queue_depth", snapshot.tx_queue_depth.into());
    map.put("tx_queue_capacity", snapshot.tx_queue_capacity.into());
    map.put_u64("tx_queue_retained_bytes", snapshot.tx_queue_retained_bytes);
    map.put_u64(
        "tx_queue_max_retained_bytes",
        snapshot.tx_queue_max_retained_bytes,
    );
    map.put("tx_queue_saturated", snapshot.tx_queue_saturated.into());
    map.put_bool(
        "tx_queue_saturated_by_count",
        snapshot.tx_queue_saturated_by_count,
    );
    map.put_bool(
        "tx_queue_saturated_by_bytes",
        snapshot.tx_queue_saturated_by_bytes,
    );
    map.put_bool(
        "tx_queue_saturated_by_age",
        snapshot.tx_queue_saturated_by_age,
    );
    map.put_u64(
        "tx_queue_oldest_queued_age_ms",
        snapshot.tx_queue_oldest_queued_age_ms,
    );
    map.finish()
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PeerLogInfo {
    index: u64,
    mnemonic: String,
    stdout_log: Option<String>,
    stderr_log: Option<String>,
}

#[derive(Clone, Debug)]
struct ThroughputArtifactRecipe {
    peers: u64,
    block_time_ms: u64,
    commit_time_ms: u64,
    block_max_txs: u64,
    warmup_blocks: u64,
    steady_blocks: u64,
    total_blocks: u64,
    warmup_txs: u64,
    steady_txs: u64,
    total_txs: u64,
    submit_batch: u64,
    submit_parallelism: u64,
    queue_soft_limit: u64,
    payload_bytes: u64,
    load_kind: String,
    transfer_accounts: u64,
    transfer_initial_balance: u64,
    transfer_max_amount: u64,
    ram_lfe_email_accounts: u64,
    ram_lfe_email_policy: String,
    ram_lfe_program: String,
    rng_seed: u64,
    snapshot_mode: String,
    snapshot_create_every_ms: u64,
    rbc_encoding: String,
    rbc_data_shards: u64,
    rbc_parity_shards: u64,
}

#[derive(Clone, Debug)]
struct ThroughputArtifactSlo {
    commit_p95_ms: u64,
    commit_p99_ms: u64,
    view_change_rate_max: f64,
    backpressure_rate_max: f64,
    queue_saturation_max: f64,
}

#[derive(Debug, Default)]
struct ThroughputArtifacts {
    recipe: Option<ThroughputArtifactRecipe>,
    slo: Option<ThroughputArtifactSlo>,
    metrics: Option<Value>,
    realistic: Option<Value>,
    warmup_metrics: Vec<PeerMetricsSnapshot>,
    after_metrics: Vec<PeerMetricsSnapshot>,
    samples: Vec<ThroughputSample>,
    fault_windows: Vec<Realistic30TpsFaultWindow>,
    status_recovery_samples: Vec<Realistic30TpsStatusRecoverySample>,
    catch_up_samples: Vec<Realistic30TpsCatchUpSample>,
    convergence_windows: Vec<Realistic30TpsConvergenceWindow>,
    error: Option<String>,
}

struct ThroughputMetricInputs<'a> {
    steady_start_statuses: &'a [Status],
    after_statuses: &'a [Status],
    warmup_metrics: Vec<PeerMetricsSnapshot>,
    after_metrics: Vec<PeerMetricsSnapshot>,
    samples: Vec<ThroughputSample>,
    committed_approved: u64,
    warmup_submit_elapsed: Duration,
    steady_submit_elapsed: Duration,
    steady_elapsed: Duration,
}

#[allow(clippy::too_many_lines)]
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn record_throughput_metrics(
    artifacts: &mut ThroughputArtifacts,
    inputs: ThroughputMetricInputs<'_>,
) -> Result<()> {
    let ThroughputMetricInputs {
        steady_start_statuses,
        after_statuses,
        warmup_metrics,
        after_metrics,
        samples,
        committed_approved,
        warmup_submit_elapsed,
        steady_submit_elapsed,
        steady_elapsed,
    } = inputs;
    let recipe = artifacts
        .recipe
        .as_ref()
        .expect("throughput recipe recorded");
    let (
        peer_count,
        warmup_blocks,
        steady_blocks,
        warmup_txs,
        steady_txs,
        submit_batch,
        submit_parallelism,
        queue_soft_limit,
        payload_bytes,
    ) = (
        recipe.peers,
        recipe.warmup_blocks,
        recipe.steady_blocks,
        recipe.warmup_txs,
        recipe.steady_txs,
        recipe.submit_batch,
        recipe.submit_parallelism,
        recipe.queue_soft_limit,
        recipe.payload_bytes,
    );
    let slo = artifacts.slo.as_ref().expect("throughput SLO recorded");
    let (slo_p95_ms, slo_p99_ms, slo_view_change_rate, slo_backpressure_rate, slo_queue_saturation) = (
        slo.commit_p95_ms,
        slo.commit_p99_ms,
        slo.view_change_rate_max,
        slo.backpressure_rate_max,
        slo.queue_saturation_max,
    );

    let max_commit_time_ms = after_statuses
        .iter()
        .map(|status| status.commit_time_ms)
        .max()
        .unwrap_or_default();
    let max_commit_time_allowed =
        THROUGHPUT_COMMIT_TIME_MS.saturating_mul(THROUGHPUT_COMMIT_TIME_MAX_MULTIPLIER);
    let mut min_commit_time_ms = u64::MAX;
    let mut sum_commit_time_ms = 0_u128;
    for status in after_statuses {
        let value = status.commit_time_ms;
        min_commit_time_ms = min_commit_time_ms.min(value);
        sum_commit_time_ms = sum_commit_time_ms.saturating_add(u128::from(value));
    }
    let avg_commit_time_ms = if after_statuses.is_empty() {
        0
    } else {
        (sum_commit_time_ms / u128::from(after_statuses.len() as u64)) as u64
    };
    let min_commit_time_ms = (min_commit_time_ms != u64::MAX)
        .then_some(min_commit_time_ms)
        .unwrap_or_default();
    let (commit_p95_ms, commit_p99_ms, commit_hist_count) =
        commit_time_quantiles(&warmup_metrics, &after_metrics);
    let commit_p95_ms = commit_p95_ms.unwrap_or_default();
    let commit_p99_ms = commit_p99_ms.unwrap_or_default();
    let committed_tps = if steady_elapsed.as_secs_f64() > 0.0 {
        committed_approved as f64 / steady_elapsed.as_secs_f64()
    } else {
        0.0
    };
    let submitted_tps = if steady_submit_elapsed.as_secs_f64() > 0.0 {
        steady_txs as f64 / steady_submit_elapsed.as_secs_f64()
    } else {
        0.0
    };
    let (view_change_avg, view_change_max) = rate_summary(
        &steady_start_statuses
            .iter()
            .map(|status| u64::from(status.view_changes))
            .collect::<Vec<_>>(),
        &after_statuses
            .iter()
            .map(|status| u64::from(status.view_changes))
            .collect::<Vec<_>>(),
        steady_elapsed,
    );
    let metric_counters = |snapshots: &[PeerMetricsSnapshot]| {
        snapshots
            .iter()
            .map(|snapshot| {
                parse_prom_counter(
                    &snapshot.payload,
                    "sumeragi_pacemaker_backpressure_deferrals_total",
                )
                .expect("metrics must expose pacemaker backpressure counter")
            })
            .collect::<Vec<_>>()
    };
    let (backpressure_avg, backpressure_max) = rate_summary(
        &metric_counters(&warmup_metrics),
        &metric_counters(&after_metrics),
        steady_elapsed,
    );
    let (saturated_samples, total_samples, max_queue_depth) = samples
        .iter()
        .flat_map(|sample| &sample.sumeragi)
        .fold((0_u64, 0_u64, 0_u64), |(saturated, total, max), status| {
            (
                saturated.saturating_add(u64::from(status.tx_queue_saturated)),
                total.saturating_add(1),
                max.max(status.tx_queue_depth),
            )
        });
    let queue_saturated_frac = if total_samples > 0 {
        saturated_samples as f64 / total_samples as f64
    } else {
        0.0
    };

    let mut metrics = JsonObject::new();
    metrics.put_f64("submitted_tps", submitted_tps);
    metrics.put_f64("committed_tps", committed_tps);
    metrics.put_u64("commit_p95_ms", commit_p95_ms);
    metrics.put_u64("commit_p99_ms", commit_p99_ms);
    metrics.put_u64("commit_hist_count", commit_hist_count);
    metrics.put_u64("commit_time_ms_min", min_commit_time_ms);
    metrics.put_u64("commit_time_ms_avg", avg_commit_time_ms);
    metrics.put_u64("commit_time_ms_max", max_commit_time_ms);
    metrics.put_f64("view_change_rate_avg", view_change_avg);
    metrics.put_f64("view_change_rate_max", view_change_max);
    metrics.put_f64("backpressure_rate_avg", backpressure_avg);
    metrics.put_f64("backpressure_rate_max", backpressure_max);
    metrics.put_f64("queue_saturated_frac", queue_saturated_frac);
    metrics.put_u64("max_queue_depth", max_queue_depth);
    metrics.put_u64("steady_elapsed_ms", steady_elapsed.as_millis() as u64);
    metrics.put_u64(
        "warmup_submit_elapsed_ms",
        warmup_submit_elapsed.as_millis() as u64,
    );
    metrics.put_u64(
        "steady_submit_elapsed_ms",
        steady_submit_elapsed.as_millis() as u64,
    );
    artifacts.metrics = Some(metrics.finish());
    artifacts.samples = samples;
    artifacts.warmup_metrics = warmup_metrics;
    artifacts.after_metrics = after_metrics;

    eprintln!(
        "localnet throughput metrics: peers={peer_count}, warmup_blocks={warmup_blocks}, steady_blocks={steady_blocks}, warmup_txs={warmup_txs}, steady_txs={steady_txs}, submit_batch={submit_batch}, submit_parallelism={submit_parallelism}, queue_soft_limit={queue_soft_limit}, payload_bytes={payload_bytes}, warmup_submit_elapsed={warmup_submit_elapsed:?}, steady_submit_elapsed={steady_submit_elapsed:?}, steady_elapsed={steady_elapsed:?}, submitted_tps={submitted_tps:.2}, committed_tps={committed_tps:.2}, commit_hist_count={commit_hist_count}, commit_time_ms(min/avg/max/p95/p99)={min_commit_time_ms}/{avg_commit_time_ms}/{max_commit_time_ms}/{commit_p95_ms}/{commit_p99_ms}, view_change_rate(avg/max)={view_change_avg:.4}/{view_change_max:.4}, backpressure_rate(avg/max)={backpressure_avg:.4}/{backpressure_max:.4}, queue_saturated_frac={queue_saturated_frac:.2}, max_queue_depth={max_queue_depth}",
    );
    ensure!(
        max_commit_time_ms <= max_commit_time_allowed,
        "commit time exceeded target: max_commit_time_ms={max_commit_time_ms}, allowed={max_commit_time_allowed}",
    );
    if commit_hist_count > 0 {
        ensure!(
            commit_p95_ms <= slo_p95_ms,
            "p95 commit time exceeded SLO: p95_ms={commit_p95_ms}, slo_p95_ms={slo_p95_ms}",
        );
        ensure!(
            commit_p99_ms <= slo_p99_ms,
            "p99 commit time exceeded SLO: p99_ms={commit_p99_ms}, slo_p99_ms={slo_p99_ms}",
        );
    }
    if slo_view_change_rate > 0.0 {
        ensure!(
            view_change_max <= slo_view_change_rate,
            "view change rate exceeded SLO: max_rate={view_change_max:.4}, slo_rate={slo_view_change_rate:.4}",
        );
    }
    if slo_backpressure_rate > 0.0 {
        ensure!(
            backpressure_max <= slo_backpressure_rate,
            "backpressure deferral rate exceeded SLO: max_rate={backpressure_max:.4}, slo_rate={slo_backpressure_rate:.4}",
        );
    }
    if slo_queue_saturation > 0.0 {
        ensure!(
            queue_saturated_frac <= slo_queue_saturation,
            "queue saturation exceeded SLO: fraction={queue_saturated_frac:.2}, slo={slo_queue_saturation:.2}",
        );
    }
    Ok(())
}

fn persist_throughput_artifacts(
    network: &Network,
    network_dir: &Path,
    artifacts: &ThroughputArtifacts,
) {
    let Some(artifact_root) = std::env::var_os("IROHA_THROUGHPUT_ARTIFACT_DIR") else {
        return;
    };
    let peer_logs = network
        .peers()
        .iter()
        .enumerate()
        .map(|(index, peer)| PeerLogInfo {
            index: u64::try_from(index).unwrap_or(u64::MAX),
            mnemonic: peer.mnemonic().to_string(),
            stdout_log: peer
                .latest_stdout_log_path()
                .map(|path| path.to_string_lossy().into_owned()),
            stderr_log: peer
                .latest_stderr_log_path()
                .map(|path| path.to_string_lossy().into_owned()),
        })
        .collect::<Vec<_>>();
    if let Err(err) = write_throughput_artifacts(
        &PathBuf::from(artifact_root),
        network_dir,
        &peer_logs,
        artifacts,
    ) {
        eprintln!("throughput artifact write failed: {err:?}");
    }
}

fn write_throughput_artifacts(
    artifact_root: &Path,
    network_dir: &Path,
    peer_logs: &[PeerLogInfo],
    artifacts: &ThroughputArtifacts,
) -> Result<PathBuf> {
    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let run_dir = artifact_root.join(format!(
        "throughput-{}",
        u64::try_from(timestamp_ms).unwrap_or(u64::MAX)
    ));
    fs::create_dir_all(&run_dir).wrap_err("create throughput artifact dir")?;

    let metrics_dir = run_dir.join("metrics");
    fs::create_dir_all(&metrics_dir).wrap_err("create metrics dir")?;
    let logs_dir = run_dir.join("logs");
    fs::create_dir_all(&logs_dir).wrap_err("create logs dir")?;

    for snapshot in &artifacts.warmup_metrics {
        let path = metrics_dir.join(format!("{}-warmup.prom", snapshot.peer));
        fs::write(&path, &snapshot.payload)
            .wrap_err_with(|| format!("write warmup metrics {}", path.display()))?;
    }
    for snapshot in &artifacts.after_metrics {
        let path = metrics_dir.join(format!("{}-steady.prom", snapshot.peer));
        fs::write(&path, &snapshot.payload)
            .wrap_err_with(|| format!("write steady metrics {}", path.display()))?;
    }

    let status_samples_value = Value::Array(
        artifacts
            .samples
            .iter()
            .map(|sample| {
                let mut map = JsonObject::new();
                if let Some(phase) = sample.phase.as_ref() {
                    map.put("phase", Value::String(phase.clone()));
                }
                map.put("timestamp_ms", sample.timestamp_ms.into());
                map.put_array(
                    "status",
                    sample.statuses.iter().map(status_snapshot_value).collect(),
                );
                map.put_array(
                    "sumeragi",
                    sample
                        .sumeragi
                        .iter()
                        .map(sumeragi_snapshot_value)
                        .collect(),
                );
                map.finish()
            })
            .collect(),
    );

    let status_path = run_dir.join("status_samples.json");
    let status_json = norito::json::to_json_pretty(&status_samples_value)
        .map_err(|err| eyre!(err.to_string()))?;
    fs::write(&status_path, status_json)
        .wrap_err_with(|| format!("write {}", status_path.display()))?;

    let config_fingerprint = config_fingerprint(network_dir)?;

    let mut summary = JsonObject::new();
    summary.put_text(
        "run_id",
        run_dir
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string(),
    );
    summary.put_u64(
        "timestamp_ms",
        u64::try_from(timestamp_ms).unwrap_or(u64::MAX),
    );
    summary.put_text("network_dir", network_dir.to_string_lossy().to_string());
    summary.put_optional_text("config_fingerprint", config_fingerprint);
    if let Some(error) = artifacts.error.as_ref() {
        summary.put("error", Value::String(error.clone()));
    }
    if !artifacts.fault_windows.is_empty() {
        summary.put_array(
            "fault_windows",
            artifacts
                .fault_windows
                .iter()
                .map(fault_window_value)
                .collect(),
        );
    }
    if !artifacts.status_recovery_samples.is_empty() {
        summary.put_array(
            "status_recovery_samples",
            artifacts
                .status_recovery_samples
                .iter()
                .map(status_recovery_sample_value)
                .collect(),
        );
        summary.put(
            "status_recovery_summary",
            status_recovery_summary_value(&artifacts.status_recovery_samples),
        );
    }
    if !artifacts.catch_up_samples.is_empty() {
        summary.put_array(
            "catch_up_samples",
            artifacts
                .catch_up_samples
                .iter()
                .map(catch_up_sample_value)
                .collect(),
        );
    }
    if !artifacts.convergence_windows.is_empty() {
        summary.put_array(
            "strict_convergence_windows",
            artifacts
                .convergence_windows
                .iter()
                .map(convergence_window_value)
                .collect(),
        );
        summary.put(
            "strict_convergence_summary",
            convergence_summary_value(&artifacts.fault_windows, &artifacts.convergence_windows),
        );
    }

    if let Some(recipe) = artifacts.recipe.as_ref() {
        let mut recipe_map = JsonObject::new();
        recipe_map.put("peers", recipe.peers.into());
        recipe_map.put("block_time_ms", recipe.block_time_ms.into());
        recipe_map.put("commit_time_ms", recipe.commit_time_ms.into());
        recipe_map.put("block_max_txs", recipe.block_max_txs.into());
        recipe_map.put("warmup_blocks", recipe.warmup_blocks.into());
        recipe_map.put("steady_blocks", recipe.steady_blocks.into());
        recipe_map.put("total_blocks", recipe.total_blocks.into());
        recipe_map.put("warmup_txs", recipe.warmup_txs.into());
        recipe_map.put("steady_txs", recipe.steady_txs.into());
        recipe_map.put("total_txs", recipe.total_txs.into());
        recipe_map.put("submit_batch", recipe.submit_batch.into());
        recipe_map.put("submit_parallelism", recipe.submit_parallelism.into());
        recipe_map.put("queue_soft_limit", recipe.queue_soft_limit.into());
        recipe_map.put("payload_bytes", recipe.payload_bytes.into());
        recipe_map.put("load_kind", (recipe.load_kind.clone()).into());
        recipe_map.put("transfer_accounts", recipe.transfer_accounts.into());
        recipe_map.put_u64("transfer_initial_balance", recipe.transfer_initial_balance);
        recipe_map.put("transfer_max_amount", recipe.transfer_max_amount.into());
        recipe_map.put_u64("ram_lfe_email_accounts", recipe.ram_lfe_email_accounts);
        recipe_map.put_text("ram_lfe_email_policy", recipe.ram_lfe_email_policy.clone());
        recipe_map.put("ram_lfe_program", (recipe.ram_lfe_program.clone()).into());
        recipe_map.put("rng_seed", recipe.rng_seed.into());
        recipe_map.put("snapshot_mode", (recipe.snapshot_mode.clone()).into());
        recipe_map.put_u64("snapshot_create_every_ms", recipe.snapshot_create_every_ms);
        recipe_map.put("rbc_encoding", (recipe.rbc_encoding.clone()).into());
        recipe_map.put("rbc_data_shards", recipe.rbc_data_shards.into());
        recipe_map.put("rbc_parity_shards", recipe.rbc_parity_shards.into());
        summary.put("recipe", recipe_map.finish());
    }

    if let Some(slo) = artifacts.slo.as_ref() {
        let mut slo_map = JsonObject::new();
        slo_map.put("commit_p95_ms", slo.commit_p95_ms.into());
        slo_map.put("commit_p99_ms", slo.commit_p99_ms.into());
        slo_map.put("view_change_rate_max", slo.view_change_rate_max.into());
        slo_map.put("backpressure_rate_max", slo.backpressure_rate_max.into());
        slo_map.put("queue_saturation_max", slo.queue_saturation_max.into());
        summary.put("slo", slo_map.finish());
    }

    if let Some(metrics) = artifacts.metrics.as_ref() {
        summary.put("metrics", metrics.clone());
    }

    if let Some(realistic) = artifacts.realistic.as_ref() {
        summary.put("realistic", realistic.clone());
    }

    let peer_logs_value: Vec<Value> = peer_logs
        .iter()
        .map(|peer| {
            let mut map = JsonObject::new();
            let copied_stdout = copy_peer_log_into_artifacts(&logs_dir, peer, "stdout");
            let copied_stderr = copy_peer_log_into_artifacts(&logs_dir, peer, "stderr");
            map.put("index", peer.index.into());
            map.put("mnemonic", Value::String(peer.mnemonic.clone()));
            map.put_optional_text("stdout_log", copied_stdout);
            map.put_optional_text("stderr_log", copied_stderr);
            map.put_optional_text("stdout_log_original", peer.stdout_log.clone());
            map.put_optional_text("stderr_log_original", peer.stderr_log.clone());
            map.finish()
        })
        .collect();
    summary.put("peer_logs", Value::Array(peer_logs_value));
    summary.put_text(
        "status_samples_path",
        status_path.to_string_lossy().to_string(),
    );
    summary.put_text("metrics_dir", metrics_dir.to_string_lossy().to_string());

    let summary_value = summary.finish();
    let summary_path = run_dir.join("summary.json");
    let summary_json =
        norito::json::to_json_pretty(&summary_value).map_err(|err| eyre!(err.to_string()))?;
    fs::write(&summary_path, summary_json)
        .wrap_err_with(|| format!("write {}", summary_path.display()))?;

    Ok(run_dir)
}

fn copy_peer_log_into_artifacts(
    logs_dir: &Path,
    peer: &PeerLogInfo,
    stream: &'static str,
) -> Option<String> {
    let source = match stream {
        "stdout" => peer.stdout_log.as_ref(),
        "stderr" => peer.stderr_log.as_ref(),
        _ => None,
    }?;
    let source_path = Path::new(source);
    if !source_path.is_file() {
        return Some(source.clone());
    }
    let file_name = peer_log_artifact_file_name(peer.index, &peer.mnemonic, stream);
    let dest = logs_dir.join(file_name);
    if let Err(err) = fs::copy(source_path, &dest) {
        eprintln!(
            "failed to copy peer {stream} log for {} from {} to {}: {err:?}",
            peer.mnemonic,
            source_path.display(),
            dest.display()
        );
        return Some(source.clone());
    }
    Some(dest.to_string_lossy().to_string())
}

fn peer_log_artifact_file_name(index: u64, mnemonic: &str, stream: &str) -> String {
    let mut sanitized: String = mnemonic
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() {
        sanitized.push_str("peer");
    }
    format!("{index}-{sanitized}-{stream}.log")
}

#[derive(Clone, Debug, Default)]
struct HistogramSnapshot {
    buckets: Vec<(f64, u64)>,
    sum: f64,
    count: u64,
}

impl HistogramSnapshot {
    #[allow(clippy::float_cmp)]
    fn saturating_sub(&self, baseline: &Self) -> Self {
        let buckets = self
            .buckets
            .iter()
            .map(|(le, count)| {
                let base = baseline
                    .buckets
                    .iter()
                    .find_map(|(base_le, base_count)| (*base_le == *le).then_some(*base_count))
                    .unwrap_or(0);
                (*le, count.saturating_sub(base))
            })
            .collect();
        let sum = (self.sum - baseline.sum).max(0.0);
        let count = self.count.saturating_sub(baseline.count);
        Self {
            buckets,
            sum,
            count,
        }
    }

    #[allow(clippy::cast_precision_loss)]
    fn quantile(&self, quantile: f64) -> Option<f64> {
        if !(0.0..=1.0).contains(&quantile) || self.count == 0 {
            return None;
        }
        let mut buckets = self.buckets.clone();
        buckets.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(Ordering::Equal));
        let target = (quantile * self.count as f64).ceil();
        let mut prev_count = 0_u64;
        let mut prev_le = 0.0;
        for (le, count) in buckets {
            if (count as f64) >= target {
                if le.is_infinite() {
                    return Some(prev_le);
                }
                let bucket_count = count.saturating_sub(prev_count);
                if bucket_count == 0 {
                    return Some(le);
                }
                let ratio = (target - prev_count as f64) / bucket_count as f64;
                return Some((le - prev_le).mul_add(ratio, prev_le));
            }
            prev_count = count;
            prev_le = le;
        }
        Some(prev_le)
    }
}

#[derive(Clone, Debug)]
struct PeerMetricsSnapshot {
    peer: String,
    payload: String,
    commit_time_hist: HistogramSnapshot,
}

#[allow(clippy::float_cmp, single_use_lifetimes)]
fn aggregate_histograms<'a>(
    histograms: impl IntoIterator<Item = &'a HistogramSnapshot>,
) -> HistogramSnapshot {
    let mut buckets: Vec<(f64, u64)> = Vec::new();
    let mut sum = 0.0;
    let mut count = 0_u64;
    for hist in histograms {
        sum += hist.sum;
        count = count.saturating_add(hist.count);
        for (le, bucket_count) in &hist.buckets {
            if let Some(entry) = buckets.iter_mut().find(|(bound, _)| *bound == *le) {
                entry.1 = entry.1.saturating_add(*bucket_count);
            } else {
                buckets.push((*le, *bucket_count));
            }
        }
    }
    buckets.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(Ordering::Equal));
    HistogramSnapshot {
        buckets,
        sum,
        count,
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::float_cmp
)]
fn parse_prom_histogram(payload: &str, metric: &str) -> HistogramSnapshot {
    let mut buckets: Vec<(f64, u64)> = Vec::new();
    let mut sum = 0.0;
    let mut count = 0_u64;
    let bucket_prefix = format!("{metric}_bucket");
    let sum_prefix = format!("{metric}_sum");
    let count_prefix = format!("{metric}_count");

    for line in payload.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let name = match parts.next() {
            Some(name) => name,
            None => continue,
        };
        let value_raw = match parts.next() {
            Some(value) => value,
            None => continue,
        };
        if name.starts_with(&bucket_prefix) {
            let le = name.find("le=\"").and_then(|pos| {
                let rest = &name[pos + 4..];
                rest.find('"').and_then(|end| {
                    let value = &rest[..end];
                    if value == "+Inf" {
                        Some(f64::INFINITY)
                    } else {
                        value.parse::<f64>().ok()
                    }
                })
            });
            let le = match le {
                Some(value) => value,
                None => continue,
            };
            let value = value_raw
                .parse::<u64>()
                .ok()
                .or_else(|| value_raw.parse::<f64>().ok().map(|v| v.round() as u64));
            if let Some(value) = value {
                if let Some(entry) = buckets.iter_mut().find(|(bound, _)| *bound == le) {
                    entry.1 = value;
                } else {
                    buckets.push((le, value));
                }
            }
        } else if name.starts_with(&sum_prefix) {
            if let Ok(value) = value_raw.parse::<f64>() {
                sum = value;
            }
        } else if name.starts_with(&count_prefix) {
            if let Ok(value) = value_raw.parse::<f64>() {
                count = value.round() as u64;
            } else if let Ok(value) = value_raw.parse::<u64>() {
                count = value;
            }
        }
    }

    buckets.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(Ordering::Equal));
    HistogramSnapshot {
        buckets,
        sum,
        count,
    }
}

fn parse_prom_counter(payload: &str, metric: &str) -> Option<u64> {
    payload
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .find_map(|line| {
            let mut parts = line.split_whitespace();
            let name = parts.next()?;
            if name != metric {
                return None;
            }
            let raw = parts.next()?;
            raw.parse::<u64>()
                .ok()
                .or_else(|| raw.parse::<f64>().ok().map(|value| value.round() as u64))
        })
}

fn metrics_url(torii_url: &str) -> String {
    if torii_url.ends_with("/metrics") {
        torii_url.to_string()
    } else if torii_url.ends_with('/') {
        format!("{torii_url}metrics")
    } else {
        format!("{torii_url}/metrics")
    }
}

fn throughput_payload(index: u64, payload_bytes: usize, seed: u64) -> String {
    let prefix = format!("localnet throughput {index} ");
    let mut payload = String::with_capacity(payload_bytes.max(prefix.len()));
    payload.push_str(&prefix);
    if payload.len() < payload_bytes {
        let mut rng = ChaCha8Rng::seed_from_u64(seed ^ index);
        let alphabet = b"abcdefghijklmnopqrstuvwxyz0123456789";
        let remaining = payload_bytes - payload.len();
        for _ in 0..remaining {
            let idx = (rng.next_u32() as usize) % alphabet.len();
            payload.push(alphabet[idx] as char);
        }
    }
    if payload.len() > payload_bytes {
        payload.truncate(payload_bytes);
    }
    payload
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn commit_time_quantiles(
    warmup: &[PeerMetricsSnapshot],
    steady: &[PeerMetricsSnapshot],
) -> (Option<u64>, Option<u64>, u64) {
    if warmup.is_empty() && steady.is_empty() {
        return (None, None, 0);
    }
    let warmup_hist = aggregate_histograms(warmup.iter().map(|s| &s.commit_time_hist));
    let steady_hist = aggregate_histograms(steady.iter().map(|s| &s.commit_time_hist));
    let delta = steady_hist.saturating_sub(&warmup_hist);
    let p95 = delta.quantile(0.95).map(|v| v.round() as u64);
    let p99 = delta.quantile(0.99).map(|v| v.round() as u64);
    (p95, p99, delta.count)
}

#[allow(clippy::cast_precision_loss)]
fn rate_summary(start: &[u64], end: &[u64], elapsed: Duration) -> (f64, f64) {
    let count = start.len().min(end.len());
    let secs = elapsed.as_secs_f64();
    if count == 0 || secs <= 0.0 {
        return (0.0, 0.0);
    }
    let mut sum = 0.0;
    let mut max_rate = 0.0;
    for (start, end) in start.iter().zip(end.iter()).take(count) {
        let delta = end.saturating_sub(*start) as f64 / secs;
        sum += delta;
        if delta > max_rate {
            max_rate = delta;
        }
    }
    (sum / count as f64, max_rate)
}

fn rate_per_second(count: u64, elapsed: Duration) -> f64 {
    let secs = elapsed.as_secs_f64();
    if secs <= 0.0 {
        return 0.0;
    }
    count as f64 / secs
}

fn duration_millis_u64(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn seconds_per_block(elapsed: Duration, blocks: u64) -> f64 {
    if blocks == 0 {
        return 0.0;
    }
    elapsed.as_secs_f64() / blocks as f64
}

fn realistic_target_blocks(
    configured_target_blocks: u64,
    total_txs: u64,
    block_max_txs: u64,
) -> u64 {
    if block_max_txs == 0 {
        return configured_target_blocks;
    }
    configured_target_blocks.max(total_txs.div_ceil(block_max_txs))
}

fn max_queue_size_for_phase(samples: &[ThroughputSample], phase: &str) -> u64 {
    samples
        .iter()
        .filter(|sample| sample.phase.as_deref() == Some(phase))
        .flat_map(|sample| sample.statuses.iter().map(|status| status.queue_size))
        .max()
        .unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
fn realistic_artifact_summary(
    baseline_non_empty: u64,
    baseline_approved: u64,
    target_non_empty: u64,
    target_approved: u64,
    submitted: u64,
    submit_elapsed: Duration,
    load_elapsed: Duration,
    total_elapsed: Duration,
    load_end: ThroughputStatusSummary,
    final_status: ThroughputStatusSummary,
    load_end_produced_blocks: u64,
    produced_blocks: u64,
    samples: &[ThroughputSample],
) -> Value {
    let drain_elapsed = total_elapsed.saturating_sub(load_elapsed);
    let load_committed = load_end.min_txs_approved.saturating_sub(baseline_approved);
    let final_committed = final_status
        .min_txs_approved
        .saturating_sub(baseline_approved);
    let mut summary = JsonObject::new();
    summary.put_u64("baseline_non_empty", baseline_non_empty);
    summary.put_u64("baseline_approved", baseline_approved);
    summary.put_u64("target_non_empty", target_non_empty);
    summary.put_u64("target_approved", target_approved);
    summary.put_u64("submitted", submitted);
    summary.put_u64(
        "load_sample_count",
        samples
            .iter()
            .filter(|sample| sample.phase.as_deref() == Some("load"))
            .count() as u64,
    );
    summary.put_u64("load_elapsed_ms", duration_millis_u64(load_elapsed));
    summary.put_u64("submit_elapsed_ms", duration_millis_u64(submit_elapsed));
    summary.put_u64("drain_elapsed_ms", duration_millis_u64(drain_elapsed));
    summary.put_u64("total_elapsed_ms", duration_millis_u64(total_elapsed));
    summary.put("load_end", throughput_status_summary_value(&load_end));
    summary.put("final", throughput_status_summary_value(&final_status));
    summary.put_u64("load_end_produced_blocks", load_end_produced_blocks);
    summary.put_u64("produced_blocks", produced_blocks);
    summary.put_f64(
        "load_submitted_tps",
        rate_per_second(submitted, submit_elapsed),
    );
    summary.put_f64(
        "load_committed_tps",
        rate_per_second(load_committed, load_elapsed),
    );
    summary.put_f64(
        "final_committed_tps",
        rate_per_second(final_committed, total_elapsed),
    );
    summary.put_f64(
        "load_avg_secs_per_block",
        seconds_per_block(load_elapsed, load_end_produced_blocks),
    );
    summary.put_f64(
        "avg_secs_per_block",
        seconds_per_block(total_elapsed, produced_blocks),
    );
    summary.finish()
}

fn config_fingerprint(root: &Path) -> Result<Option<String>> {
    if !root.exists() {
        return Ok(None);
    }
    let mut paths = Vec::new();
    collect_config_paths(root, &mut paths);
    if paths.is_empty() {
        return Ok(None);
    }
    paths.sort();
    let mut hasher = Blake3Hasher::new();
    for path in paths {
        hasher.update(path.to_string_lossy().as_bytes());
        let contents = fs::read(&path).wrap_err_with(|| format!("read {}", path.display()))?;
        hasher.update(&contents);
    }
    Ok(Some(hasher.finalize().to_hex().to_string()))
}

fn collect_config_paths(root: &Path, output: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_config_paths(&path, output);
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if name.contains("config")
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
        {
            output.push(path);
        }
    }
}
