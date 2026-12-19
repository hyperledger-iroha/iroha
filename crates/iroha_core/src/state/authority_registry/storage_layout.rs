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

mod structure;

const HEADER: &str = "# Baseline installed storage; local structural evidence only. Never a definition or commitment input.\n# namespace\tposition\tdeclared_codec\tsha256_recursive_structure\n";

/// A type whose structure changed after the current local capture of `PINNED`.
struct ChangedSincePin {
    /// The Rust path of the type, for messages.
    name: &'static str,
    /// Whether a recursive structure reaches the type. This is decided by the Rust type, not by
    /// the schema type identity, which can be a bare name such as `Algorithm`.
    reached_by: fn(&iroha_schema::MetaMap) -> bool,
}

/// The types whose structure changed after `PINNED` was captured, each with the commits that
/// changed it. Every pinned row that reaches none of them must print unchanged, which is what
/// shows that `print_baseline_storage_layouts` reproduces the pinned rows. Listing a type here does
/// not accept its drift: `baseline_storage_layouts_stay_frozen` still refuses it. A commit that
/// changes a baseline layout adds its type here; a re-pin of `PINNED` empties the list.
const CHANGED_SINCE_PIN: &[ChangedSincePin] = &[
    ChangedSincePin {
        // f75448594b added the Stock replay prefix to the signed checkpoint.
        name: "iroha_data_model::game::SignedGameCheckpointV1",
        reached_by: iroha_schema::MetaMap::contains_key::<
            iroha_data_model::game::SignedGameCheckpointV1,
        >,
    },
    ChangedSincePin {
        // Validator staking candidate. Historical liability starts survive unbonding.
        name: "iroha_data_model::nexus::staking::PublicLaneStakeShare",
        reached_by: iroha_schema::MetaMap::contains_key::<
            iroha_data_model::nexus::PublicLaneStakeShare,
        >,
    },
    ChangedSincePin {
        // Validator staking candidate. Missing proof of custody suspends future selection.
        name: "iroha_data_model::nexus::staking::PublicLaneValidatorStatus",
        reached_by: iroha_schema::MetaMap::contains_key::<
            iroha_data_model::nexus::PublicLaneValidatorStatus,
        >,
    },
];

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
    let expected =
        std::fs::read_to_string(PINNED).expect("baseline storage structural evidence fixture");
    let actual = baseline_storage_layouts();
    let expected_rows: BTreeMap<_, _> = expected
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| {
            let mut columns = line.splitn(3, '\t');
            (
                (columns.next().unwrap(), columns.next().unwrap()),
                columns.next().unwrap(),
            )
        })
        .collect();
    let changed: Vec<_> = actual
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| {
            let mut columns = line.splitn(3, '\t');
            let key = (columns.next().unwrap(), columns.next().unwrap());
            (expected_rows.get(&key).copied() != columns.next()).then_some(key)
        })
        .collect();
    assert!(
        actual == expected,
        "baseline storage layout drift at {changed:?}; preserve its existing codec or publish a governed storage successor and migration. This fixture is independent of frozen descriptor IDs and must not be regenerated to conceal drift"
    );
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
#[ignore = "prints the layout table that specs/runtime_baseline_storage_layouts.tsv pins"]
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
        let changes: Vec<&str> = CHANGED_SINCE_PIN
            .iter()
            .filter(|changed| (changed.reached_by)(&structure))
            .map(|changed| changed.name)
            .collect();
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
