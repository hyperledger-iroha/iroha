#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
//! Integration tests for the Nexus lane manifest registry.

use std::{collections::BTreeMap, path::PathBuf, time::Duration};

use eyre::Result;
use iroha_config::parameters::actual::{GovernanceCatalog, GovernanceModule, LaneRegistry};
use iroha_core::governance::manifest::{LaneManifestRegistry, LaneManifestStatus};
use iroha_data_model::nexus::{LaneCatalog, LaneConfig, LaneId, LaneStorageProfile};
use nonzero_ext::nonzero;

fn fixtures_path(relative: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root exists")
        .join(relative)
}

fn assert_manifest_status(
    status: &LaneManifestStatus,
    file_name: &str,
    governance: &str,
    protected_namespace: &str,
) {
    let path = status
        .manifest_path
        .as_ref()
        .expect("lane manifest should load");
    assert!(
        path.file_name().is_some_and(|name| name == file_name),
        "expected {file_name} manifest file",
    );
    let rules = status.rules().expect("lane manifest rules parsed");
    assert_eq!(
        (rules.validators.len(), rules.validator_bindings.len()),
        (2, 2),
        "fixture manifest should expose its validator roster and explicit peer bindings"
    );
    assert_eq!(rules.quorum, Some(2));
    assert_eq!(status.governance.as_deref(), Some(governance));
    assert!(
        rules
            .protected_namespaces
            .iter()
            .any(|namespace| namespace.as_ref() == protected_namespace),
        "manifest should protect the `{protected_namespace}` namespace",
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn lane_manifest_registry_loads_fixture_manifests() -> Result<()> {
    let lane_catalog = LaneCatalog::new(
        nonzero!(3_u32),
        vec![
            LaneConfig {
                id: LaneId::new(0),
                alias: "core".to_string(),
                ..LaneConfig::default()
            },
            LaneConfig {
                id: LaneId::new(1),
                alias: "governance".to_string(),
                governance: Some("parliament".to_string()),
                ..LaneConfig::default()
            },
            LaneConfig {
                id: LaneId::new(2),
                alias: "zk".to_string(),
                governance: Some("council".to_string()),
                storage: LaneStorageProfile::CommitmentOnly,
                ..LaneConfig::default()
            },
        ],
    )?;

    let mut governance_catalog = GovernanceCatalog::default();
    governance_catalog.modules.insert(
        "parliament".to_string(),
        GovernanceModule {
            module_type: Some("parliament".to_string()),
            params: BTreeMap::new(),
        },
    );

    let registry_cfg = LaneRegistry {
        manifest_directory: Some(fixtures_path("fixtures/nexus/lanes/manifests")),
        cache_directory: Some(fixtures_path("fixtures/nexus/lanes/cache")),
        poll_interval: Duration::from_secs(0),
    };

    let registry =
        LaneManifestRegistry::from_config(&lane_catalog, &governance_catalog, &registry_cfg);

    let governance_status = registry
        .status(LaneId::new(1))
        .expect("governance lane status present");
    assert_manifest_status(
        governance_status,
        "governance.manifest.json",
        "parliament",
        "apps",
    );
    let governance_rules = governance_status.rules().expect("governance rules parsed");
    assert!(
        governance_rules.hooks.runtime_upgrade.is_some(),
        "governance manifest should surface runtime upgrade hook",
    );

    let zk_status = registry
        .status(LaneId::new(2))
        .expect("zk lane status present");
    assert_manifest_status(zk_status, "zk.manifest.json", "council", "confidential");
    assert_eq!(
        zk_status.privacy_commitments().len(),
        1,
        "zk manifest should advertise a privacy commitment"
    );

    assert!(
        registry.missing_aliases().is_empty(),
        "all governance lanes should have manifests"
    );
    assert!(
        registry.ensure_lane_ready(LaneId::new(0)).is_ok(),
        "lane without governance should be considered ready"
    );
    assert!(
        registry.ensure_lane_ready(LaneId::new(1)).is_ok(),
        "governance lane should be ready once manifest loads"
    );
    assert!(
        registry.ensure_lane_ready(LaneId::new(2)).is_ok(),
        "overlay manifest should ready the zk lane"
    );

    Ok(())
}
