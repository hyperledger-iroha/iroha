//! Independent source-layout checks for governed row projections.
//!
//! These checks supplement the full baseline check. They do not allow the
//! expanded schema under an installed storage definition.

use std::collections::{BTreeMap, BTreeSet};

use iroha_data_model::{bridge::SccpNetworkV1, isi::installed_sccp};
use iroha_schema::{IntoSchema, Metadata};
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

/// Rebuild the proposal graph from the installed table and the two exact additions.
/// Replacing the SCCP enum alone must reproduce the original SCCP-only candidate.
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
    assert!(!source.insert::<installed_sccp::SccpNetworkV1>(Metadata::Enum(expanded.clone())));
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
    let (kusd, retained) = successor.variants.split_last().unwrap();
    assert_eq!(retained, original.variants.as_slice());
    assert_eq!(kusd.discriminant, 0x46);
    assert_eq!(kusd.tag, "ton_testnet_kusd");
    assert!(kusd.ty.is_none());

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
                // Hold the rest of the compiled graph fixed. The new tag
                // must be its only difference from the original capture.
                assert!(!target.insert::<SccpNetworkV1>(Metadata::Enum(original.clone())));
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
            assert!(!graph.insert::<SccpNetworkV1>(Metadata::Enum(original.clone())));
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
