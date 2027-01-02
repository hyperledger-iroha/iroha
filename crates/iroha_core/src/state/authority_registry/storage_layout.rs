//! Independent release evidence for the recursively described layouts of installed baseline storage.
//!
//! These hashes are local drift guards, never definition IDs, commitment inputs or upgrade authority.
//! Native schemas retain every reachable field, enum discriminant and container. Borrowed semantic
//! projections retain their owned DTO schema; separate encoder/DTO conformance tests cover their
//! manual forwarding. These hashes do not prove arbitrary manual codec semantics. Creating the
//! first fixture captures this checkout; it does not retroactively qualify an earlier release.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    io::Write as _,
};

use iroha_data_model::runtime::definition::{DefinitionDescriptorV1, StorageShapeV1};
use iroha_schema::IntoSchema as _;

use super::{Canonical, Field, Role, Schema, WORLD_FIELDS};

const PINNED: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../specs/runtime_baseline_storage_layouts.tsv"
);

mod installed;
mod structure;

const HEADER: &str = "# Baseline installed storage; local structural evidence only. Never a definition or commitment input.\n# namespace\tposition\tdeclared_codec\tsha256_recursive_structure\n";

// Bind the comparison to the exact pre-PQ local capture (f6b3044dd2), with the private
// settlement and change-set rows reviewed in 5046773326. A new genesis does not grant
// permission to replace this file or to reuse a predecessor network's State.
const PINNED_SHA256: &str = "fcb556195d097f633f34bf8fa97e368ac53e0adec86479359da1d7d6dab8c475";
const FRESH_GENESIS_DELTA: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../specs/runtime_pq_genesis_storage_layouts.tsv"
));
const DELTA_HEADER: &str = "# Fresh genesis only. No authority to migrate or reuse retained State.\n# namespace\tposition\tbaseline_sha256\tfresh_genesis_sha256\tchanged_rust_types\n";
const SCCP_NETWORK: &str = "iroha_data_model::bridge::sccp::SccpNetworkV1";

/// A type whose structure changed after the current local capture of `PINNED`.
struct ChangedSincePin {
    /// The Rust path of the type, for messages.
    name: &'static str,
    /// Whether a recursive structure reaches the type. This is decided by the Rust type, not by
    /// the schema type identity, which can be a bare name such as `Algorithm`.
    reached_by: fn(&iroha_schema::MetaMap) -> bool,
}

/// Attribution only. Each changed position must independently match both exact hashes
/// and all reachable changed Rust types in the fresh-genesis evidence.
const CHANGED_SINCE_PIN: &[ChangedSincePin] = &[
    ChangedSincePin {
        // A fresh revision can include a precise payment or beneficiary fee limit.
        name: "iroha_data_model::nexus::fee_sponsor_program::FeeSponsorRuleSelector",
        reached_by: iroha_schema::MetaMap::contains_key::<
            iroha_data_model::nexus::FeeSponsorRuleSelector,
        >,
    },
    ChangedSincePin {
        // The genesis-selected PqV1 variant reaches every stored epoch authorization.
        name: "iroha_data_model::sumeragi::epoch::BeaconEpochBindingV1",
        reached_by: iroha_schema::MetaMap::contains_key::<
            iroha_data_model::sumeragi::epoch::BeaconEpochBindingV1,
        >,
    },
    ChangedSincePin {
        // Native escrow legs retain the debit owner's reviewed retail fee assessment.
        name: "iroha_data_model::sumeragi_amx::AmxTransferLegV1",
        reached_by: iroha_schema::MetaMap::contains_key::<
            iroha_data_model::sumeragi_amx::AmxTransferLegV1,
        >,
    },
    ChangedSincePin {
        // The transition additionally stores the target seats' PQ readiness proofs.
        name: "iroha_data_model::nexus::ValidatorCommitteeTransitionV1",
        reached_by: iroha_schema::MetaMap::contains_key::<
            iroha_data_model::nexus::ValidatorCommitteeTransitionV1,
        >,
    },
    ChangedSincePin {
        // Historical liability starts survive unbonding.
        name: "iroha_data_model::nexus::staking::PublicLaneStakeShare",
        reached_by: iroha_schema::MetaMap::contains_key::<
            iroha_data_model::nexus::PublicLaneStakeShare,
        >,
    },
    ChangedSincePin {
        // Missing proof of custody suspends future selection.
        name: "iroha_data_model::nexus::staking::PublicLaneValidatorStatus",
        reached_by: iroha_schema::MetaMap::contains_key::<
            iroha_data_model::nexus::PublicLaneValidatorStatus,
        >,
    },
    ChangedSincePin {
        // A second Taira route on TON testnet carries KUSD. SCCP tables are keyed by the network.
        name: SCCP_NETWORK,
        reached_by: iroha_schema::MetaMap::contains_key::<
            iroha_data_model::bridge::sccp::SccpNetworkV1,
        >,
    },
    ChangedSincePin {
        // A route revision and a registration can name a Solana bridge.
        name: "iroha_data_model::sccp::deployment::SccpDeploymentV1",
        reached_by: iroha_schema::MetaMap::contains_key::<
            iroha_data_model::sccp::deployment::SccpDeploymentV1,
        >,
    },
    ChangedSincePin {
        // The shared proposal enum also describes the anonymous economic mandate.
        name: "iroha_data_model::governance::types::ProposalKind",
        reached_by: iroha_schema::MetaMap::contains_key::<
            iroha_data_model::governance::types::ProposalKind,
        >,
    },
    ChangedSincePin {
        // Outbound limits add a Parliament action to the governed proposal payload.
        name: "iroha_data_model::sccp::governance::SccpGovernanceActionV1",
        reached_by: iroha_schema::MetaMap::contains_key::<
            iroha_data_model::sccp::governance::SccpGovernanceActionV1,
        >,
    },
    ChangedSincePin {
        // An observation names the process and configuration generations it reports.
        name: "iroha_data_model::soracloud::SoraInrouReplicaRuntimeStateV1",
        reached_by: iroha_schema::MetaMap::contains_key::<
            iroha_data_model::soracloud::SoraInrouReplicaRuntimeStateV1,
        >,
    },
    ChangedSincePin {
        // The `Suspended` status is removed.
        name: "iroha_data_model::soracloud::SoraServiceLeaseStatusV1",
        reached_by: iroha_schema::MetaMap::contains_key::<
            iroha_data_model::soracloud::SoraServiceLeaseStatusV1,
        >,
    },
    ChangedSincePin {
        // Prepare barriers and finalized receipts carry suite-tagged quorum signatures.
        name: "iroha_data_model::nexus::PrivateSettlementPhaseCertificateV1",
        reached_by: iroha_schema::MetaMap::contains_key::<
            iroha_data_model::nexus::PrivateSettlementPhaseCertificateV1,
        >,
    },
];

fn changed_types(structure: &iroha_schema::MetaMap) -> Vec<&'static str> {
    CHANGED_SINCE_PIN
        .iter()
        .filter(|changed| (changed.reached_by)(structure))
        .map(|changed| changed.name)
        .collect()
}

fn semantic_structure(identity: &str) -> iroha_schema::MetaMap {
    use super::world::{
        musubi_availability_policy::MusubiAvailabilityAuthorityV1,
        musubi_universal_policy::{MusubiDirectoryAuthorityV1, MusubiResolverAuthorityV1},
    };
    match identity {
        "iroha:state:executor-semantic:v1" => {
            crate::executor::executor_norito::state_authority_structure()
        }
        "iroha:state:musubi-availability-authority:v1" => MusubiAvailabilityAuthorityV1::schema(),
        "iroha:state:musubi-resolver-authority:v1" => MusubiResolverAuthorityV1::schema(),
        "iroha:state:musubi-directory-authority:v1" => MusubiDirectoryAuthorityV1::schema(),
        _ => crate::smartcontracts::isi::triggers::set::world_authority_structure(identity)
            .unwrap_or_else(|| {
                panic!("semantic projection {identity} has no structural evidence owner")
            }),
    }
}

fn schema_structure(field: &'static str, schema: Schema) -> (String, iroha_schema::MetaMap) {
    let codec =
        super::keyed_commitment::codec_identity(field, schema).expect("resolved storage codec");
    let structure = match schema {
        Schema::Norito { structure, .. } => {
            structure.unwrap_or_else(|| panic!("{field} has no typed structural schema"))()
        }
        Schema::Semantic { identity, .. } => semantic_structure(identity),
        Schema::Required { .. } => panic!("{field} has no canonical storage codec"),
    };
    (codec, structure)
}

fn schema_evidence(field: &'static str, schema: Schema) -> (String, String) {
    let (codec, structure) = schema_structure(field, schema);
    (codec, structure::digest(structure))
}

fn flatten(fields: &'static [Field], out: &mut BTreeMap<&'static str, &'static Field>) {
    for field in fields {
        assert!(
            out.insert(field.id, field).is_none(),
            "duplicate State authority identity"
        );
        if let Role::Canonical(Canonical::Owner(children)) = field.role {
            flatten(children, out);
        }
    }
}

/// Every installed baseline storage position with its declared codec and recursive structure.
fn baseline_storage_rows() -> BTreeMap<(&'static str, &'static str), (String, iroha_schema::MetaMap)>
{
    let catalog = crate::runtime::release_catalog().expect("release catalog");
    let mut fields = BTreeMap::new();
    flatten(WORLD_FIELDS, &mut fields);
    let mut rows = BTreeMap::new();
    for id in &catalog.baseline.installed_storage {
        let DefinitionDescriptorV1::Storage(storage) = &catalog.definitions[id] else {
            panic!("baseline installed identity is not storage");
        };
        let field = fields
            .get(storage.namespace.as_str())
            .expect("baseline storage authority owner");
        let (key, value) = match field.role {
            Role::Canonical(Canonical::Table { key, value }) => {
                assert!(matches!(storage.shape, StorageShapeV1::Table { .. }));
                (Some(key), value)
            }
            Role::Canonical(Canonical::Cell(value)) => {
                assert!(matches!(storage.shape, StorageShapeV1::Cell));
                (None, value)
            }
            _ => panic!("baseline storage is not a canonical table or cell"),
        };
        for (position, schema) in key
            .map(|key| ("key", key))
            .into_iter()
            .chain([("value", value)])
        {
            let evidence = schema_structure(field.id, schema);
            assert!(rows.insert((field.id, position), evidence).is_none());
        }
    }
    assert!(!rows.is_empty());
    rows
}

fn layout_row(namespace: &str, position: &str, codec: &str, digest: &str) -> String {
    format!("{namespace}\t{position}\t{codec}\t{digest}")
}

fn baseline_storage_layouts() -> String {
    let mut output = String::from(HEADER);
    for ((namespace, position), (codec, structure)) in baseline_storage_rows() {
        let digest = structure::digest(structure);
        writeln!(
            output,
            "{}",
            layout_row(namespace, position, &codec, &digest)
        )
        .unwrap();
    }
    output
}

/// The schema type identity of every type a recursive structure reaches. An identity can be a
/// bare name (`Algorithm`), so attribution in tests goes by the Rust type (`ChangedSincePin`).
fn reached_types(structure: &iroha_schema::MetaMap) -> BTreeSet<&str> {
    structure
        .iter()
        .map(|(_, entry)| entry.type_id.as_str())
        .collect()
}

#[test]
fn baseline_storage_layouts_stay_frozen() {
    use sha2::{Digest, Sha256};

    let pinned =
        std::fs::read_to_string(PINNED).expect("baseline storage structural evidence fixture");
    assert_eq!(
        hex::encode(Sha256::digest(pinned.as_bytes())),
        PINNED_SHA256,
        "preserve the original baseline capture"
    );
    let mut positions = pinned
        .strip_prefix(HEADER)
        .expect("original baseline header")
        .lines()
        .map(|line| line.rsplit_once('\t').expect("pinned row and digest"));
    let mut delta = String::from(DELTA_HEADER);
    for ((namespace, position), (codec, structure)) in baseline_storage_rows() {
        let (label, old) = positions.next().expect("unexpected new storage position");
        assert_eq!(label, format!("{namespace}\t{position}\t{codec}"));
        let changes = changed_types(&structure);
        let new = structure::digest(structure);
        if old != new {
            // Only the SCCP network enum gained a key variant for fresh genesis.
            // The exact positions and both digests must also match the reviewed delta.
            if position == "key" {
                assert!(
                    namespace.starts_with("world.sccp_") && changes == [SCCP_NETWORK],
                    "unexpected key change at {namespace}: {changes:?}"
                );
            }
            assert!(!changes.is_empty(), "unattributed drift at {namespace}");
            writeln!(
                delta,
                "{namespace}\t{position}\t{old}\t{new}\t{}",
                changes.join(",")
            )
            .unwrap();
        }
    }
    assert!(positions.next().is_none(), "missing baseline position");
    assert_eq!(
        delta, FRESH_GENESIS_DELTA,
        "unreviewed storage layout drift. A retained network must preserve its codec or use a governed storage successor and migration"
    );
}

#[test]
fn governed_table_programs_cover_the_exact_source_and_target_positions() {
    let fresh: BTreeMap<_, _> = FRESH_GENESIS_DELTA
        .strip_prefix(DELTA_HEADER)
        .unwrap()
        .lines()
        .map(|row| {
            let [table, position, old, new, _] = row.split('\t').collect::<Vec<_>>()[..] else {
                panic!("invalid fresh-genesis storage evidence");
            };
            ((table, position), (old, new))
        })
        .collect();
    assert_eq!(fresh.len(), 37);
    let pinned = std::fs::read_to_string(PINNED).unwrap();
    let installed: BTreeMap<_, _> = pinned
        .strip_prefix(HEADER)
        .unwrap()
        .lines()
        .map(|row| {
            let mut columns = row.split('\t');
            (
                (columns.next().unwrap(), columns.next().unwrap()),
                columns.nth(1).unwrap(),
            )
        })
        .collect();
    let mut seen = BTreeSet::new();
    let mut evidence = String::new();
    for (source, destination, position, changed, before, after) in
        crate::runtime::layout_upgrade::schema_pairs()
    {
        assert!(seen.insert((source, position)));
        assert_ne!(source, destination);
        assert!(!installed.contains_key(&(destination, position)));
        let original = structure::digest(before);
        let successor = structure::digest(after);
        assert_eq!(
            original,
            installed[&(source, position)],
            "{source} {position}"
        );
        assert_eq!(changed, original != successor, "{source} {position}");
        assert_eq!(
            fresh.contains_key(&(source, position)),
            changed,
            "fresh and governed changed positions differ at {source} {position}"
        );
        if changed {
            let (baseline, direct) = fresh[&(source, position)];
            assert_eq!(original, baseline, "{source} {position}");
            // Only the governed receipt needs to distinguish an authenticated
            // installed frame from a receipt issued after the transition.
            let preserves_frame =
                (source, position) == ("world.private_settlement_receipts", "value");
            assert_eq!(
                successor != direct,
                preserves_frame,
                "unexpected fresh/retained layout relationship at {source} {position}"
            );
            writeln!(evidence, "{destination}\t{position}\t{successor}").unwrap();
        }
    }
    assert_eq!(seen.len(), 56);
    assert_eq!(evidence.lines().count(), 30);
    assert_eq!(
        evidence,
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../specs/runtime_successor_storage_layouts.tsv"
        ))
    );
}

#[test]
fn stock_checkpoint_is_reachable_only_through_its_distinct_dormant_table() {
    use iroha_data_model::game::{SignedGameCheckpointV1, SignedStockCheckpointV1};

    let catalog = crate::runtime::release_catalog().unwrap();
    let mut fields = BTreeMap::new();
    flatten(WORLD_FIELDS, &mut fields);
    for (name, replay) in [
        ("world.game_sessions", false),
        ("world.replay_game_sessions", true),
    ] {
        let field = fields[name];
        let Role::Canonical(Canonical::Table { value, .. }) = field.role else {
            panic!("missing game table");
        };
        let (_, graph) = schema_structure(field.id, value);
        assert_eq!(graph.contains_key::<SignedGameCheckpointV1>(), !replay);
        assert_eq!(graph.contains_key::<SignedStockCheckpointV1>(), replay);
        assert_eq!(
            catalog
                .baseline
                .installed_storage
                .contains(&catalog.world_storage[name]),
            !replay
        );
    }
}

#[test]
fn every_canonical_world_schema_has_closed_structural_evidence() {
    // Additions need complete owner graphs too, even while they are dormant and
    // therefore absent from the immutable baseline fixture.
    let mut fields = BTreeMap::new();
    flatten(WORLD_FIELDS, &mut fields);
    for field in fields.into_values() {
        match field.role {
            Role::Canonical(Canonical::Table { key, value }) => {
                schema_evidence(field.id, key);
                schema_evidence(field.id, value);
            }
            Role::Canonical(Canonical::Cell(value)) => {
                schema_evidence(field.id, value);
            }
            _ => {}
        }
    }
}

#[test]
#[ignore = "prints current layouts for comparison with the original capture"]
fn print_baseline_storage_layouts() {
    print!("{}", baseline_storage_layouts());
}

#[test]
#[ignore = "prints the types each baseline storage layout reaches, to attribute layout drift"]
fn print_baseline_storage_layout_types() {
    // `namespace<TAB>position<TAB>type<TAB>type...`: type identities can contain spaces.
    let mut output = String::new();
    for ((namespace, position), (_, structure)) in baseline_storage_rows() {
        let types: Vec<_> = reached_types(&structure).into_iter().collect();
        writeln!(output, "{namespace}\t{position}\t{}", types.join("\t")).unwrap();
    }
    print!("{output}");
}

#[test]
fn printer_reproduces_every_pinned_row_outside_the_types_changed_since_the_pin() {
    let pinned =
        std::fs::read_to_string(PINNED).expect("baseline storage structural evidence fixture");
    assert!(
        pinned.starts_with(HEADER),
        "the printer writes the pinned header"
    );
    let pinned_rows: BTreeMap<_, _> = pinned
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| {
            let mut columns = line.splitn(3, '\t');
            ((columns.next().unwrap(), columns.next().unwrap()), line)
        })
        .collect();
    let rows = baseline_storage_rows();
    assert!(
        rows.keys().eq(pinned_rows.keys()),
        "the printer lists exactly the pinned positions in the pinned order"
    );
    let mut unchanged = 0;
    let mut reached_changes = BTreeSet::<&str>::new();
    for ((namespace, position), (codec, structure)) in rows {
        assert_eq!(
            structure.contains_key::<iroha_data_model::game::SignedGameCheckpointV1>(),
            (namespace, position) == ("world.game_sessions", "value"),
            "only the game session value stores the signed checkpoint"
        );
        assert_eq!(
            structure.contains_key::<iroha_data_model::nexus::FeeSponsorRuleSelector>(),
            (namespace, position) == ("world.fee_sponsor_program_revisions", "value"),
            "only fee sponsor revision values store sponsor rule selectors"
        );
        assert_eq!(
            structure.contains_key::<iroha_data_model::governance::types::ProposalKind>(),
            (namespace, position) == ("world.governance_proposals", "value"),
            "only governance proposal values store the proposal kind"
        );
        assert_eq!(
            structure.contains_key::<iroha_data_model::sccp::governance::SccpGovernanceActionV1>(),
            (namespace, position) == ("world.governance_proposals", "value"),
            "only governance proposals store an SCCP governance action"
        );
        let changes = changed_types(&structure);
        if changes.is_empty() {
            let digest = structure::digest(structure);
            assert_eq!(
                layout_row(namespace, position, &codec, &digest),
                pinned_rows[&(namespace, position)],
                "{namespace} {position} reaches no type changed since the pin, so it prints its pinned row"
            );
            unchanged += 1;
        }
        reached_changes.extend(changes);
    }
    assert!(
        unchanged > 0,
        "the pin keeps rows that the printer reproduces"
    );
    assert!(
        reached_changes.len() == CHANGED_SINCE_PIN.len(),
        "every type listed as changed since the pin is reached by a baseline row"
    );
}

#[test]
#[ignore = "creates the first local storage-layout evidence fixture only; refuses to replace existing evidence"]
fn capture_runtime_baseline_storage_layouts() {
    let evidence = baseline_storage_layouts();
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(PINNED)
        .expect("create first evidence fixture; existing evidence must not be overwritten");
    file.write_all(evidence.as_bytes())
        .expect("write structural evidence");
}

#[test]
#[should_panic(expected = "has no structural evidence owner")]
fn an_unowned_semantic_projection_cannot_pass_on_its_nominal_identity() {
    semantic_structure("iroha:state:unowned-test-projection:v1");
}

#[test]
#[should_panic(expected = "has no typed structural schema")]
fn a_native_codec_without_structural_evidence_cannot_pass_on_its_nominal_identity() {
    schema_evidence("world.unowned_test", super::schema::<bool>());
}
