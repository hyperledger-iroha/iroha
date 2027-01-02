//! Governed definition identity for the ordered radix State commitment.

use iroha_data_model::runtime::definition::{DefinitionId, DefinitionLookup, RootSelectionV1};
pub use iroha_data_model::runtime::keyed_state::profile_descriptor as descriptor;
use iroha_data_model::{
    NetworkId,
    runtime::{
        keyed_state::{adoption_kernel, profile_id},
        lifecycle::{ChangeSetV1, RootScopeV1, SelectionTransitionV1},
    },
};

mod carrier_transition;
pub(crate) mod checked;
pub(crate) mod genesis;
pub use genesis::{StockFounding, genesis_recipe, genesis_recipe_with, taira_stock_genesis_recipe};

/// Validate the separately selected carrier shape using original published plus staged definitions.
/// The installed native-only transition function below retains its existing schema semantics.
pub(crate) fn validate_transition_with_definitions(
    previous: &RootSelectionV1,
    next: &RootSelectionV1,
    published: &impl DefinitionLookup,
) -> Result<(), String> {
    let catalog = super::release_catalog().map_err(|error| error.to_string())?;
    let carrier = catalog
        .generic_carriers
        .ok_or("carrier profile has no compiled owner")?;
    if previous.commitment_profile == carrier.commitment
        || next.commitment_profile == carrier.commitment
        || next.kernel == carrier.kernel
        || next
            .installed_storage
            .binary_search(&carrier.backing)
            .is_ok()
    {
        carrier_transition::validate(previous, next, published)
    } else {
        validate_transition(previous, next)
    }
}

/// Whether the committed selection explicitly selects this construction.
pub fn selected(selection: &RootSelectionV1) -> bool {
    selection.commitment_profile == profile_id()
        || selection.commitment_profile == iroha_data_model::runtime::carrier::keyed::profile_id()
}

/// A known keyed successor has exactly the compiled State owners. The predecessor
/// must explicitly adopt the kernel before its first profile cutover. A downgrade to
/// the historical known profile would abandon the indexed State without a migration.
pub(super) fn validate_transition(
    previous: &RootSelectionV1,
    next: &RootSelectionV1,
) -> Result<(), String> {
    let catalog = super::release_catalog().map_err(|e| e.to_string())?;
    if selected(previous) && next.commitment_profile == catalog.baseline.commitment_profile {
        return Err(
            "cannot restore the predecessor commitment without a governed migration".into(),
        );
    }
    if !selected(next) {
        if next.commitment_profile == catalog.baseline.commitment_profile
            && catalog
                .keyed_storage
                .iter()
                .any(|id| next.installed_storage.binary_search(id).is_ok())
        {
            return Err(
                "the World-only commitment cannot install State-level keyed storage".into(),
            );
        }
        return Ok(());
    }
    let adoption = adoption_kernel(&catalog.keyed_storage)
        .id()
        .map_err(|e| e.to_string())?;
    if !selected(previous)
        && (previous.kernel != adoption
            || previous.commitment_profile != catalog.baseline.commitment_profile
            || next.kernel != adoption
            || next.services_profile != previous.services_profile
            || next.bindings != previous.bindings
            || !previous
                .installed_storage
                .iter()
                .all(|id| next.installed_storage.contains(id)))
    {
        return Err(
            "keyed State adoption requires the original storage, kernel, and application bindings"
                .into(),
        );
    }
    schema_digest(next)?;
    Ok(())
}

/// Resolve the keyed schema from the release descriptors and an independently chosen selection.
/// # Errors
/// Unknown or incomplete keyed selection.
pub fn schema_digest(selection: &RootSelectionV1) -> Result<[u8; 32], String> {
    crate::state::keyed_state::schema_for(selection).map(|schema| schema.digest)
}

/// One of the two governed keyed State steps, in the order a root takes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum KeyedStateStep {
    /// Select the kernel whose descriptor names the complete set of State storage owners.
    KernelAdoption,
    /// Install those owners and select the keyed commitment profile.
    ProfileCutover,
}

/// How a network approves a keyed State step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyedStateRoute {
    /// A plan all four validators sign, from a selection only Taira's certified steps reach.
    Certificate,
    /// A proposal its SORA Parliament enacts, as on public Taira.
    Parliament,
}

impl KeyedStateRoute {
    /// Name of the route in operator reports.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Certificate => "certificate",
            Self::Parliament => "parliament",
        }
    }
}

/// The keyed State step that can be approved from `previous`: how, which one, and its exact change
/// set.
///
/// # Errors
/// The certificate does not cover `previous` and `previous` has no Parliament able to enact a
/// proposal, or [`next_change_set`] cannot draft the step.
pub(crate) fn next_approvable_step(
    network: NetworkId,
    previous: &RootSelectionV1,
    published: &impl DefinitionLookup,
    effective_height: u64,
    qualification: [u8; 32],
) -> Result<(KeyedStateRoute, KeyedStateStep, ChangeSetV1), String> {
    let uncertified = match taira_next_change_set(
        network,
        previous,
        published,
        effective_height,
        qualification,
    ) {
        Ok((step, change)) => return Ok((KeyedStateRoute::Certificate, step, change)),
        Err(error) => error,
    };
    super::catalog::parliament_runtime_enactment::require_production_support(previous)
        .map_err(|error| format!("{uncertified}; {error}"))?;
    let change = next_change_set(
        network,
        previous,
        published,
        effective_height,
        qualification,
    )?;
    let adopts_kernel = change
        .transitions
        .iter()
        .any(|transition| matches!(transition, SelectionTransitionV1::SetKernel(_)));
    let step = if adopts_kernel {
        KeyedStateStep::KernelAdoption
    } else {
        KeyedStateStep::ProfileCutover
    };
    Ok((KeyedStateRoute::Parliament, step, change))
}

/// Whether `selection` is exactly what the certified Time and Ironwood activation left on Taira:
/// the compiled composition on the SoraFS repair kernel. No other selection carries that kernel
/// past the repair, and only Taira's certified boundaries reach it.
fn is_taira_time_ironwood(network: NetworkId, selection: &RootSelectionV1) -> bool {
    super::ironwood::taira_time_ironwood_selection(network).is_ok_and(|taira| &taira == selection)
}

/// The only keyed State step Taira's owner authorization covers from `previous`: the kernel
/// adoption from the exact certified Time and Ironwood selection, or the profile cutover from
/// exactly that adoption's successor (`specs/runtime/taira_keyed_state_v1.md`). The change set is
/// the one [`next_change_set`] drafts; this adds the exact-predecessor rule and names the step.
///
/// # Errors
/// `previous` is neither of the two exact predecessors, or the step cannot be drafted.
pub fn taira_next_change_set(
    network: NetworkId,
    previous: &RootSelectionV1,
    published: &impl DefinitionLookup,
    effective_height: u64,
    qualification: [u8; 32],
) -> Result<(KeyedStateStep, ChangeSetV1), String> {
    let catalog = super::release_catalog().map_err(|e| e.to_string())?;
    let mut adopted =
        super::ironwood::taira_time_ironwood_selection(network).map_err(|e| e.to_string())?;
    let step = if previous == &adopted {
        KeyedStateStep::KernelAdoption
    } else {
        adopted.kernel = adoption_kernel(&catalog.keyed_storage)
            .id()
            .map_err(|e| e.to_string())?;
        if previous != &adopted {
            return Err(
                "Taira keyed State requires the exact Time and Ironwood selection or its kernel \
                 adoption"
                    .into(),
            );
        }
        KeyedStateStep::ProfileCutover
    };
    next_change_set(
        network,
        previous,
        published,
        effective_height,
        qualification,
    )
    .map(|change| (step, change))
}

/// Draft one of the two governed transitions using the caller's authenticated
/// selection and published definitions. The first installs the adoption kernel.
/// The second imports the complete original State during the commitment switch.
/// Neither transition changes a running network until its ordinary governance
/// and validator attestations have authorized the exact proposal.
///
/// The adoption starts from the baseline kernel, or from the exact selection the certified
/// Time and Ironwood activation left on Taira, whose repair kernel executes as the baseline
/// kernel does. A second repair stays refused under the adoption kernel: the repair requires
/// the baseline kernel and an unconsumed bootstrap record.
/// # Errors
/// The predecessor is unsupported, qualification or height is missing, or the
/// resulting selection would strand or drop a definition.
pub fn next_change_set(
    network: NetworkId,
    previous: &RootSelectionV1,
    published: &impl DefinitionLookup,
    effective_height: u64,
    qualification: [u8; 32],
) -> Result<ChangeSetV1, String> {
    if effective_height < 2 || qualification == [0; 32] {
        return Err("a qualified successor height is required".into());
    }
    let catalog = super::release_catalog().map_err(|e| e.to_string())?;
    let kernel = adoption_kernel(&catalog.keyed_storage)
        .id()
        .map_err(|e| e.to_string())?;
    if previous.commitment_profile != catalog.baseline.commitment_profile
        || catalog.unsupported(previous).is_some()
    {
        return Err("unsupported keyed State activation predecessor".into());
    }
    let mut successor = previous.clone();
    let mut needed = Vec::new();
    let mut transitions = Vec::new();
    if previous.kernel == catalog.baseline.kernel
        || (previous.kernel != kernel && is_taira_time_ironwood(network, previous))
    {
        needed.push(kernel);
        transitions.push(SelectionTransitionV1::SetKernel(kernel));
        successor.kernel = kernel;
    } else if previous.kernel == kernel {
        if catalog
            .keyed_storage
            .iter()
            .any(|id| previous.installed_storage.binary_search(id).is_ok())
        {
            return Err("a partial State storage import cannot be activated".into());
        }
        let permission = super::state_row_permission::descriptor()
            .id()
            .map_err(|e| e.to_string())?;
        needed.extend([profile_id(), permission]);
        needed.extend_from_slice(&catalog.keyed_storage);
        transitions.extend(
            catalog
                .keyed_storage
                .iter()
                .copied()
                .map(SelectionTransitionV1::InstallStorage),
        );
        transitions.push(SelectionTransitionV1::SetCommitmentProfile(profile_id()));
        transitions.push(SelectionTransitionV1::Activate(permission));
        successor.commitment_profile = profile_id();
        successor.active.push(permission);
        successor.active.sort_unstable();
        successor
            .installed_storage
            .extend_from_slice(&catalog.keyed_storage);
        successor.installed_storage.sort_unstable();
    } else {
        return Err("selected kernel cannot import the keyed State owners".into());
    }
    needed.sort_unstable();
    let publish = needed
        .into_iter()
        .filter(|id| published.definition(id).is_none())
        .map(|id| {
            catalog
                .definitions
                .get(&id)
                .cloned()
                .ok_or_else(|| format!("missing compiled definition {id}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let change = ChangeSetV1 {
        network,
        root: RootScopeV1::Universal,
        predecessor: previous.id().map_err(|e| e.to_string())?,
        successor: successor.id().map_err(|e| e.to_string())?,
        effective_height,
        publish,
        transitions,
        qualification,
    };
    change
        .apply(previous, published)
        .map_err(|e| e.to_string())?;
    Ok(change)
}

/// Add the complete State storage and row-read capability of an initial keyed selection.
/// The kernel, services, application bindings and their installed storage stay with that root.
pub(super) fn select_genesis_owners(
    selection: &mut RootSelectionV1,
    profile: DefinitionId,
    permission: DefinitionId,
    storage: &[DefinitionId],
) {
    selection.commitment_profile = profile;
    selection.installed_storage.extend_from_slice(storage);
    selection.installed_storage.sort_unstable();
    selection.installed_storage.dedup();
    selection.active.push(permission);
    selection.active.sort_unstable();
    selection.active.dedup();
}

/// Install the profile in an isolated genesis fixture, retaining all of its active applications.
/// Production transitions require governed publication and installation of the same owners.
///
/// Beside what the World already publishes, the fixture publishes exactly the owners the
/// governed cutover publishes ([`next_change_set`]): the profile, its row permission and the
/// State-level storage. A root never publishes its whole release catalog, whose compositions
/// over every predecessor profile no single selection can reach.
#[cfg(any(test, feature = "iroha-core-tests"))]
pub fn install_for_test(world: &mut crate::state::World) {
    use crate::state::StorageReadOnly as _;
    use mv::cell::Cell;
    let catalog = super::release_catalog().expect("compiled catalog");
    let profile = descriptor().id().expect("compiled profile id");
    let permission = super::state_row_permission::descriptor()
        .id()
        .expect("compiled permission");
    let mut selection = world.runtime_selection.view().get().clone();
    select_genesis_owners(&mut selection, profile, permission, &catalog.keyed_storage);
    let mut published: std::collections::BTreeMap<_, _> = world
        .runtime_definitions
        .view()
        .iter()
        .map(|(id, definition)| (*id, definition.clone()))
        .collect();
    for id in [profile, permission]
        .into_iter()
        .chain(catalog.keyed_storage.iter().copied())
    {
        let definition = catalog
            .definitions
            .get(&id)
            .expect("compiled keyed State owner");
        published.insert(id, definition.clone());
    }
    world.runtime_definitions = published.into_iter().collect();
    world.runtime_selection = Cell::new(selection);
}

/// Exercise the approved kernel and commitment-profile transitions on a genuine certified test chain.
/// The fixture seeds each scheduled four-signature record; native activation and publication remain mandatory.
#[cfg(any(test, feature = "iroha-core-tests"))]
pub fn activate_for_test(chain: &mut crate::sumeragi::test_chain::CertifiedTestChain) {
    use crate::state::{StorageReadOnly, WorldReadOnly};
    for step in 0..2 {
        let height = chain.height() + 2;
        let change = {
            let view = chain.state().view();
            let published: std::collections::BTreeMap<_, _> = view
                .world()
                .runtime_definitions()
                .iter()
                .map(|(id, definition)| (*id, definition.clone()))
                .collect();
            next_change_set(
                chain.network_id(),
                view.world().runtime_selection(),
                &published,
                height,
                [step + 1; 32],
            )
            .unwrap()
        };
        let at = chain.committed(chain.height()).block_time_ms() + 1;
        super::ironwood::test_activation::schedule_change(chain, at, change.clone());
        chain.commit_at(at + 1, vec![]);
        chain.commit_at(at + 2, vec![]);
        assert_eq!(chain.height(), height);
        assert_eq!(
            chain
                .state()
                .view()
                .world()
                .runtime_selection()
                .id()
                .unwrap(),
            change.successor
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keyed_profile_is_a_distinct_immutable_selection() {
        let catalog = crate::runtime::release_catalog().unwrap();
        let mut selection = catalog.baseline.clone();
        assert!(!selected(&selection));
        selection.commitment_profile = descriptor().id().unwrap();
        assert!(selected(&selection));
        assert_ne!(selection.id().unwrap(), catalog.baseline_id);
    }
    #[test]
    fn the_fixture_publishes_exactly_the_governed_owners() {
        use crate::state::{StorageReadOnly as _, World};
        use iroha_data_model::runtime::definition::DefinitionDescriptorV1;
        use std::collections::BTreeMap;
        let catalog = crate::runtime::release_catalog().unwrap();
        let mut world = World::new();
        let mut expected: BTreeMap<_, DefinitionDescriptorV1> = world
            .runtime_definitions
            .view()
            .iter()
            .map(|(id, definition)| (*id, definition.clone()))
            .collect();
        assert_eq!(
            expected.keys().copied().collect::<Vec<_>>(),
            catalog.baseline_definitions,
            "a founded World publishes its baseline only"
        );
        install_for_test(&mut world);
        let permission = crate::runtime::state_row_permission::descriptor()
            .id()
            .unwrap();
        for id in [profile_id(), permission]
            .into_iter()
            .chain(catalog.keyed_storage.iter().copied())
        {
            expected.insert(id, catalog.definitions[&id].clone());
        }
        let published: BTreeMap<_, DefinitionDescriptorV1> = world
            .runtime_definitions
            .view()
            .iter()
            .map(|(id, definition)| (*id, definition.clone()))
            .collect();
        assert_eq!(published, expected);
        assert!(
            published.len() < catalog.definitions.len(),
            "no root publishes every composition of its release"
        );
        let selection = world.runtime_selection.view().get().clone();
        assert!(selected(&selection));
        selection
            .check_closure(&published)
            .expect("the fixture publishes everything its selection retains");
        // A repeated installation publishes and selects nothing further.
        install_for_test(&mut world);
        assert_eq!(world.runtime_selection.view().get(), &selection);
        assert_eq!(
            world.runtime_definitions.view().iter().count(),
            published.len()
        );
    }
    #[test]
    fn governed_kernel_then_profile_import_the_exact_registered_owners() {
        use iroha_crypto::{Hash, HashOf};
        use iroha_data_model::runtime::definition::DefinitionDescriptorV1;
        use std::collections::BTreeMap;
        let catalog = crate::runtime::release_catalog().unwrap();
        let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"keyed transition test",
        )));
        let mut published: BTreeMap<_, DefinitionDescriptorV1> = catalog
            .baseline_definitions
            .iter()
            .map(|id| (*id, catalog.definitions[id].clone()))
            .collect();
        let first = next_change_set(network, &catalog.baseline, &published, 10, [1; 32]).unwrap();
        let upgraded = first.apply(&catalog.baseline, &published).unwrap();
        assert_eq!(
            upgraded.selection.commitment_profile,
            catalog.baseline.commitment_profile
        );
        published.extend(upgraded.published);
        let second =
            next_change_set(network, &upgraded.selection, &published, 20, [2; 32]).unwrap();
        let imported = second.apply(&upgraded.selection, &published).unwrap();
        assert!(selected(&imported.selection));
        validate_transition(&upgraded.selection, &imported.selection).unwrap();
        assert!(validate_transition(&catalog.baseline, &imported.selection).is_err());
        let mut partial = imported.selection.clone();
        partial
            .installed_storage
            .retain(|id| *id != catalog.keyed_storage[0]);
        assert!(schema_digest(&partial).is_err());
        let mut partial_on_lthash = catalog.baseline.clone();
        partial_on_lthash
            .installed_storage
            .push(catalog.keyed_storage[0]);
        partial_on_lthash.installed_storage.sort_unstable();
        assert!(validate_transition(&catalog.baseline, &partial_on_lthash).is_err());
        let mut incomplete = second;
        incomplete
            .transitions
            .retain(|t| *t != SelectionTransitionV1::InstallStorage(catalog.keyed_storage[0]));
        assert!(incomplete.apply(&upgraded.selection, &published).is_err());
        assert!(validate_transition(&imported.selection, &upgraded.selection).is_err());
    }

    #[test]
    fn independent_executions_agree_on_keyed_roots_in_every_insertion_order() {
        use crate::{
            state::World,
            sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
        };

        let mut source = None;
        let mut reference = None;
        for offset in 0..4 {
            let mut world = World::new();
            {
                let mut rows = world.smart_contract_state.block();
                for i in 0..4 {
                    let value = (offset + i) % 4;
                    rows.insert(format!("fixture/row/{value}").parse().unwrap(), vec![value]);
                }
                rows.commit();
            }
            install_for_test(&mut world);
            let mut chain = CertifiedTestChain::start(TestChainConfig::new(world, 1000)).unwrap();
            if offset == 3 {
                chain.replay_from(source.as_ref().unwrap()).unwrap();
            } else {
                chain.commit_at(2000, vec![]);
                chain.commit_at(3000, vec![]);
            }
            let roots: Vec<_> = (1..=3)
                .map(|height| {
                    let tip = chain.committed(height);
                    let execution = tip.commitment().execution;
                    (
                        tip.result(),
                        execution.parent_world_state_root,
                        execution.world_state_root,
                    )
                })
                .collect();
            let published = chain.state().verify_replayed_state_commitment().unwrap();
            let observed = (roots, published);
            assert_eq!(&observed, reference.get_or_insert_with(|| observed.clone()));
            if source.is_none() {
                source = Some(chain);
            }
        }
    }

    #[test]
    fn certified_blocks_adopt_keyed_state_without_changing_the_predecessor_root() {
        use crate::{
            state::{StorageReadOnly, World, WorldReadOnly},
            sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
        };
        use iroha_allocation::AllocationBudget;
        use std::collections::BTreeMap;
        let mut world = World::new();
        super::super::ironwood::install_for_test(&mut world);
        let mut chain = CertifiedTestChain::start(TestChainConfig::new(world, 1000)).unwrap();
        for step in 0..2 {
            let height = chain.height() + 2;
            let change = {
                let view = chain.state().view();
                let published: BTreeMap<_, _> = view
                    .world()
                    .runtime_definitions()
                    .iter()
                    .map(|(id, definition)| (*id, definition.clone()))
                    .collect();
                next_change_set(
                    chain.network_id(),
                    view.world().runtime_selection(),
                    &published,
                    height,
                    [step + 1; 32],
                )
                .unwrap()
            };
            let at = chain.committed(chain.height()).block_time_ms() + 1000;
            super::super::ironwood::test_activation::schedule_change(&chain, at, change.clone());
            chain.commit_at(at, vec![]);
            let before = chain.state().verify_world_state_accumulator().unwrap();
            chain.commit_at(at + 1000, vec![]);
            let tip = chain.committed(height);
            assert_eq!(tip.commitment().execution.parent_world_state_root, before);
            let view = chain.state().view();
            assert_eq!(
                view.world().runtime_selection().id().unwrap(),
                change.successor
            );
            drop(view);
            let rows = vec![(String::from("state.transactions.frontier"), vec![])];
            let answer = chain.state().keyed_state_rows(
                chain.state().view(),
                &tip,
                &rows,
                &AllocationBudget::new(1 << 20),
            );
            if step == 0 {
                assert!(answer.is_err());
            } else {
                let answer = answer.unwrap();
                assert_eq!(
                    answer.rows[0].value.as_ref().unwrap(),
                    &norito::codec::encode_adaptive(&height)
                );
                assert!(answer.rows[0].witness.verify(
                    &answer.schema_hash,
                    tip.commitment().execution.world_state_root.payload(),
                    &answer.rows[0].position,
                    answer.rows[0].value.as_deref()
                ));
                let applied = chain.state().verify_replayed_state_commitment().unwrap();
                chain.commit_at(at + 2000, vec![]);
                assert_eq!(
                    chain
                        .committed(height + 1)
                        .commitment()
                        .execution
                        .parent_world_state_root,
                    applied
                );
            }
        }
    }
}
