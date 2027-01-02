//! Apply Sora runtime defaults while respecting explicit TOML configuration.

use crate::{base::read::ConfigReader, parameters::actual};
use iroha_torii_shared::{TAIRA_CHAIN_DISCRIMINANT, TAIRA_CHAIN_ID};

/// Source selections captured before parser defaults erase the distinction between
/// omitted and explicitly configured values.
///
/// Capture this from the same loaded sources used to parse the runtime configuration.
/// Apply it only when the caller has selected the Sora runtime profile. An explicit
/// topology field selects the entire parsed geometry, including default-valued fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SoraProfileSelection {
    topology: bool,
    storage: bool,
    discovery: bool,
    nts_enforcement: bool,
    fastpq_artifacts: bool,
    fastpq_sidecar: bool,
}

impl SoraProfileSelection {
    /// Capture explicit selections from all loaded TOML sources, including `extends`.
    #[must_use]
    pub fn from_reader(reader: &ConfigReader) -> Self {
        Self::from_contains(|path| reader.contains_toml_parameter(path))
    }

    /// Capture explicit selections from a flattened configuration table.
    ///
    /// Callers that support `extends` must use [`Self::from_reader`] after loading
    /// those sources, rather than supplying only the leaf table here.
    #[must_use]
    pub fn from_table(table: &toml::Table) -> Self {
        Self::from_contains(|path| {
            let Some((first, rest)) = path.split_first() else {
                return false;
            };
            let mut value = table.get(*first);
            for segment in rest {
                value = value.and_then(|value| value.get(*segment));
            }
            value.is_some()
        })
    }

    fn from_contains(contains: impl Fn(&[&str]) -> bool) -> Self {
        Self {
            topology: [
                "lane_count",
                "lane_catalog",
                "dataspace_catalog",
                "routing_policy",
            ]
            .into_iter()
            .any(|field| contains(&["nexus", field])),
            storage: contains(&["sorafs", "storage", "enabled"]),
            discovery: contains(&["sorafs", "discovery", "discovery_enabled"]),
            nts_enforcement: contains(&["nts", "enforcement_mode"]),
            fastpq_sidecar: contains(&["zk", "fastpq", "proof_sidecar_max_bytes"]),
            fastpq_artifacts: ["max_artifact_bytes", "max_artifacts", "max_total_bytes"]
                .into_iter()
                .any(|field| contains(&["kura", "fastpq_artifacts", field])),
        }
    }

    /// Apply the selected Sora defaults to the configuration parsed from these sources.
    ///
    /// Explicit geometry is preserved as a coherent unit. Omitted geometry may
    /// receive the bundled catalogs. Taira defaults to rejecting time-sensitive
    /// admissions when network time is unhealthy. Explicit storage, discovery
    /// and time enforcement settings retain their parsed values. Any explicit
    /// FASTPQ storage limit selects the whole parsed storage policy, including
    /// generic defaults for omitted fields. The producer's sidecar limit is
    /// selected independently and remains subject to the Kura object limit.
    pub fn apply(self, config: &mut actual::Root) {
        let storage_enabled = config.torii.sorafs_storage.enabled;
        let discovery_enabled = config.torii.sorafs_discovery.discovery_enabled;
        if self.topology {
            config.apply_sora_service_defaults();
        } else {
            config.apply_sora_profile();
        }
        if self.storage {
            config.torii.sorafs_storage.enabled = storage_enabled;
        }
        if self.discovery {
            config.torii.sorafs_discovery.discovery_enabled = discovery_enabled;
        }
        if config.common.chain.as_ref() == TAIRA_CHAIN_ID
            && *config.common.chain_discriminant.value() == TAIRA_CHAIN_DISCRIMINANT
        {
            if !self.nts_enforcement {
                config.nts.enforcement_mode = actual::NtsEnforcementMode::Reject;
            }
            if !self.fastpq_sidecar {
                config.zk.fastpq.proof_sidecar_max_bytes =
                    crate::parameters::defaults::taira::FASTPQ_PROOF_SIDECAR_MAX_BYTES;
            }
            if !self.fastpq_artifacts {
                use crate::parameters::defaults::taira;
                config.kura.fastpq_artifacts = if retained_split(config) || canonical_split(config)
                {
                    taira::RETAINED_FASTPQ_POLICY
                } else {
                    taira::FASTPQ_ARTIFACT_POLICY
                };
            }
        }
    }
}

fn retained_split(config: &actual::Root) -> bool {
    use crate::parameters::defaults::taira;
    non_provider_split(
        config,
        taira::RETAINED_STORAGE_BYTES,
        [
            taira::RETAINED_KURA_BPS,
            taira::RETAINED_WSV_BPS,
            taira::RETAINED_SORAFS_BPS,
        ],
    )
}

fn canonical_split(config: &actual::Root) -> bool {
    use crate::parameters::defaults::taira;
    non_provider_split(
        config,
        taira::NEXUS_STORAGE_BUDGET_BYTES,
        [
            taira::NEXUS_KURA_BLOCKS_BPS,
            taira::NEXUS_WSV_SNAPSHOTS_BPS,
            taira::NEXUS_SORAFS_BPS,
        ],
    )
}

fn non_provider_split(config: &actual::Root, budget: u64, [kura, wsv, sorafs]: [u16; 3]) -> bool {
    let storage = &config.nexus.storage;
    let weights = &storage.disk_budget_weights;
    !config.torii.sorafs_storage.enabled
        && storage
            .local_budget_bytes
            .map(crate::base::util::Bytes::get)
            == Some(budget)
        && weights.kura_blocks_bps == kura
        && weights.wsv_snapshots_bps == wsv
        && weights.sorafs_bps == sorafs
}

/// Check the effective v2 migration target after applying profile defaults
/// and storage budgets. The candidate CLI and launcher use the same predicate.
/// This checks configuration only. Physical headroom requires a fresh probe.
#[must_use]
pub fn retained_taira_storage_ready(config: &actual::Root) -> bool {
    use crate::parameters::defaults::taira;
    retained_split(config)
        && config.kura.fastpq_artifacts == taira::RETAINED_FASTPQ_POLICY
        && exact_effective_limits(
            config,
            taira::RETAINED_STORAGE_BYTES,
            taira::RETAINED_LEDGER_BYTES,
        )
}

/// Check the effective limits of a seat of a new network.
/// A smaller ledger share on one seat would stop that seat before the others.
/// Its FASTPQ limit may be lower, for example with a compiled node profile,
/// because that leaves more of the Kura share to the ledger.
#[must_use]
pub fn canonical_taira_storage_ready(config: &actual::Root) -> bool {
    use crate::parameters::defaults::taira;
    canonical_split(config)
        && config.kura.fastpq_artifacts.max_total_bytes
            <= taira::RETAINED_FASTPQ_POLICY.max_total_bytes
        && exact_effective_limits(
            config,
            taira::NEXUS_STORAGE_BUDGET_BYTES,
            taira::NEXUS_LEDGER_BYTES,
        )
}

fn exact_effective_limits(config: &actual::Root, budget: u64, ledger: u64) -> bool {
    use crate::{base::util::Bytes, kura::InitMode, parameters::defaults::taira};
    let storage = &config.nexus.storage;
    config.common.chain.as_ref() == TAIRA_CHAIN_ID
        && *config.common.chain_discriminant.value() == TAIRA_CHAIN_DISCRIMINANT
        && storage.effective_local_budget_bytes.map(Bytes::get) == Some(budget)
        && storage.max_wsv_memory_bytes.get() == taira::NEXUS_MAX_WSV_MEMORY_BYTES
        && storage
            .configured_sorafs_max_capacity_bytes()
            .map(Bytes::get)
            == Some(taira::SORAFS_STORAGE_CAP_BYTES)
        && config.torii.sorafs_storage.max_capacity_bytes.get() == taira::SORAFS_STORAGE_CAP_BYTES
        && config.tiered_state.max_cold_bytes.get() == 512 * 1024 * 1024
        && config.kura.init_mode == InitMode::Strict
        && config.kura.max_disk_usage_bytes.get()
            == taira::RETAINED_FASTPQ_POLICY.max_total_bytes.get() + ledger
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::toml::TomlSource;

    #[test]
    fn only_canonical_taira_defaults_to_rejecting_unhealthy_network_time() {
        use actual::NtsEnforcementMode::{Reject, Warn};
        let table: toml::Table = include_str!("../tests/fixtures/base.toml").parse().unwrap();
        let selection = SoraProfileSelection::from_table(&table);
        let mut config = actual::Root::from_toml_source(TomlSource::inline(table)).unwrap();
        config.common.chain_discriminant =
            crate::base::WithOrigin::inline(TAIRA_CHAIN_DISCRIMINANT);
        selection.apply(&mut config);
        assert_eq!(config.nts.enforcement_mode, Warn);
        config.common.chain = TAIRA_CHAIN_ID.into();
        config.common.chain_discriminant = crate::base::WithOrigin::inline(753);
        selection.apply(&mut config);
        assert_eq!(config.nts.enforcement_mode, Warn);
        config.common.chain_discriminant =
            crate::base::WithOrigin::inline(TAIRA_CHAIN_DISCRIMINANT);

        let inherited = "[nts]\nenforcement_mode = 'warn'".parse().unwrap();
        let reader = ConfigReader::new()
            .with_toml_source(TomlSource::inline(inherited))
            .with_toml_source(TomlSource::inline(toml::Table::new()));
        SoraProfileSelection::from_reader(&reader).apply(&mut config);
        let _ = reader.into_result();
        assert_eq!(config.nts.enforcement_mode, Warn);
        selection.apply(&mut config);
        assert_eq!(config.nts.enforcement_mode, Reject);
    }

    #[test]
    fn taira_fastpq_storage_applies_to_sora_validators_and_observers() {
        use crate::{
            base::toml::Writer,
            node_config::{NodeConfigOptions, open_node_config_source},
            parameters::{
                actual::NodeRole,
                defaults::{kura, taira},
            },
        };
        for (role, expected) in [
            ("validator", NodeRole::Validator),
            ("observer", NodeRole::Observer),
        ] {
            let mut table: toml::Table =
                include_str!("../tests/fixtures/base.toml").parse().unwrap();
            Writer::new(&mut table)
                .write(["chain"], TAIRA_CHAIN_ID)
                .write(["chain_discriminant"], i64::from(TAIRA_CHAIN_DISCRIMINANT))
                .write(["sumeragi", "role"], role);
            let selection = SoraProfileSelection::from_table(&table);
            let node = open_node_config_source(
                TomlSource::inline(table),
                NodeConfigOptions { sora: true },
            )
            .unwrap();
            let loaded = SoraProfileSelection::from_reader(node.reader());
            assert_eq!(loaded, selection);
            let mut config = node.read().unwrap().0.parse().unwrap();
            assert_eq!(config.kura.fastpq_artifacts, kura::FASTPQ_ARTIFACT_POLICY);
            loaded.apply(&mut config);
            assert_eq!(config.sumeragi.role, expected);
            assert_eq!(config.kura.fastpq_artifacts, taira::FASTPQ_ARTIFACT_POLICY);
            assert_eq!(
                config.zk.fastpq.proof_sidecar_max_bytes.get(),
                taira::FASTPQ_PROOF_SIDECAR_MAX_BYTES.get()
            );
        }
    }

    #[test]
    fn taira_artifact_capacity_requires_both_identifiers_and_respects_time_policy() {
        use crate::parameters::defaults::{kura, taira};
        let table: toml::Table = include_str!("../tests/fixtures/base.toml").parse().unwrap();
        let mut config = actual::Root::from_toml_source(TomlSource::inline(table)).unwrap();
        let explicit_time = "[nts]\nenforcement_mode = 'warn'\n[kura.fastpq_artifacts]"
            .parse()
            .unwrap();
        let selection = SoraProfileSelection::from_table(&explicit_time);
        config.common.chain_discriminant =
            crate::base::WithOrigin::inline(TAIRA_CHAIN_DISCRIMINANT);
        selection.apply(&mut config);
        assert_eq!(config.kura.fastpq_artifacts, kura::FASTPQ_ARTIFACT_POLICY);
        config.common.chain = TAIRA_CHAIN_ID.into();
        config.common.chain_discriminant = crate::base::WithOrigin::inline(753);
        selection.apply(&mut config);
        assert_eq!(config.kura.fastpq_artifacts, kura::FASTPQ_ARTIFACT_POLICY);
        config.common.chain_discriminant =
            crate::base::WithOrigin::inline(TAIRA_CHAIN_DISCRIMINANT);
        selection.apply(&mut config);
        assert_eq!(
            config.nts.enforcement_mode,
            actual::NtsEnforcementMode::Warn
        );
        let policy = config.kura.fastpq_artifacts;
        assert_eq!(policy, taira::FASTPQ_ARTIFACT_POLICY);
        assert!(policy.validate().is_ok());
        assert_eq!(policy.max_artifact_bytes.get(), 32 * 1024 * 1024);
        assert_eq!(policy.max_artifacts.get(), 131_072);
        assert_eq!(policy.max_total_bytes.get(), 4_u64 * 1024 * 1024 * 1024);
    }

    #[test]
    fn retained_storage_refuses_unmigrated_and_clamped_seats() {
        use crate::{base::util::Bytes, kura::InitMode, parameters::defaults::taira};
        let table: toml::Table = include_str!("../tests/fixtures/base.toml").parse().unwrap();
        let mut config = actual::Root::from_toml_source(TomlSource::inline(table)).unwrap();
        config.common.chain = TAIRA_CHAIN_ID.into();
        config.common.chain_discriminant =
            crate::base::WithOrigin::inline(TAIRA_CHAIN_DISCRIMINANT);
        config.nexus.storage.max_wsv_memory_bytes = Bytes(taira::NEXUS_MAX_WSV_MEMORY_BYTES);
        config.nexus.storage.local_budget_bytes = Some(Bytes(8_589_934_592));
        config.nexus.storage.disk_budget_weights = actual::NexusStorageWeights {
            kura_blocks_bps: 6250,
            wsv_snapshots_bps: 625,
            sorafs_bps: 3125,
        };
        config.torii.sorafs_storage.enabled = false;
        config.torii.sorafs_storage.max_capacity_bytes = Bytes(2_684_354_560);
        let selected =
            SoraProfileSelection::from_table(&"[sorafs.storage]\nenabled = false".parse().unwrap());
        selected.apply(&mut config);
        config.apply_storage_budget();
        assert!(retained_taira_storage_ready(&config));
        let refused = |edit: fn(&mut actual::Root)| {
            let mut other = config.clone();
            edit(&mut other);
            assert!(!retained_taira_storage_ready(&other));
        };
        refused(|c| c.common.chain_discriminant = crate::base::WithOrigin::inline(753));
        refused(|c| c.nexus.storage.local_budget_bytes = Some(Bytes(5_368_709_120)));
        refused(|c| c.nexus.storage.effective_local_budget_bytes = None);
        refused(|c| c.nexus.storage.max_wsv_memory_bytes = Bytes(1));
        refused(|c| c.tiered_state.max_cold_bytes = Bytes(1));
        refused(|c| c.torii.sorafs_storage.enabled = true);
        refused(|c| c.torii.sorafs_storage.max_capacity_bytes = Bytes(1));
        refused(|c| c.kura.init_mode = InitMode::Fast);
        refused(|c| c.kura.max_disk_usage_bytes = Bytes(0));
        refused(|c| c.kura.max_disk_usage_bytes = Bytes(5_368_709_119));
        refused(|c| c.kura.fastpq_artifacts = taira::FASTPQ_ARTIFACT_POLICY);
        refused(|c| {
            c.kura.fastpq_artifacts.max_artifacts = std::num::NonZeroUsize::new(16_384).unwrap()
        });
        refused(|c| {
            c.kura.fastpq_artifacts.max_artifact_bytes = std::num::NonZeroUsize::new(1).unwrap()
        });
    }

    #[test]
    fn canonical_storage_requires_its_exact_effective_limits_and_no_other_split() {
        use crate::{base::util::Bytes, kura::InitMode, parameters::defaults::taira};
        let table: toml::Table = include_str!("../tests/fixtures/base.toml").parse().unwrap();
        let mut config = actual::Root::from_toml_source(TomlSource::inline(table)).unwrap();
        config.common.chain = TAIRA_CHAIN_ID.into();
        config.common.chain_discriminant =
            crate::base::WithOrigin::inline(TAIRA_CHAIN_DISCRIMINANT);
        config.nexus.storage.max_wsv_memory_bytes = Bytes(taira::NEXUS_MAX_WSV_MEMORY_BYTES);
        config.nexus.storage.local_budget_bytes = Some(Bytes(21_474_836_480));
        config.nexus.storage.disk_budget_weights = actual::NexusStorageWeights {
            kura_blocks_bps: 8500,
            wsv_snapshots_bps: 250,
            sorafs_bps: 1250,
        };
        config.torii.sorafs_storage.enabled = false;
        config.torii.sorafs_storage.max_capacity_bytes = Bytes(2_684_354_560);
        let selected =
            SoraProfileSelection::from_table(&"[sorafs.storage]\nenabled = false".parse().unwrap());
        selected.apply(&mut config);
        config.apply_storage_budget();
        assert_eq!(config.kura.fastpq_artifacts, taira::RETAINED_FASTPQ_POLICY);
        assert_eq!(config.kura.max_disk_usage_bytes.get(), 18_253_611_008);
        assert!(canonical_taira_storage_ready(&config));
        // Each predicate names one profile only.
        assert!(!retained_taira_storage_ready(&config));
        let refused = |edit: fn(&mut actual::Root)| {
            let mut other = config.clone();
            edit(&mut other);
            assert!(!canonical_taira_storage_ready(&other));
        };
        refused(|c| c.common.chain_discriminant = crate::base::WithOrigin::inline(753));
        refused(|c| c.nexus.storage.local_budget_bytes = Some(Bytes(8_589_934_592)));
        refused(|c| c.nexus.storage.effective_local_budget_bytes = None);
        refused(|c| c.nexus.storage.max_wsv_memory_bytes = Bytes(1));
        refused(|c| {
            c.nexus.storage.disk_budget_weights.kura_blocks_bps -= 1;
            c.nexus.storage.disk_budget_weights.wsv_snapshots_bps += 1;
        });
        refused(|c| c.tiered_state.max_cold_bytes = Bytes(1));
        refused(|c| c.torii.sorafs_storage.enabled = true);
        refused(|c| c.torii.sorafs_storage.max_capacity_bytes = Bytes(1));
        refused(|c| c.kura.init_mode = InitMode::Fast);
        refused(|c| c.kura.max_disk_usage_bytes = Bytes(0));
        refused(|c| c.kura.max_disk_usage_bytes = Bytes(18_253_611_007));
        refused(|c| c.kura.fastpq_artifacts = taira::FASTPQ_ARTIFACT_POLICY);
        // A lower FASTPQ limit never takes space from the ledger.
        config.kura.fastpq_artifacts = crate::parameters::defaults::kura::FASTPQ_ARTIFACT_POLICY;
        assert!(canonical_taira_storage_ready(&config));
    }

    #[test]
    fn retained_artifact_policy_requires_the_exact_non_provider_geometry() {
        use crate::parameters::defaults::taira;
        let table: toml::Table = include_str!("../tests/fixtures/base.toml").parse().unwrap();
        let mut config = actual::Root::from_toml_source(TomlSource::inline(table)).unwrap();
        config.common.chain = TAIRA_CHAIN_ID.into();
        config.common.chain_discriminant =
            crate::base::WithOrigin::inline(TAIRA_CHAIN_DISCRIMINANT);
        config.nexus.storage.local_budget_bytes = Some(crate::base::util::Bytes(8_589_934_592));
        config.nexus.storage.disk_budget_weights = actual::NexusStorageWeights {
            kura_blocks_bps: 6250,
            wsv_snapshots_bps: 625,
            sorafs_bps: 3125,
        };
        config.torii.sorafs_storage.enabled = false;
        let selected =
            SoraProfileSelection::from_table(&"[sorafs.storage]\nenabled = false".parse().unwrap());
        selected.apply(&mut config);
        let policy = config.kura.fastpq_artifacts;
        assert_eq!(policy, taira::RETAINED_FASTPQ_POLICY);
        assert_eq!(policy.max_total_bytes.get(), 3_758_096_384);
        assert_eq!(policy.max_artifacts.get(), 131_072);
        assert_eq!(policy.max_artifact_bytes.get(), 33_554_432);
        assert!(policy.validate().is_ok());
        config.kura.fastpq_artifacts = taira::FASTPQ_ARTIFACT_POLICY;
        let explicit = SoraProfileSelection::from_table(
            &"[sorafs.storage]\nenabled = false\n[kura.fastpq_artifacts]\nmax_total_bytes = 4294967296".parse().unwrap(),
        );
        explicit.apply(&mut config);
        assert_eq!(config.kura.fastpq_artifacts, taira::FASTPQ_ARTIFACT_POLICY);
        config.torii.sorafs_storage.enabled = true;
        selected.apply(&mut config);
        assert_eq!(config.kura.fastpq_artifacts, taira::FASTPQ_ARTIFACT_POLICY);
        config.torii.sorafs_storage.enabled = false;
        config.nexus.storage.disk_budget_weights.kura_blocks_bps -= 1;
        config.nexus.storage.disk_budget_weights.wsv_snapshots_bps += 1;
        selected.apply(&mut config);
        assert_eq!(config.kura.fastpq_artifacts, taira::FASTPQ_ARTIFACT_POLICY);
    }

    #[test]
    fn explicit_and_inherited_fastpq_limits_keep_the_whole_parsed_policy() {
        for assignment in [
            "max_artifact_bytes = 65536",
            "max_artifacts = 1024",
            "max_total_bytes = 8388608",
        ] {
            let mut table: toml::Table =
                include_str!("../tests/fixtures/base.toml").parse().unwrap();
            let policy: toml::Table = format!(
                "[kura.fastpq_artifacts]\n{assignment}\n[zk.fastpq]\nproof_sidecar_max_bytes = 65536"
            )
            .parse()
            .unwrap();
            table.insert("kura".into(), policy["kura"].clone());
            table.insert("zk".into(), policy["zk"].clone());
            let mut config =
                actual::Root::from_toml_source(TomlSource::inline(table.clone())).unwrap();
            config.common.chain = TAIRA_CHAIN_ID.into();
            config.common.chain_discriminant =
                crate::base::WithOrigin::inline(TAIRA_CHAIN_DISCRIMINANT);
            let before = config.kura.fastpq_artifacts;
            let reader = ConfigReader::new()
                .with_toml_source(TomlSource::inline(table.clone()))
                .with_toml_source(TomlSource::inline(toml::Table::new()));
            let inherited = SoraProfileSelection::from_reader(&reader);
            let _ = reader.into_result();
            assert_eq!(inherited, SoraProfileSelection::from_table(&table));
            inherited.apply(&mut config);
            assert_eq!(config.kura.fastpq_artifacts, before, "{assignment}");
            assert_eq!(config.zk.fastpq.proof_sidecar_max_bytes.get(), 65536);
            assert_eq!(
                config.nts.enforcement_mode,
                actual::NtsEnforcementMode::Reject
            );
        }
    }

    #[test]
    fn table_and_reader_select_every_explicit_geometry_field() {
        for source in [
            "[nexus]\nlane_count = 1",
            "[nexus]\nlane_catalog = []",
            "[nexus]\ndataspace_catalog = []",
            "[nexus.routing_policy]",
        ] {
            let table: toml::Table = source.parse().expect("explicit geometry");
            let reader = ConfigReader::new().with_toml_source(TomlSource::inline(table.clone()));
            let selected = SoraProfileSelection::from_table(&table);
            assert!(selected.topology, "{source}");
            assert_eq!(selected, SoraProfileSelection::from_reader(&reader));
            let _ = reader.into_result();
        }
    }

    #[test]
    fn unrelated_nexus_settings_do_not_select_geometry() {
        let table: toml::Table = "[nexus.storage]\nlocal_budget_bytes = 4096"
            .parse()
            .expect("storage settings");
        let selection = SoraProfileSelection::from_table(&table);
        assert!(!selection.topology);
        assert!(!selection.storage);
        assert!(!selection.discovery);
    }

    #[test]
    fn source_selection_keeps_explicit_false_service_settings() {
        let table: toml::Table =
            "[sorafs.storage]\nenabled = false\n[sorafs.discovery]\ndiscovery_enabled = false"
                .parse()
                .expect("service opt-outs");
        let reader = ConfigReader::new().with_toml_source(TomlSource::inline(table.clone()));
        let selection = SoraProfileSelection::from_reader(&reader);
        assert!(selection.storage);
        assert!(selection.discovery);
        assert!(!selection.topology);
        assert_eq!(selection, SoraProfileSelection::from_table(&table));
        let _ = reader.into_result();
    }

    #[test]
    fn loaded_sources_preserve_inherited_geometry_selection() {
        let inherited: toml::Table = "[nexus]\nlane_count = 1".parse().expect("base geometry");
        let child: toml::Table = "[nexus.storage]\nlocal_budget_bytes = 4096"
            .parse()
            .expect("child storage");
        let reader = ConfigReader::new()
            .with_toml_source(TomlSource::inline(inherited))
            .with_toml_source(TomlSource::inline(child.clone()));
        assert!(!SoraProfileSelection::from_table(&child).topology);
        assert!(SoraProfileSelection::from_reader(&reader).topology);
        let _ = reader.into_result();
    }
}
