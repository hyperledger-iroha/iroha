//! Test-only identity replay of the strict roster before f703b13d6e.
//!
//! No release publishes these descriptors. Equality here verifies the archived
//! owner hashes and the exact change of roster, never an installation, execution
//! guarantee or authority to retire any network's definitions.

use super::*;
use iroha_crypto::{Hash, HashOf};

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../python/iroha_python/iroha_python_rs/src/scheduled_lifecycle_supported_pairs.rs"
));

fn lifecycle_pair(selection: &RootSelectionV1) -> LifecyclePair {
    (
        selection.services_profile.0,
        selection.bindings[0].implementation.0,
        *HashOf::try_new(&selection.bindings).unwrap().as_ref(),
    )
}

/// Rebuild the historical standalone foundation from the strict transport
/// roster and the unchanged baseline contract. Replay Ironwood and lifecycle
/// with the same release builders. Neither builder receives an expected ID.
pub(super) fn historical_owners(
    catalog: &ReleaseCatalog,
    scoped: &RootSelectionV1,
) -> [DefinitionId; 2] {
    let mut archive = catalog.clone();
    archive
        .definitions
        .retain(|id, _| catalog.baseline_definitions.binary_search(id).is_ok());
    let previous = catalog.baseline.bindings[0].implementation;
    let Some(DefinitionDescriptorV1::Implementation(mut bundle)) =
        archive.definitions.remove(&previous)
    else {
        panic!("foundation bundle")
    };
    let layout = layout_suffix(crate::state::authority_registry::V1_LAYOUT);
    let mut strict = BTreeMap::new();
    for instruction in iroha_data_model::isi::registry::built_in_instruction_schemas()
        .filter(|schema| !schema.tolerant)
    {
        let wire = instruction.wire_id;
        let interface = archive
            .publish(DefinitionDescriptorV1::Interface(InterfaceDescriptorV1 {
                wire_id: wire.into(),
                payload: SchemaV1::Codec(format!("norito:{}@{layout}", (instruction.payload)())),
                rejection_codes: Vec::new(),
                events: bundle.events.clone(),
                metering_class: BASELINE_METERING.into(),
                contract_statement: baseline_digest(&[b"interface", wire.as_bytes()]),
            }))
            .unwrap();
        assert!(strict.insert(wire, interface).is_none());
    }
    assert_eq!(strict.len(), catalog.baseline.bindings.len() + 1);
    for binding in &catalog.baseline.bindings {
        assert_eq!(strict[binding.wire_id.as_str()], binding.interface);
    }
    let report = strict[RETAINED_SERVICE_REPORT];
    assert!(!catalog.definitions.contains_key(&report));
    bundle.invokes = sorted(strict.values().copied().collect());
    bundle.entrypoint = EntrypointV1::Instructions(bundle.invokes.clone());
    let owner = archive
        .publish(DefinitionDescriptorV1::Implementation(bundle))
        .unwrap();
    let baseline = &mut archive.baseline;
    baseline.active.retain(|id| *id != previous);
    baseline.active.extend([report, owner]);
    baseline.active.sort_unstable();
    baseline.bindings = strict
        .into_iter()
        .map(|(wire, interface)| BindingV1 {
            wire_id: wire.into(),
            interface,
            implementation: owner,
        })
        .collect();
    baseline.check_closure(&archive.definitions).unwrap();
    archive.baseline_id = baseline.id().unwrap();
    archive.baseline_definitions = archive.definitions.keys().copied().collect();
    assert_eq!(
        archive.baseline_id.to_string(),
        "65da3500a8b7d850c0f6b302c592c29ae86e731cd244356bbacf5261539af291"
    );
    assert!(catalog.unsupported(baseline).is_some());

    let ironwood = crate::runtime::ironwood::build_catalog(&mut archive).unwrap();
    assert_eq!(
        ironwood.selection.id().unwrap().to_string(),
        "be44ac3e2c7e63870b38ed4f9e4464e1f21061f70479ea2b7552b8d580819dd5"
    );
    let definitions: Vec<_> = ironwood
        .definitions
        .iter()
        .map(|id| (*id, archive.definitions[id].clone()))
        .collect();
    assert_eq!(definitions.len(), 429);
    assert_eq!(
        Hash::new(norito::encode_canonical(&definitions).unwrap()).to_string(),
        "a05d8c662fc22e4455cb496c0ee5859adbccddf2302cbc92bef15a99eb4cc197"
    );
    let combined = archive.lifecycle_successor(&ironwood.selection).unwrap();
    assert_eq!(combined.services_profile, scoped.services_profile);
    assert!(catalog.unsupported(&combined).is_some());
    assert!(!SUPPORTED_LIFECYCLE_PAIRS.contains(&lifecycle_pair(&combined)));
    assert!(SUPPORTED_LIFECYCLE_PAIRS.contains(&lifecycle_pair(scoped)));
    [owner, combined.bindings[0].implementation]
}
