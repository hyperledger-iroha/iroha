use super::*;
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    runtime::definition::{BindingV1, RestrictionEntryV1, RestrictionV1},
};

use crate::runtime::catalog::additions::{
    CHILD_ADMIN, DEFERRED_CONSENT, IVM_C10, KAGEMUSHA_SPARTAN, NATIVE_ESCROW_CAPTURE,
    RESTRICTED_DATASPACE_READ, RUNTIME_LIFECYCLE,
};

fn network() -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([7; 32])))
}

fn activate(
    catalog: &ReleaseCatalog,
    module: &str,
    before: &RootSelectionV1,
) -> Result<RootSelectionV1, CatalogError> {
    Ok(catalog
        .activation(module, before, &catalog.definitions, network(), 50, [9; 32])?
        .apply(before, &catalog.definitions)
        .expect("a drafted activation applies")
        .selection)
}

fn bound(selection: &RootSelectionV1) -> &BindingV1 {
    selection
        .bindings
        .iter()
        .find(|binding| binding.wire_id == CustomInstruction::WIRE_ID)
        .expect("every root binds the multisig instructions")
}

fn families(catalog: &ReleaseCatalog) -> Vec<RootSelectionV1> {
    let ironwood = catalog
        .ironwood
        .as_ref()
        .expect("compiled Ironwood")
        .selection
        .clone();
    vec![
        catalog.baseline.clone(),
        catalog.lifecycle.clone(),
        catalog
            .clone()
            .lifecycle_successor(&ironwood)
            .expect("Ironwood with Time"),
        ironwood,
    ]
}

#[test]
fn the_successor_rebinds_only_the_multisig_envelope_of_every_family() {
    let catalog = crate::runtime::release_catalog().expect("release catalog");
    for before in families(catalog) {
        assert!(!selected(&before));
        let after = activate(catalog, MULTISIG_REGISTRATION.module, &before).expect("activation");
        assert!(selected(&after));
        assert_eq!(catalog.unsupported(&after), None);
        assert_eq!(after.installed_storage, before.installed_storage);
        assert_eq!(after.services_profile, before.services_profile);
        assert_eq!(after.kernel, before.kernel);
        assert_eq!(after.commitment_profile, before.commitment_profile);
        for (old, new) in before.bindings.iter().zip(&after.bindings) {
            if old.wire_id == CustomInstruction::WIRE_ID {
                assert_eq!(old.interface, new.interface);
                assert_ne!(old.implementation, new.implementation);
            } else {
                assert_eq!(old, new);
            }
        }
        let DefinitionDescriptorV1::Implementation(predecessor) =
            &catalog.definitions[&bound(&before).implementation]
        else {
            panic!("native bundle")
        };
        let DefinitionDescriptorV1::Implementation(successor) =
            &catalog.definitions[&bound(&after).implementation]
        else {
            panic!("native successor")
        };
        let mut restored = successor.clone();
        restored.code = predecessor.code.clone();
        restored.entrypoint = predecessor.entrypoint.clone();
        assert_eq!(&restored, predecessor);
        assert!(activate(catalog, MULTISIG_REGISTRATION.module, &after).is_err());
    }
}

#[test]
fn the_successor_composes_with_the_other_additions_in_both_orders() {
    let catalog = crate::runtime::release_catalog().expect("release catalog");
    for family in families(catalog) {
        for module in [
            RESTRICTED_DATASPACE_READ.module,
            RUNTIME_LIFECYCLE.module,
            DEFERRED_CONSENT.module,
            NATIVE_ESCROW_CAPTURE.module,
            IVM_C10.module,
            CHILD_ADMIN.module,
            KAGEMUSHA_SPARTAN.module,
        ] {
            let Ok(other) = activate(catalog, module, &family) else {
                // Some services additions require an earlier one; the order below covers them.
                continue;
            };
            let after = activate(catalog, MULTISIG_REGISTRATION.module, &other)
                .unwrap_or_else(|error| panic!("{module} first: {error}"));
            let first =
                activate(catalog, MULTISIG_REGISTRATION.module, &family).expect("activation");
            let before = activate(catalog, module, &first)
                .unwrap_or_else(|error| panic!("{module} second: {error}"));
            assert!(selected(&after) && selected(&before), "{module}");
            assert_eq!(after, before, "{module}");
        }
    }
}

#[test]
fn the_successor_composes_after_every_native_service() {
    let catalog = crate::runtime::release_catalog().expect("release catalog");
    for family in families(catalog) {
        let mut selection = family;
        for module in [
            DEFERRED_CONSENT.module,
            NATIVE_ESCROW_CAPTURE.module,
            IVM_C10.module,
        ] {
            selection = activate(catalog, module, &selection)
                .unwrap_or_else(|error| panic!("{module}: {error}"));
        }
        let after =
            activate(catalog, MULTISIG_REGISTRATION.module, &selection).expect("activation");
        assert!(selected(&after));
        assert_eq!(catalog.unsupported(&after), None);
    }
}

#[test]
fn the_successor_keeps_the_containment_of_its_predecessor() {
    let catalog = crate::runtime::release_catalog().expect("release catalog");
    let mut before = catalog.baseline.clone();
    before.restrictions.push(RestrictionEntryV1 {
        definition: bound(&before).implementation,
        restriction: RestrictionV1::AdmissionClosed(20),
    });
    let after = activate(catalog, MULTISIG_REGISTRATION.module, &before).expect("activation");
    assert!(after.restrictions.contains(&RestrictionEntryV1 {
        definition: bound(&after).implementation,
        restriction: RestrictionV1::AdmissionClosed(50),
    }));
    before.restrictions[0].restriction = RestrictionV1::AdmissionClosed(60);
    assert!(activate(catalog, MULTISIG_REGISTRATION.module, &before).is_err());
}

#[test]
fn an_unknown_predecessor_has_no_successor() {
    let mut catalog = crate::runtime::release_catalog()
        .expect("release catalog")
        .clone();
    let mut before = catalog.baseline.clone();
    let DefinitionDescriptorV1::Implementation(mut foreign) =
        catalog.definitions[&bound(&before).implementation].clone()
    else {
        panic!("native bundle")
    };
    foreign.code = ImplementationCodeV1::Native {
        module: "iroha.unqualified.multisig_bundle".into(),
        reference_closure: [77; 32],
    };
    let descriptor = DefinitionDescriptorV1::Implementation(foreign);
    let foreign = descriptor.id().expect("identity");
    catalog.definitions.insert(foreign, descriptor);
    for binding in &mut before.bindings {
        binding.implementation = foreign;
    }
    assert!(for_selection(&catalog, &before).is_err());
    before
        .bindings
        .retain(|binding| binding.wire_id != CustomInstruction::WIRE_ID);
    assert!(for_selection(&catalog, &before).is_err());
    assert!(!selected(&before));
}
