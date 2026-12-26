//! Independent source-layout checks for governed row projections.
//!
//! These checks supplement the full baseline check. They do not allow the
//! expanded schema under an installed storage definition.

use std::collections::{BTreeMap, BTreeSet};

use iroha_data_model::{
    bridge::SccpNetworkV1,
    isi::{installed_sccp, installed_settlement, installed_soracloud},
};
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
            assert!(!graph.insert::<SccpNetworkV1>(Metadata::Enum(original.clone())));
            let label = format!("{name}\t{position}\t{codec}");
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
fn installed_storage_codecs_match_the_original_recursive_graphs() {
    // Reproduce the installed lock shape only to check the retained barrier
    // against the frozen digest. Live locks must drain before any cutover.
    #[derive(IntoSchema)]
    #[expect(
        dead_code,
        clippy::large_enum_variant,
        reason = "structural evidence for the complete installed lock, never constructed"
    )]
    enum PrivateSettlementStagedLockRecordV1 {
        Bundle {
            barrier: installed_settlement::PrivateSettlementPrepareBarrierV1,
            registered_at_height: u64,
            pinned_locks: Vec<iroha_data_model::escrow::EscrowId>,
        },
        Resource {
            bundle_id: iroha_crypto::Hash,
            prepared_bundle_digest: iroha_crypto::Hash,
            leg_ordinal: u8,
        },
    }
    let positions = pinned_positions();
    for (name, graph) in [
        (
            "world.contract_manifests",
            installed_sccp::ContractManifest::schema(),
        ),
        (
            "world.private_settlement_receipts",
            installed_settlement::PrivateSettlementReceiptV1::schema(),
        ),
        (
            "world.private_settlement_staged_locks",
            PrivateSettlementStagedLockRecordV1::schema(),
        ),
        (
            "world.soracloud_service_deployments",
            installed_soracloud::SoraServiceDeploymentStateV1::schema(),
        ),
        (
            "world.soracloud_inrou_replica_runtime",
            installed_soracloud::SoraInrouReplicaRuntimeStateV1::schema(),
        ),
    ] {
        let prefix = format!("{name}\tvalue\t");
        let (_, expected) = positions
            .iter()
            .find(|(line, _)| line.starts_with(&prefix))
            .unwrap();
        assert_eq!(structure::digest(graph), *expected, "{name}");
    }
}
