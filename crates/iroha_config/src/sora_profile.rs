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
    /// generic defaults for omitted fields.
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
            if !self.fastpq_artifacts {
                config.kura.fastpq_artifacts =
                    crate::parameters::defaults::taira::FASTPQ_ARTIFACT_POLICY;
            }
        }
    }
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
        assert_eq!(policy.max_artifacts.get(), 16_384);
        assert_eq!(policy.max_total_bytes.get(), 4_u64 * 1024 * 1024 * 1024);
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
            let policy: toml::Table = format!("[kura.fastpq_artifacts]\n{assignment}")
                .parse()
                .unwrap();
            table.insert("kura".into(), policy["kura"].clone());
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
