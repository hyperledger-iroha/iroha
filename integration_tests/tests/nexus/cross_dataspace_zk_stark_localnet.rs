#![cfg(feature = "stark-network-tests")]
//! Data spaces share public proof outcomes for globally executed work. Check
//! that responses across restricted routes omit the submitted proof bytes.
use super::localnet_npos::npos_override_instruction;
use base64::Engine as _;
use eyre::{Result, ensure, eyre};
use integration_tests::sandbox;
use iroha::{
    client::Client,
    data_model::{
        Level,
        account::{Account, AccountId},
        asset::{AssetDefinition, AssetDefinitionId, AssetId},
        da::commitment::DaProofPolicyBundle,
        domain::Domain,
        isi::{
            ActivatePublicLaneValidator, Grant, InstructionBox, Log, Mint, Register,
            RegisterPublicLaneValidator, consensus_keys::RegisterConsensusKey, zk::VerifyProof,
        },
        nexus::{LaneCatalog, LaneConfig as ModelLaneConfig, LaneVisibility},
        prelude::Quantity,
        proof::{
            ProofAttachment, ProofId, ProofRecord, ProofStatus, VerifyingKeyBox, VerifyingKeyId,
            VerifyingKeyRecord,
        },
        transaction::TransactionEntrypoint,
        zk::{BackendTag, OpenVerifyEnvelope, StarkFriOpenProofV1},
    },
};
use iroha_config::parameters::actual::LaneConfig as ActualLaneConfig;
use iroha_core::{da::proof_policy_bundle, state::derive_committee_key_id};
use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::sumeragi_lanes::{
    SumeragiFixedLane, SumeragiLaneMember, SumeragiLanePolicy, SumeragiLaneRoute,
};
use iroha_executor_data_model::permission::governance::CanManageVerifyingKeys;
use iroha_genesis::GenesisTopologyEntry;
use iroha_model_base::domain::DomainId;
use iroha_model_base::metadata::Metadata;
use iroha_model_base::peer::PeerId;
use iroha_model_base::{topology::DataSpaceId, topology::LaneId};
use iroha_primitives::numeric::NumericSpec;
use iroha_test_network::{
    NetworkBuilder, genesis_participant_committee_key_instructions, read_on_dedicated_thread,
    unexecuted_genesis_factory_with_post_topology,
};
use iroha_test_samples::{ALICE_ID, BOB_ID, BOB_KEYPAIR, SAMPLE_GENESIS_ACCOUNT_ID};
use reqwest::{Client as HttpClient, StatusCode};
use std::{collections::BTreeSet, num::NonZeroU64, time::Duration};
use tokio::time::sleep;
use toml::{Table, Value as TomlValue};
const NEXUS_ALIAS: &str = "universal";
const DS1_ALIAS: &str = "ds1";
const DS2_ALIAS: &str = "ds2";
const NEXUS_ID_U64: u64 = 0;
const DS1_ID_U64: u64 = 1;
const DS2_ID_U64: u64 = 2;
const DS1_MANIFEST_HASH: &str = "0100000000000000000000000000000000000000000000000000000000000000";
const DS2_MANIFEST_HASH: &str = "0200000000000000000000000000000000000000000000000000000000000000";
const NEXUS_LANE_INDEX: u32 = 0;
const DS1_LANE_INDEX: u32 = 1;
const DS2_LANE_INDEX: u32 = 2;
const TOTAL_PEERS: usize = 4;
const VALIDATOR_STAKE_PER_LANE: u64 = 2_000;
const NEXUS_FEE_SEED_AMOUNT: u32 = 1_000_000;
const STATUS_WAIT_TIMEOUT: Duration = Duration::from_secs(45);
const STATUS_POLL_INTERVAL: Duration = Duration::from_millis(200);
const PROOF_FETCH_HTTP_TIMEOUT: Duration = Duration::from_secs(2);
const STARK_BACKEND: &str = iroha_core_zk::stark::STARK_FRI_PROFILE_ID_V1;
const CIRCUIT_ID_VALID: &str =
    "stark/fri/poseidon-x7-goldilocks-6x64-v1:cross-dataspace-verifyproof-v1";
const CIRCUIT_ID_MISMATCH: &str =
    "stark/fri/poseidon-x7-goldilocks-6x64-v1:cross-dataspace-verifyproof-v2";
const VALID_KEY: &str = "cross_ds_stark_verifyproof_ok";
const MISMATCH_KEY: &str = "cross_ds_stark_verifyproof_bad";
const SCHEMA_VALID: &[u8] = b"nexus:cross-dataspace:verifyproof:schema:v1";
const SCHEMA_MISMATCH: &[u8] = b"nexus:cross-dataspace:verifyproof:schema:v2";
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct ExpectedLaneValidatorBinding {
    validator: String,
    peer_id: String,
}
fn validator_authority_account_for_peer(index: usize) -> AccountId {
    let keypair = KeyPair::try_from_seed(validator_authority_seed(index), Algorithm::Ed25519)
        .expect("fixture cross-dataspace STARK validator authority key");
    AccountId::new(keypair.public_key().clone())
}
fn validator_authority_seed(index: usize) -> Vec<u8> {
    let mut seed = vec![0_u8; 32];
    seed[0] = 0xD3;
    seed[1..9].copy_from_slice(&u64::try_from(index).unwrap_or(u64::MAX).to_le_bytes());
    seed
}
#[test]
fn validator_authority_account_uses_checked_seed_derivation() {
    let expected = KeyPair::try_from_seed(validator_authority_seed(2), Algorithm::Ed25519)
        .expect("fixture cross-dataspace STARK validator authority key");
    assert_eq!(
        validator_authority_account_for_peer(2),
        AccountId::new(expected.public_key().clone())
    );
}
fn expected_lane_binding_for_peer(index: usize, peer_id: &PeerId) -> ExpectedLaneValidatorBinding {
    ExpectedLaneValidatorBinding {
        validator: validator_authority_account_for_peer(index).to_string(),
        peer_id: peer_id.to_string(),
    }
}
fn stake_asset_definition_id() -> AssetDefinitionId {
    nexus_fee_asset_definition_id()
}
fn genesis_staking_policy() -> iroha_data_model::block::consensus::PublicLaneStakingPolicy {
    iroha_genesis::default_staking_policy(
        stake_asset_definition_id(),
        ALICE_ID.clone(),
        ALICE_ID.clone(),
    )
}
fn nexus_fee_asset_definition_id() -> AssetDefinitionId {
    AssetDefinitionId::derive_from_components(
        DomainId::try_new("universal", "universal").expect("fee asset domain"),
        "xor".parse().expect("fee asset name"),
    )
}
enum RouteProbeOutcome {
    Approved(NonZeroU64),
    Rejected(NonZeroU64, String),
}
fn render_rejection_reason(reason: &(impl std::fmt::Display + std::fmt::Debug)) -> String {
    let display = reason.to_string();
    let debug = format!("{reason:?}");
    if display == debug {
        display
    } else {
        format!("{display}; details: {debug}")
    }
}
fn localnet_builder() -> NetworkBuilder {
    NetworkBuilder::new()
        .with_peers(TOTAL_PEERS)
        .with_npos_consensus()
        .without_npos_genesis_bootstrap()
        .with_genesis_block(|topology, topology_entries| {
            let post_topology = npos_multilane_genesis_post_topology_transactions(
                topology.as_ref(),
                &topology_entries,
            );
            // The source is signed as permissioned. Let the builder bind the
            // final committee and DA policies together before pre-execution.
            unexecuted_genesis_factory_with_post_topology(
                Vec::new(),
                post_topology,
                topology,
                topology_entries,
                genesis_staking_policy(),
            )
        })
        .with_genesis_instruction(npos_override_instruction(TOTAL_PEERS))
        .with_config_layer(move |layer| {
            let mut lane_nexus = Table::new();
            lane_nexus.insert("index".into(), TomlValue::Integer(0));
            lane_nexus.insert("alias".into(), TomlValue::String("lane-nexus".to_owned()));
            lane_nexus.insert(
                "dataspace".into(),
                TomlValue::String(NEXUS_ALIAS.to_owned()),
            );
            lane_nexus.insert("visibility".into(), TomlValue::String("public".to_owned()));
            lane_nexus.insert("metadata".into(), TomlValue::Table(Table::new()));
            let mut lane_ds1 = Table::new();
            lane_ds1.insert("index".into(), TomlValue::Integer(1));
            lane_ds1.insert("alias".into(), TomlValue::String("lane-ds1".to_owned()));
            lane_ds1.insert("dataspace".into(), TomlValue::String(DS1_ALIAS.to_owned()));
            lane_ds1.insert(
                "visibility".into(),
                TomlValue::String("restricted".to_owned()),
            );
            lane_ds1.insert("metadata".into(), TomlValue::Table(Table::new()));
            let mut lane_ds2 = Table::new();
            lane_ds2.insert("index".into(), TomlValue::Integer(2));
            lane_ds2.insert("alias".into(), TomlValue::String("lane-ds2".to_owned()));
            lane_ds2.insert("dataspace".into(), TomlValue::String(DS2_ALIAS.to_owned()));
            lane_ds2.insert(
                "visibility".into(),
                TomlValue::String("restricted".to_owned()),
            );
            lane_ds2.insert("metadata".into(), TomlValue::Table(Table::new()));
            let mut ds_nexus = Table::new();
            ds_nexus.insert("alias".into(), TomlValue::String(NEXUS_ALIAS.to_owned()));
            ds_nexus.insert(
                "id".into(),
                TomlValue::Integer(i64::try_from(NEXUS_ID_U64).expect("data space id fits i64")),
            );
            ds_nexus.insert(
                "description".into(),
                TomlValue::String("main nexus dataspace".to_owned()),
            );
            ds_nexus.insert("fault_tolerance".into(), TomlValue::Integer(1));
            let mut ds1 = Table::new();
            ds1.insert("alias".into(), TomlValue::String(DS1_ALIAS.to_owned()));
            ds1.insert(
                "id".into(),
                TomlValue::Integer(i64::try_from(DS1_ID_U64).expect("data space id fits i64")),
            );
            ds1.insert(
                "manifest_hash".into(),
                TomlValue::String(DS1_MANIFEST_HASH.to_owned()),
            );
            ds1.insert(
                "description".into(),
                TomlValue::String("private dataspace one".to_owned()),
            );
            ds1.insert("fault_tolerance".into(), TomlValue::Integer(1));
            let mut ds2 = Table::new();
            ds2.insert("alias".into(), TomlValue::String(DS2_ALIAS.to_owned()));
            ds2.insert(
                "id".into(),
                TomlValue::Integer(i64::try_from(DS2_ID_U64).expect("data space id fits i64")),
            );
            ds2.insert(
                "manifest_hash".into(),
                TomlValue::String(DS2_MANIFEST_HASH.to_owned()),
            );
            ds2.insert(
                "description".into(),
                TomlValue::String("private dataspace two".to_owned()),
            );
            ds2.insert("fault_tolerance".into(), TomlValue::Integer(1));
            let mut matcher_alice = Table::new();
            matcher_alice.insert("account".into(), TomlValue::String(ALICE_ID.to_string()));
            let mut rule_alice = Table::new();
            rule_alice.insert("lane".into(), TomlValue::Integer(1));
            rule_alice.insert("dataspace".into(), TomlValue::String(DS1_ALIAS.to_owned()));
            rule_alice.insert("matcher".into(), TomlValue::Table(matcher_alice));
            let mut matcher_bob = Table::new();
            matcher_bob.insert("account".into(), TomlValue::String(BOB_ID.to_string()));
            let mut rule_bob = Table::new();
            rule_bob.insert("lane".into(), TomlValue::Integer(2));
            rule_bob.insert("dataspace".into(), TomlValue::String(DS2_ALIAS.to_owned()));
            rule_bob.insert("matcher".into(), TomlValue::Table(matcher_bob));
            let mut policy = Table::new();
            policy.insert("default_lane".into(), TomlValue::Integer(0));
            policy.insert(
                "default_dataspace".into(),
                TomlValue::String(NEXUS_ALIAS.to_owned()),
            );
            policy.insert(
                "rules".into(),
                TomlValue::Array(vec![
                    TomlValue::Table(rule_alice),
                    TomlValue::Table(rule_bob),
                ]),
            );
            layer
                .write(["nexus", "lane_count"], 3_i64)
                .write(["norito", "allow_gpu_compression"], false)
                .write(
                    ["nexus", "lane_catalog"],
                    TomlValue::Array(vec![
                        TomlValue::Table(lane_nexus),
                        TomlValue::Table(lane_ds1),
                        TomlValue::Table(lane_ds2),
                    ]),
                )
                .write(
                    ["nexus", "dataspace_catalog"],
                    TomlValue::Array(vec![
                        TomlValue::Table(ds_nexus),
                        TomlValue::Table(ds1),
                        TomlValue::Table(ds2),
                    ]),
                )
                .write(["nexus", "routing_policy"], TomlValue::Table(policy))
                .write(
                    ["nexus", "staking", "restricted_validator_mode"],
                    "stake_elected",
                )
                .write(
                    ["nexus", "staking", "public_validator_mode"],
                    "stake_elected",
                )
                .write(
                    ["nexus", "staking", "max_validators"],
                    i64::try_from(TOTAL_PEERS).expect("peer count fits i64"),
                );
        })
}
// The signed policy binds all four validators to both restricted routes.
// Each committee certifies batches for Global execution.
fn restricted_lane_policy(entries: &[GenesisTopologyEntry]) -> SumeragiLanePolicy {
    assert_eq!(entries.len(), TOTAL_PEERS);
    let mut committee = entries
        .iter()
        .map(|entry| SumeragiLaneMember {
            peer: entry.peer.clone(),
            pop: entry
                .pop_bytes()
                .expect("valid topology PoP")
                .expect("lane PoP"),
        })
        .collect::<Vec<_>>();
    committee.sort_by(|left, right| left.peer.cmp(&right.peer));
    let mut policy = SumeragiLanePolicy::for_chain(
        iroha_data_model::parameter::system::SumeragiParameters::default(),
        iroha_sumeragi::availability::recommended_data_availability_layout(),
    );
    for (index, id, account) in [
        (DS1_LANE_INDEX, DS1_ID_U64, &*ALICE_ID),
        (DS2_LANE_INDEX, DS2_ID_U64, &*BOB_ID),
    ] {
        let lane = LaneId::new(index);
        policy.fixed.push(SumeragiFixedLane {
            lane,
            dataspace: DataSpaceId::new(id),
            committee: committee.clone(),
        });
        policy.routes.push(SumeragiLaneRoute {
            lane,
            account: Some(account.to_string()),
            instruction: None,
        });
    }
    policy.validate().expect("signed STARK routes");
    policy
}
fn npos_multilane_genesis_post_topology_transactions(
    topology: &[PeerId],
    topology_entries: &[GenesisTopologyEntry],
) -> Vec<Vec<InstructionBox>> {
    assert_eq!(
        topology.len(),
        TOTAL_PEERS,
        "expected {TOTAL_PEERS} peers in genesis topology, got {}",
        topology.len()
    );
    let universal_domain: DomainId =
        DomainId::try_new("universal", "universal").expect("universal domain");
    let ds1_domain: DomainId = DomainId::try_new("ds1", "universal").expect("ds1 domain");
    let ds2_domain: DomainId = DomainId::try_new("ds2", "universal").expect("ds2 domain");
    let stake_asset_id = stake_asset_definition_id();
    let fee_asset_id = nexus_fee_asset_definition_id();
    let mut bootstrap_tx = vec![
        Register::domain(Domain::new(universal_domain.clone())).into(),
        Register::domain(Domain::new(ds1_domain)).into(),
        Register::domain(Domain::new(ds2_domain)).into(),
        Register::asset_definition({
            let __asset_definition_id = stake_asset_id.clone();
            AssetDefinition::new(
                __asset_definition_id.clone(),
                "XOR".to_owned(),
                NumericSpec::fractional(9),
                iroha_data_model::asset::AssetBalancePolicy::Global,
                Some(universal_domain),
            )
        })
        .into(),
        Mint::asset_quantity(
            NEXUS_FEE_SEED_AMOUNT,
            AssetId::new(fee_asset_id.clone(), ALICE_ID.clone()),
        )
        .into(),
        Mint::asset_quantity(
            NEXUS_FEE_SEED_AMOUNT,
            AssetId::new(fee_asset_id.clone(), BOB_ID.clone()),
        )
        .into(),
    ];
    let mut validator_tx = Vec::new();
    bootstrap_tx.extend(genesis_participant_committee_key_instructions(
        topology_entries,
        topology,
    ));
    let lanes = [NEXUS_LANE_INDEX, DS1_LANE_INDEX, DS2_LANE_INDEX];
    let mint_amount =
        VALIDATOR_STAKE_PER_LANE.saturating_mul(u64::try_from(lanes.len()).unwrap_or(u64::MAX));
    for (index, peer) in topology.iter().enumerate() {
        let validator_id = validator_authority_account_for_peer(index);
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
                NEXUS_FEE_SEED_AMOUNT,
                AssetId::new(fee_asset_id.clone(), validator_id.clone()),
            )
            .into(),
        );
        for lane_index in lanes {
            let lane_id = LaneId::new(lane_index);
            validator_tx.push(
                RegisterPublicLaneValidator::new(
                    lane_id,
                    validator_id.clone(),
                    peer.clone(),
                    validator_id.clone(),
                    Quantity::from(VALIDATOR_STAKE_PER_LANE),
                    Metadata::default(),
                    iroha_data_model::nexus::PublicLaneMonetaryPlanV1::genesis_registration(
                        AssetId::new(stake_asset_id.clone(), validator_id.clone()),
                        AssetId::new(stake_asset_id.clone(), ALICE_ID.clone()),
                        Quantity::from(VALIDATOR_STAKE_PER_LANE),
                    ),
                )
                .into(),
            );
            validator_tx
                .push(ActivatePublicLaneValidator::new(lane_id, validator_id.clone()).into());
        }
    }
    // Key administration is governed. Bind both test keys in the original
    // signed genesis. Neither submitter needs the registry capability.
    bootstrap_tx.push(
        Grant::account_permission(CanManageVerifyingKeys, SAMPLE_GENESIS_ACCOUNT_ID.clone()).into(),
    );
    for (name, circuit, schema, exponent) in [
        (
            VALID_KEY,
            CIRCUIT_ID_VALID,
            SCHEMA_VALID,
            iroha_core_zk::stark::STARK_FRI_CONSENSUS_MIN_N_LOG2,
        ),
        (
            MISMATCH_KEY,
            CIRCUIT_ID_MISMATCH,
            SCHEMA_MISMATCH,
            iroha_core_zk::stark::STARK_FRI_CONSENSUS_MIN_N_LOG2 + 1,
        ),
    ] {
        bootstrap_tx.push(genesis_stark_vk(name, circuit, schema, exponent));
    }
    bootstrap_tx.push(
        iroha_data_model::isi::SetParameter::new(iroha_data_model::parameter::Parameter::Custom(
            restricted_lane_policy(topology_entries).into_custom_parameter(),
        ))
        .into(),
    );
    vec![bootstrap_tx, validator_tx]
}
fn multilane_da_proof_policy_bundle() -> DaProofPolicyBundle {
    let lane_count = std::num::NonZeroU32::new(3).expect("lane count");
    let lanes = vec![
        ModelLaneConfig {
            id: LaneId::new(NEXUS_LANE_INDEX),
            dataspace_id: DataSpaceId::new(NEXUS_ID_U64),
            alias: "lane-nexus".to_owned(),
            visibility: LaneVisibility::Public,
            ..ModelLaneConfig::default()
        },
        ModelLaneConfig {
            id: LaneId::new(DS1_LANE_INDEX),
            dataspace_id: DataSpaceId::new(DS1_ID_U64),
            alias: "lane-ds1".to_owned(),
            visibility: LaneVisibility::Restricted,
            ..ModelLaneConfig::default()
        },
        ModelLaneConfig {
            id: LaneId::new(DS2_LANE_INDEX),
            dataspace_id: DataSpaceId::new(DS2_ID_U64),
            alias: "lane-ds2".to_owned(),
            visibility: LaneVisibility::Restricted,
            ..ModelLaneConfig::default()
        },
    ];
    let catalog = LaneCatalog::new(lane_count, lanes).expect("lane catalog");
    let lane_config = ActualLaneConfig::from_catalog(&catalog);
    proof_policy_bundle(&lane_config)
}
#[test]
fn cross_dataspace_zk_stark_localnet_genesis_preexecution_smoke() {
    let _guard = sandbox::serial_guard();
    let network = localnet_builder().build();
    let genesis = network.genesis();
    let authority = SAMPLE_GENESIS_ACCOUNT_ID.clone();
    iroha_core::block::check_genesis_block(&genesis.0, &authority)
        .expect("configured STARK genesis authenticates after executing its staking plans");
    assert_eq!(
        genesis.0.da_proof_policies(),
        Some(&multilane_da_proof_policy_bundle()),
        "the signed genesis must cover all three configured routes"
    );
    let policies = genesis
        .0
        .external_transactions()
        .filter_map(|tx| match tx.instructions() {
            iroha_data_model::transaction::Executable::Instructions(instructions) => {
                Some(instructions.iter())
            }
            _ => None,
        })
        .flatten()
        .filter_map(|instruction| {
            let set = instruction
                .as_any()
                .downcast_ref::<iroha_data_model::isi::SetParameter>()?;
            let iroha_data_model::parameter::Parameter::Custom(custom) = set.inner() else {
                return None;
            };
            use iroha_data_model::block::consensus::PublicLaneStakingPolicy;
            (custom.id() == &PublicLaneStakingPolicy::parameter_id()).then(|| {
                PublicLaneStakingPolicy::from_custom_parameter(custom)
                    .expect("canonical original signed staking policy")
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(
        policies,
        vec![genesis_staking_policy()],
        "one signed staking policy preserves the fixture's XOR and ALICE custody"
    );
}
fn expected_lane_validators(
    network: &sandbox::SerializedNetwork,
) -> BTreeSet<ExpectedLaneValidatorBinding> {
    network
        .peers()
        .iter()
        .enumerate()
        .map(|(index, peer)| expected_lane_binding_for_peer(index, &peer.id()))
        .collect()
}
fn lane_validator_snapshot(
    snapshot: &norito::json::Value,
    context: &str,
) -> Result<(usize, BTreeSet<ExpectedLaneValidatorBinding>)> {
    let root = snapshot
        .as_object()
        .ok_or_else(|| eyre!("{context}: lane validator response is not an object"))?;
    let total = root
        .get("total")
        .and_then(norito::json::Value::as_u64)
        .ok_or_else(|| eyre!("{context}: lane validator response is missing total"))?;
    let items = root
        .get("items")
        .and_then(norito::json::Value::as_array)
        .ok_or_else(|| eyre!("{context}: lane validator response is missing items"))?;
    let mut active = BTreeSet::new();
    for item in items {
        let entry = item
            .as_object()
            .ok_or_else(|| eyre!("{context}: validator entry is not an object"))?;
        let validator = entry
            .get("validator")
            .and_then(norito::json::Value::as_str)
            .ok_or_else(|| eyre!("{context}: validator entry missing validator literal"))?;
        let peer_id = entry
            .get("peer_id")
            .and_then(norito::json::Value::as_str)
            .ok_or_else(|| eyre!("{context}: validator entry missing peer_id literal"))?;
        let status_type = entry
            .get("status")
            .and_then(norito::json::Value::as_object)
            .and_then(|status| status.get("type"))
            .and_then(norito::json::Value::as_str)
            .ok_or_else(|| eyre!("{context}: validator entry missing status.type"))?;
        if status_type == "Active" {
            active.insert(ExpectedLaneValidatorBinding {
                validator: validator.to_owned(),
                peer_id: peer_id.to_owned(),
            });
        }
    }
    Ok((usize::try_from(total).unwrap_or(usize::MAX), active))
}
async fn wait_for_active_lane_validators(
    client: &Client,
    lane_id: LaneId,
    expected_active: &BTreeSet<ExpectedLaneValidatorBinding>,
    context: &str,
) -> Result<()> {
    let started = tokio::time::Instant::now();
    let mut last_total = 0usize;
    let mut last_active = BTreeSet::new();
    while started.elapsed() <= STATUS_WAIT_TIMEOUT {
        let polling_client = client.clone();
        let snapshot =
            read_on_dedicated_thread(move || polling_client.get_public_lane_validators(lane_id))
                .await
                .map_err(|err| eyre!(err))?;
        let (total, active) = lane_validator_snapshot(&snapshot, context)?;
        last_total = total;
        last_active = active.clone();
        if total == expected_active.len() && active == *expected_active {
            return Ok(());
        }
        sleep(STATUS_POLL_INTERVAL).await;
    }
    Err(eyre!(
        "{context}: timed out waiting for active validators on lane {lane_id}; expected total {} active {:?}, observed total {} active {:?}",
        expected_active.len(),
        expected_active,
        last_total,
        last_active
    ))
}
async fn activate_and_probe_routes(
    network: &sandbox::SerializedNetwork,
    alice: &Client,
    bob: &Client,
) -> Result<()> {
    wait_for_active_lane_validators(
        alice,
        LaneId::new(NEXUS_LANE_INDEX),
        &expected_lane_validators(network),
        "nexus lane validator activation",
    )
    .await?;
    // Two paid Global transactions take the chain to the activation height.
    // The public validator endpoint must not enumerate restricted committees.
    let key = KeyPair::try_from_seed(validator_authority_seed(0), Algorithm::Ed25519)?;
    let activation = network.peer().client_for(
        &validator_authority_account_for_peer(0),
        key.private_key().clone(),
    );
    let operator = network.client();
    let policy = restricted_lane_policy(network.topology_entries());
    read_on_dedicated_thread(move || {
        for height in [2, 3] {
            activation.submit(
                Log::new(Level::INFO, format!("activate STARK routes {height}")),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )?;
        }
        super::tx_query_cross_dataspace_routing_localnet::wait_for_restricted_lane_instances(
            &operator, &policy,
        )
    })
    .await?;
    network.ensure_blocks(3).await?;
    wait_for_route_probe_approval(
        alice,
        alice,
        InstructionBox::from(Log::new(Level::INFO, "route probe ds1".to_owned())),
        LaneId::new(DS1_LANE_INDEX),
        DataSpaceId::new(DS1_ID_U64),
        "route probe ds1",
    )
    .await?;
    wait_for_route_probe_approval(
        bob,
        alice,
        InstructionBox::from(Log::new(Level::INFO, "route probe ds2".to_owned())),
        LaneId::new(DS2_LANE_INDEX),
        DataSpaceId::new(DS2_ID_U64),
        "route probe ds2",
    )
    .await?;
    Ok(())
}
async fn wait_for_route_probe(
    submitter: &Client,
    ledger_reader: &Client,
    instruction: InstructionBox,
    expected_lane_id: LaneId,
    expected_dataspace_id: DataSpaceId,
    context: &str,
) -> Result<RouteProbeOutcome> {
    let account = submitter.account_client()?;
    let mut payload = account.prepare_transaction(iroha::client::AccountTransactionDraft::new(
        [instruction],
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        Metadata::default(),
    ))?;
    let quote = account
        .quote_fees(iroha::client::FeeQuoteRequest::AccountSignature { payload: &payload })
        .await
        .map_err(|err| eyre!("{context}: fee quote failed: {err:#}"))?;
    ensure!(
        payload
            .fee_payment
            .has_same_payer_and_gas_bound(&quote.intent),
        "{context}: quote changed payer or gas bound"
    );
    payload.fee_payment = quote.intent;
    let transaction = account.sign_transaction(payload)?;
    let hash = transaction.hash();
    let submitted = account
        .submit_transaction(&transaction)
        .await
        .map_err(|err| eyre!("{context}: failed to submit route probe transaction: {err}"))?;
    ensure!(submitted == hash, "{context}: changed submission hash");
    // A restricted submitter does not have to receive ledger events. Use
    // the original ledger reader and bind the state-resolved finality result
    // to the same input, committed route and output in its Global carrier.
    // Verification can span several views after signed custody. Use the
    // submitter's original finality budget, independently of the shorter
    // observation window for already-applied public proof records.
    let timeout = submitter.transaction_status_timeout();
    let reader = ledger_reader.clone();
    read_on_dedicated_thread(move || {
        let options = iroha::client::TransactionWaitOptions {
            timeout,
            poll_interval: STATUS_POLL_INTERVAL,
        };
        let (height, applied) = match reader.wait_for_transaction_applied(hash, options) {
            Ok(outcome) => (outcome.block_height, true),
            Err(err) => {
                let Some(failure) = err.chain().find_map(|cause| {
                    cause.downcast_ref::<iroha::client::TransactionFinalityFailure>()
                }) else {
                    return Err(err);
                };
                failure.validate_for_hash(hash)?;
                let status = &failure.response().status;
                ensure!(
                    status.kind == "Rejected",
                    "unexpected terminal status: {}",
                    status.kind
                );
                (status.block_height, false)
            }
        };
        let height = height
            .and_then(NonZeroU64::new)
            .ok_or_else(|| eyre!("missing status height"))?;
        let reader = iroha::blocking::AccountClient::from_client(reader.account_client()?)?;
        let mut stream = reader.blocks().subscribe(height)?;
        let block = stream
            .recv(Some(STATUS_WAIT_TIMEOUT))?
            .ok_or_else(|| eyre!("missing Global block at {height}"))?;
        stream.close()?;
        ensure!(
            block.header().height() == height,
            "wrong Global block height"
        );
        let mut matches = block.network_entrypoints().enumerate().filter(
            |(_, input)| matches!(input,TransactionEntrypoint::External(tx) if tx.hash()==hash),
        );
        let (index, input) = matches
            .next()
            .ok_or_else(|| eyre!("missing original transaction at {height}"))?;
        let expected = iroha_data_model::block::ExternalExecutionContext::new(
            input.hash(),
            expected_lane_id,
            expected_dataspace_id,
        );
        ensure!(
            matches.next().is_none()
                && block.network_entrypoint_count() - index <= block.merged_entrypoint_count()
                && block
                    .execution_context()
                    .and_then(|ctx| ctx.external.get(index))
                    == Some(&expected)
                && block.lane_merge().is_some_and(|section| section
                    .merges
                    .iter()
                    .any(|range| range.lane == expected_lane_id)),
            "original transaction did not merge on the expected route"
        );
        let (_, output) = block
            .network_output_at(u32::try_from(index)?)
            .ok_or_else(|| eyre!("missing Global transaction result"))?;
        ensure!(
            output.result.0.is_ok() == applied,
            "status and execution result disagree"
        );
        Ok(match &output.result.0 {
            Ok(_) => RouteProbeOutcome::Approved(height),
            Err(reason) => RouteProbeOutcome::Rejected(height, render_rejection_reason(reason)),
        })
    })
    .await
    .map_err(|err| eyre!("{context}: {err:#}"))
}
async fn wait_for_route_probe_approval(
    submitter: &Client,
    ledger_reader: &Client,
    instruction: InstructionBox,
    expected_lane_id: LaneId,
    expected_dataspace_id: DataSpaceId,
    context: &str,
) -> Result<NonZeroU64> {
    let outcome = wait_for_route_probe(
        submitter,
        ledger_reader,
        instruction,
        expected_lane_id,
        expected_dataspace_id,
        context,
    )
    .await?;
    match outcome {
        RouteProbeOutcome::Approved(height) => Ok(height),
        RouteProbeOutcome::Rejected(_, reason) => Err(eyre!(
            "{context}: route probe transaction rejected: {reason}"
        )),
    }
}
async fn wait_for_route_probe_rejection(
    submitter: &Client,
    ledger_reader: &Client,
    instruction: InstructionBox,
    expected_lane_id: LaneId,
    expected_dataspace_id: DataSpaceId,
    context: &str,
) -> Result<(NonZeroU64, String)> {
    let outcome = wait_for_route_probe(
        submitter,
        ledger_reader,
        instruction,
        expected_lane_id,
        expected_dataspace_id,
        context,
    )
    .await?;
    match outcome {
        RouteProbeOutcome::Approved(_) => Err(eyre!(
            "{context}: route probe transaction was approved unexpectedly"
        )),
        RouteProbeOutcome::Rejected(height, reason) => Ok((height, reason)),
    }
}
fn sample_stark_vk_box(circuit_id: &str, n_log2: u8) -> VerifyingKeyBox {
    let vk_payload = iroha_core_zk::stark::StarkFriVerifyingKeyV1 {
        version: 1,
        circuit_id: circuit_id.to_owned(),
        n_log2,
        blowup_log2: iroha_core_zk::stark::STARK_FRI_CONSENSUS_MIN_BLOWUP_LOG2,
        fold_arity: 2,
        queries: iroha_core_zk::stark::STARK_FRI_CONSENSUS_MIN_QUERIES,
        merkle_arity: 2,
    };
    let bytes = norito::encode_canonical(&vk_payload).expect("encode stark vk payload");
    VerifyingKeyBox::new(STARK_BACKEND.to_owned(), bytes)
}
fn genesis_stark_vk(name: &str, circuit_id: &str, schema: &[u8], exponent: u8) -> InstructionBox {
    let vk_box = sample_stark_vk_box(circuit_id, exponent);
    let mut record = VerifyingKeyRecord::new(
        1,
        circuit_id,
        BackendTag::Stark,
        "goldilocks",
        Hash::new(schema).into(),
        iroha_core_zk::hash_vk(&vk_box),
    );
    record.status = iroha_data_model::confidential::ConfidentialStatus::Active;
    record.gas_schedule_id = Some("sched_cross_ds".to_owned());
    record.vk_len = vk_box.bytes.len() as u32;
    record.max_proof_bytes = 8 * 1024 * 1024;
    record.key = Some(vk_box);
    iroha_data_model::isi::verifying_keys::RegisterVerifyingKey {
        id: VerifyingKeyId::new(STARK_BACKEND, name),
        record,
    }
    .into()
}
fn build_stark_attachment(
    vk_ref: VerifyingKeyId,
    vk_box: &VerifyingKeyBox,
    circuit_id: &str,
    schema: &[u8],
) -> Result<ProofAttachment> {
    let proof = iroha_core_zk::prove_stark_fri_open_verify_envelope(
        STARK_BACKEND,
        circuit_id,
        vk_box,
        schema,
        vec![vec![[0x11_u8; 32]], vec![[0x22_u8; 32]]],
    )
    .map_err(|err| eyre!(err))?;
    Ok(ProofAttachment::new_ref(
        STARK_BACKEND.to_owned(),
        proof,
        vk_ref,
    ))
}
fn proof_id_for_attachment(attachment: &ProofAttachment) -> ProofId {
    ProofId {
        backend: attachment.backend.clone(),
        proof_hash: iroha_core_zk::hash_proof(&attachment.proof),
    }
}
fn proof_marker(proof_bytes: &[u8]) -> &[u8] {
    // Leave at least 16 bytes after trimming either side to complete
    // base64 groups, even when a binary prefix precedes the proof.
    let width = proof_bytes.len().min(21);
    let start = (proof_bytes.len() - width) / 2;
    &proof_bytes[start..start + width]
}
fn contains_subsequence(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}
fn assert_payload_redacted(payload: &[u8], marker: &[u8], context: &str) -> Result<()> {
    ensure!(marker.len() >= 21, "{context}: incomplete proof marker");
    ensure!(
        !contains_subsequence(payload, marker),
        "{context}: binary proof bytes exposed"
    );
    for encoded in [hex::encode(marker), hex::encode_upper(marker)] {
        ensure!(
            !contains_subsequence(payload, encoded.as_bytes()),
            "{context}: hex proof bytes exposed"
        );
    }
    for offset in 0..3 {
        let group = &marker[offset..offset + 18];
        for alphabet in [
            base64::engine::general_purpose::STANDARD,
            base64::engine::general_purpose::URL_SAFE,
        ] {
            ensure!(
                !contains_subsequence(payload, alphabet.encode(group).as_bytes()),
                "{context}: base64 proof bytes exposed"
            );
        }
    }
    Ok(())
}
#[test]
fn proof_marker_detects_binary_hex_and_embedded_base64_at_every_alignment() {
    let proof: Vec<u8> = (180..=255).collect();
    let marker = proof_marker(&proof);
    assert!(assert_payload_redacted(b"public status", marker, "control").is_ok());
    assert!(assert_payload_redacted(b"", proof_marker(&[]), "empty").is_err());
    for encoded in [
        proof.clone(),
        hex::encode(&proof).into_bytes(),
        hex::encode_upper(&proof).into_bytes(),
    ] {
        assert!(assert_payload_redacted(&encoded, marker, "leak").is_err());
    }
    for prefix in 0..3 {
        let mut framed = vec![0; prefix];
        framed.extend_from_slice(&proof);
        for alphabet in [
            base64::engine::general_purpose::STANDARD,
            base64::engine::general_purpose::URL_SAFE,
        ] {
            assert!(
                assert_payload_redacted(alphabet.encode(&framed).as_bytes(), marker, "leak")
                    .is_err()
            );
        }
    }
}
fn tamper_stark_attachment_inner_envelope(attachment: &ProofAttachment) -> Result<ProofAttachment> {
    let mut tampered = attachment.clone();
    let mut open_verify: OpenVerifyEnvelope = norito::decode_from_bytes(&tampered.proof.bytes)?;
    ensure!(
        open_verify.backend == BackendTag::Stark,
        "tamper helper expected STARK backend envelope"
    );
    let mut open: StarkFriOpenProofV1 = norito::decode_from_bytes(&open_verify.proof_bytes)?;
    ensure!(
        !open.envelope_bytes.is_empty(),
        "tamper helper cannot mutate empty STARK inner envelope"
    );
    let pivot = open.envelope_bytes.len() / 2;
    open.envelope_bytes[pivot] ^= 0x01;
    open_verify.proof_bytes = norito::encode_canonical(&open)?;
    tampered.proof.bytes = norito::encode_canonical(&open_verify)?;
    Ok(tampered)
}
// Only a complete fanout can establish presence or absence. A proxy error,
// an unknown HTTP path and a single missing route prove neither.
fn check_proof_fanout(status: StatusCode, headers: &reqwest::header::HeaderMap) -> Result<()> {
    let matches = |name: &str, expected: &str| {
        headers.get_all(name).iter().count() == 1
            && headers.get(name).is_some_and(|value| value == expected)
    };
    ensure!(
        matches("x-iroha-fanout-routes-attempted", "3"),
        "incomplete proof fanout"
    );
    match status {
        StatusCode::OK => ensure!(
            matches("x-iroha-fanout-routes-succeeded", "3"),
            "partial proof success"
        ),
        StatusCode::NOT_FOUND => ensure!(
            matches("x-iroha-reject-code", "not_found")
                && matches("x-iroha-fanout-routes-succeeded", "0")
                && matches("x-iroha-fanout-routes-not-found", "3"),
            "unconfirmed proof absence"
        ),
        _ => return Err(eyre!("unexpected proof response {status}")),
    }
    Ok(())
}
fn decode_proof_record_payload(payload: &[u8], id: &ProofId) -> Result<ProofRecord> {
    let record: ProofRecord = norito::decode_from_bytes(payload)?;
    ensure!(&record.id == id, "proof response has the wrong identity");
    Ok(record)
}
fn check_absence_payload(payload: &[u8]) -> Result<()> {
    let envelope: iroha_torii_shared::ErrorEnvelope = norito::decode_from_bytes(payload)?;
    ensure!(
        envelope.code == "not_found"
            && envelope.message == "no dataspace returned a matching result"
            && envelope.details.is_none(),
        "incorrect proof absence response"
    );
    Ok(())
}
async fn fetch_proof_record_payload(
    observer: &Client,
    proof_id: &ProofId,
) -> Result<Option<(ProofRecord, Vec<u8>)>> {
    let mut url = observer.endpoint().clone();
    {
        let mut segments = url
            .path_segments_mut()
            .expect("torii_url must be a base URL");
        segments.clear();
        let proof_id_string = proof_id.to_string();
        segments.extend(["v1", "proofs", proof_id_string.as_str()]);
    }
    let response = HttpClient::builder()
        .timeout(PROOF_FETCH_HTTP_TIMEOUT)
        .build()?
        .get(url)
        .header("Accept", "application/x-norito")
        .send()
        .await?;
    let status = response.status();
    check_proof_fanout(status, response.headers())?;
    let payload = response.bytes().await?.to_vec();
    if status == StatusCode::NOT_FOUND {
        check_absence_payload(&payload)?;
        return Ok(None);
    }
    let record = decode_proof_record_payload(&payload, proof_id)?;
    Ok(Some((record, payload)))
}
// A 404 from a peer that has only persisted the carrier is inconclusive.
// Wait for applied State before inspecting a single public response.
async fn wait_for_proof_observer(observer: &Client, height: NonZeroU64) -> Result<()> {
    let deadline = tokio::time::Instant::now() + STATUS_WAIT_TIMEOUT;
    loop {
        let status = crate::status_poll::read_until(deadline, || async {
            observer.status().get().await.map_err(Into::into)
        })
        .await?;
        if status.blocks >= height.get() {
            return Ok(());
        }
        let wake = tokio::time::Instant::now() + STATUS_POLL_INTERVAL;
        tokio::time::sleep_until(wake.min(deadline)).await;
    }
}

async fn require_public_proof(
    observers: [&Client; 3],
    attachment: &ProofAttachment,
    vk: &VerifyingKeyBox,
    height: NonZeroU64,
    status: ProofStatus,
) -> Result<()> {
    let expected = ProofRecord {
        id: proof_id_for_attachment(attachment),
        vk_ref: Some(attachment.vk_ref.clone()),
        vk_commitment: Some(iroha_core_zk::hash_vk(vk)),
        status,
        verified_at_height: Some(height.get()),
        bridge: None,
    };
    let marker = proof_marker(&attachment.proof.bytes);
    for (observer, context) in observers
        .into_iter()
        .zip(["ds1 peer", "ds2 peer", "nexus peer"])
    {
        wait_for_proof_observer(observer, height).await?;
        let (record, payload) = fetch_proof_record_payload(observer, &expected.id)
            .await?
            .ok_or_else(|| eyre!("{context}: missing proof at {height}"))?;
        assert_payload_redacted(&payload, marker, context)?;
        ensure!(
            record == expected,
            "{context}: proof record differs from committed outcome at {height}"
        );
    }
    Ok(())
}
async fn wait_for_absent_proof_record(
    observers: [&Client; 2],
    proof_id: &ProofId,
    height: NonZeroU64,
) -> Result<()> {
    for observer in observers {
        wait_for_proof_observer(observer, height).await?;
    }
    let deadline = tokio::time::Instant::now() + STATUS_WAIT_TIMEOUT;
    loop {
        for observer in observers {
            ensure!(
                fetch_proof_record_payload(observer, proof_id)
                    .await?
                    .is_none(),
                "unexpected proof record after rejection at {height}"
            );
        }
        if tokio::time::Instant::now() >= deadline {
            return Ok(());
        }
        sleep(STATUS_POLL_INTERVAL).await;
    }
}

#[tokio::test]
#[ignore = "starts a disposable four-validator network and proves a native STARK"]
async fn stark_cross_dataspace_verifyproof_validity_without_payload_leak() -> Result<()> {
    // Finish CPU-bound proof generation before opening any network clients.
    let valid_vk_id = VerifyingKeyId::new(STARK_BACKEND, VALID_KEY);
    let valid_vk_box = sample_stark_vk_box(
        CIRCUIT_ID_VALID,
        iroha_core_zk::stark::STARK_FRI_CONSENSUS_MIN_N_LOG2,
    );
    let attachment =
        build_stark_attachment(valid_vk_id, &valid_vk_box, CIRCUIT_ID_VALID, SCHEMA_VALID)?;
    let Some(network) = sandbox::start_network_async_or_skip(
        localnet_builder(),
        stringify!(stark_cross_dataspace_verifyproof_validity_without_payload_leak),
    )
    .await?
    else {
        return Ok(());
    };
    network.ensure_blocks(1).await?;
    let alice = network.peers()[0].client().client().clone();
    let bob = network.peers()[1]
        .client_for(&BOB_ID, BOB_KEYPAIR.private_key().clone())
        .client()
        .clone();
    let nexus_observer = network.peers()[2].client().client().clone();
    activate_and_probe_routes(&network, &alice, &bob).await?;
    let height = wait_for_route_probe_approval(
        &alice,
        &alice,
        InstructionBox::from(VerifyProof::new(attachment.clone())),
        LaneId::new(DS1_LANE_INDEX),
        DataSpaceId::new(DS1_ID_U64),
        "verifyproof submit ds1",
    )
    .await?;
    require_public_proof(
        [&alice, &bob, &nexus_observer],
        &attachment,
        &valid_vk_box,
        height,
        ProofStatus::Verified,
    )
    .await
}
#[tokio::test]
#[ignore = "starts a disposable four-validator network and proves a native STARK"]
async fn stark_cross_dataspace_verifyproof_validity_ds2_submission_without_payload_leak()
-> Result<()> {
    // Finish CPU-bound proof generation before opening any network clients.
    let valid_vk_id = VerifyingKeyId::new(STARK_BACKEND, VALID_KEY);
    let valid_vk_box = sample_stark_vk_box(
        CIRCUIT_ID_VALID,
        iroha_core_zk::stark::STARK_FRI_CONSENSUS_MIN_N_LOG2,
    );
    let attachment =
        build_stark_attachment(valid_vk_id, &valid_vk_box, CIRCUIT_ID_VALID, SCHEMA_VALID)?;
    let Some(network) = sandbox::start_network_async_or_skip(
        localnet_builder(),
        stringify!(stark_cross_dataspace_verifyproof_validity_ds2_submission_without_payload_leak),
    )
    .await?
    else {
        return Ok(());
    };
    network.ensure_blocks(1).await?;
    let alice = network.peers()[0].client().client().clone();
    let bob = network.peers()[1]
        .client_for(&BOB_ID, BOB_KEYPAIR.private_key().clone())
        .client()
        .clone();
    let nexus_observer = network.peers()[2].client().client().clone();
    activate_and_probe_routes(&network, &alice, &bob).await?;
    let height = wait_for_route_probe_approval(
        &bob,
        &alice,
        InstructionBox::from(VerifyProof::new(attachment.clone())),
        LaneId::new(DS2_LANE_INDEX),
        DataSpaceId::new(DS2_ID_U64),
        "verifyproof submit ds2",
    )
    .await?;
    require_public_proof(
        [&alice, &bob, &nexus_observer],
        &attachment,
        &valid_vk_box,
        height,
        ProofStatus::Verified,
    )
    .await
}
#[tokio::test]
#[ignore = "starts a disposable four-validator network and proves a native STARK"]
async fn stark_cross_dataspace_verifyproof_rejection_without_payload_leak() -> Result<()> {
    // Finish CPU-bound proof generation before opening any network clients.
    let valid_vk_id = VerifyingKeyId::new(STARK_BACKEND, VALID_KEY);
    let valid_vk_box = sample_stark_vk_box(
        CIRCUIT_ID_VALID,
        iroha_core_zk::stark::STARK_FRI_CONSENSUS_MIN_N_LOG2,
    );
    let mismatch_vk_id = VerifyingKeyId::new(STARK_BACKEND, MISMATCH_KEY);
    let valid_attachment =
        build_stark_attachment(valid_vk_id, &valid_vk_box, CIRCUIT_ID_VALID, SCHEMA_VALID)?;
    let mismatched_attachment = ProofAttachment::new_ref(
        STARK_BACKEND.to_owned(),
        valid_attachment.proof.clone(),
        mismatch_vk_id,
    );
    let Some(network) = sandbox::start_network_async_or_skip(
        localnet_builder(),
        stringify!(stark_cross_dataspace_verifyproof_rejection_without_payload_leak),
    )
    .await?
    else {
        return Ok(());
    };
    network.ensure_blocks(1).await?;
    let alice = network.peers()[0].client().client().clone();
    let bob = network.peers()[1]
        .client_for(&BOB_ID, BOB_KEYPAIR.private_key().clone())
        .client()
        .clone();
    let nexus_observer = network.peers()[2].client().client().clone();
    activate_and_probe_routes(&network, &alice, &bob).await?;
    let (height, rejection_reason) = wait_for_route_probe_rejection(
        &alice,
        &alice,
        InstructionBox::from(VerifyProof::new(mismatched_attachment.clone())),
        LaneId::new(DS1_LANE_INDEX),
        DataSpaceId::new(DS1_ID_U64),
        "verifyproof submit ds1 mismatched vk",
    )
    .await?;
    ensure!(
        rejection_reason.contains("proof verifying key circuit mismatch"),
        "wrong key rejected for unrelated reason: {rejection_reason}"
    );
    let proof_id = proof_id_for_attachment(&mismatched_attachment);
    wait_for_absent_proof_record([&bob, &nexus_observer], &proof_id, height).await?;
    let mut malformed_attachment = valid_attachment.clone();
    // Empty bytes fail structural admission before execution. A one-byte
    // payload is admissible but cannot be an OpenVerifyEnvelope.
    malformed_attachment.proof.bytes.truncate(1);
    ensure!(malformed_attachment.structural_error().is_none());
    let (height, malformed_rejection_reason) = wait_for_route_probe_rejection(
        &alice,
        &alice,
        InstructionBox::from(VerifyProof::new(malformed_attachment.clone())),
        LaneId::new(DS1_LANE_INDEX),
        DataSpaceId::new(DS1_ID_U64),
        "verifyproof submit ds1 malformed proof",
    )
    .await?;
    ensure!(
        malformed_rejection_reason
            .contains("proofs for this backend must use OpenVerifyEnvelope payload"),
        "malformed proof rejected for unrelated reason: {malformed_rejection_reason}"
    );
    let malformed_proof_id = proof_id_for_attachment(&malformed_attachment);
    wait_for_absent_proof_record([&bob, &nexus_observer], &malformed_proof_id, height).await?;
    Ok(())
}
#[tokio::test]
#[ignore = "starts a disposable four-validator network and proves a native STARK"]
async fn stark_cross_dataspace_verifyproof_tampered_payload_rejected_without_payload_leak()
-> Result<()> {
    // Finish CPU-bound proof generation before opening any network clients.
    let valid_vk_id = VerifyingKeyId::new(STARK_BACKEND, VALID_KEY);
    let valid_vk_box = sample_stark_vk_box(
        CIRCUIT_ID_VALID,
        iroha_core_zk::stark::STARK_FRI_CONSENSUS_MIN_N_LOG2,
    );
    let valid_attachment =
        build_stark_attachment(valid_vk_id, &valid_vk_box, CIRCUIT_ID_VALID, SCHEMA_VALID)?;
    let tampered_attachment = tamper_stark_attachment_inner_envelope(&valid_attachment)?;
    let Some(network) = sandbox::start_network_async_or_skip(
        localnet_builder(),
        stringify!(
            stark_cross_dataspace_verifyproof_tampered_payload_rejected_without_payload_leak
        ),
    )
    .await?
    else {
        return Ok(());
    };
    network.ensure_blocks(1).await?;
    let alice = network.peers()[0].client().client().clone();
    let bob = network.peers()[1]
        .client_for(&BOB_ID, BOB_KEYPAIR.private_key().clone())
        .client()
        .clone();
    let nexus_observer = network.peers()[2].client().client().clone();
    activate_and_probe_routes(&network, &alice, &bob).await?;
    let height = wait_for_route_probe_approval(
        &alice,
        &alice,
        InstructionBox::from(VerifyProof::new(tampered_attachment.clone())),
        LaneId::new(DS1_LANE_INDEX),
        DataSpaceId::new(DS1_ID_U64),
        "verifyproof submit ds1 tampered payload",
    )
    .await?;
    require_public_proof(
        [&alice, &bob, &nexus_observer],
        &tampered_attachment,
        &valid_vk_box,
        height,
        ProofStatus::Rejected,
    )
    .await
}
#[cfg(test)]
mod tests {
    use super::{
        DS1_ID_U64, DS1_MANIFEST_HASH, DS2_ID_U64, DS2_MANIFEST_HASH, NEXUS_ALIAS, NEXUS_ID_U64,
        ProofId, STARK_BACKEND, StatusCode, check_proof_fanout, decode_proof_record_payload,
    };
    use iroha::data_model::proof::{ProofRecord, ProofStatus};
    use iroha_model_base::topology::DataSpaceId;
    fn sample_proof_id() -> ProofId {
        ProofId {
            backend: STARK_BACKEND.into(),
            proof_hash: [0xAB; 32],
        }
    }
    fn decode_manifest_hash_fixture(raw: &str) -> [u8; 32] {
        assert_eq!(raw.len(), 64);
        let mut hash = [0_u8; 32];
        for (idx, chunk) in raw.as_bytes().chunks_exact(2).enumerate() {
            let pair = std::str::from_utf8(chunk).expect("hex pair");
            hash[idx] = u8::from_str_radix(pair, 16).expect("manifest hash hex");
        }
        hash
    }
    #[test]
    fn dataspace_fixture_manifest_hashes_derive_config_ids() {
        let ds1_hash = decode_manifest_hash_fixture(DS1_MANIFEST_HASH);
        let ds2_hash = decode_manifest_hash_fixture(DS2_MANIFEST_HASH);
        assert_eq!(NEXUS_ALIAS, "universal");
        assert_eq!(NEXUS_ID_U64, DataSpaceId::UNIVERSAL.as_u64());
        assert_eq!(DataSpaceId::from_hash(&ds1_hash).as_u64(), DS1_ID_U64);
        assert_eq!(DataSpaceId::from_hash(&ds2_hash).as_u64(), DS2_ID_U64);
        assert_ne!(DataSpaceId::from_hash(&ds1_hash), DataSpaceId::UNIVERSAL);
        assert_ne!(DataSpaceId::from_hash(&ds2_hash), DataSpaceId::UNIVERSAL);
    }
    #[test]
    fn decode_proof_record_payload_rejects_partial_json() {
        let payload = format!(
            r#"{{
                "id": {{
                    "backend": "{backend}",
                    "proof_hash": "{proof_hash}"
                }},
                "status": "Rejected"
            }}"#,
            backend = STARK_BACKEND,
            proof_hash = hex::encode([0xAB; 32]),
        );
        assert!(decode_proof_record_payload(payload.as_bytes(), &sample_proof_id()).is_err());
    }
    #[test]
    fn decode_proof_record_payload_accepts_norito_record_payload() {
        let record = ProofRecord {
            id: sample_proof_id(),
            vk_ref: None,
            vk_commitment: None,
            status: ProofStatus::Verified,
            verified_at_height: None,
            bridge: None,
        };
        let payload = norito::to_bytes(&record).expect("encode norito proof record");
        let mut other = record.id.clone();
        other.proof_hash[0] ^= 1;
        assert!(decode_proof_record_payload(&payload, &other).is_err());
        let decoded =
            decode_proof_record_payload(&payload, &record.id).expect("decode norito payload");
        assert_eq!(decoded.id, record.id);
        assert_eq!(decoded.status, ProofStatus::Verified);
    }
    #[test]
    fn proof_fanout_requires_all_three_routes_and_exact_absence() {
        let mut absence = iroha_torii_shared::ErrorEnvelope::new(
            "not_found",
            "no dataspace returned a matching result",
        );
        super::check_absence_payload(&norito::to_bytes(&absence).unwrap()).unwrap();
        absence.message.push_str(" unexpected content");
        assert!(super::check_absence_payload(&norito::to_bytes(&absence).unwrap()).is_err());
        let mut headers = reqwest::header::HeaderMap::new();
        assert!(check_proof_fanout(StatusCode::NOT_FOUND, &headers).is_err());
        let successes = "x-iroha-fanout-routes-succeeded";
        headers.insert("x-iroha-fanout-routes-attempted", "3".parse().unwrap());
        headers.insert(successes, "2".parse().unwrap());
        assert!(check_proof_fanout(StatusCode::OK, &headers).is_err());
        headers.insert(successes, "3".parse().unwrap());
        check_proof_fanout(StatusCode::OK, &headers).unwrap();
        headers.insert(successes, "0".parse().unwrap());
        headers.insert("x-iroha-reject-code", "not_found".parse().unwrap());
        assert!(check_proof_fanout(StatusCode::NOT_FOUND, &headers).is_err());
        headers.insert("x-iroha-fanout-routes-not-found", "3".parse().unwrap());
        check_proof_fanout(StatusCode::NOT_FOUND, &headers).unwrap();
        headers.append(successes, "1".parse().unwrap());
        assert!(check_proof_fanout(StatusCode::NOT_FOUND, &headers).is_err());
    }
}

#[test]
fn route_proof_binds_the_native_profile_and_detects_tampering() -> Result<()> {
    let key = sample_stark_vk_box(
        CIRCUIT_ID_VALID,
        iroha_core_zk::stark::STARK_FRI_CONSENSUS_MIN_N_LOG2,
    );
    let attachment = build_stark_attachment(
        VerifyingKeyId::new(STARK_BACKEND, "probe"),
        &key,
        CIRCUIT_ID_VALID,
        SCHEMA_VALID,
    )?;
    assert!(
        iroha_core_zk::verify_backend(STARK_BACKEND, &attachment.proof, Some(&key))
            .expect("verify original")
    );
    let mut truncated = attachment.clone();
    truncated.proof.bytes.truncate(1);
    assert!(truncated.structural_error().is_none());
    assert!(norito::decode_from_bytes::<OpenVerifyEnvelope>(&truncated.proof.bytes).is_err());
    truncated.proof.bytes.clear();
    assert!(truncated.structural_error().is_some());
    let tampered = tamper_stark_attachment_inner_envelope(&attachment)?;
    assert!(
        !iroha_core_zk::verify_backend(STARK_BACKEND, &tampered.proof, Some(&key))
            .expect("verify tampered")
    );
    Ok(())
}

#[test]
fn genesis_staking_plans_bind_funded_validators_to_configured_custody() {
    iroha_test_network::init_instruction_registry();
    let entries = (0..4)
        .map(|index| {
            let key = iroha_crypto::KeyPair::try_from_seed(
                vec![index + 1; 32],
                iroha_crypto::Algorithm::BlsNormal,
            )
            .expect("deterministic genesis staking validator");
            GenesisTopologyEntry::new(
                PeerId::new(key.public_key().clone()),
                iroha_crypto::bls_normal_pop_prove(key.private_key())
                    .expect("deterministic genesis staking validator PoP"),
            )
        })
        .collect::<Vec<_>>();
    let topology = entries
        .iter()
        .map(|entry| entry.peer.clone())
        .collect::<Vec<_>>();
    let transactions = npos_multilane_genesis_post_topology_transactions(&topology, &entries);
    let committee_registrations = transactions
        .iter()
        .flatten()
        .filter_map(|instruction| instruction.as_any().downcast_ref::<RegisterConsensusKey>())
        .collect::<Vec<_>>();
    assert_eq!(committee_registrations.len(), TOTAL_PEERS);
    for (registration, peer) in committee_registrations.iter().zip(&topology) {
        assert_eq!(registration.id, derive_committee_key_id(peer.public_key()));
    }
    let key_ids = transactions
        .iter()
        .flatten()
        .filter_map(|instruction| {
            instruction
                .as_any()
                .downcast_ref::<iroha_data_model::isi::verifying_keys::RegisterVerifyingKey>()
        })
        .map(|registration| {
            let id = registration.id();
            assert!(
                iroha_core_zk::validate_and_prepare_verifying_key_record_v1(
                    id,
                    registration.record()
                )
                .expect("valid STARK key")
                .is_some()
            );
            id.clone()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        key_ids,
        [
            VerifyingKeyId::new(STARK_BACKEND, VALID_KEY),
            VerifyingKeyId::new(STARK_BACKEND, MISMATCH_KEY)
        ]
    );
    let registrations = transactions
        .iter()
        .flatten()
        .filter_map(|instruction| {
            instruction
                .as_any()
                .downcast_ref::<RegisterPublicLaneValidator>()
        })
        .collect::<Vec<_>>();
    assert_eq!(registrations.len(), 12);
    for registration in registrations {
        assert_eq!(
            registration.monetary_plan.network_scope,
            iroha_data_model::nexus::PublicLaneMonetaryScopeV1::Genesis
        );
        assert_eq!(registration.monetary_plan.valid_until_height, 1);
        assert_eq!(
            registration.monetary_plan.source_asset,
            iroha_data_model::asset::AssetId::new(
                stake_asset_definition_id(),
                registration.validator.clone()
            )
        );
        assert_eq!(
            registration.monetary_plan.destination_asset,
            iroha_data_model::asset::AssetId::new(stake_asset_definition_id(), ALICE_ID.clone())
        );
        assert_eq!(
            registration.monetary_plan.amount,
            registration.initial_stake
        );
        assert_eq!(
            registration.monetary_plan.precondition,
            iroha_data_model::nexus::PublicLaneMonetaryPreconditionV1::Registration(
                iroha_data_model::nexus::PublicLaneMonetaryRegistrationV1 {
                    activation_height: 1
                }
            )
        );
    }
}
