//! Shared concrete fixtures for the three-lane Nexus localnet tests.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
};

use eyre::{Result, eyre};
use integration_tests::sandbox;
use iroha::client::Client;
use iroha_config::{
    base::WithOrigin,
    kura::{FsyncMode, InitMode},
    parameters::{
        actual::{Kura as KuraConfig, LaneConfig as ActualLaneConfig},
        defaults,
    },
};
use iroha_config_base::toml::{WriteExt as _, Writer as TomlWriter};
use iroha_core::{
    da::proof_policy_bundle,
    kura::Kura,
    query::store::LiveQueryStore,
    state::{State, World},
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::{Account, AccountId},
    asset::{AssetDefinition, AssetDefinitionId, AssetId},
    da::commitment::{DaProofPolicyBundle, DaProofScheme},
    domain::{Domain, DomainId},
    isi::{
        InstructionBox, Mint, Register,
        staking::{ActivatePublicLaneValidator, RegisterPublicLaneValidator},
    },
    metadata::Metadata,
    nexus::{
        DataSpaceId, DataSpaceMetadata, LaneCatalog, LaneConfig as ModelLaneConfig, LaneId,
        LaneStorageProfile, LaneVisibility,
    },
    peer::PeerId,
};
use iroha_primitives::numeric::Quantity;
use norito::json::Value as JsonValue;
use toml::{Table, Value as TomlValue};

pub(super) const NEXUS_ALIAS: &str = "universal";
pub(super) const DS1_ALIAS: &str = "ds1";
pub(super) const DS2_ALIAS: &str = "ds2";
pub(super) const NEXUS_ID_U64: u64 = 0;
pub(super) const DS1_ID_U64: u64 = 1;
pub(super) const DS2_ID_U64: u64 = 2;
pub(super) const NEXUS_LANE_INDEX: u32 = 0;
pub(super) const DS1_LANE_INDEX: u32 = 1;
pub(super) const DS2_LANE_INDEX: u32 = 2;
pub(super) const DS1_MANIFEST_HASH: &str =
    "0100000000000000000000000000000000000000000000000000000000000000";
pub(super) const DS2_MANIFEST_HASH: &str =
    "0200000000000000000000000000000000000000000000000000000000000000";
pub(super) const MULTILANE_TOTAL_PEERS: usize = 12;
pub(super) const MULTILANE_VALIDATORS_PER_LANE: usize = 4;
pub(super) const MULTILANE_VALIDATOR_STAKE: u64 = 2_000;
pub(super) const MULTILANE_FEE_SEED_AMOUNT: u32 = 1_000_000;

pub(super) fn stake_asset_definition_id() -> AssetDefinitionId {
    AssetDefinitionId::new(
        DomainId::try_new("nexus", "universal").expect("nexus domain"),
        "xor".parse().expect("stake asset name"),
    )
}

pub(super) fn stake_asset_id_literal() -> String {
    stake_asset_definition_id().to_string()
}

pub(super) fn nexus_fee_asset_definition_id() -> AssetDefinitionId {
    AssetDefinitionId::new(
        DomainId::try_new("universal", "universal").expect("fee asset domain"),
        "xor".parse().expect("fee asset name"),
    )
}

pub(super) fn cross_dataspace_asset_definitions() -> (AssetDefinitionId, AssetDefinitionId) {
    let domain = DomainId::try_new("nexus", "universal").expect("asset definition domain");
    (
        AssetDefinitionId::new(
            domain.clone(),
            "ds1coin".parse().expect("asset definition name"),
        ),
        AssetDefinitionId::new(domain, "ds2coin".parse().expect("asset definition name")),
    )
}

#[derive(Clone, Copy)]
pub(super) enum MultilaneConfigProfile {
    Standard,
    Autoscale,
    Stark,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) struct ExpectedLaneValidatorBinding {
    pub(super) validator: String,
    pub(super) peer_id: String,
}

#[derive(Clone, Copy)]
enum LaneFixture {
    Core,
    Governance,
    Zk,
    Nexus,
    Ds1,
    Ds2,
}

fn model_lane(fixture: LaneFixture) -> ModelLaneConfig {
    let (id, dataspace_id, alias) = match fixture {
        LaneFixture::Core => (0, DataSpaceId::UNIVERSAL, "core"),
        LaneFixture::Governance => (1, DataSpaceId::new(1), "governance"),
        LaneFixture::Zk => (2, DataSpaceId::new(2), "zk"),
        LaneFixture::Nexus => (
            NEXUS_LANE_INDEX,
            DataSpaceId::new(NEXUS_ID_U64),
            "lane-nexus",
        ),
        LaneFixture::Ds1 => (DS1_LANE_INDEX, DataSpaceId::new(DS1_ID_U64), "lane-ds1"),
        LaneFixture::Ds2 => (DS2_LANE_INDEX, DataSpaceId::new(DS2_ID_U64), "lane-ds2"),
    };
    let (description, visibility, lane_type) = match fixture {
        LaneFixture::Core => (
            Some("Primary execution lane"),
            LaneVisibility::Public,
            Some("default_public"),
        ),
        LaneFixture::Governance => (
            Some("Governance & parliament traffic"),
            LaneVisibility::Restricted,
            Some("governance"),
        ),
        LaneFixture::Zk => (
            Some("Zero-knowledge attachments"),
            LaneVisibility::Restricted,
            Some("attachments"),
        ),
        LaneFixture::Nexus => (None, LaneVisibility::Public, None),
        LaneFixture::Ds1 | LaneFixture::Ds2 => (None, LaneVisibility::Restricted, None),
    };
    ModelLaneConfig {
        id: LaneId::new(id),
        dataspace_id,
        alias: alias.to_owned(),
        description: description.map(str::to_owned),
        visibility,
        lane_type: lane_type.map(str::to_owned),
        governance: None,
        settlement: None,
        storage: LaneStorageProfile::FullReplica,
        proof_scheme: DaProofScheme::default(),
        metadata: BTreeMap::default(),
    }
}

pub(super) fn sample_lanes() -> Vec<ModelLaneConfig> {
    [LaneFixture::Core, LaneFixture::Governance, LaneFixture::Zk]
        .map(model_lane)
        .to_vec()
}

pub(super) fn sample_dataspaces(describe_universal: bool) -> Vec<DataSpaceMetadata> {
    vec![
        DataSpaceMetadata {
            description: describe_universal.then(|| "Single-lane data space".to_owned()),
            ..DataSpaceMetadata::default()
        },
        DataSpaceMetadata {
            id: DataSpaceId::new(1),
            alias: "governance".to_owned(),
            description: Some("Governance proposals & manifests".to_owned()),
            fault_tolerance: 1,
        },
        DataSpaceMetadata {
            id: DataSpaceId::new(2),
            alias: "zk".to_owned(),
            description: Some("Zero-knowledge proofs and attachments".to_owned()),
            fault_tolerance: 1,
        },
    ]
}

pub(super) fn kura_config(store_dir: PathBuf) -> KuraConfig {
    KuraConfig {
        init_mode: InitMode::Strict,
        store_dir: WithOrigin::inline(store_dir),
        max_disk_usage_bytes: defaults::kura::MAX_DISK_USAGE_BYTES,
        blocks_in_memory: defaults::kura::BLOCKS_IN_MEMORY,
        debug_output_new_blocks: false,
        merge_ledger_cache_capacity: defaults::kura::MERGE_LEDGER_CACHE_CAPACITY,
        fsync_mode: FsyncMode::Batched,
        fsync_interval: defaults::kura::FSYNC_INTERVAL,
        block_sync_roster_retention: defaults::kura::BLOCK_SYNC_ROSTER_RETENTION,
        roster_sidecar_retention: defaults::kura::ROSTER_SIDECAR_RETENTION,
        replica_advert: defaults::kura::REPLICA_ADVERT_POLICY,
    }
}

pub(super) fn new_state(kura: Arc<Kura>) -> State {
    let query = LiveQueryStore::start_test();
    #[cfg(feature = "telemetry")]
    let state = State::new(
        World::default(),
        kura,
        query,
        iroha_core::telemetry::StateTelemetry::default(),
    );
    #[cfg(not(feature = "telemetry"))]
    let state = State::new(World::default(), kura, query);
    state
}

pub(super) fn leader_or_highest_height_peer_index(
    network: &sandbox::SerializedNetwork,
    status_client: &Client,
) -> usize {
    let peers = network.peers();
    if peers.is_empty() {
        return 0;
    }
    if let Ok(status) = status_client.get_sumeragi_status()
        && let Ok(index) = usize::try_from(status.leader)
        && let Some(peer) = peers.get(index)
    {
        let leader_height = peer
            .client()
            .get_sumeragi_status()
            .map(|status| status.last_committed_height)
            .unwrap_or(0);
        if leader_height.saturating_add(1) >= status.last_committed_height {
            return index;
        }
    }
    peers
        .iter()
        .enumerate()
        .max_by_key(|(_, peer)| {
            peer.client()
                .get_sumeragi_status()
                .map(|status| status.last_committed_height)
                .unwrap_or(0)
        })
        .map_or(0, |(index, _)| index)
}

pub(super) fn decode_manifest_hash_fixture(raw: &str) -> [u8; 32] {
    assert_eq!(raw.len(), 64);
    let mut hash = [0_u8; 32];
    for (index, chunk) in raw.as_bytes().chunks_exact(2).enumerate() {
        let pair = std::str::from_utf8(chunk).expect("hex pair");
        hash[index] = u8::from_str_radix(pair, 16).expect("manifest hash hex");
    }
    hash
}

pub(super) fn validator_authority_seed(tag: u8, index: usize) -> Vec<u8> {
    let mut seed = vec![0_u8; 32];
    seed[0] = tag;
    seed[1..9].copy_from_slice(&u64::try_from(index).unwrap_or(u64::MAX).to_le_bytes());
    seed
}

pub(super) fn validator_authority_key_pair(
    tag: u8,
    index: usize,
    derivation_context: &'static str,
) -> KeyPair {
    KeyPair::try_from_seed(validator_authority_seed(tag, index), Algorithm::Ed25519)
        .expect(derivation_context)
}

pub(super) fn validator_authority_account(
    tag: u8,
    index: usize,
    derivation_context: &'static str,
) -> AccountId {
    let key_pair = validator_authority_key_pair(tag, index, derivation_context);
    AccountId::new(key_pair.public_key().clone())
}

pub(super) fn deterministic_topology(
    tag: u8,
    peer_count: usize,
    derivation_context: &'static str,
) -> Vec<PeerId> {
    (0..peer_count)
        .map(|index| {
            let key_pair = validator_authority_key_pair(tag, index, derivation_context);
            PeerId::new(key_pair.public_key().clone())
        })
        .collect()
}

fn register_numeric_asset(id: &AssetDefinitionId) -> InstructionBox {
    Register::asset_definition(
        AssetDefinition::numeric(id.clone()).with_name(id.name().to_string()),
    )
    .into()
}

fn mint_asset(
    amount: Quantity,
    definition: &AssetDefinitionId,
    account: &AccountId,
) -> InstructionBox {
    Mint::asset_quantity(amount, AssetId::new(definition.clone(), account.clone())).into()
}

pub(super) fn multilane_genesis_transactions(
    topology: &[PeerId],
    ds1_seed_amount: Quantity,
    ds2_seed_amount: Quantity,
    extra_nexus_validator_fee: bool,
    derivation_context: &'static str,
) -> Vec<Vec<InstructionBox>> {
    assert_eq!(
        topology.len(),
        MULTILANE_TOTAL_PEERS,
        "expected {MULTILANE_TOTAL_PEERS} peers in genesis topology, got {}",
        topology.len()
    );
    let nexus_domain = DomainId::try_new("nexus", "universal").expect("nexus domain");
    let universal_domain = DomainId::try_new("universal", "universal").expect("universal domain");
    let ds1_domain = DomainId::try_new("ds1", "universal").expect("ds1 domain");
    let ds2_domain = DomainId::try_new("ds2", "universal").expect("ds2 domain");
    let stake_asset_id = stake_asset_definition_id();
    let fee_asset_id = nexus_fee_asset_definition_id();
    let (ds1_asset_id, ds2_asset_id) = cross_dataspace_asset_definitions();
    let (alice, bob) = (&*iroha_test_samples::ALICE_ID, &*iroha_test_samples::BOB_ID);
    let fee_seed_amount = Quantity::from(MULTILANE_FEE_SEED_AMOUNT);
    let validator_stake = Quantity::from(MULTILANE_VALIDATOR_STAKE);
    let mut bootstrap = vec![
        Register::domain(Domain::new(nexus_domain)).into(),
        Register::domain(Domain::new(universal_domain)).into(),
        Register::domain(Domain::new(ds1_domain)).into(),
        Register::domain(Domain::new(ds2_domain)).into(),
        register_numeric_asset(&stake_asset_id),
        register_numeric_asset(&fee_asset_id),
        register_numeric_asset(&ds1_asset_id),
        register_numeric_asset(&ds2_asset_id),
        mint_asset(ds1_seed_amount, &ds1_asset_id, alice),
        mint_asset(fee_seed_amount.clone(), &fee_asset_id, alice),
        mint_asset(fee_seed_amount.clone(), &fee_asset_id, bob),
        mint_asset(ds2_seed_amount, &ds2_asset_id, bob),
    ];
    for (index, peer) in topology.iter().enumerate() {
        let lane_index =
            u32::try_from(index / MULTILANE_VALIDATORS_PER_LANE).expect("lane index fits u32");
        let lane_id = LaneId::new(lane_index);
        let validator = validator_authority_account(0xC1, index, derivation_context);
        bootstrap.push(Register::account(Account::new(validator.clone())).into());
        if extra_nexus_validator_fee && lane_index == NEXUS_LANE_INDEX {
            bootstrap.push(mint_asset(
                fee_seed_amount.clone(),
                &fee_asset_id,
                &validator,
            ));
        }
        bootstrap.push(mint_asset(
            validator_stake.clone(),
            &stake_asset_id,
            &validator,
        ));
        bootstrap.push(mint_asset(
            fee_seed_amount.clone(),
            &fee_asset_id,
            &validator,
        ));
        bootstrap.push(
            RegisterPublicLaneValidator::new(
                lane_id,
                validator.clone(),
                peer.clone(),
                validator.clone(),
                validator_stake.clone(),
                Metadata::default(),
            )
            .into(),
        );
        bootstrap.push(ActivatePublicLaneValidator::new(lane_id, validator).into());
    }
    vec![bootstrap]
}

pub(super) fn routed_url(
    client: &Client,
    path_segments: &[String],
    query_pairs: &[(String, String)],
) -> Result<reqwest::Url> {
    let mut url = client.torii_url.clone();
    let torii_url_literal = url.to_string();
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|_| eyre!("torii URL `{torii_url_literal}` cannot accept path segments"))?;
        segments.pop_if_empty();
        for segment in path_segments {
            segments.push(segment);
        }
    }
    if !query_pairs.is_empty() {
        let mut query = url.query_pairs_mut();
        for (key, value) in query_pairs {
            query.append_pair(key, value);
        }
    }
    Ok(url)
}

pub(super) fn assert_fixture_manifest_hashes() {
    let ds1_hash = decode_manifest_hash_fixture(DS1_MANIFEST_HASH);
    let ds2_hash = decode_manifest_hash_fixture(DS2_MANIFEST_HASH);
    assert_eq!(NEXUS_ALIAS, "universal");
    assert_eq!(NEXUS_ID_U64, DataSpaceId::UNIVERSAL.as_u64());
    assert_eq!(DataSpaceId::from_hash(&ds1_hash).as_u64(), DS1_ID_U64);
    assert_eq!(DataSpaceId::from_hash(&ds2_hash).as_u64(), DS2_ID_U64);
    assert_ne!(DataSpaceId::from_hash(&ds1_hash), DataSpaceId::UNIVERSAL);
    assert_ne!(DataSpaceId::from_hash(&ds2_hash), DataSpaceId::UNIVERSAL);
}

pub(super) fn assert_multilane_policy_layout() {
    let bundle = multilane_da_proof_policy_bundle();
    let expected_hash = DaProofPolicyBundle::new(bundle.policies.clone()).policy_hash;
    assert_eq!(bundle.version, DaProofPolicyBundle::VERSION_V1);
    assert_eq!(bundle.policy_hash, expected_hash);
    assert_eq!(bundle.policies.len(), 3);
    assert_eq!(bundle.policies[0].lane_id.as_u32(), 0);
    assert_eq!(bundle.policies[0].dataspace_id.as_u64(), 0);
    assert_eq!(bundle.policies[0].alias, "lane-nexus");
    assert_eq!(bundle.policies[0].proof_scheme, DaProofScheme::MerkleSha256);
    assert_eq!(bundle.policies[1].lane_id.as_u32(), 1);
    assert_eq!(bundle.policies[1].dataspace_id.as_u64(), 1);
    assert_eq!(bundle.policies[1].alias, "lane-ds1");
    assert_eq!(bundle.policies[2].lane_id.as_u32(), 2);
    assert_eq!(bundle.policies[2].dataspace_id.as_u64(), 2);
    assert_eq!(bundle.policies[2].alias, "lane-ds2");
}

fn toml_text(value: &str) -> TomlValue {
    TomlValue::String(value.to_owned())
}

fn lane_config(index: i64, alias: &str, dataspace: &str, visibility: &str) -> TomlValue {
    TomlValue::Table(Table::from_iter([
        ("index".into(), TomlValue::Integer(index)),
        ("alias".into(), toml_text(alias)),
        ("dataspace".into(), toml_text(dataspace)),
        ("visibility".into(), toml_text(visibility)),
        ("metadata".into(), TomlValue::Table(Table::new())),
    ]))
}

fn dataspace_config(
    alias: &str,
    id: i64,
    manifest_hash: Option<&str>,
    description: &str,
) -> TomlValue {
    let mut table = Table::from_iter([
        ("alias".into(), toml_text(alias)),
        ("id".into(), TomlValue::Integer(id)),
        ("description".into(), toml_text(description)),
        ("fault_tolerance".into(), TomlValue::Integer(1)),
    ]);
    if let Some(hash) = manifest_hash {
        table.insert("manifest_hash".into(), toml_text(hash));
    }
    TomlValue::Table(table)
}

fn routing_rule(account: String, lane: i64, dataspace: &str) -> TomlValue {
    let matcher = Table::from_iter([("account".into(), TomlValue::String(account))]);
    TomlValue::Table(Table::from_iter([
        ("lane".into(), TomlValue::Integer(lane)),
        ("dataspace".into(), TomlValue::String(dataspace.to_owned())),
        ("matcher".into(), TomlValue::Table(matcher)),
    ]))
}

pub(super) fn multilane_config_table(
    profile: MultilaneConfigProfile,
    alice_account: String,
    bob_account: String,
    gas_account: String,
    stake_asset_id: String,
    max_validators: i64,
) -> Table {
    let mut table = Table::new();
    {
        let text = TomlValue::String;
        let elected = text("stake_elected".to_owned());
        let mut layer = TomlWriter::new(&mut table);
        layer
            .write(["nexus", "enabled"], true)
            .write(["nexus", "lane_count"], 3_i64);
        if matches!(profile, MultilaneConfigProfile::Autoscale) {
            layer.write(
                ["nexus", "autoscale"],
                TomlValue::Table(Table::from_iter([
                    ("enabled".into(), TomlValue::Boolean(true)),
                    ("min_lanes".into(), TomlValue::Integer(3)),
                    ("max_lanes".into(), TomlValue::Integer(4)),
                    ("target_block_ms".into(), TomlValue::Integer(120_000)),
                    ("scale_out_latency_ratio".into(), TomlValue::Float(1.20)),
                    ("scale_in_latency_ratio".into(), TomlValue::Float(0.80)),
                    ("scale_out_utilization_ratio".into(), TomlValue::Float(0.25)),
                    ("scale_in_utilization_ratio".into(), TomlValue::Float(0.05)),
                    ("scale_out_window_blocks".into(), TomlValue::Integer(2)),
                    ("scale_in_window_blocks".into(), TomlValue::Integer(4)),
                    ("cooldown_blocks".into(), TomlValue::Integer(1)),
                    ("per_lane_target_tps".into(), TomlValue::Integer(100)),
                ])),
            );
        }
        let routing_policy = TomlValue::Table(Table::from_iter([
            ("default_lane".into(), TomlValue::Integer(0)),
            ("default_dataspace".into(), text(NEXUS_ALIAS.to_owned())),
            (
                "rules".into(),
                TomlValue::Array(vec![
                    routing_rule(alice_account, 1, DS1_ALIAS),
                    routing_rule(bob_account, 2, DS2_ALIAS),
                ]),
            ),
        ]));
        let staking = TomlValue::Table(Table::from_iter([
            ("restricted_validator_mode".into(), elected.clone()),
            ("public_validator_mode".into(), elected),
            ("stake_asset_id".into(), text(stake_asset_id)),
            ("stake_escrow_account_id".into(), text(gas_account.clone())),
            ("slash_sink_account_id".into(), text(gas_account)),
            ("max_validators".into(), TomlValue::Integer(max_validators)),
        ]));
        layer
            .write(["norito", "allow_gpu_compression"], false)
            .write(
                ["nexus", "lane_catalog"],
                TomlValue::Array(vec![
                    lane_config(0, "lane-nexus", NEXUS_ALIAS, "public"),
                    lane_config(1, "lane-ds1", DS1_ALIAS, "restricted"),
                    lane_config(2, "lane-ds2", DS2_ALIAS, "restricted"),
                ]),
            )
            .write(
                ["nexus", "dataspace_catalog"],
                TomlValue::Array(vec![
                    dataspace_config(NEXUS_ALIAS, 0, None, "main nexus dataspace"),
                    dataspace_config(
                        DS1_ALIAS,
                        1,
                        Some(DS1_MANIFEST_HASH),
                        "private dataspace one",
                    ),
                    dataspace_config(
                        DS2_ALIAS,
                        2,
                        Some(DS2_MANIFEST_HASH),
                        "private dataspace two",
                    ),
                ]),
            )
            .write(["nexus", "routing_policy"], routing_policy)
            .write(["nexus", "staking"], staking);
        if matches!(profile, MultilaneConfigProfile::Stark) {
            layer.write(["zk", "stark", "enabled"], true);
        }
    }
    table
}

pub(super) fn multilane_da_proof_policy_bundle() -> DaProofPolicyBundle {
    let lanes = [LaneFixture::Nexus, LaneFixture::Ds1, LaneFixture::Ds2]
        .map(model_lane)
        .to_vec();
    let catalog = LaneCatalog::new(std::num::NonZeroU32::new(3).expect("lane count"), lanes)
        .expect("lane catalog");
    proof_policy_bundle(&ActualLaneConfig::from_catalog(&catalog))
}

pub(super) fn lane_validator_snapshot(
    snapshot: &JsonValue,
    context: &str,
) -> Result<(usize, BTreeSet<ExpectedLaneValidatorBinding>)> {
    let root = snapshot
        .as_object()
        .ok_or_else(|| eyre!("{context}: lane validator response is not an object"))?;
    let total = root
        .get("total")
        .and_then(JsonValue::as_u64)
        .ok_or_else(|| eyre!("{context}: lane validator response is missing total"))?;
    let items = root
        .get("items")
        .and_then(JsonValue::as_array)
        .ok_or_else(|| eyre!("{context}: lane validator response is missing items"))?;
    let mut active = BTreeSet::new();
    for item in items {
        let entry = item
            .as_object()
            .ok_or_else(|| eyre!("{context}: validator entry is not an object"))?;
        let validator = entry
            .get("validator")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| eyre!("{context}: validator entry missing validator literal"))?;
        let peer_id = entry
            .get("peer_id")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| eyre!("{context}: validator entry missing peer_id literal"))?;
        let status_type = entry
            .get("status")
            .and_then(JsonValue::as_object)
            .and_then(|status| status.get("type"))
            .and_then(JsonValue::as_str)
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
