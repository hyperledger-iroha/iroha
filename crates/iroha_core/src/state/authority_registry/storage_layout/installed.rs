//! Independent source-layout checks for governed row projections.
//!
//! These checks supplement the full baseline check. They do not allow the
//! expanded schema under an installed storage definition.

use std::collections::{BTreeMap, BTreeSet};

use iroha_data_model::{
    bridge::SccpNetworkV1,
    isi::installed_sccp,
    sccp::deployment::{SccpDeploymentV1, SccpSolanaDeploymentV1},
};
use iroha_schema::{IntoSchema, MetaMap, Metadata};
use sha2::{Digest, Sha256};

use super::{HEADER, PINNED_SHA256, baseline_storage_rows, structure};

fn pinned_positions() -> BTreeMap<&'static str, &'static str> {
    let pinned = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../specs/runtime_baseline_storage_layouts.tsv"
    ));
    assert_eq!(
        hex::encode(Sha256::digest(pinned.as_bytes())),
        PINNED_SHA256
    );
    pinned
        .strip_prefix(HEADER)
        .unwrap()
        .lines()
        .map(|line| line.rsplit_once('\t').unwrap())
        .collect()
}

/// Undo the reviewed SCCP additions in a compiled graph: the networks after the installed five
/// and the Solana deployment of a route. Everything else must equal the original capture.
fn remove_sccp_additions(graph: &mut MetaMap, networks: &iroha_schema::EnumMeta) {
    assert!(!graph.insert::<SccpNetworkV1>(Metadata::Enum(networks.clone())));
    if graph.contains_key::<SccpDeploymentV1>() {
        let installed = installed_sccp::SccpDeploymentV1::schema();
        let families = installed
            .get::<installed_sccp::SccpDeploymentV1>()
            .expect("installed deployment families");
        assert!(!graph.insert::<SccpDeploymentV1>(families.clone()));
        assert!(graph.remove::<SccpSolanaDeploymentV1>());
    }
}

/// Rebuild the proposal graph from the installed table and the reviewed additions.
/// The KUSD network, the first of the additions, must reproduce the original SCCP-only candidate.
fn check_proposal_extensions(
    compiled: iroha_schema::MetaMap,
    frozen: &str,
    original: &iroha_schema::EnumMeta,
    expanded: &iroha_schema::EnumMeta,
) {
    use iroha_data_model::governance::economics::authority::EconomicProposalV1;

    let (_, _, _, changed, mut source, target) = crate::runtime::layout_upgrade::schema_pairs()
        .find(|(name, _, side, ..)| (*name, *side) == ("world.governance_proposals", "value"))
        .expect("governed proposal storage");
    assert!(changed);
    assert_eq!(compiled, target);
    assert_eq!(
        source.get::<installed_sccp::SccpNetworkV1>(),
        Some(&Metadata::Enum(original.clone()))
    );
    assert_eq!(structure::digest(source.clone()), frozen);
    let mut kusd_only = expanded.clone();
    kusd_only.variants.truncate(original.variants.len() + 1);
    assert!(!source.insert::<installed_sccp::SccpNetworkV1>(Metadata::Enum(kusd_only)));
    assert_eq!(
        structure::digest(source.clone()),
        "a882f84067ad5f1b69d997f827be402fbc9dca4125a4d2cd8beecbdbd0aa9d10"
    );
    let Some(Metadata::Enum(mut kinds)) = source.get::<installed_sccp::ProposalKind>().cloned()
    else {
        panic!("installed proposal kind must be an enum")
    };
    assert_eq!(kinds.variants.len(), 10);
    type Mandate = Box<EconomicProposalV1>;
    Mandate::update_schema_map(&mut source);
    kinds.variants.push(iroha_schema::EnumVariant {
        tag: "EconomicMandate".to_owned(),
        discriminant: 10,
        ty: Some(std::any::TypeId::of::<Mandate>()),
    });
    assert!(!source.insert::<installed_sccp::ProposalKind>(Metadata::Enum(kinds)));
    // The KUSD + economic mandate projection before adding the Solana and Ethereum Sepolia routes
    // and the transfer-limit action. Index 13 is reserved. The mandate is the one of this release:
    // its constitutional terms carry the round of a motion and no digest of the electorate.
    assert_eq!(
        structure::digest(source.clone()),
        "074d5def2f945d7c5f9137bbb59288bfb9446023db88bf00226b63532e31b65b"
    );
    assert!(!source.insert::<installed_sccp::SccpNetworkV1>(Metadata::Enum(expanded.clone())));
    SccpSolanaDeploymentV1::update_schema_map(&mut source);
    let families = SccpDeploymentV1::schema();
    let families = families
        .get::<SccpDeploymentV1>()
        .expect("deployment families");
    assert!(!source.insert::<installed_sccp::SccpDeploymentV1>(families.clone()));
    let Some(Metadata::Enum(mut actions)) = source
        .get::<installed_sccp::SccpGovernanceActionV1>()
        .cloned()
    else {
        panic!("installed SCCP governance actions must be an enum")
    };
    assert_eq!(actions.variants.len(), 18);
    assert_eq!(actions.variants.last().unwrap().discriminant, 18);
    type Limit = iroha_data_model::sccp::governance::SccpSetOutboundTransferLimitActionV1;
    Limit::update_schema_map(&mut source);
    actions.variants.push(iroha_schema::EnumVariant {
        tag: "set_outbound_transfer_limit".to_owned(),
        discriminant: 19,
        ty: Some(std::any::TypeId::of::<Limit>()),
    });
    assert!(!source.insert::<installed_sccp::SccpGovernanceActionV1>(Metadata::Enum(actions)));
    assert_eq!(structure::digest(compiled), structure::digest(source));
}

#[test]
fn installed_sccp_rows_cover_every_network_position_and_only_extend_the_enum() {
    let positions = pinned_positions();

    let installed = installed_sccp::SccpNetworkV1::schema();
    let Some(Metadata::Enum(original)) = installed.get::<installed_sccp::SccpNetworkV1>() else {
        panic!("installed network must be an enum")
    };
    let expanded = SccpNetworkV1::schema();
    let Some(Metadata::Enum(successor)) = expanded.get::<SccpNetworkV1>() else {
        panic!("expanded network must be an enum")
    };
    let (retained, added) = successor.variants.split_at(original.variants.len());
    assert_eq!(retained, original.variants.as_slice());
    assert!(added.iter().all(|network| network.ty.is_none()));
    assert_eq!(
        added
            .iter()
            .map(|network| (network.discriminant, network.tag.as_str()))
            .collect::<Vec<_>>(),
        [
            (0x46, "ton_testnet_kusd"),
            (0x47, "solana_testnet"),
            (0x48, "ethereum_sepolia")
        ]
    );
    let families = |schema: Option<&Metadata>| {
        let Some(Metadata::Enum(families)) = schema else {
            panic!("deployment families must be an enum")
        };
        families
            .variants
            .iter()
            .map(|family| (family.discriminant, family.tag.clone(), family.ty))
            .collect::<Vec<_>>()
    };
    let installed_families = families(
        installed_sccp::SccpDeploymentV1::schema().get::<installed_sccp::SccpDeploymentV1>(),
    );
    let expanded_families = families(SccpDeploymentV1::schema().get::<SccpDeploymentV1>());
    let (retained, added) = expanded_families.split_at(installed_families.len());
    assert_eq!(retained, installed_families);
    assert_eq!(
        added,
        [(
            3,
            "solana".to_owned(),
            Some(std::any::TypeId::of::<SccpSolanaDeploymentV1>())
        )]
    );

    let rows = baseline_storage_rows();
    let networks: BTreeSet<_> = rows
        .iter()
        .filter(|((name, _), (_, graph))| {
            name.starts_with("world.sccp_") && graph.contains_key::<SccpNetworkV1>()
        })
        .map(|(position, _)| *position)
        .collect();
    let mut projected = BTreeSet::new();
    let mut tables = BTreeSet::new();
    for table in installed_sccp::storage::TABLES {
        let name = table.namespace();
        assert!(tables.insert(name), "duplicate table {name}");
        let (source_key, source_value) = table.installed_layouts();
        let (target_key, target_value) = table.expanded_layouts();
        for (side, source, mut target) in [
            ("key", source_key, target_key),
            ("value", source_value, target_value),
        ] {
            let (codec, compiled) = &rows[&(name, side)];
            let label = format!("{name}\t{side}\t{codec}");
            let frozen = positions[label.as_str()];
            assert_eq!(structure::digest(source), frozen, "{label} source");
            assert_eq!(&target, compiled, "{label} destination");
            if target.contains_key::<SccpNetworkV1>() {
                projected.insert((name, side));
                // Hold the rest of the compiled graph fixed. The additions
                // must be its only difference from the original capture.
                remove_sccp_additions(&mut target, original);
            }
            assert_eq!(
                structure::digest(target),
                frozen,
                "{label} unrelated changes"
            );
        }
    }
    assert_eq!(projected, networks);
    assert_eq!(
        projected.iter().filter(|(_, side)| *side == "key").count(),
        16
    );
    assert_eq!(
        projected
            .iter()
            .filter(|(_, side)| *side == "value")
            .count(),
        6
    );

    // The same network reaches proposal and trigger payloads under unrelated
    // World owners. The direct table transform may never claim those rows.
    let mut nested = BTreeSet::new();
    for ((name, position), (codec, mut graph)) in rows {
        if !name.starts_with("world.sccp_") && graph.contains_key::<SccpNetworkV1>() {
            assert_eq!(position, "value");
            nested.insert(name);
            let label = format!("{name}\t{position}\t{codec}");
            if name == "world.governance_proposals" {
                check_proposal_extensions(graph, positions[label.as_str()], original, successor);
                continue;
            }
            remove_sccp_additions(&mut graph, original);
            assert_eq!(
                structure::digest(graph),
                positions[label.as_str()],
                "{label}"
            );
        }
    }
    assert_eq!(
        nested,
        BTreeSet::from([
            "triggers.data",
            "world.contract_manifests",
            "world.governance_proposals",
        ])
    );
}

#[test]
fn bare_sccp_preflight_matches_the_governed_stage_and_barrier_codecs() {
    // The catalog and the World projection must agree on both leaf types.
    let mut programs = BTreeMap::new();
    for (name, _, side, _, source, target) in crate::runtime::layout_upgrade::schema_pairs() {
        if name.starts_with("world.sccp_") {
            assert!(programs.insert((name, side), (source, target)).is_none());
        }
    }
    for table in installed_sccp::storage::TABLES {
        let name = table.namespace();
        let (old_key, old_value) = table.installed_layouts();
        let (new_key, new_value) = table.expanded_layouts();
        for (side, source, target) in [("key", old_key, new_key), ("value", old_value, new_value)] {
            let pair = programs
                .remove(&(name, side))
                .expect("missing migration table");
            assert_eq!(pair, (source, target), "{name} {side}");
        }
    }
    assert!(programs.is_empty(), "an SCCP table bypasses preflight");
}
