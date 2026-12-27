//! Test-only replay of the 409-wire foundation from f556ae6cb4. The release
//! catalog and SDK support list remain untouched. Reproducing a selection
//! cannot prove that any network installed or retired it.

use iroha_crypto::{Hash, HashOf};
use iroha_data_model::runtime::definition::{
    DefinitionDescriptorV1, EntrypointV1, RootSelectionV1,
};

use crate::runtime::ReleaseCatalog;

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../python/iroha_python/iroha_python_rs/src/scheduled_lifecycle_supported_pairs.rs"
));

// Exact Time and Time + Ironwood triples from the 409-wire SDK file
// (Git blob 929edac5ad775e7337c1745bb58c7c622429f0fa, rows 0 and 1).
// The scoped candidate has the combined row's services and ordered bindings.
const ARCHIVED_PAIRS: [[&str; 3]; 2] = [
    [
        "ef666f5989fd0402c621a0848b509efab1075b6eeb6370697fadb3b9b6d9f237",
        "c9def9c0929fa3122ee131fdbbd5268a69510a71e8d06635bafc3968e25228e1",
        "7cff3578eb57ca00f931ef664b7f7a92f1c11b1c509c578cec813ec783a8cf95",
    ],
    [
        "233cb26adc22d4624ce7426c8f315884834b86c66de74a9ba91f5a7b31442fcb",
        "52774e60d9c9d1f24f76ee5f63c82ba4dbc273818608b71841407baecc3ae3fb",
        "ea4ed993723a5cba8d8e14edccef9cd4b28ae2d0badf392c8d2e82f3207707e3",
    ],
];

fn lifecycle_pair(selection: &RootSelectionV1) -> LifecyclePair {
    let owner = selection.bindings[0].implementation;
    assert!(selection.bindings.iter().all(|b| b.implementation == owner));
    (
        selection.services_profile.0,
        owner.0,
        *HashOf::try_new(&selection.bindings).unwrap().as_ref(),
    )
}

/// Remove exactly the service report and rebuild the historical owner on a
/// private catalog. No expected identity is an input to a descriptor builder.
pub(super) fn historical_roots(
    catalog: &ReleaseCatalog,
    scoped: &RootSelectionV1,
) -> [RootSelectionV1; 4] {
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
    let mut baseline = catalog.baseline.clone();
    assert_eq!(baseline.bindings.len(), 410);
    let index = baseline
        .bindings
        .binary_search_by(|b| {
            b.wire_id
                .as_str()
                .cmp("soracloud::SetSoracloudRuntimeState")
        })
        .expect("the current foundation binds the report");
    let report = baseline.bindings.remove(index).interface;
    assert!(archive.definitions.remove(&report).is_some());
    let mut interfaces: Vec<_> = baseline.bindings.iter().map(|b| b.interface).collect();
    interfaces.sort_unstable();
    bundle.invokes = interfaces.into();
    bundle.entrypoint = EntrypointV1::Instructions(bundle.invokes.clone());
    let owner = archive
        .publish(DefinitionDescriptorV1::Implementation(bundle))
        .unwrap();
    assert_eq!(
        hex::encode(owner.0),
        "cddc648f8b656a9bbaf51a0450c07ca871e7122f71f091e527b2504c9e3619d3"
    );
    baseline
        .active
        .retain(|id| *id != previous && *id != report);
    baseline.active.push(owner);
    baseline.active.sort_unstable();
    for binding in &mut baseline.bindings {
        binding.implementation = owner;
    }
    baseline.check_closure(&archive.definitions).unwrap();
    archive.baseline_id = baseline.id().unwrap();
    archive.baseline = baseline.clone();
    archive.baseline_definitions = archive.definitions.keys().copied().collect();
    assert_eq!(
        archive.baseline_id.to_string(),
        "03f1f14261ae3b6bd156e578ea2c4476cb5a28ca4bcef228affe71be5bb46eff"
    );

    let ironwood = crate::runtime::ironwood::build_catalog(&mut archive).unwrap();
    assert_eq!(
        ironwood.migration.to_string(),
        "214d5243f645b6ddfbba27f23d84235d79f94eb21d0c9d8f26f4168a4f17fed1"
    );
    assert_eq!(
        ironwood.selection.id().unwrap().to_string(),
        "73f0beee273dcb147701f47a2a9614d0278b97b16c18e503045ee06bfa494063"
    );
    let definitions: Vec<_> = ironwood
        .definitions
        .iter()
        .map(|id| (*id, archive.definitions[id].clone()))
        .collect();
    assert_eq!(definitions.len(), 428);
    assert_eq!(
        Hash::new(norito::encode_canonical(&definitions).unwrap()).to_string(),
        "a17befc2009416ed55d884246996d07441cd6b940edb927ca64803a8da30cc43"
    );
    let lifecycle = archive.lifecycle_successor(&baseline).unwrap();
    let combined = archive.lifecycle_successor(&ironwood.selection).unwrap();
    for (i, (old, live)) in [(&lifecycle, &catalog.lifecycle), (&combined, scoped)]
        .into_iter()
        .enumerate()
    {
        let pair = lifecycle_pair(old);
        assert_eq!([pair.0, pair.1, pair.2].map(hex::encode), ARCHIVED_PAIRS[i]);
        assert!(!SUPPORTED_LIFECYCLE_PAIRS.contains(&pair));
        assert_eq!(old.services_profile, live.services_profile);
        assert_eq!(SUPPORTED_LIFECYCLE_PAIRS[i], lifecycle_pair(live));
    }
    let roots = [baseline, lifecycle, ironwood.selection, combined];
    for root in &roots {
        assert!(catalog.unsupported(root).is_some());
    }
    roots
}
