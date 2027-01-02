//! Tests for compiled profiles, `derive(n)` and the profile digests.

use super::*;
use crate::parameters::defaults;
use crate::parameters::user;
use iroha_data_model::{account::AccountId, asset::AssetDefinitionId};
use iroha_model_base::{domain::DomainId, name::Name};

fn sora() -> Profile {
    Profile::compiled(ProfileId::SoraNexusV1).expect("sora-nexus-v1 loads")
}

fn value_at<'a>(table: &'a toml::Table, key: &str) -> &'a toml::Value {
    let mut segments = key.split('.');
    let first = segments.next().expect("non-empty key");
    let mut value = table
        .get(first)
        .unwrap_or_else(|| panic!("missing `{key}`"));
    for segment in segments {
        value = value
            .get(segment)
            .unwrap_or_else(|| panic!("missing `{key}`"));
    }
    value
}

fn integer_at(table: &toml::Table, key: &str) -> i64 {
    value_at(table, key)
        .as_integer()
        .unwrap_or_else(|| panic!("`{key}` is not an integer"))
}

fn string_at<'a>(table: &'a toml::Table, key: &str) -> &'a str {
    value_at(table, key)
        .as_str()
        .unwrap_or_else(|| panic!("`{key}` is not a string"))
}

fn set(table: &mut toml::Table, key: &str, value: toml::Value) {
    let path: Vec<&str> = key.split('.').collect();
    let (leaf, parent) = path.split_last().unwrap();
    let mut cursor = table;
    for segment in parent {
        cursor = cursor
            .entry((*segment).to_owned())
            .or_insert_with(|| toml::Value::Table(toml::Table::new()))
            .as_table_mut()
            .unwrap();
    }
    cursor.insert((*leaf).to_owned(), value);
}

#[test]
fn every_compiled_profile_loads_with_its_identity() {
    for (id, discriminant) in [
        (ProfileId::SoraNexusV1, 369),
        (ProfileId::SoraNexusV1Qual, 369),
        (ProfileId::IrohaDevV1, 753),
    ] {
        let profile = Profile::compiled(id).unwrap_or_else(|error| panic!("{id}: {error}"));
        assert_eq!(profile.id(), id);
        assert_eq!(profile.version(), 1);
        assert_eq!(profile.chain_discriminant(), discriminant);
        assert_eq!(profile.node_tunable(), ["logger.level", "logger.filter"]);
        for role in ProfileRole::ALL {
            assert!(profile.role(role).contains_key("sumeragi"), "{id} {role}");
        }
        assert_eq!(
            profile.genesis_recipe().consensus_mode(),
            if id == ProfileId::IrohaDevV1 {
                ConsensusMode::Permissioned
            } else {
                ConsensusMode::Npos
            }
        );
    }
}

#[test]
fn compiled_validator_key_policy_matches_genesis_and_runtime_defaults() {
    let genesis =
        norito::json::to_value(&iroha_data_model::parameter::system::SumeragiParameters::default())
            .expect("serialize public genesis parameters");
    let algorithms = defaults::sumeragi::key_allowed_algorithms();
    assert_eq!(
        genesis.as_object().unwrap().get("key_allowed_algorithms"),
        Some(&norito::json::to_value(&algorithms).unwrap()),
    );
    let expected = algorithms
        .iter()
        .map(|algorithm| toml::Value::String(algorithm.as_static_str().to_owned()))
        .collect::<Vec<_>>();
    for id in ProfileId::ALL {
        let profile = Profile::compiled(id).unwrap();
        assert_eq!(
            value_at(profile.static_config(), "sumeragi.keys.allowed_algorithms")
                .as_array()
                .unwrap(),
            &expected,
            "{id} must admit the exact committed consensus policy"
        );
    }
}

#[test]
fn shipping_gossip_profiles_and_execution_overlay_carry_the_default_frame() {
    let expected = i64::try_from(defaults::network::MAX_FRAME_BYTES_TX_GOSSIP.get())
        .expect("default gossip frame bound fits the TOML integer");
    assert_eq!(expected, 17 * 1024 * 1024);
    assert!(
        defaults::network::MAX_FRAME_BYTES_TX_GOSSIP
            <= defaults::network::MAX_PLAINTEXT_FRAME_BYTES
    );
    for id in [ProfileId::SoraNexusV1, ProfileId::SoraNexusV1Qual] {
        let profile = Profile::compiled(id).unwrap();
        assert_eq!(
            integer_at(&profile.static_config, "network.max_frame_bytes_tx_gossip"),
            expected
        );
    }
    let overlay: toml::Table = toml::from_str(include_str!(
        "../../../../configs/soranexus/execution-proof-transport.toml"
    ))
    .unwrap();
    assert_eq!(
        integer_at(&overlay, "network.max_frame_bytes_tx_gossip"),
        expected
    );
}

#[test]
fn profile_and_role_names_roundtrip() {
    for id in ProfileId::ALL {
        assert_eq!(id.as_str().parse::<ProfileId>(), Ok(id));
        assert_eq!(id.to_string(), id.as_str());
    }
    assert_eq!(
        "sora-nexus-v2".parse::<ProfileId>(),
        Err(ProfileError::UnknownProfile("sora-nexus-v2".to_owned()))
    );
    for role in ProfileRole::ALL {
        assert_eq!(role.as_str().parse::<ProfileRole>(), Ok(role));
        assert_eq!(role.to_string(), role.as_str());
    }
    assert!(matches!(
        "voter".parse::<ProfileRole>(),
        Err(ProfileError::UnknownRole(_))
    ));
}

#[test]
fn sora_nexus_v1_carries_the_deployed_taira_shape() {
    let profile = sora();
    let recipe = profile.genesis_recipe();
    assert_eq!(recipe.block_cadence_ms, 5_000);
    assert_eq!(recipe.epoch_length_blocks, 3_600);
    let derive = profile.derive_inputs();
    assert_eq!(derive.authenticated_non_validator_sources, 4);
    assert_eq!(derive.max_external_committee_peers, 12);
    // Baseline catalog: core system lanes plus the public `nexus` lane, no customer dataspace.
    let lanes = value_at(profile.static_config(), "nexus.lane_catalog")
        .as_array()
        .unwrap();
    let aliases: Vec<&str> = lanes
        .iter()
        .map(|lane| lane.get("alias").and_then(toml::Value::as_str).unwrap())
        .collect();
    assert_eq!(aliases, ["core", "governance", "zk", "nexus"]);
    assert_eq!(integer_at(profile.static_config(), "nexus.lane_count"), 4);
    let dataspaces: Vec<&str> = derive
        .dataspace_catalog
        .iter()
        .map(|entry| entry.get("alias").and_then(toml::Value::as_str).unwrap())
        .collect();
    assert_eq!(dataspaces, ["universal", "nexus"]);
    assert!(
        !profile.static_config()["nexus"]
            .as_table()
            .unwrap()
            .contains_key("registry")
    );
    assert_eq!(
        value_at(profile.static_config(), "sumeragi")
            .as_table()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        ["keys"],
        "the profile binds only the consensus key policy; block limits are chain parameters"
    );
    assert!(
        profile
            .derived_config(&profile.derive(4).unwrap())
            .get("sumeragi")
            .is_none(),
        "validator counts derive network capacity, not consensus node settings"
    );
    assert_eq!(profile.host().systemd_memory_max, "4G");
    assert_eq!(profile.host().systemd_cpu_quota, "200%");
    assert_eq!(
        integer_at(profile.policy(), "snapshot.create_every_ms"),
        600_000
    );
    assert_eq!(
        value_at(
            profile.role(ProfileRole::Validator),
            "soracloud_runtime.production_mode"
        )
        .as_bool(),
        Some(true)
    );
    for role in [ProfileRole::LaneValidator, ProfileRole::Observer] {
        assert_eq!(
            value_at(profile.role(role), "soracloud_runtime.production_mode").as_bool(),
            Some(false)
        );
    }
}

/// Every governance role and the VPN operator is its own keyless role account, never the published
/// sample key of the code defaults (which Kagami's Taira output still uses). Every protocol
/// custody role is the profile's keyless custody account, which has no signing key (Kagami derived
/// its equivalent from each genesis key). Staking and fees both use the canonical XOR, as the code
/// defaults and Kagami's Taira output do.
#[test]
fn sora_nexus_v1_literals_are_the_defaults_for_discriminant_369() {
    let profile = sora();
    let published_sample = defaults::governance::bond_escrow_account_id()
        .to_i105_for_discriminant(369)
        .unwrap();
    let static_config = profile.static_config();
    for role in KeylessRole::ALL {
        let section = if role.is_static() {
            static_config
        } else {
            profile.policy()
        };
        let expected = keyless_role_account(ProfileId::SoraNexusV1, role)
            .to_i105_for_discriminant(369)
            .unwrap();
        let literal = string_at(section, role.config_key());
        assert_eq!(literal, expected, "{}", role.config_key());
        assert_ne!(literal, published_sample, "{}", role.config_key());
    }
    let custody = protocol_custody_account(ProfileId::SoraNexusV1)
        .to_i105_for_discriminant(369)
        .unwrap();
    for account in [
        &profile
            .genesis_recipe()
            .public_lane_staking
            .stake_escrow_account_id,
        &profile
            .genesis_recipe()
            .public_lane_staking
            .slash_sink_account_id,
    ] {
        assert_eq!(account.to_i105_for_discriminant(369).unwrap(), custody);
    }
    for account in [
        &profile.genesis_recipe().root_fees.fee_sink_account_id,
        &profile
            .genesis_recipe()
            .root_fees
            .sponsor_vault_custody_account_id,
    ] {
        assert_eq!(account.to_i105_for_discriminant(369).unwrap(), custody);
    }
    assert!(
        static_config["nexus"].get("fees").is_none(),
        "fees are authored by genesis recipe"
    );
    assert!(
        static_config["pipeline"].get("gas").is_none(),
        "pipeline fee policy belongs exclusively to committed parameters"
    );
    let asset = |domain: &str| {
        AssetDefinitionId::derive_from_components(
            DomainId::parse_fully_qualified(domain).unwrap(),
            "xor".parse::<Name>().unwrap(),
        )
        .to_string()
    };
    assert_eq!(
        profile
            .genesis_recipe()
            .root_fees
            .fee_asset_id
            .canonical_address(),
        defaults::nexus::fees::fee_asset_id()
    );
    assert_eq!(
        profile
            .genesis_recipe()
            .root_fees
            .fee_asset_id
            .canonical_address(),
        asset("universal.universal")
    );
    assert_eq!(
        string_at(profile.policy(), "torii.faucet.asset_definition_id"),
        asset("universal.universal")
    );
    assert_eq!(
        profile
            .genesis_recipe()
            .public_lane_staking
            .stake_asset_id
            .canonical_address(),
        defaults::nexus::fees::fee_asset_id()
    );
    assert_eq!(
        profile
            .genesis_recipe()
            .public_lane_staking
            .stake_asset_id
            .canonical_address(),
        asset("universal.universal")
    );
}

/// The custody account is a keyless derivation scoped to the base profile. The code-default
/// custody and governance literals belong to the published sample key and must not be reused.
#[test]
fn every_compiled_profile_keeps_stake_and_slashes_in_its_keyless_custody() {
    for (id, base) in [
        (ProfileId::SoraNexusV1, ProfileId::SoraNexusV1),
        (ProfileId::SoraNexusV1Qual, ProfileId::SoraNexusV1),
        (ProfileId::IrohaDevV1, ProfileId::IrohaDevV1),
    ] {
        let profile = Profile::compiled(id).unwrap();
        let staking = &profile.genesis_recipe().public_lane_staking;
        let custody = protocol_custody_account(base);
        assert_eq!(staking.stake_escrow_account_id, custody, "{id}");
        assert_eq!(staking.slash_sink_account_id, custody, "{id}");
    }
}

#[test]
fn protocol_custody_account_is_keyless_and_profile_scoped() {
    let sora = protocol_custody_account(ProfileId::SoraNexusV1);
    assert_eq!(sora, protocol_custody_account(ProfileId::SoraNexusV1));
    assert_ne!(sora, protocol_custody_account(ProfileId::IrohaDevV1));
    assert_eq!(
        sora,
        AccountId::protocol(
            iroha_data_model::account::protocol_domains::PROFILE_PROTOCOL_CUSTODY,
            &[b"sora-nexus-v1"]
        )
    );
    assert_ne!(sora, defaults::governance::bond_escrow_account_id());
    let _default = iroha_data_model::account::address::ChainDiscriminantGuard::enter(
        defaults::common::chain_discriminant(),
    );
    assert_ne!(
        sora,
        AccountId::parse_encoded(&defaults::pipeline::gas_tech_account()).unwrap()
    );
}

/// Each keyless role has its own account, scoped to the base profile, distinct from the custody
/// account and from the published sample key.
#[test]
fn keyless_role_accounts_are_distinct_and_profile_scoped() {
    let accounts: std::collections::BTreeSet<_> = KeylessRole::ALL
        .into_iter()
        .map(|role| keyless_role_account(ProfileId::SoraNexusV1, role))
        .collect();
    assert_eq!(accounts.len(), KeylessRole::ALL.len());
    assert!(!accounts.contains(&protocol_custody_account(ProfileId::SoraNexusV1)));
    assert!(!accounts.contains(&defaults::governance::bond_escrow_account_id()));
    assert_ne!(
        keyless_role_account(ProfileId::SoraNexusV1, KeylessRole::BondEscrow),
        keyless_role_account(ProfileId::IrohaDevV1, KeylessRole::BondEscrow)
    );
    assert_eq!(
        keyless_role_account(ProfileId::SoraNexusV1, KeylessRole::BondEscrow),
        AccountId::protocol(
            iroha_data_model::account::protocol_domains::PROFILE_KEYLESS_ROLE,
            &[b"sora-nexus-v1", b"gov.bond_escrow_account"]
        )
    );
    assert!(
        KeylessRole::ALL
            .iter()
            .all(|role| { role.is_static() == role.config_key().starts_with("gov.") })
    );
}

/// Profiles configure local implementations, while signed genesis owns ordinary admission.
#[test]
fn profiles_do_not_install_local_crypto_admission_authorities() {
    use iroha_config_base::util::Emitter;
    for id in ProfileId::ALL {
        let profile = Profile::compiled(id).unwrap();
        let table = profile
            .static_config()
            .get("crypto")
            .and_then(toml::Value::as_table)
            .expect("profile local crypto options")
            .clone();
        assert!(!table.contains_key("allowed_signing"));
        assert!(!table.contains_key("curves"));
        let user = ConfigReader::new()
            .without_env()
            .with_toml_source(TomlSource::inline(table))
            .read_and_complete::<user::Crypto>()
            .expect("local options parse");
        let mut emitter = Emitter::new();
        let _local = user.parse(&mut emitter);
        emitter.into_result().unwrap();
    }
}

/// TODO: delete together with `defaults::taira` at the P8 cutover.
#[test]
fn sora_nexus_v1_policy_matches_defaults_taira() {
    use defaults::taira;
    let profile = sora();
    let policy = profile.policy();
    let expect = |key: &str, value: u64| {
        assert_eq!(
            u64::try_from(integer_at(policy, key)).unwrap(),
            value,
            "{key} drifted from defaults::taira"
        );
    };
    expect(
        "soracloud_runtime.hydration_concurrency",
        taira::HYDRATION_CONCURRENCY as u64,
    );
    expect(
        "soracloud_runtime.prepared_runtime_cache_capacity",
        taira::PREPARED_RUNTIME_CACHE_CAPACITY as u64,
    );
    expect(
        "soracloud_runtime.inrou.guest_image_max_bytes",
        taira::INROU_GUEST_IMAGE_MAX_BYTES,
    );
    expect(
        "soracloud_runtime.inrou.max_cpu_millis",
        u64::from(taira::INROU_MAX_CPU_MILLIS),
    );
    expect(
        "soracloud_runtime.inrou.max_memory_bytes",
        taira::INROU_MAX_MEMORY_BYTES,
    );
    expect(
        "soracloud_runtime.inrou.max_storage_bytes",
        taira::INROU_MAX_STORAGE_BYTES,
    );
    // `iroha3d_taira` guards `TAIRA_INROU_{START,STOP}_GRACE_MS_V1`.
    expect("soracloud_runtime.inrou.start_grace_ms", 30_000);
    expect("soracloud_runtime.inrou.stop_grace_ms", 10_000);
    expect(
        "nexus.storage.local_budget_bytes",
        taira::NEXUS_STORAGE_BUDGET_BYTES,
    );
    expect(
        "nexus.storage.max_wsv_memory_bytes",
        taira::NEXUS_MAX_WSV_MEMORY_BYTES,
    );
    expect(
        "nexus.storage.disk_budget_weights.kura_blocks_bps",
        u64::from(taira::NEXUS_KURA_BLOCKS_BPS),
    );
    expect(
        "nexus.storage.disk_budget_weights.wsv_snapshots_bps",
        u64::from(taira::NEXUS_WSV_SNAPSHOTS_BPS),
    );
    expect(
        "nexus.storage.disk_budget_weights.sorafs_bps",
        u64::from(taira::NEXUS_SORAFS_BPS),
    );
    expect(
        "sorafs.storage.max_capacity_bytes",
        taira::SORAFS_STORAGE_CAP_BYTES,
    );
    assert_eq!(
        value_at(policy, "sorafs.storage.enabled").as_bool(),
        Some(false)
    );
}

/// Decoded blocks may fill a quarter of the service memory each profile states. The code default
/// would fill all of the developer service and half of the Nexus one.
#[test]
fn resident_blocks_take_a_quarter_of_each_service_memory() {
    const GIB: u64 = 1024 * 1024 * 1024;
    for id in ProfileId::ALL {
        let profile = Profile::compiled(id).unwrap();
        let memory: u64 = profile
            .host()
            .systemd_memory_max
            .strip_suffix('G')
            .expect("compiled profiles state whole gibibytes")
            .parse()
            .unwrap();
        let resident =
            u64::try_from(integer_at(profile.policy(), "kura.resident_block_bytes")).unwrap();
        assert_eq!(resident, memory * GIB / 4, "{id}");
        assert!(
            resident < defaults::kura::RESIDENT_BLOCK_BYTES.get(),
            "{id}"
        );
    }
}

#[test]
fn qual_overrides_only_cadence_epoch_snapshot_and_storage_budget() {
    let base = sora();
    let qual = Profile::compiled(ProfileId::SoraNexusV1Qual).unwrap();
    assert_eq!(qual.static_config(), base.static_config());
    assert_eq!(qual.derive_inputs(), base.derive_inputs());
    assert_eq!(qual.host(), base.host());
    for role in ProfileRole::ALL {
        assert_eq!(qual.role(role), base.role(role));
    }
    assert_eq!(qual.chain_discriminant(), base.chain_discriminant());
    assert_eq!(
        qual.genesis_recipe(),
        &GenesisRecipeV1 {
            block_cadence_ms: 1_000,
            epoch_length_blocks: 64,
            ..base.genesis_recipe().clone()
        }
    );
    let mut expected_policy = base.policy().clone();
    set(
        &mut expected_policy,
        "snapshot.create_every_ms",
        toml::Value::Integer(30_000),
    );
    set(
        &mut expected_policy,
        "nexus.storage.local_budget_bytes",
        toml::Value::Integer(512 * 1024 * 1024),
    );
    for (weight, bps) in [
        ("kura_blocks_bps", 2_500),
        ("wsv_snapshots_bps", 1_250),
        ("sorafs_bps", 6_250),
    ] {
        set(
            &mut expected_policy,
            &format!("nexus.storage.disk_budget_weights.{weight}"),
            toml::Value::Integer(bps),
        );
    }
    assert_eq!(qual.policy(), &expected_policy);
}

#[test]
fn derive_admits_three_f_plus_one_rosters() {
    let profile = sora();
    for (validators, faults) in [(4_u32, 1_u32), (7, 2), (10, 3)] {
        let geometry = profile.derive(validators as usize).unwrap();
        let committee = validators + 12;
        assert_eq!(geometry.validators, validators);
        assert_eq!(geometry.npos_max_validators, validators);
        assert_eq!(geometry.fault_tolerance, faults);
        assert_eq!(geometry.commit_quorum, 2 * faults + 1);
        assert_eq!(geometry.committee_sources, committee);
        assert_eq!(geometry.authenticated_non_validator_sources, 4);
        assert_eq!(
            geometry.max_total_connections,
            u64::from(validators - 1 + 12 + 4)
        );
        let fragment = profile.derived_config(&geometry);
        assert_eq!(
            integer_at(&fragment, "network.max_total_connections"),
            i64::try_from(geometry.max_total_connections).unwrap()
        );
        assert!(
            fragment.get("sumeragi").is_none(),
            "the roster derives no Sumeragi node configuration"
        );
        for entry in value_at(&fragment, "nexus.dataspace_catalog")
            .as_array()
            .unwrap()
        {
            assert_eq!(
                entry
                    .get("fault_tolerance")
                    .and_then(toml::Value::as_integer),
                Some(i64::from(faults))
            );
        }
    }
    for id in [ProfileId::SoraNexusV1Qual, ProfileId::IrohaDevV1] {
        let profile = Profile::compiled(id).unwrap();
        for validators in [4, 7, 10] {
            profile
                .derive(validators)
                .unwrap_or_else(|error| panic!("{id} derive({validators}): {error}"));
        }
    }
}

#[test]
fn derive_rejects_rosters_that_are_not_three_f_plus_one() {
    let profile = sora();
    for validators in [0, 1, 2, 3, 5, 6, 8, 9, 11] {
        assert!(
            matches!(
                profile.derive(validators),
                Err(ProfileError::Geometry { .. })
            ),
            "{validators}"
        );
    }
    assert!(matches!(
        profile.derive(34),
        Err(ProfileError::Geometry { .. })
    ));
}

#[test]
fn digests_are_stable_across_loads_and_formatting() {
    let first = sora();
    let second = sora();
    assert_eq!(
        first.consensus_digest(4).unwrap(),
        second.consensus_digest(4).unwrap()
    );
    assert_eq!(
        first.policy_digest().unwrap(),
        second.policy_digest().unwrap()
    );
    // Re-serializing the fragments changes the TOML text, never the digest.
    let mut reformatted = sora();
    reformatted.static_config =
        toml::from_str(&toml::to_string_pretty(&first.static_config).unwrap()).unwrap();
    reformatted.policy = toml::from_str(&toml::to_string(&first.policy).unwrap()).unwrap();
    assert_eq!(
        reformatted.consensus_digest(4).unwrap(),
        first.consensus_digest(4).unwrap()
    );
    assert_eq!(
        reformatted.policy_digest().unwrap(),
        first.policy_digest().unwrap()
    );
    assert_eq!(
        first
            .consensus_digest_for(&first.derive(4).unwrap())
            .unwrap(),
        first.consensus_digest(4).unwrap()
    );
}

/// Golden digests of `sora-nexus-v1` for four validators. Any change to the profile file, the
/// derivation or the canonical encoding moves them; update them deliberately, because a new
/// consensus digest means a network reset.
#[test]
fn digests_are_pinned() {
    let profile = sora();
    // The first-release profile admits complete 17 MiB transaction-gossip frames.
    // The validator policy admits homogeneous BLS-normal and ML-DSA-65 rosters.
    // Pipeline fee and ZK validity policies belong to committed parameters.
    // The signed staking recipe binds 21-day unbonding and 10000-bps maximum slashing.
    // The root fee policy is part of the signed genesis recipe (`[genesis_recipe.root_fees]`),
    // with TEU work and byte rates, sponsor custody and an empty exemption set.
    // The profile binds the account commitments for custody and keyless roles.
    assert_eq!(
        profile.consensus_digest(4).unwrap().to_string(),
        "e0e14d13c5d3bc4aff001f5f7f33313d47b060977675a0441410049a3535e43f"
    );
    // The retired Torii KAGEMUSHA command policy is absent from this canonical input.
    // Native proof-backend selection above does not change this separate policy input.
    // The Soracloud host egress policy is absent too: a service manifest and its prepaid
    // lease decide what a guest may send.
    // `kura.resident_block_bytes` is set because the default does not suit a 4 GiB service.
    // The storage budget and its split are policy inputs: new Taira validators start
    // with 20 GiB, 8500/250/1250 basis points.
    assert_eq!(
        profile.policy_digest().unwrap().to_string(),
        "74922684eaf967c0473f1b6b386c8f6a43c1301d3fade560036fa55a1004b003"
    );
}

#[test]
fn compiled_sccp_staking_policy_is_bound_into_consensus_digest() {
    let profile = sora();
    let consensus = profile.consensus_digest(4).unwrap();
    let policy = profile.policy_digest().unwrap();
    let original = &profile.genesis_recipe.public_lane_staking;
    assert_eq!(original.unbonding_delay_ms, 1_814_400_000);
    assert_eq!(original.max_slash_bps, 10_000);
    for field in ["unbonding_delay_ms", "max_slash_bps"] {
        let mut changed = profile.clone();
        let staking = &mut changed.genesis_recipe.public_lane_staking;
        match field {
            "unbonding_delay_ms" => staking.unbonding_delay_ms -= 1,
            "max_slash_bps" => staking.max_slash_bps -= 1,
            _ => unreachable!(),
        }
        assert_ne!(changed.consensus_digest(4).unwrap(), consensus, "{field}");
        assert_eq!(changed.policy_digest().unwrap(), policy, "{field}");
    }
    let mut altered = profile.clone();
    altered
        .genesis_recipe
        .public_lane_staking
        .unbonding_delay_ms = 0;
    altered.genesis_recipe.public_lane_staking.max_slash_bps = 0;
    assert_ne!(altered.consensus_digest(4).unwrap(), consensus);
    assert_eq!(altered.policy_digest().unwrap(), policy);
    altered
        .genesis_recipe
        .public_lane_staking
        .unbonding_delay_ms = original.unbonding_delay_ms;
    altered.genesis_recipe.public_lane_staking.max_slash_bps = original.max_slash_bps;
    assert_eq!(altered.static_config, profile.static_config);
    assert_eq!(altered.genesis_recipe, profile.genesis_recipe);
    assert_eq!(altered.consensus_digest(4).unwrap(), consensus);
    assert_eq!(altered.policy_digest().unwrap(), policy);
}

#[test]
fn consensus_digest_is_sensitive_to_every_consensus_input() {
    let base = sora();
    let consensus = base.consensus_digest(4).unwrap();
    let policy = base.policy_digest().unwrap();
    assert_ne!(base.consensus_digest(7).unwrap(), consensus, "roster size");

    for (key, value) in [
        ("sumeragi.keys.overlap_grace_blocks", 9),
        ("nexus.lane_count", 5),
    ] {
        let mut changed = sora();
        set(&mut changed.static_config, key, toml::Value::Integer(value));
        assert_ne!(changed.consensus_digest(4).unwrap(), consensus, "{key}");
        assert_eq!(
            changed.policy_digest().unwrap(),
            policy,
            "static is not policy: {key}"
        );
    }

    let mut changed = sora();
    changed.derive.authenticated_non_validator_sources = 8;
    assert_ne!(
        changed.consensus_digest(4).unwrap(),
        consensus,
        "derive input"
    );

    let mut changed = sora();
    changed.derive.dataspace_catalog[1].insert(
        "description".into(),
        toml::Value::String("renamed".to_owned()),
    );
    assert_ne!(
        changed.consensus_digest(4).unwrap(),
        consensus,
        "catalog template"
    );

    let mut changed = sora();
    changed.genesis_recipe.epoch_length_blocks = 64;
    assert_ne!(
        changed.consensus_digest(4).unwrap(),
        consensus,
        "genesis recipe"
    );
    assert_eq!(changed.policy_digest().unwrap(), policy);

    let mut changed = sora();
    changed.chain_discriminant = 753;
    assert_ne!(
        changed.consensus_digest(4).unwrap(),
        consensus,
        "discriminant"
    );

    let qual = Profile::compiled(ProfileId::SoraNexusV1Qual).unwrap();
    assert_ne!(qual.consensus_digest(4).unwrap(), consensus, "profile id");
}

#[test]
fn genesis_fee_authoring_orders_exemptions_and_rejects_duplicates() {
    let discriminant = defaults::common::chain_discriminant();
    let _chain = iroha_data_model::account::address::ChainDiscriminantGuard::enter(discriminant);
    let defaults = defaults::nexus::fees::genesis_policy();
    let mut accounts = [
        defaults.fee_sink_account_id.clone(),
        defaults.sponsor_vault_custody_account_id.clone(),
    ];
    accounts.sort();
    let author = |exemptions: Vec<String>| GenesisRootFeesFile {
        fee_asset_id: defaults.fee_asset_id.canonical_address(),
        fee_sink_account_id: defaults.fee_sink_account_id.to_string(),
        sponsor_vault_custody_account_id: defaults.sponsor_vault_custody_account_id.to_string(),
        successful_claim_fee_exempt_authorities: exemptions,
        base_fee: defaults.base_fee.clone(),
        per_byte_fee: defaults.per_byte_fee.clone(),
        per_instruction_fee: defaults.per_instruction_fee.clone(),
        per_gas_unit_fee: defaults.per_gas_unit_fee.clone(),
    };
    let policy = author(accounts.iter().rev().map(ToString::to_string).collect())
        .into_policy(discriminant)
        .expect("unordered authored exemptions are canonicalized");
    assert_eq!(
        policy
            .successful_claim_fee_exempt_authorities
            .iter()
            .collect::<Vec<_>>(),
        accounts.iter().collect::<Vec<_>>(),
    );
    assert_eq!(
        author(vec![accounts[0].to_string(), accounts[0].to_string()])
            .into_policy(discriminant)
            .unwrap_err(),
        "genesis fee exemptions repeat an account",
    );
}

#[test]
fn consensus_digest_binds_every_signed_root_fee_field() {
    let base = sora();
    let consensus = base.consensus_digest(4).unwrap();
    let policy = base.policy_digest().unwrap();
    let alternate = keyless_role_account(ProfileId::SoraNexusV1, KeylessRole::ALL[0]);
    // Each distinct monetary field changes the canonical genesis recipe while
    // leaving node policy, role overlays and host policy unchanged.
    for field in 0..8 {
        let mut changed = base.clone();
        let fees = &mut changed.genesis_recipe.root_fees;
        match field {
            0 => {
                fees.fee_asset_id = AssetDefinitionId::derive_from_components(
                    DomainId::parse_fully_qualified("profile.universal").unwrap(),
                    "otherfee".parse().unwrap(),
                )
            }
            1 => fees.fee_sink_account_id = alternate.clone(),
            2 => fees.sponsor_vault_custody_account_id = alternate.clone(),
            3 => {
                fees.successful_claim_fee_exempt_authorities
                    .try_insert(alternate.clone())
                    .expect("fixture fee exemption");
            }
            4 => fees.base_fee = 17_u32.into(),
            5 => fees.per_byte_fee = 19_u32.into(),
            6 => fees.per_instruction_fee = 23_u32.into(),
            7 => fees.per_gas_unit_fee = 29_u32.into(),
            _ => unreachable!(),
        }
        assert_ne!(
            changed.genesis_recipe.root_fees, base.genesis_recipe.root_fees,
            "field {field}"
        );
        assert_ne!(
            changed.consensus_digest(4).unwrap(),
            consensus,
            "root fee field {field}"
        );
        assert_eq!(
            changed.policy_digest().unwrap(),
            policy,
            "root fees are signed monetary input: {field}"
        );
    }
    for profile in [
        ProfileId::IrohaDevV1,
        ProfileId::SoraNexusV1,
        ProfileId::SoraNexusV1Qual,
    ] {
        let loaded = Profile::compiled(profile).unwrap();
        assert!(
            loaded
                .static_config()
                .get("nexus")
                .and_then(|nexus| nexus.get("fees"))
                .is_none()
        );
        let parameter = loaded
            .genesis_recipe()
            .root_fees
            .clone()
            .into_custom_parameter()
            .unwrap();
        assert_eq!(
            RootFeePolicy::from_custom_parameter(&parameter).unwrap(),
            loaded.genesis_recipe().root_fees
        );
    }
}

#[test]
fn policy_digest_is_sensitive_to_every_policy_input() {
    let base = sora();
    let consensus = base.consensus_digest(4).unwrap();
    let policy = base.policy_digest().unwrap();

    let mut changed = sora();
    set(
        &mut changed.policy,
        "snapshot.create_every_ms",
        toml::Value::Integer(60_000),
    );
    assert_ne!(changed.policy_digest().unwrap(), policy, "policy");
    assert_eq!(
        changed.consensus_digest(4).unwrap(),
        consensus,
        "policy is not consensus"
    );

    let mut changed = sora();
    set(
        changed.roles.get_mut(&ProfileRole::Observer).unwrap(),
        "logger.level",
        toml::Value::String("debug".to_owned()),
    );
    assert_ne!(changed.policy_digest().unwrap(), policy, "role overlay");
    assert_eq!(changed.consensus_digest(4).unwrap(), consensus);

    let mut changed = sora();
    changed.host.systemd_memory_max = "8G".to_owned();
    assert_ne!(changed.policy_digest().unwrap(), policy, "host");

    let mut changed = sora();
    changed.node_tunable.pop();
    assert_ne!(changed.policy_digest().unwrap(), policy, "node tunable");
}

#[test]
fn digest_inputs_roundtrip_through_norito() {
    let profile = sora();
    let geometry = profile.derive(4).unwrap();
    let decoded: DerivedGeometryV1 =
        norito::decode_canonical(&norito::encode_canonical(&geometry).unwrap()).unwrap();
    assert_eq!(decoded, geometry);
    let recipe = profile.genesis_recipe().clone();
    let decoded: GenesisRecipeV1 =
        norito::decode_canonical(&norito::encode_canonical(&recipe).unwrap()).unwrap();
    assert_eq!(decoded, recipe);
    let host = profile.host().clone();
    let decoded: HostPolicyV1 =
        norito::decode_canonical(&norito::encode_canonical(&host).unwrap()).unwrap();
    assert_eq!(decoded, host);
    let consensus = ConsensusDigestInputV1 {
        profile: profile.id().as_str().to_owned(),
        version: profile.version(),
        chain_discriminant: profile.chain_discriminant(),
        static_config: CanonicalTableV1::from_table(profile.static_config()).unwrap(),
        derived_config: CanonicalTableV1::from_table(&profile.derived_config(&geometry)).unwrap(),
        geometry,
        genesis_recipe: recipe,
    };
    let decoded: ConsensusDigestInputV1 =
        norito::decode_canonical(&norito::encode_canonical(&consensus).unwrap()).unwrap();
    assert_eq!(decoded, consensus);
    let policy = PolicyDigestInputV1 {
        profile: profile.id().as_str().to_owned(),
        version: profile.version(),
        node_tunable: profile.node_tunable().to_vec(),
        policy: CanonicalTableV1::from_table(profile.policy()).unwrap(),
        host,
        roles: ProfileRole::ALL
            .into_iter()
            .map(|role| {
                (
                    role.as_str().to_owned(),
                    CanonicalTableV1::from_table(profile.role(role)).unwrap(),
                )
            })
            .collect(),
    };
    let decoded: PolicyDigestInputV1 =
        norito::decode_canonical(&norito::encode_canonical(&policy).unwrap()).unwrap();
    assert_eq!(decoded, policy);
    let digest = profile.consensus_digest(4).unwrap();
    let decoded: ProfileDigest =
        norito::decode_canonical(&norito::encode_canonical(&digest).unwrap()).unwrap();
    assert_eq!(decoded, digest);
    assert_eq!(digest.to_string().len(), 64);
}

fn sora_table() -> toml::Table {
    parse_profile_text(ProfileId::SoraNexusV1).unwrap()
}

#[test]
fn genesis_recipe_rejects_retired_seat_band() {
    Profile::from_table(ProfileId::SoraNexusV1, sora_table()).expect("canonical profile");
    for value in [0, 5, 100] {
        let mut table = sora_table();
        set(
            &mut table,
            "genesis_recipe.npos_seat_band_pct",
            toml::Value::Integer(value),
        );
        assert!(matches!(
            Profile::from_table(ProfileId::SoraNexusV1, table),
            Err(ProfileError::Malformed { .. })
        ));
    }
}

#[test]
fn chain_discriminant_cannot_be_overridden_by_policy_or_roles() {
    for layer in [
        "policy",
        "role.validator",
        "role.lane_validator",
        "role.observer",
    ] {
        let mut table = sora_table();
        set(
            &mut table,
            &format!("{layer}.chain_discriminant"),
            toml::Value::Integer(753),
        );
        assert!(
            matches!(
                Profile::from_table(ProfileId::SoraNexusV1, table),
                Err(ProfileError::StaticOverride { key, layer: found, .. })
                    if key == "chain_discriminant" && found == layer
            ),
            "{layer} must not replace the profile's network identity"
        );
    }
}

#[test]
fn consensus_keys_cannot_be_reached_by_later_layers() {
    let cases: [(&str, &str); 6] = [
        ("policy.sumeragi.keys.allowed_algorithms", "policy"),
        ("policy.nexus.lane_count", "policy"),
        ("role.observer.nexus.lane_count", "role.observer"),
        ("policy.network.max_total_connections", "policy"),
        ("static.network.max_total_connections", "derive(n)"),
        ("static.genesis.public_key", "node file"),
    ];
    for (key, layer) in cases {
        let mut table = sora_table();
        set(&mut table, key, toml::Value::Integer(1));
        match Profile::from_table(ProfileId::SoraNexusV1, table) {
            Err(ProfileError::StaticOverride { layer: found, .. }) => {
                assert_eq!(found, layer, "{key}");
            }
            other => panic!("{key}: expected a static override, got {other:?}"),
        }
    }
    // A profile-tunable key in `[static]` would be node-overridable too.
    let mut table = sora_table();
    set(
        &mut table,
        "static.logger.level",
        toml::Value::String("info".to_owned()),
    );
    assert!(matches!(
        Profile::from_table(ProfileId::SoraNexusV1, table),
        Err(ProfileError::StaticOverride { .. })
    ));
}

#[test]
fn malformed_profiles_are_rejected() {
    let mut table = sora_table();
    set(
        &mut table,
        "profile.id",
        toml::Value::String("iroha-dev-v1".to_owned()),
    );
    assert!(matches!(
        Profile::from_table(ProfileId::SoraNexusV1, table),
        Err(ProfileError::Malformed { .. })
    ));
    let mut table = sora_table();
    set(&mut table, "profile.unknown_key", toml::Value::Integer(1));
    assert!(matches!(
        Profile::from_table(ProfileId::SoraNexusV1, table),
        Err(ProfileError::Malformed { .. })
    ));
    let mut table = sora_table();
    table
        .get_mut("role")
        .unwrap()
        .as_table_mut()
        .unwrap()
        .remove("observer");
    assert!(matches!(
        Profile::from_table(ProfileId::SoraNexusV1, table),
        Err(ProfileError::Malformed { .. })
    ));
    let mut table = sora_table();
    set(
        &mut table,
        "genesis_recipe.consensus_mode",
        toml::Value::String("pow".to_owned()),
    );
    assert!(matches!(
        Profile::from_table(ProfileId::SoraNexusV1, table),
        Err(ProfileError::Malformed { .. })
    ));
    let mut table = sora_table();
    table.remove("static");
    assert!(matches!(
        Profile::from_table(ProfileId::SoraNexusV1, table),
        Err(ProfileError::Malformed { .. })
    ));
}

#[test]
fn node_key_admission_follows_the_allowlist_and_tunables() {
    let profile = sora();
    for admitted in [
        "chain",
        "genesis.expected_hash",
        "genesis.file",
        "torii.account_onboarding.credentials",
        "soracloud_runtime.submission.signer.handle",
        "soracloud_runtime.inrou.portable_vm_uid",
        "lifecycle.exit_on_stdin_close",
        "logger.level",
        "logger.filter",
    ] {
        assert!(profile.admits_node_key(admitted), "{admitted}");
    }
    for rejected in [
        "chainx",
        "lifecycle_trace.v2_activation_height",
        "lifecycle_trace.enabled",
        "lifecycle_trace.activation_height",
        "chain_discriminant",
        "sumeragi.role",
        "genesisx",
        "logger.format",
        "torii.faucet.amount",
        "torii.kagemusha_v1_commands.redemption_authority",
        "soracloud_runtime.inrou.max_cpu_millis",
        "sumeragi.keys.allowed_algorithms",
        "kura.store_dir",
        "private_key_file",
    ] {
        assert!(!profile.admits_node_key(rejected), "{rejected}");
    }
}

#[test]
fn removed_publisher_keys_are_rejected_by_every_compiled_profile() {
    for id in ProfileId::ALL {
        let profile = Profile::compiled(id).unwrap();
        for rejected in [
            "kagemusha_load_authorizer.keyring_file",
            "kagemusha_load_authorizer.submitter_key_file",
            "kagemusha_load_authorizer",
            "kagemusha_load_authorizer.enabled",
            "kagemusha_load_authorizer.keyring",
            "kagemusha_load_authorizer.submitter_key",
            "kagemusha_load_authorizer.poll_interval_ms",
            "kagemusha_load_authorizer.page_size",
            "kagemusha_load_authorizer.block_bytes",
            "kagemusha_load_authorizer.journal_bytes",
            "kagemusha_load_authorizer.block_count",
            "kagemusha_load_authorizer.allocated_bytes",
            "kagemusha_load_authorizer.transaction_ttl_ms",
            "kagemusha_load_authorizer.charge_limits",
            "kagemusha_load_authorizer.keyring_file.inline",
            "kagemusha_load_authorizer.submitter_key_file.inline",
        ] {
            assert!(!profile.admits_node_key(rejected), "{id}: {rejected}");
        }
        assert!(
            !profile
                .static_config()
                .contains_key("kagemusha_load_authorizer")
        );
        assert!(!profile.policy().contains_key("kagemusha_load_authorizer"));
        for role in ProfileRole::ALL {
            assert!(!profile.role(role).contains_key("kagemusha_load_authorizer"));
        }
    }
}

#[test]
fn layers_are_ordered_static_derive_policy_role() {
    let profile = sora();
    let geometry = profile.derive(4).unwrap();
    let layers = profile.layers(&geometry, ProfileRole::Observer);
    let names: Vec<String> = layers
        .iter()
        .map(|layer| layer.path().display().to_string())
        .collect();
    assert_eq!(
        names,
        [
            "<profile sora-nexus-v1>/static",
            "<profile sora-nexus-v1>/derive(4)",
            "<profile sora-nexus-v1>/policy",
            "<profile sora-nexus-v1>/role.observer",
        ]
    );
    let mut static_config = profile.static_config().clone();
    static_config.insert(
        "chain_discriminant".to_owned(),
        toml::Value::Integer(i64::from(profile.chain_discriminant())),
    );
    assert_eq!(layers[0].table(), &static_config);
    assert_eq!(layers[1].table(), &profile.derived_config(&geometry));
    assert_eq!(layers[2].table(), profile.policy());
    assert_eq!(layers[3].table(), profile.role(ProfileRole::Observer));
}

#[test]
fn table_helpers_merge_and_enumerate() {
    let mut base: toml::Table = toml::from_str("a = 1\n[t]\nx = 1\ny = [1]\n").unwrap();
    let overlay: toml::Table = toml::from_str("b = 2\n[t]\ny = [2]\nz = 3\n").unwrap();
    deep_merge(&mut base, overlay);
    let expected: toml::Table =
        toml::from_str("a = 1\nb = 2\n[t]\nx = 1\ny = [2]\nz = 3\n").unwrap();
    assert_eq!(base, expected);
    let mut keys = leaf_keys(&base);
    keys.sort();
    assert_eq!(keys, ["a", "b", "t.x", "t.y", "t.z"]);
    assert!(is_below("t.x", "t"));
    assert!(!is_below("tx", "t"));
    assert!(!is_below("t", "t"));
    assert!(keys_overlap("a.b", "a"));
    assert!(keys_overlap("a", "a.b"));
    assert!(keys_overlap("a", "a"));
    assert!(!keys_overlap("a", "ab"));
    assert_eq!(to_usize(7), 7);
    assert_eq!(parse_consensus_mode("npos"), Some(ConsensusMode::Npos));
    assert_eq!(parse_consensus_mode("other"), None);
}

#[test]
fn signed_staking_recipe_survives_fee_exemption_authoring_and_duplicate_retry() {
    let base = sora();
    let original = parse_profile_text(ProfileId::SoraNexusV1).unwrap();
    let mut accounts = [
        keyless_role_account(ProfileId::SoraNexusV1, KeylessRole::ALL[0]),
        keyless_role_account(ProfileId::SoraNexusV1, KeylessRole::ALL[1]),
    ];
    accounts.sort();
    assert_ne!(accounts[0], accounts[1]);
    let literals: Vec<_> = accounts
        .iter()
        .map(|account| {
            account
                .to_i105_for_discriminant(base.chain_discriminant())
                .unwrap()
        })
        .collect();
    let mut authored = original.clone();
    set(
        &mut authored,
        "genesis_recipe.root_fees.successful_claim_fee_exempt_authorities",
        toml::Value::Array(
            literals
                .iter()
                .rev()
                .cloned()
                .map(toml::Value::String)
                .collect(),
        ),
    );
    let loaded = Profile::from_table(ProfileId::SoraNexusV1, authored.clone()).unwrap();
    let mut expected_fees = base.genesis_recipe.root_fees.clone();
    expected_fees.successful_claim_fee_exempt_authorities =
        iroha_data_model::block::consensus::RootFeeExemptions::try_from_iter(accounts).unwrap();
    assert_eq!(loaded.genesis_recipe.root_fees, expected_fees);
    assert_eq!(
        loaded.genesis_recipe.public_lane_staking,
        base.genesis_recipe.public_lane_staking,
    );
    let mut duplicate = authored.clone();
    set(
        &mut duplicate,
        "genesis_recipe.root_fees.successful_claim_fee_exempt_authorities",
        toml::Value::Array(vec![
            toml::Value::String(literals[0].clone()),
            toml::Value::String(literals[0].clone()),
        ]),
    );
    assert_eq!(
        Profile::from_table(ProfileId::SoraNexusV1, duplicate).unwrap_err(),
        ProfileError::Malformed {
            profile: ProfileId::SoraNexusV1,
            message: "genesis fee exemptions repeat an account".to_owned(),
        },
    );
    let retry = Profile::from_table(ProfileId::SoraNexusV1, authored).unwrap();
    assert_eq!(retry.genesis_recipe, loaded.genesis_recipe);
    assert_eq!(
        Profile::from_table(ProfileId::SoraNexusV1, original)
            .unwrap()
            .genesis_recipe,
        base.genesis_recipe,
    );
}

/// Emit exact public compiled-profile inputs for independently replayable golden refreshes.
/// The capture does not update expectations or certify a network or a release.
#[test]
#[ignore = "explicit native capture of public profile bytes; redirect stdout to a retained report"]
fn capture_compiled_profile_digest_preimages() {
    for id in ProfileId::ALL {
        let profile = Profile::compiled(id).expect("compiled profile");
        let geometry = profile.derive(4).expect("four-validator geometry");
        let consensus = ConsensusDigestInputV1 {
            profile: id.as_str().to_owned(),
            version: profile.version(),
            chain_discriminant: profile.chain_discriminant(),
            static_config: CanonicalTableV1::from_table(profile.static_config()).unwrap(),
            derived_config: CanonicalTableV1::from_table(&profile.derived_config(&geometry))
                .unwrap(),
            geometry,
            genesis_recipe: profile.genesis_recipe().clone(),
        };
        let policy = PolicyDigestInputV1 {
            profile: id.as_str().to_owned(),
            version: profile.version(),
            node_tunable: profile.node_tunable().to_vec(),
            policy: CanonicalTableV1::from_table(profile.policy()).unwrap(),
            host: profile.host().clone(),
            roles: ProfileRole::ALL
                .into_iter()
                .map(|role| {
                    (
                        role.as_str().to_owned(),
                        CanonicalTableV1::from_table(profile.role(role)).unwrap(),
                    )
                })
                .collect(),
        };
        let consensus_bytes = norito::encode_canonical(&consensus).unwrap();
        let decoded: ConsensusDigestInputV1 = norito::decode_canonical(&consensus_bytes).unwrap();
        assert_eq!(decoded, consensus);
        let policy_bytes = norito::encode_canonical(&policy).unwrap();
        let decoded: PolicyDigestInputV1 = norito::decode_canonical(&policy_bytes).unwrap();
        assert_eq!(decoded, policy);
        for (kind, domain, encoded, expected, fields) in [
            (
                "profile_consensus",
                CONSENSUS_DIGEST_DOMAIN,
                consensus_bytes,
                profile.consensus_digest(4).unwrap(),
                format!("{consensus:#?}"),
            ),
            (
                "profile_policy",
                POLICY_DIGEST_DOMAIN,
                policy_bytes,
                profile.policy_digest().unwrap(),
                format!("{policy:#?}"),
            ),
        ] {
            let preimage = [domain, encoded.as_slice()].concat();
            assert_eq!(<[u8; 32]>::from(Hash::new(&preimage)), expected.0);
            let record = norito::json!({
                "schema_version": 1,
                "kind": kind,
                "case": (id.as_str()),
                "validators": 4,
                "domain_hex": (hex::encode(domain)),
                "encoded_hex": (hex::encode(&encoded)),
                "preimage_hex": (hex::encode(&preimage)),
                "digest_hex": (expected.to_string()),
                "canonical_fields": fields,
            });
            println!(
                "IROHA_CONFIG_DIGEST_CAPTURE_V1={}",
                norito::json::to_json(&record).unwrap()
            );
        }
    }
}
