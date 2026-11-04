//! One explicit native transfer of unchanged obligations to a qualified fee-service selection.
//!
//! This recognizes only the compiled complete replacement map. It neither treats arbitrary
//! active code as inherited authority nor retains a second runtime/services profile.

use crate::runtime::ReleaseCatalog;
use iroha_data_model::runtime::definition::{
    DefinitionDescriptorV1, DefinitionId, DefinitionLookup, RootSelectionV1,
};

/// Reconstruct the predecessor closure only after checking the complete native transfer map.
/// The returned selection is a comparison image, never committed or executed.
pub(super) fn preserved_successor(
    predecessor: &RootSelectionV1,
    successor: &RootSelectionV1,
    published: &impl DefinitionLookup,
    catalog: &ReleaseCatalog,
) -> Result<RootSelectionV1, String> {
    let protocol = catalog
        .institutional_protocol
        .as_ref()
        .ok_or("services transfer has no source-qualified institutional candidate")?;
    if predecessor.services_profile != protocol.old_services
        || successor.services_profile != protocol.new_services
        || !predecessor.completion_closures.is_empty()
        || !successor.completion_closures.is_empty()
    {
        return Err("services transfer is outside the exact supported predecessor/closure".into());
    }
    let exact = |id: &DefinitionId| -> Result<(), String> {
        if published.definition(id) != catalog.definitions.get(id)
            || !catalog.definitions.contains_key(id)
        {
            return Err(format!(
                "services transfer definition {id} is not the exact compiled original"
            ));
        }
        Ok(())
    };
    for id in [
        protocol.old_services,
        protocol.new_services,
        protocol.selector_definition_id,
        protocol.protocol_definition_id,
        protocol.implementation,
    ] {
        exact(&id)?;
    }
    // The new service changes only fee-protocol behavior; authorization, hooks and all other
    // services retain their exact archived reference closures, not matching names alone.
    let services = |id| match published.definition(&id) {
        Some(DefinitionDescriptorV1::ServicesProfile(profile)) => Ok(&profile.services),
        _ => Err("services transfer profile has the wrong native definition kind".to_owned()),
    };
    let old = services(protocol.old_services)?;
    let new = services(protocol.new_services)?;
    if old.len() != new.len()
        || old
            .iter()
            .zip(new)
            .any(|(old, new)| old.name != new.name || (old.name != "fees" && old != new))
    {
        return Err("services transfer changed an unqualified non-fee service".into());
    }
    let inventory = &catalog.institutional_payment;
    for (wire, interface) in &inventory.interfaces {
        exact(interface)?;
        if !successor.active.contains(interface)
            || !successor.bindings.iter().any(|binding| {
                binding.wire_id == *wire
                    && binding.interface == *interface
                    && binding.implementation == protocol.implementation
            })
        {
            return Err(
                "services transfer lacks an exact institutional instruction binding".into(),
            );
        }
    }
    for storage in inventory.storage.values() {
        exact(storage)?;
        if !successor.installed_storage.contains(storage) {
            return Err("services transfer has no exact installed institutional table".into());
        }
    }
    for id in [
        protocol.selector_definition_id,
        protocol.protocol_definition_id,
        protocol.implementation,
    ] {
        if !successor.active.contains(&id) {
            return Err("services transfer lacks a protocol dependency".into());
        }
    }
    let mut inverse = std::collections::BTreeMap::new();
    for old in predecessor.active.iter().filter(|id| {
        matches!(
            published.definition(id),
            Some(DefinitionDescriptorV1::Implementation(_))
        )
    }) {
        let new = protocol
            .implementation_rebindings
            .get(old)
            .ok_or("live native implementation has no qualified services transfer")?;
        exact(old)?;
        exact(new)?;
        if !successor.active.contains(new) || inverse.insert(*new, *old).is_some() {
            return Err("services transfer implementation map is absent or ambiguous".into());
        }
        if predecessor
            .restrictions
            .iter()
            .any(|entry| entry.definition == *old)
        {
            return Err(
                "original implementation restriction has no exact timestamp-preserving transfer"
                    .into(),
            );
        }
    }
    let added = |id: &DefinitionId| {
        inventory.interfaces.values().any(|value| value == id)
            || *id == protocol.selector_definition_id
            || *id == protocol.protocol_definition_id
            || *id == protocol.implementation
    };
    if successor
        .restrictions
        .iter()
        .any(|entry| added(&entry.definition))
    {
        return Err(
            "services transfer combines new admission restrictions with obligation transfer".into(),
        );
    }
    let mut image = successor.clone();
    image.services_profile = predecessor.services_profile;
    image.active.retain(|id| !added(id));
    for id in &mut image.active {
        if let Some(old) = inverse.get(id) {
            *id = *old;
        }
    }
    image.active.sort_unstable();
    image
        .installed_storage
        .retain(|id| !inventory.storage.values().any(|value| value == id));
    image
        .bindings
        .retain(|binding| !inventory.interfaces.contains_key(binding.wire_id.as_str()));
    for binding in &mut image.bindings {
        if let Some(old) = inverse.get(&binding.implementation) {
            binding.implementation = *old;
        }
    }
    for entry in &mut image.restrictions {
        if let Some(old) = inverse.get(&entry.definition) {
            entry.definition = *old;
        }
    }
    image.restrictions.sort_unstable();
    if &image != predecessor {
        return Err(
            "services transfer changes an original storage, binding, restriction or dependency"
                .into(),
        );
    }
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{
        catalog::test_catalog,
        obligations::{LiveObligations, stranded},
    };
    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
    use iroha_data_model::{
        NetworkId,
        account::{AccountId, MultisigMember, MultisigPolicy},
        institutional_fee::InstitutionalFeeWindowPolicyV1,
    };

    fn candidate() -> (ReleaseCatalog, RootSelectionV1) {
        let source = crate::runtime::release_catalog().unwrap().clone();
        let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"transfer-fixture",
        )));
        let members = [71, 72]
            .into_iter()
            .map(|seed| {
                MultisigMember::new(
                    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
                        .unwrap()
                        .public_key()
                        .clone(),
                    1,
                )
                .unwrap()
            })
            .collect();
        let selector = InstitutionalFeeWindowPolicyV1 {
            schema_version: 1,
            network_id: network,
            max_approval_window_ms: 86_400_000,
            institutional_multisig_accounts: vec![AccountId::new_multisig(
                MultisigPolicy::new(2, members).unwrap(),
            )],
        };
        let candidate = source.with_institutional_selector(selector).unwrap();
        let change = candidate
            .institutional_activation(&source.baseline, &source.definitions, network, 150, [7; 32])
            .unwrap();
        let next = change
            .apply(&source.baseline, &source.definitions)
            .unwrap()
            .selection;
        (candidate, next)
    }

    #[test]
    fn exact_transfer_preserves_known_escrow_amx_and_original_fee_closures() {
        let (catalog, next) = candidate();
        assert_eq!(
            preserved_successor(&catalog.baseline, &next, &catalog.definitions, &catalog).unwrap(),
            catalog.baseline
        );
        let world = crate::state::World::new();
        let mut block = world.block();
        let mut tx = block
            .try_transaction(
                #[cfg(feature = "telemetry")]
                None,
                iroha_config::parameters::actual::LaneConfig::default(),
                0,
            )
            .expect("native World admits the test transaction checkpoint");
        tx.smart_contract_state.insert(
            "retail_fee_receipts_v1/original/history".parse().unwrap(),
            vec![1, 2, 3],
        );
        let mut live = LiveObligations::of(&tx);
        live.capture_fee_originals(&tx);
        live.escrows = 1;
        live.amx_decisions = 1;
        live.amx_settlements = 1;
        test_catalog::with_catalog(catalog.clone(), || {
            assert_eq!(
                stranded(&catalog.baseline, &next, &catalog.definitions, &live),
                None
            );
            assert!(live.fee_originals_unchanged(&tx));
            tx.smart_contract_state.insert(
                "retail_fee_receipts_v1/original/history".parse().unwrap(),
                vec![1, 2, 4],
            );
            assert!(!live.fee_originals_unchanged(&tx));
        });
    }

    #[test]
    fn fee_history_guard_belongs_only_to_the_separately_selected_service() {
        use iroha_data_model::runtime::definition::{RestrictionEntryV1, RestrictionV1};
        let (catalog, selected) = candidate();
        let world = crate::state::World::new();
        let mut block = world.block();
        let mut tx = block
            .try_transaction(
                #[cfg(feature = "telemetry")]
                None,
                iroha_config::parameters::actual::LaneConfig::default(),
                0,
            )
            .expect("native World admits the test transaction checkpoint");
        tx.smart_contract_state.insert(
            "retail_fee_receipts_v1/original/history".parse().unwrap(),
            vec![1, 2, 3],
        );
        let mut live = LiveObligations::of(&tx);
        assert!(
            live.fee.is_empty(),
            "baseline does not capture or hash fee-history rows"
        );
        assert!(live.institutional.is_empty());
        assert_eq!(live.unmapped_deferred, 0);
        assert!(
            live.is_empty(),
            "baseline executor retains original custody semantics"
        );
        let claim = catalog
            .baseline
            .bindings
            .iter()
            .find(|binding| {
                binding.wire_id == "iroha.instruction.v1::staking::ClaimPublicLaneRewards"
            })
            .unwrap()
            .interface;
        let contain = |mut selection: RootSelectionV1| {
            selection.restrictions.push(RestrictionEntryV1 {
                definition: claim,
                restriction: RestrictionV1::Disabled(150),
            });
            selection.restrictions.sort_unstable();
            selection
        };
        test_catalog::with_catalog(catalog.clone(), || {
            *tx.runtime_selection.get_mut() = selected.clone();
            assert!(
                !LiveObligations::of(&tx).is_empty(),
                "the selected new service retains history for executor replacement"
            );
            assert_eq!(
                stranded(
                    &catalog.baseline,
                    &contain(catalog.baseline.clone()),
                    &catalog.definitions,
                    &live
                ),
                None,
                "baseline governance must not acquire new institutional retention semantics"
            );
            live.capture_fee_originals(&tx);
            assert!(
                stranded(
                    &selected,
                    &contain(selected.clone()),
                    &catalog.definitions,
                    &live
                )
                .unwrap()
                .contains("retained fee")
            );
        });
    }

    #[test]
    fn unmapped_services_definitions_and_history_changes_never_inherit_obligations() {
        let (catalog, next) = candidate();
        let original = &catalog.baseline;
        let mut unknown = next.clone();
        unknown.services_profile = DefinitionId([0x71; 32]);
        assert!(preserved_successor(original, &unknown, &catalog.definitions, &catalog).is_err());
        let mut changed_storage = next.clone();
        changed_storage
            .installed_storage
            .retain(|id| id != &original.installed_storage[0]);
        assert!(
            preserved_successor(original, &changed_storage, &catalog.definitions, &catalog)
                .is_err()
        );
        let mut changed_binding = next.clone();
        changed_binding
            .bindings
            .iter_mut()
            .find(|binding| binding.wire_id == original.bindings[0].wire_id)
            .unwrap()
            .implementation = catalog
            .institutional_protocol
            .as_ref()
            .unwrap()
            .implementation;
        assert!(
            preserved_successor(original, &changed_binding, &catalog.definitions, &catalog)
                .is_err()
        );
        let mut changed_definition = catalog.definitions.clone();
        changed_definition.remove(&original.services_profile);
        assert!(preserved_successor(original, &next, &changed_definition, &catalog).is_err());
        let mut live = LiveObligations::with_amx(1, 1);
        live.unmapped_deferred = 1;
        test_catalog::with_catalog(catalog.clone(), || {
            assert!(
                stranded(original, &next, &catalog.definitions, &live)
                    .unwrap()
                    .contains("deferred consent/trigger")
            );
        });
    }
}
