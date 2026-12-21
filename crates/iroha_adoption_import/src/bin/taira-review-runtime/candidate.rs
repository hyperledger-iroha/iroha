//! Structural reference for the offline Taira delta audit. No change set, publication,
//! authorization or block produced here is an input to governance or execution.
use std::collections::{BTreeMap, BTreeSet};

use iroha_core::runtime::{
    attestation::{ReleaseSupport, release_support_with_definitions},
    ironwood, keyed_state, release_catalog, state_row_permission, state_scope_permission,
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId,
    governance::anonymous_ballot::CreateAnonymousRuntimeUpgradeAttemptV1,
    runtime::{
        PARLIAMENT_ANONYMOUS_WIRE_IDS,
        definition::{DefinitionDescriptorV1, DefinitionId, RootSelectionV1},
        keyed_state::{adoption_kernel, profile_id},
    },
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};

type Definitions = BTreeMap<DefinitionId, DefinitionDescriptorV1>;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const PARLIAMENT: &str = "iroha.governance.parliament.anonymous.v1";
pub(super) const EXTRA_WIRE: &str = CreateAnonymousRuntimeUpgradeAttemptV1::WIRE_ID;
// The eight publications in the historical plan took effect at 17,201. See
// scripts/taira_parliament_archive/README.md. This is a comparison coordinate
// only. Today's composition closes two older wires at its effective height.
// Those restrictions do not establish a historical policy or a cutover date.
const REFERENCE_HEIGHT: u64 = 17_201;

pub(super) fn network() -> Result<NetworkId> {
    let genesis = Hash::from_marked_bytes(TAIRA_NETWORK_ID_V1).ok_or("invalid Taira genesis")?;
    Ok(NetworkId::from_genesis_hash(
        HashOf::from_untyped_unchecked(genesis),
    ))
}

// Recover only the release's *schema* delta for keyed State. Never copy the
// foundation's root, kernel, ordinary World storage, services or bindings.
fn keyed(network: NetworkId) -> Result<RootSelectionV1> {
    let catalog = release_catalog()?;
    let mut selected = ironwood::taira_time_ironwood_selection(network)?;
    let schema = &catalog.keyed_genesis_foundation()?.selection;
    let state: Vec<_> = schema
        .installed_storage
        .iter()
        .copied()
        .filter(|id| {
            catalog
                .baseline
                .installed_storage
                .binary_search(id)
                .is_err()
        })
        .collect();
    let mut permissions = schema
        .active
        .iter()
        .copied()
        .filter(|id| catalog.baseline.active.binary_search(id).is_err());
    let row = permissions.next().ok_or("missing keyed row permission")?;
    if state.is_empty() || permissions.next().is_some() || schema.commitment_profile != profile_id()
    {
        return Err("unexpected keyed State descriptor set".into());
    }
    selected.kernel = adoption_kernel(&state).id()?;
    selected.commitment_profile = profile_id();
    selected.installed_storage.extend(state);
    selected.installed_storage.sort_unstable();
    // Only the exact-row permission was present. Scoped reads require a
    // separate change and are absent from the reviewed donor.
    selected.active.push(row);
    selected.active.sort_unstable();
    selected.check_closure(&catalog.definitions)?;
    keyed_state::schema_digest(&selected)?;
    if !state_row_permission::active(&selected) || state_scope_permission::selected(&selected) {
        return Err("unexpected keyed read capabilities".into());
    }
    Ok(selected)
}

pub(super) fn build() -> Result<(RootSelectionV1, Definitions)> {
    let catalog = release_catalog()?;
    let network = network()?;
    let before = keyed(network)?;
    // A zero qualification explicitly denotes no evidence. Use only the compiled
    // composition and drop the temporary change without serializing it.
    let composition = catalog.activation(
        PARLIAMENT,
        &before,
        &catalog.definitions,
        network,
        REFERENCE_HEIGHT,
        [0; 32],
    )?;
    let target = composition.apply(&before, &catalog.definitions)?.selection;
    let mut wires: BTreeSet<_> = before.bindings.iter().map(|b| b.wire_id.as_str()).collect();
    if wires.contains(EXTRA_WIRE) || !PARLIAMENT_ANONYMOUS_WIRE_IDS.contains(&EXTRA_WIRE) {
        return Err("unexpected Parliament upgrade interface".into());
    }
    wires.extend(PARLIAMENT_ANONYMOUS_WIRE_IDS);
    if !wires
        .into_iter()
        .eq(target.bindings.iter().map(|b| b.wire_id.as_str()))
    {
        return Err("Parliament composition changed the application wire set".into());
    }
    let mut selected = Definitions::new();
    for id in [
        target.kernel,
        target.commitment_profile,
        target.services_profile,
    ]
    .iter()
    .chain(&target.installed_storage)
    .chain(&target.active)
    {
        let descriptor = catalog
            .definitions
            .get(id)
            .ok_or("missing compiled descriptor")?;
        if descriptor.id()? != *id {
            return Err("incorrect compiled descriptor identity".into());
        }
        selected.insert(*id, descriptor.clone());
    }
    target.check_closure(&selected)?;
    keyed_state::schema_digest(&target)?;
    if release_support_with_definitions(catalog, &target, &selected)? != ReleaseSupport::Supported {
        return Err("unsupported runtime composition".into());
    }
    for table in [
        "world.account_controllers",
        "world.parliament_anonymous_runtime_enactments",
    ] {
        let id = catalog
            .world_storage
            .get(table)
            .ok_or("unavailable storage owner")?;
        if target.installed_storage.binary_search(id).is_err() {
            return Err("uninstalled controller or Parliament storage".into());
        }
    }
    Ok((target, selected))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::runtime::definition::RestrictionV1;

    #[test]
    fn compiled_composition_keeps_keyed_owners_and_exposes_parliament_delta() {
        assert_eq!(network().unwrap().as_bytes(), &TAIRA_NETWORK_ID_V1);
        let (selection, mut definitions) = build().unwrap();
        let catalog = release_catalog().unwrap();
        selection.check_closure(&definitions).unwrap();
        assert!(keyed_state::selected(&selection));
        keyed_state::schema_digest(&selection).unwrap();
        assert!(state_row_permission::active(&selection));
        assert!(!state_scope_permission::selected(&selection));
        let extra = selection
            .bindings
            .iter()
            .find(|b| b.wire_id == EXTRA_WIRE)
            .unwrap();
        assert_eq!(
            catalog.native_module(&extra.implementation),
            Some(PARLIAMENT)
        );
        assert!(
            !selection
                .restrictions
                .iter()
                .any(|r| [extra.implementation, extra.interface].contains(&r.definition))
        );
        assert_eq!(selection.restrictions.len(), 2);
        for r in &selection.restrictions {
            assert_eq!(
                r.restriction,
                RestrictionV1::AdmissionClosed(REFERENCE_HEIGHT)
            );
        }
        let controllers = catalog.world_storage["world.account_controllers"];
        assert!(selection.installed_storage.contains(&controllers));
        assert!(definitions.remove(&controllers).is_some());
        assert!(selection.check_closure(&definitions).is_err());
    }
}
