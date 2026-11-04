//! Exact selected-profile admission; these component fixtures do not grant governance authority.
use super::*;
use crate::{runtime::catalog::HEADER_CLOCK_MODULE, state::World};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    runtime::{
        definition::{CompletionClosureV1, RestrictionEntryV1},
        lifecycle::RootScopeV1,
    },
};

fn network() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([31; 32])))
}

#[test]
fn immutable_host_profile_requires_publication_selection_and_exact_native_definition() {
    let catalog = crate::runtime::release_catalog().unwrap();
    let mut world = World::default();
    let mut block = world.block();
    let baseline = ivm::HostProfileV1::Baseline;
    let clock = ivm::HostProfileV1::ExecutionHeaderClock;
    assert_eq!(
        require_host_profile(&block, baseline.hash(), 9, HostProfileUse::Execute).unwrap(),
        baseline
    );
    assert!(require_host_profile(&block, clock.hash(), 9, HostProfileUse::Execute).is_err());
    assert!(require_host_profile(&block, [0; 32], 9, HostProfileUse::Execute).is_err());
    let id = catalog.host_profile_definition(clock).unwrap();
    block
        .runtime_definitions
        .insert(id, catalog.definitions[&id].clone());
    assert!(
        require_host_profile(&block, clock.hash(), 9, HostProfileUse::Execute).is_err(),
        "publication alone grants no activation"
    );
    let change = catalog
        .host_profile_activation(
            HEADER_CLOCK_MODULE,
            block.runtime_selection.get(),
            &crate::runtime::change_set::PublishedDefinitions(&block.runtime_definitions),
            network(),
            RootScopeV1::Universal,
            10,
            [1; 32],
        )
        .unwrap();
    let applied = change
        .apply(
            block.runtime_selection.get(),
            &crate::runtime::change_set::PublishedDefinitions(&block.runtime_definitions),
        )
        .unwrap();
    assert!(
        applied.published.is_empty(),
        "immutable published descriptor reused"
    );
    *block.runtime_selection.get_mut() = applied.selection;
    assert_eq!(
        require_host_profile(&block, clock.hash(), 10, HostProfileUse::Execute).unwrap(),
        clock
    );
    assert_eq!(
        require_host_profile(&block, baseline.hash(), 10, HostProfileUse::Execute).unwrap(),
        baseline
    );
    block.runtime_definitions.remove(id);
    assert!(
        require_host_profile(&block, clock.hash(), 10, HostProfileUse::Execute).is_err(),
        "selected missing definition refuses"
    );
}

#[test]
fn immutable_host_profile_addition_retains_pending_closures_and_frozen_baseline() {
    let catalog = crate::runtime::release_catalog().unwrap();
    let baseline = catalog
        .host_profile_definition(ivm::HostProfileV1::Baseline)
        .unwrap();
    let clock = catalog
        .host_profile_definition(ivm::HostProfileV1::ExecutionHeaderClock)
        .unwrap();
    assert!(catalog.baseline_definitions.contains(&baseline));
    assert!(!catalog.baseline_definitions.contains(&clock));
    let mut current = catalog.baseline.clone();
    current.completion_closures.push(CompletionClosureV1 {
        obligation: [7; 32],
        definitions: vec![baseline],
    });
    let change = catalog
        .host_profile_activation(
            HEADER_CLOCK_MODULE,
            &current,
            &catalog.definitions,
            network(),
            RootScopeV1::Universal,
            10,
            [1; 32],
        )
        .unwrap();
    let applied = change.apply(&current, &catalog.definitions).unwrap();
    let mut expected = current.clone();
    expected.active.push(clock);
    expected.active.sort_unstable();
    assert_eq!(
        applied.selection, expected,
        "adding a host cannot rewrite old bindings, storage or completion custody"
    );
    assert!(
        catalog
            .host_profile_activation(
                HEADER_CLOCK_MODULE,
                &applied.selection,
                &catalog.definitions,
                network(),
                RootScopeV1::Universal,
                11,
                [1; 32]
            )
            .is_err()
    );
}

#[test]
fn immutable_host_profile_restrictions_apply_at_the_exact_execution_height() {
    let catalog = crate::runtime::release_catalog().unwrap();
    let mut world = World::default();
    let mut block = world.block();
    let profile = ivm::HostProfileV1::Baseline;
    let id = catalog.host_profile_definition(profile).unwrap();
    for restriction in [
        RestrictionV1::Deprecated(10),
        RestrictionV1::AdmissionClosed(10),
        RestrictionV1::CompletionOnly(10),
        RestrictionV1::Disabled(10),
    ] {
        block.runtime_selection.get_mut().restrictions = vec![RestrictionEntryV1 {
            definition: id,
            restriction,
        }];
        assert!(require_host_profile(&block, profile.hash(), 9, HostProfileUse::Publish).is_ok());
        assert!(require_host_profile(&block, profile.hash(), 10, HostProfileUse::Publish).is_err());
        assert_eq!(
            require_host_profile(&block, profile.hash(), 10, HostProfileUse::Execute).is_ok(),
            matches!(restriction, RestrictionV1::Deprecated(_))
        );
    }
}
