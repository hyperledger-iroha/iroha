//! Compile the three transitions against the actual predecessor. This module
//! does not insert candidate definitions in the supported release catalog.

use std::collections::BTreeMap;

use iroha_data_model::{
    NetworkId,
    isi::layout_successors::LAYOUTS,
    runtime::{
        definition::{
            DefinitionDescriptorV1 as Definition, DefinitionId, DefinitionLookup, EntrypointV1,
            ImplementationCodeV1, MigrationDescriptorV1, ProjectionV1, ResourceLimitsV1,
            RestrictionEntryV1, RestrictionV1, RootSelectionV1, SchemaV1, StorageShapeV1,
        },
        lifecycle::{
            ChangeSetStatusV1, ChangeSetV1, RestrictionKindV1, RootScopeV1,
            SelectionTransitionV1 as Transition,
        },
        obligation::MigrationStatusV1,
    },
};
use mv::storage::StorageReadOnly as _;

use super::{
    ROWS_PER_STAGE,
    tables::{TABLES, Table},
};
use crate::{
    runtime::{
        CatalogError, ReleaseCatalog,
        catalog::{MigrationStep, addition_digest},
        change_set::{self, PublishedDefinitions},
        draft_scope, migration, release_catalog,
    },
    state::WorldReadOnly,
};

const MODULE: &str = "iroha.runtime.governed_layouts.v1";

fn fail(reason: impl ToString) -> CatalogError {
    CatalogError::Addition {
        module: MODULE.into(),
        reason: reason.to_string(),
    }
}

type Definitions = BTreeMap<DefinitionId, Definition>;
type Replacements = BTreeMap<DefinitionId, DefinitionId>;

fn declare(
    definitions: &mut Definitions,
    descriptor: Definition,
) -> Result<DefinitionId, CatalogError> {
    descriptor.validate()?;
    let id = descriptor.id()?;
    if definitions.insert(id, descriptor).is_some() {
        return Err(fail("duplicate candidate definition"));
    }
    Ok(id)
}

fn storage_program(
    catalog: &ReleaseCatalog,
    services_profile: DefinitionId,
    table: &Table,
) -> Result<(DefinitionId, Definition, Definition), CatalogError> {
    let source = *catalog
        .world_storage
        .get(table.source)
        .ok_or_else(|| fail(table.source))?;
    let Some(Definition::Storage(old)) = catalog.definitions.get(&source) else {
        return Err(fail("installed storage is missing"));
    };
    if old.namespace != table.source || old.initial.is_some() {
        return Err(fail("not a source table"));
    }
    let mut new = old.clone();
    new.namespace = table.destination.into();
    let StorageShapeV1::Table { key } = &mut new.shape else {
        return Err(fail("not a table"));
    };
    let cursor = key.clone();
    if table.key_changed {
        *key = SchemaV1::Codec(format!("norito:{}@0.0.2", (table.target_key)()));
    }
    if table.value_changed {
        new.value = SchemaV1::Codec(format!("norito:{}@0.0.2", (table.target_value)()));
        if matches!(new.projection, ProjectionV1::Semantic(_)) {
            let projection = "iroha:state:trigger-data-action:expanded-network:v1";
            new.value = SchemaV1::Codec(format!("semantic:{projection}@0.0.2"));
            new.projection = ProjectionV1::Semantic(projection.to_owned());
        }
    }
    new.invariants = addition_digest(MODULE, &[b"storage", table.destination.as_bytes()]);
    let destination = Definition::Storage(new);
    let id = destination.id()?;
    let module = format!("{MODULE}.copy.{}", table.source);
    let program = Definition::Migration(MigrationDescriptorV1 {
        code: ImplementationCodeV1::Native {
            reference_closure: addition_digest(
                &module,
                &[b"compact-v1-root-bound-copy-mirror-drain", &source.0, &id.0],
            ),
            module,
        },
        from: vec![source].into(),
        to: vec![id].into(),
        cursor,
        host_profile: None,
        services_profile,
        limits: ResourceLimitsV1 {
            max_gas: u64::MAX,
            max_effects: ROWS_PER_STAGE,
            max_call_depth: 1,
        },
    });
    Ok((source, destination, program))
}

fn rewrite(ids: &mut [DefinitionId], replacements: &Replacements) -> bool {
    let mut changed = false;
    for id in ids.iter_mut() {
        if let Some(replacement) = replacements.get(id) {
            *id = *replacement;
            changed = true;
        }
    }
    ids.sort_unstable();
    changed
}

// Replace affected owners, including handlers reached only by invocation.
// Permissions, services, events, metering, code kind, call depth and effect
// bounds are retained. No dependency on an old table may survive cutover.
fn cutover(
    catalog: &ReleaseCatalog,
    successor: &mut RootSelectionV1,
    storage: &Replacements,
    definitions: &mut Definitions,
    transitions: &mut Vec<Transition>,
) -> Result<(), CatalogError> {
    let mut replacements = Replacements::new();
    let mut wires = BTreeMap::new();
    for pair in LAYOUTS {
        let binding = successor
            .bindings
            .iter()
            .find(|binding| binding.wire_id == pair.installed)
            .ok_or_else(|| fail(format!("missing source binding {}", pair.installed)))?;
        let Some(Definition::Interface(interface)) = catalog.definitions.get(&binding.interface)
        else {
            return Err(fail("unrecognized source interface"));
        };
        if interface.wire_id != pair.installed
            || successor
                .bindings
                .iter()
                .any(|b| b.wire_id == pair.successor)
        {
            return Err(fail("unexpected instruction binding"));
        }
        let mut target = interface.clone();
        target.wire_id = pair.successor.into();
        target.payload = SchemaV1::Codec(format!("norito:{}@0.0.2", (pair.payload)()));
        target.contract_statement =
            addition_digest(MODULE, &[b"interface", pair.successor.as_bytes()]);
        let id = declare(definitions, Definition::Interface(target))?;
        replacements.insert(binding.interface, id);
        wires.insert(pair.installed, pair.successor);
    }
    for id in &successor.active {
        let Some(Definition::Implementation(original)) = catalog.definitions.get(id) else {
            continue;
        };
        let mut owner = original.clone();
        let mut changed = rewrite(&mut owner.reads, storage);
        changed |= rewrite(&mut owner.writes, storage);
        changed |= rewrite(&mut owner.scans, storage);
        changed |= rewrite(&mut owner.invokes, &replacements);
        if let EntrypointV1::Instructions(ids) = &mut owner.entrypoint {
            changed |= rewrite(ids, &replacements);
        }
        if !changed {
            continue;
        }
        if !matches!(original.code, ImplementationCodeV1::Native { .. }) {
            return Err(fail(
                "non-native owner needs a separately qualified replacement",
            ));
        }
        owner.code = ImplementationCodeV1::Native {
            module: format!("{MODULE}.owner.{}", hex::encode(id.0)),
            reference_closure: addition_digest(MODULE, &[b"owner", &id.0]),
        };
        replacements.insert(
            *id,
            declare(definitions, Definition::Implementation(owner))?,
        );
    }
    for (&definition, &target) in &replacements {
        if successor
            .restrictions
            .iter()
            .any(|entry| entry.definition == definition)
        {
            return Err(fail("resolve predecessor restrictions before cutover"));
        }
        transitions.push(Transition::Restrict {
            definition,
            restriction: RestrictionKindV1::Disabled,
        });
        transitions.push(Transition::Deactivate(definition));
        transitions.push(Transition::Activate(target));
    }
    rewrite(&mut successor.active, &replacements);
    for binding in &mut successor.bindings {
        let wire = wires.get(binding.wire_id.as_str()).copied();
        let owner = replacements.get(&binding.implementation).copied();
        if let Some(new) = wire {
            transitions.push(Transition::Unbind(binding.wire_id.clone()));
            binding.wire_id = new.into();
            binding.interface = replacements[&binding.interface];
        }
        if let Some(new) = owner {
            binding.implementation = new;
        }
        if wire.is_some() || owner.is_some() {
            transitions.push(Transition::Bind(binding.clone()));
        }
    }
    successor.bindings.sort_by(|a, b| a.wire_id.cmp(&b.wire_id));
    Ok(())
}

// Neither a staging cursor nor a completed record releases a live settlement
// claim or supplies the missing generation of a replica observation. Both
// tables must actually be empty in the same view used to draft the transition.
fn require_drained_obligations(world: &impl WorldReadOnly) -> Result<(), CatalogError> {
    if !world.private_settlement_staged_locks().is_empty() {
        return Err(fail("installed private settlement locks have not drained"));
    }
    if !world.soracloud_inrou_replica_runtime().is_empty() {
        return Err(fail(
            "installed SoraCloud replica observations have not drained",
        ));
    }
    Ok(())
}

/// Draft a single root-bound migration step. This reads the same committed
/// selection, migration records and authority scope as other governed changes.
/// The caller supplies the qualification digest, never a proposed authority.
///
/// # Errors
/// Refuses missing lifecycle support, premature transitions, restrictions,
/// unsigned scope changes, unrecognized owners and stranded obligations.
pub fn draft(
    world: &impl WorldReadOnly,
    network: NetworkId,
    step: MigrationStep,
    effective_height: u64,
    qualification: [u8; 32],
) -> Result<ChangeSetV1, CatalogError> {
    let current = world.runtime_selection();
    if !migration::lifecycle_installed(current) {
        return Err(fail("migration lifecycle is not installed"));
    }
    if step != MigrationStep::Start {
        require_drained_obligations(world)?;
    }
    let change = build(
        release_catalog()?,
        current,
        &PublishedDefinitions(world.runtime_definitions()),
        |id| {
            world
                .runtime_migrations()
                .get(id)
                .map(|record| record.status)
        },
        network,
        step,
        effective_height,
        qualification,
    )?;
    let change = draft_scope::bind(world, network, change).map_err(fail)?;
    // Apply the existing admission rules to the committed timeline. A draft
    // computed before an earlier scheduled change must fail on a stale
    // predecessor, even if its proposed selection is closed in isolation.
    let mut due = Vec::new();
    for (id, record) in world.runtime_change_sets().iter() {
        if record.status != ChangeSetStatusV1::Scheduled {
            continue;
        }
        if record.change_set.network != network || record.change_set.root != change.root {
            return Err(fail("foreign change on the scheduled timeline"));
        }
        if record.change_set.effective_height < effective_height {
            due.try_reserve(1).map_err(fail)?;
            due.push((id, record));
        }
    }
    due.sort_unstable_by_key(|(id, record)| (record.change_set.effective_height, **id));
    change_set::successor_from_ordered_records(
        &change,
        change.id().map_err(fail)?,
        current,
        &due,
        &PublishedDefinitions(world.runtime_definitions()),
    )
    .map_err(fail)?;
    Ok(change)
}

#[allow(clippy::too_many_arguments)]
fn build(
    catalog: &ReleaseCatalog,
    current: &RootSelectionV1,
    published: &impl DefinitionLookup,
    status: impl Fn(&DefinitionId) -> Option<MigrationStatusV1>,
    network: NetworkId,
    step: MigrationStep,
    effective_height: u64,
    qualification: [u8; 32],
) -> Result<ChangeSetV1, CatalogError> {
    current.check_closure(published)?;
    // A signed publication may be valid in the abstract but outside this
    // release's compiled family. Never silently leave such an owner behind.
    if step != MigrationStep::Retire {
        for id in &current.active {
            if let Some(implementation @ Definition::Implementation(_)) = published.definition(id)
                && catalog.definitions.get(id) != Some(implementation)
            {
                return Err(fail("unrecognized predecessor implementation"));
            }
        }
    }
    let mut successor = current.clone();
    let mut definitions = Definitions::new();
    let mut storage = Replacements::new();
    let mut transitions = Vec::new();
    for table in TABLES {
        let (from, destination, program) =
            storage_program(catalog, current.services_profile, table)?;
        let to = destination.id()?;
        let migration = program.id()?;
        if !current.installed_storage.contains(&from)
            || published.definition(&from) != catalog.definitions.get(&from)
            || current
                .restrictions
                .iter()
                .any(|r| r.definition == from || r.definition == to)
        {
            return Err(fail(format!(
                "unavailable source or destination for {}",
                table.source
            )));
        }
        if step == MigrationStep::CutOver
            && current
                .completion_closures
                .iter()
                .any(|closure| closure.definitions.contains(&from))
        {
            return Err(fail("an obligation still needs the installed owner"));
        }
        storage.insert(from, to);
        let restriction = current
            .restrictions
            .iter()
            .find(|r| r.definition == migration);
        let activated = current.active.contains(&migration);
        if step != MigrationStep::Start
            && (!activated
                || !current.installed_storage.contains(&to)
                || published.definition(&to) != Some(&destination)
                || published.definition(&migration) != Some(&program))
        {
            return Err(fail("incomplete migration cohort"));
        }
        match (step, status(&migration)) {
            (MigrationStep::Start, None)
                if !activated && !current.installed_storage.contains(&to) =>
            {
                declare(&mut definitions, destination)?;
                declare(&mut definitions, program)?;
                transitions.push(Transition::InstallStorage(to));
                transitions.push(Transition::Activate(migration));
                successor.installed_storage.push(to);
                successor.active.push(migration);
            }
            (MigrationStep::CutOver, Some(MigrationStatusV1::Complete(height)))
                if restriction.is_none() && height < effective_height =>
            {
                transitions.push(Transition::Restrict {
                    definition: migration,
                    restriction: RestrictionKindV1::CompletionOnly,
                });
                successor.restrictions.push(RestrictionEntryV1 {
                    definition: migration,
                    restriction: RestrictionKindV1::CompletionOnly.at(effective_height),
                });
            }
            (MigrationStep::Retire, Some(MigrationStatusV1::Drained(height)))
                if height < effective_height
                    && matches!(
                        restriction.map(|r| &r.restriction),
                        Some(RestrictionV1::CompletionOnly(_))
                    ) =>
            {
                transitions.push(Transition::RetireStorage(from));
                transitions.push(Transition::Restrict {
                    definition: migration,
                    restriction: RestrictionKindV1::Disabled,
                });
                transitions.push(Transition::Deactivate(migration));
                successor.installed_storage.retain(|id| *id != from);
                successor.active.retain(|id| *id != migration);
                successor.restrictions.retain(|r| r.definition != migration);
            }
            _ => return Err(fail(format!("{} is not ready for {step:?}", table.source))),
        }
    }
    if step == MigrationStep::CutOver {
        cutover(
            catalog,
            &mut successor,
            &storage,
            &mut definitions,
            &mut transitions,
        )?;
    }
    successor.installed_storage.sort_unstable();
    successor.active.sort_unstable();
    successor.restrictions.sort_by_key(|r| r.definition);
    for (id, candidate) in &definitions {
        if published
            .definition(id)
            .is_some_and(|known| known != candidate)
        {
            return Err(fail("published definition differs from the candidate"));
        }
    }
    let change = ChangeSetV1 {
        network,
        root: RootScopeV1::Universal,
        predecessor: current.id()?,
        successor: successor.id()?,
        effective_height,
        qualification,
        transitions,
        publish: definitions
            .into_iter()
            .filter(|(id, _)| published.definition(id).is_none())
            .map(|(_, d)| d)
            .collect(),
    };
    change.apply(current, published).map_err(fail)?;
    Ok(change)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::runtime::definition::CompletionClosureV1;

    fn network() -> NetworkId {
        NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::prehashed([7; 32]),
        ))
    }

    #[test]
    fn all_sources_move_together_and_no_definition_is_rewritten() {
        let catalog = release_catalog().unwrap();
        let mut known = catalog.definitions.clone();
        let network = network();
        let activation = catalog
            .activation(
                "iroha.runtime.lifecycle.v1",
                &catalog.baseline,
                &known,
                network,
                1,
                [1; 32],
            )
            .unwrap();
        let before = activation
            .apply(&catalog.baseline, &known)
            .unwrap()
            .selection;
        let start = build(
            catalog,
            &before,
            &known,
            |_| None,
            network,
            MigrationStep::Start,
            2,
            [2; 32],
        )
        .unwrap();
        assert_eq!(start.publish.len(), 54);
        let applied = start.apply(&before, &known).unwrap();
        let copying = applied.selection;
        assert_eq!(before.bindings, copying.bindings);
        known.extend(applied.published);
        let skip = copying
            .active
            .iter()
            .find(|id| matches!(known.get(id), Some(Definition::Migration(_))))
            .copied()
            .unwrap();
        let ready = |_: &DefinitionId| Some(MigrationStatusV1::Complete(3));
        let try_cut = |current: &RootSelectionV1| {
            build(
                catalog,
                current,
                &known,
                ready,
                network,
                MigrationStep::CutOver,
                4,
                [4; 32],
            )
        };
        assert!(
            build(
                catalog,
                &copying,
                &known,
                |id| if *id == skip {
                    Some(MigrationStatusV1::Faulted(3))
                } else {
                    ready(id)
                },
                network,
                MigrationStep::CutOver,
                4,
                [4; 32]
            )
            .is_err()
        );
        let binding = copying
            .bindings
            .iter()
            .find(|b| b.wire_id == "iroha.register")
            .unwrap();
        let mut restricted = copying.clone();
        restricted.restrictions.push(RestrictionEntryV1 {
            definition: binding.implementation,
            restriction: RestrictionV1::AdmissionClosed(2),
        });
        restricted
            .restrictions
            .sort_by_key(|entry| entry.definition);
        assert!(try_cut(&restricted).is_err());
        let mut live = copying.clone();
        live.completion_closures.push(CompletionClosureV1 {
            obligation: [5; 32],
            definitions: vec![binding.interface],
        });
        assert!(try_cut(&live).is_err());
        let change = try_cut(&copying).unwrap();
        let applied = change.apply(&copying, &known).unwrap();
        known.extend(applied.published);
        let cut = applied.selection;
        assert_eq!(before.bindings.len(), cut.bindings.len());
        // A simultaneous interface and owner change emits just one final binding.
        let rebound: Vec<_> = change
            .transitions
            .iter()
            .filter_map(|transition| match transition {
                Transition::Bind(binding) => Some(binding),
                _ => None,
            })
            .collect();
        let changed: Vec<_> = cut
            .bindings
            .iter()
            .filter(|binding| !before.bindings.contains(binding))
            .collect();
        assert_eq!(rebound.len(), changed.len());
        assert!(changed.iter().all(|binding| rebound.contains(binding)));
        for pair in LAYOUTS {
            let old = before
                .bindings
                .iter()
                .find(|b| b.wire_id == pair.installed)
                .unwrap();
            let new = cut
                .bindings
                .iter()
                .find(|b| b.wire_id == pair.successor)
                .unwrap();
            assert!(!cut.bindings.iter().any(|b| b.wire_id == pair.installed));
            assert_ne!(old.interface, new.interface);
            let Definition::Implementation(a) = &known[&old.implementation] else {
                panic!()
            };
            let Definition::Implementation(b) = &known[&new.implementation] else {
                panic!()
            };
            assert_eq!(a.limits, b.limits);
            assert_eq!(a.permissions, b.permissions);
            assert_eq!(a.services_profile, b.services_profile);
            assert_eq!(a.host_profile, b.host_profile);
            assert_eq!(a.events, b.events);
            assert_eq!(a.parameters, b.parameters);
        }
        assert!(
            build(
                catalog,
                &cut,
                &known,
                ready,
                network,
                MigrationStep::Retire,
                6,
                [6; 32]
            )
            .is_err()
        );
        let end = build(
            catalog,
            &cut,
            &known,
            |_| Some(MigrationStatusV1::Drained(5)),
            network,
            MigrationStep::Retire,
            6,
            [6; 32],
        )
        .unwrap();
        let retired = end.apply(&cut, &known).unwrap().selection;
        assert_eq!(
            before.installed_storage.len(),
            retired.installed_storage.len()
        );
        for table in TABLES {
            let (source, target, _) =
                storage_program(catalog, before.services_profile, table).unwrap();
            assert!(!retired.installed_storage.contains(&source));
            assert!(retired.installed_storage.contains(&target.id().unwrap()));
        }
        assert!(
            catalog
                .definitions
                .iter()
                .all(|(id, d)| known.get(id) == Some(d))
        );
    }

    #[test]
    fn root_draft_requires_the_committed_lifecycle() {
        use crate::state::World;
        let world = World::default();
        assert!(draft(&world.view(), network(), MigrationStep::Start, 4, [4; 32]).is_err());
        crate::runtime::activate_additions_for_testing(&world, "iroha.runtime.lifecycle.v1")
            .unwrap();
        let change = draft(&world.view(), network(), MigrationStep::Start, 4, [4; 32]).unwrap();
        assert_eq!(change.root, RootScopeV1::Universal);
        assert_eq!(change.qualification, [4; 32]);
        assert_eq!(change.publish.len(), 54);
    }

    #[test]
    fn completed_copy_cannot_discharge_retained_locks_or_replica_observations() {
        use crate::{
            private_settlement::global_state::tests::prepared_world_fixture, state::World,
        };
        use iroha_crypto::{Algorithm, Hash, KeyPair};
        use iroha_data_model::{account::AccountId, soracloud};
        use iroha_model_base::peer::PeerId;

        let locks = prepared_world_fixture();
        assert!(matches!(
            require_drained_obligations(&locks.view()),
            Err(CatalogError::Addition { reason, .. }) if reason.contains("settlement locks")
        ));
        let mut world = World::default();
        require_drained_obligations(&world.view()).unwrap();
        let validator = KeyPair::from_seed(vec![9; 32], Algorithm::Ed25519)
            .public_key()
            .clone();
        let report = soracloud::SoraInrouReplicaRuntimeStateV1 {
            schema_version: soracloud::SORA_INROU_REPLICA_RUNTIME_STATE_VERSION_V1,
            service_name: "portal".parse().unwrap(),
            service_version: "1.0.0".into(),
            replica_slot: 1,
            placement_incarnation: Hash::new(b"original placement"),
            validator_account_id: AccountId::new(validator.clone()),
            peer_id: PeerId::from(validator).to_string(),
            selected_guest_isa: soracloud::SoraInrouGuestIsaV1::Aarch64,
            health_status: soracloud::SoraServiceHealthStatusV1::Healthy,
            load_factor_bps: 250,
            materialized_bundle_hash: Hash::new(b"deployed bundle"),
            process_generation: 1,
            config_generation: 0,
            reporting_epoch: 1,
            accounted_egress_bytes: 0,
            updated_at_ms: 1_000,
            last_error: None,
        };
        let key = (
            report.service_name.to_string(),
            report.service_version.clone(),
            report.replica_slot.to_string(),
        );
        world.soracloud_inrou_replica_runtime.insert(key, report);
        assert!(matches!(
            require_drained_obligations(&world.view()),
            Err(CatalogError::Addition { reason, .. }) if reason.contains("replica observations")
        ));
    }
}
