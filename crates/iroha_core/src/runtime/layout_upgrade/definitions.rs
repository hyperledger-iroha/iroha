//! Compile the three transitions against the actual predecessor. This module
//! does not insert candidate definitions in the supported release catalog.

use std::collections::BTreeMap;

use iroha_data_model::{
    NetworkId,
    isi::layout_successors::{LAYOUTS, LayoutPair},
    runtime::{
        definition::{
            DefinitionDescriptorV1 as Definition, DefinitionId, DefinitionLookup, EntrypointV1,
            ImplementationCodeV1, ImplementationDescriptorV1, MigrationDescriptorV1, ProjectionV1,
            ResourceLimitsV1, RestrictionEntryV1, RestrictionV1, RootSelectionV1, SchemaV1,
            StorageShapeV1,
        },
        lifecycle::{
            ChangeSetStatusV1, ChangeSetV1, RestrictionKindV1, RootScopeV1,
            SelectionTransitionV1 as Transition,
        },
        obligation::{MigrationRecordV1, MigrationStatusV1},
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
        catalog::{
            MigrationStep, addition_digest,
            parliament_runtime_enactment::TIMED_OVN_ADMISSION_WIRE_IDS,
        },
        change_set::{self, PublishedDefinitions},
        draft_scope, migration, release_catalog,
    },
    state::WorldReadOnly,
};

const MODULE: &str = "iroha.runtime.governed_layouts.v1";

mod replay;
pub use replay::SuccessorReplay;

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

// The trigger source is the baseline storage contract. Ironwood's trigger
// projection and its separate interface family require their own migration.
fn target_interface(
    catalog: &ReleaseCatalog,
    pair: &LayoutPair,
) -> Result<(DefinitionId, Definition), CatalogError> {
    let binding = catalog
        .baseline
        .bindings
        .iter()
        .find(|b| b.wire_id == pair.installed)
        .ok_or_else(|| fail(format!("missing baseline binding {}", pair.installed)))?;
    let Some(Definition::Interface(interface)) = catalog.definitions.get(&binding.interface) else {
        return Err(fail("unrecognized source interface"));
    };
    let mut target = interface.clone();
    target.wire_id = pair.successor.into();
    target.payload = SchemaV1::Codec(format!("norito:{}@0.0.2", (pair.payload)()));
    target.contract_statement = addition_digest(MODULE, &[b"interface", pair.successor.as_bytes()]);
    Ok((binding.interface, Definition::Interface(target)))
}

// Replace affected owners, including handlers reached only by invocation.
// Permissions, services, events, metering, code kind, call depth and effect
// bounds are retained. Reuse the exact projection when checking retirement.
fn target_owner(
    id: DefinitionId,
    original: &ImplementationDescriptorV1,
    storage: &Replacements,
    interfaces: &Replacements,
) -> Result<Option<Definition>, CatalogError> {
    let mut owner = original.clone();
    let mut changed = rewrite(&mut owner.reads, storage);
    changed |= rewrite(&mut owner.writes, storage);
    changed |= rewrite(&mut owner.scans, storage);
    changed |= rewrite(&mut owner.invokes, interfaces);
    if let EntrypointV1::Instructions(ids) = &mut owner.entrypoint {
        changed |= rewrite(ids, interfaces);
    }
    if !changed {
        return Ok(None);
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
    Ok(Some(Definition::Implementation(owner)))
}

fn cutover(
    catalog: &ReleaseCatalog,
    successor: &mut RootSelectionV1,
    storage: &Replacements,
    definitions: &mut Definitions,
    transitions: &mut Vec<Transition>,
    effective_height: u64,
) -> Result<(), CatalogError> {
    let mut replacements = Replacements::new();
    let mut wires = BTreeMap::new();
    for pair in LAYOUTS {
        let binding = successor
            .bindings
            .iter()
            .find(|binding| binding.wire_id == pair.installed)
            .ok_or_else(|| fail(format!("missing source binding {}", pair.installed)))?;
        let (source, target) = target_interface(catalog, pair)?;
        if binding.interface != source
            || successor
                .bindings
                .iter()
                .any(|b| b.wire_id == pair.successor)
        {
            return Err(fail("unexpected instruction binding"));
        }
        let id = declare(definitions, target)?;
        replacements.insert(binding.interface, id);
        wires.insert(pair.installed, pair.successor);
    }
    for id in &successor.active {
        let Some(Definition::Implementation(original)) = catalog.definitions.get(id) else {
            continue;
        };
        if let Some(owner) = target_owner(*id, original, storage, &replacements)? {
            replacements.insert(*id, declare(definitions, owner)?);
        }
    }
    for (&definition, &target) in &replacements {
        transitions.push(Transition::Restrict {
            definition,
            restriction: RestrictionKindV1::Disabled,
        });
        transitions.push(Transition::Deactivate(definition));
        transitions.push(Transition::Activate(target));
        if let Some(entry) = successor
            .restrictions
            .iter_mut()
            .find(|r| r.definition == definition)
        {
            // The anonymous family closes both timed-OVN admission wires. A
            // fresh wire must never reopen its creator or relax a stronger hold.
            if !matches!(catalog.definitions.get(&definition), Some(Definition::Interface(old))
                if TIMED_OVN_ADMISSION_WIRE_IDS.contains(&old.wire_id.as_str()))
            {
                return Err(fail("resolve predecessor restrictions before cutover"));
            }
            let restriction = match entry.restriction {
                RestrictionV1::AdmissionClosed(h) if h <= effective_height => {
                    RestrictionKindV1::AdmissionClosed
                }
                RestrictionV1::CompletionOnly(h) if h <= effective_height => {
                    RestrictionKindV1::CompletionOnly
                }
                RestrictionV1::Disabled(h) if h <= effective_height => RestrictionKindV1::Disabled,
                _ => return Err(fail("invalid timed-OVN predecessor restriction")),
            };
            transitions.push(Transition::Restrict {
                definition: target,
                restriction,
            });
            *entry = RestrictionEntryV1 {
                definition: target,
                restriction: restriction.at(effective_height),
            };
        }
    }
    rewrite(&mut successor.active, &replacements);
    for binding in &mut successor.bindings {
        let wire = wires.get(binding.wire_id.as_str());
        let owner = replacements.get(&binding.implementation);
        if wire.is_none() && owner.is_none() {
            continue;
        }
        if let Some(&new) = wire {
            transitions.push(Transition::Unbind(binding.wire_id.clone()));
            binding.wire_id = new.into();
            binding.interface = replacements[&binding.interface];
        }
        if let Some(owner) = owner {
            binding.implementation = *owner;
        }
        transitions.push(Transition::Bind(binding.clone()));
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

// A status tag is insufficient on a restored root. The kernel counts even an
// empty final copy as one stage. It records cutover at a separate boundary
// before the first drain stage, retaining the copy cursor and row count.
// The block-start census visits each migration at most once per height.
// Suspension can skip heights, so elapsed blocks give only an upper bound.
fn require_progress(
    table: &Table,
    record: &MigrationRecordV1,
    step: MigrationStep,
    restriction: Option<RestrictionV1>,
    effective_height: u64,
) -> Result<(), CatalogError> {
    let invalid = || fail(format!("{} is not ready for {step:?}", table.source));
    let (fewest_copies, most_copies) = match (step, record.status, restriction) {
        (MigrationStep::CutOver, MigrationStatusV1::Complete(at), None)
            if record.stages > 0
                && record.started_at <= at
                && at < effective_height
                && record.stages - 1 <= at - record.started_at =>
        {
            (record.stages, record.stages)
        }
        (
            MigrationStep::Retire,
            MigrationStatusV1::Drained(at),
            Some(RestrictionV1::CompletionOnly(cutover)),
        ) if record.stages >= 2
            && record.started_at < cutover
            && cutover < at
            && at < effective_height
            && record.stages <= at - record.started_at =>
        {
            // Drains consume stages but never increase the copied-row count.
            // At least one copy and one drain must fit on opposite sides of cutover.
            (
                record.stages.saturating_sub(at - cutover).max(1),
                (record.stages - 1).min(cutover - record.started_at),
            )
        }
        _ => return Err(invalid()),
    };
    // Every nonfinal copy consumed a full stage and one lookahead. The last
    // copy can be empty if intervening writes deleted that lookahead. Match
    // the kernel's saturating row counter for this fixed-width program.
    let width = u64::from(ROWS_PER_STAGE);
    let minimum = (fewest_copies - 1).saturating_mul(width);
    let maximum = most_copies.saturating_mul(width);
    if !(minimum..=maximum).contains(&record.rows) {
        return Err(invalid());
    }
    if record.cursor.is_empty() != (record.rows == 0) {
        return Err(fail(format!(
            "{} copy cursor disagrees with row count",
            table.source
        )));
    }
    if !record.cursor.is_empty() {
        (table.compare)(&record.cursor, &record.cursor)
            .map_err(|error| fail(format!("{} copy cursor: {error}", table.source)))?;
    }
    Ok(())
}

/// Draft a single root-bound migration step. This reads the same committed
/// selection, migration records and authority scope as other governed changes.
/// The caller supplies the qualification digest, never a proposed authority.
///
/// # Errors
/// Refuses missing lifecycle support, inconsistent progress, premature transitions, restrictions,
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
    let records = world.runtime_migrations();
    let change = build(
        release_catalog()?,
        current,
        &PublishedDefinitions(world.runtime_definitions()),
        |id| records.get(id),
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
fn build<'records>(
    catalog: &ReleaseCatalog,
    current: &RootSelectionV1,
    published: &impl DefinitionLookup,
    record: impl Fn(&DefinitionId) -> Option<&'records MigrationRecordV1>,
    network: NetworkId,
    step: MigrationStep,
    effective_height: u64,
    qualification: [u8; 32],
) -> Result<ChangeSetV1, CatalogError> {
    replay::check_selection(catalog, current, published, step, effective_height)?;
    let mut successor = current.clone();
    let mut definitions = Definitions::new();
    let mut storage = Replacements::new();
    let mut transitions = Vec::new();
    let mut started_at = None;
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
        let progress = record(&migration);
        if let Some(progress) = progress {
            if started_at
                .replace(progress.started_at)
                .is_some_and(|height| height != progress.started_at)
            {
                return Err(fail("migration cohort did not start together"));
            }
            require_progress(
                table,
                progress,
                step,
                restriction.map(|r| r.restriction),
                effective_height,
            )?;
        }
        match (step, progress) {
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
            (MigrationStep::CutOver, Some(_)) => {
                transitions.push(Transition::Restrict {
                    definition: migration,
                    restriction: RestrictionKindV1::CompletionOnly,
                });
                successor.restrictions.push(RestrictionEntryV1 {
                    definition: migration,
                    restriction: RestrictionKindV1::CompletionOnly.at(effective_height),
                });
            }
            (MigrationStep::Retire, Some(_)) => {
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
            effective_height,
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
    fn retained_progress_requires_an_ordered_copy_cutover_and_drain() {
        let counts = super::super::table("world.sccp_pending_counts").unwrap();
        let cut = |record: &MigrationRecordV1| {
            require_progress(counts, record, MigrationStep::CutOver, None, 4)
        };
        let retire = |record: &MigrationRecordV1, cutover| {
            require_progress(
                counts,
                record,
                MigrationStep::Retire,
                Some(RestrictionV1::CompletionOnly(cutover)),
                6,
            )
        };
        let mut record = MigrationRecordV1::started(2);
        record.status = MigrationStatusV1::Complete(3);
        assert!(cut(&record).is_err());
        record.stages = 1;
        cut(&record).unwrap();
        record.stages = 2;
        assert!(cut(&record).is_err());
        record.cursor = norito::codec::encode_bare_with_layout(
            &(iroha_data_model::bridge::SccpNetworkV1::TonTestnet, 2_u32),
            norito::core::WireLayout::Compact,
        )
        .unwrap();
        record.rows = 2;
        cut(&record).unwrap();
        for stages in [3, u64::MAX] {
            record.stages = stages;
            assert!(cut(&record).is_err());
        }
        record.stages = 1;
        record.status = MigrationStatusV1::Complete(2);
        cut(&record).unwrap();
        for at in [1, 4, 5] {
            record.status = MigrationStatusV1::Complete(at);
            assert!(cut(&record).is_err());
        }
        record.status = MigrationStatusV1::Drained(5);
        assert!(retire(&record, 4).is_err());
        record.stages = 2;
        retire(&record, 4).unwrap();
        record.stages = 3;
        retire(&record, 4).unwrap();
        for stages in [4, u64::MAX] {
            record.stages = stages;
            assert!(retire(&record, 4).is_err());
        }
        record.stages = 2;
        for cutover in [1, 2, 5, 6] {
            assert!(retire(&record, cutover).is_err());
        }
        for status in [
            MigrationStatusV1::Drained(6),
            MigrationStatusV1::Drained(7),
            MigrationStatusV1::StaleWrite(5),
            MigrationStatusV1::Faulted(5),
        ] {
            record.status = status;
            assert!(retire(&record, 4).is_err());
        }
    }

    #[test]
    fn copy_row_bounds_exclude_drain_stages_and_allow_a_deleted_lookahead() {
        let counts = super::super::table("world.sccp_pending_counts").unwrap();
        let mut record = MigrationRecordV1::started(2);
        record.cursor = norito::codec::encode_bare_with_layout(
            &(iroha_data_model::bridge::SccpNetworkV1::TonTestnet, 7_u32),
            norito::core::WireLayout::Compact,
        )
        .unwrap();
        record.stages = 2;
        for rows in [1, 2, 3, 4, 5, 6, u64::MAX] {
            record.rows = rows;
            record.status = MigrationStatusV1::Complete(3);
            assert_eq!(
                require_progress(counts, &record, MigrationStep::CutOver, None, 4).is_ok(),
                (2..=4).contains(&rows)
            );
            record.status = MigrationStatusV1::Drained(6);
            record.stages = 4;
            let retired = |at| {
                require_progress(
                    counts,
                    &record,
                    MigrationStep::Retire,
                    Some(RestrictionV1::CompletionOnly(at)),
                    7,
                )
                .is_ok()
            };
            // Four stages across heights 2..=6. The cutover height is not a stage.
            assert_eq!(retired(3), rows <= 2);
            assert_eq!(retired(4), (2..=4).contains(&rows));
            assert_eq!(retired(5), (4..=6).contains(&rows));
            record.stages = 2;
        }
        record.status = MigrationStatusV1::Complete(u64::MAX - 1);
        record.stages = u64::MAX - 2;
        record.rows = u64::MAX;
        require_progress(counts, &record, MigrationStep::CutOver, None, u64::MAX).unwrap();
        record.rows -= 1;
        assert!(require_progress(counts, &record, MigrationStep::CutOver, None, u64::MAX).is_err());
    }

    #[test]
    fn transition_checks_the_cursor_under_the_installed_key_codec() {
        use iroha_data_model::bridge::SccpNetworkV1;
        use norito::core::WireLayout;

        let counts = super::super::table("world.sccp_pending_counts").unwrap();
        let cursor = |network| {
            norito::codec::encode_bare_with_layout(&(network, 1_u32), WireLayout::Compact).unwrap()
        };
        let mut record = MigrationRecordV1::started(2);
        record.stages = 1;
        record.status = MigrationStatusV1::Complete(3);
        let cut = |record: &MigrationRecordV1| {
            require_progress(counts, record, MigrationStep::CutOver, None, 4)
        };
        record.cursor = cursor(SccpNetworkV1::TonTestnet);
        assert!(cut(&record).is_err());
        record.rows = 1;
        cut(&record).unwrap();
        record.cursor = cursor(SccpNetworkV1::TonTestnetKusd);
        assert!(cut(&record).is_err());
        record.stages = 2;
        record.status = MigrationStatusV1::Drained(5);
        let retire = |record: &MigrationRecordV1| {
            require_progress(
                counts,
                record,
                MigrationStep::Retire,
                Some(RestrictionV1::CompletionOnly(4)),
                6,
            )
        };
        assert!(retire(&record).is_err());
        record.cursor.clear();
        assert!(retire(&record).is_err());
        record.cursor = cursor(SccpNetworkV1::TonTestnet);
        retire(&record).unwrap();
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
        assert!(SuccessorReplay::bind(&copying, &known, network, 3).is_err());
        let skip = copying
            .active
            .iter()
            .find(|id| matches!(known.get(id), Some(Definition::Migration(_))))
            .copied()
            .unwrap();
        let complete = MigrationRecordV1 {
            status: MigrationStatusV1::Complete(3),
            stages: 1,
            ..MigrationRecordV1::started(2)
        };
        let faulted = MigrationRecordV1 {
            status: MigrationStatusV1::Faulted(3),
            ..complete.clone()
        };
        let late_start = MigrationRecordV1 {
            started_at: 3,
            ..complete.clone()
        };
        assert!(matches!(
            build(catalog, &copying, &known, |id| Some(if *id == skip { &late_start } else { &complete }), network, MigrationStep::CutOver, 4, [4;32]),
            Err(CatalogError::Addition { reason, .. }) if reason.contains("did not start together")
        ));
        let ready = |_: &DefinitionId| Some(&complete);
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
                    Some(&faulted)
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
        assert!(SuccessorReplay::bind(&cut, &known, network, 3).is_err());
        let mut split = cut.clone();
        split
            .restrictions
            .iter_mut()
            .find(|r| r.definition == skip)
            .unwrap()
            .restriction = RestrictionV1::CompletionOnly(3);
        assert!(SuccessorReplay::bind(&split, &known, network, 4).is_err());
        let mut changed = known.clone();
        let Definition::Implementation(modified) =
            changed.get_mut(&cut.bindings[0].implementation).unwrap()
        else {
            panic!("selected implementation");
        };
        modified.limits.max_effects ^= 1;
        cut.check_closure(&changed).unwrap();
        assert!(SuccessorReplay::bind(&cut, &changed, network, 4).is_err());
        assert_eq!(before.bindings.len(), cut.bindings.len());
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
        let drained = MigrationRecordV1 {
            status: MigrationStatusV1::Drained(5),
            stages: 2,
            ..complete
        };
        let premature = MigrationRecordV1 {
            status: MigrationStatusV1::Drained(3),
            ..drained.clone()
        };
        assert!(
            build(
                catalog,
                &cut,
                &known,
                |id| Some(if *id == skip { &premature } else { &drained }),
                network,
                MigrationStep::Retire,
                6,
                [6; 32],
            )
            .is_err()
        );
        let end = build(
            catalog,
            &cut,
            &known,
            |_| Some(&drained),
            network,
            MigrationStep::Retire,
            6,
            [6; 32],
        )
        .unwrap();
        let retired = end.apply(&cut, &known).unwrap().selection;
        for (selection, height) in [(&cut, 4), (&retired, 6)] {
            check_successor_replay(selection, &known, height);
        }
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

    fn check_successor_replay(selection: &RootSelectionV1, known: &Definitions, height: u64) {
        use crate::{
            execution_attempt::ExecutionAttemptError::{Deferred, Rejected},
            runtime::layout_upgrade::{MigrationError, Row},
        };
        use iroha_data_model::{
            bridge::SccpNetworkV1,
            isi::{layout_successors::Successor, sccp::RecordSccpMessage},
        };
        use norito::{codec::encode_bare_with_layout, core::WireLayout};

        let replay = SuccessorReplay::bind(selection, known, network(), height).unwrap();
        let wire = RecordSccpMessage::SUCCESSOR_ID;
        let binding = selection
            .bindings
            .iter()
            .find(|b| b.wire_id == wire)
            .unwrap();
        let payload = norito::encode_canonical(&RecordSccpMessage {
            network: SccpNetworkV1::TonTestnetKusd,
            expected_revision: 1,
            amount: 1_u32.into(),
            recipient: vec![7; 32],
        })
        .unwrap();
        let inspect = |interface, owner, id: &str, frame: &[u8]| {
            replay.check_instruction(interface, owner, id, frame)
        };
        let (i, owner) = (binding.interface, binding.implementation);
        inspect(i, owner, wire, &payload).unwrap();
        let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
        assert!(matches!(
            norito::with_decode_limits_scope(limits, || inspect(i, owner, wire, &payload)),
            Err(Deferred(_))
        ));
        assert!(matches!(
            inspect(i, owner, wire, &payload[1..]),
            Err(Rejected(_))
        ));
        assert!(matches!(inspect(i, i, wire, &payload), Err(Rejected(_))));
        assert!(matches!(
            inspect(owner, owner, wire, &payload),
            Err(Rejected(_))
        ));
        assert!(matches!(
            inspect(
                i,
                owner,
                "iroha.instruction.v1::sccp::RecordSccpMessage",
                &payload
            ),
            Err(Rejected(_))
        ));

        let catalog = release_catalog().unwrap();
        let table = super::super::table("world.sccp_pending_counts").unwrap();
        let (from, target, _) =
            storage_program(catalog, selection.services_profile, table).unwrap();
        let to = target.id().unwrap();
        let key = encode_bare_with_layout(&(SccpNetworkV1::TonTestnet, 1_u32), WireLayout::Compact)
            .unwrap();
        let value = encode_bare_with_layout(&(1_u64, 2_u64), WireLayout::Compact).unwrap();
        let row = Row {
            key: &key,
            value: &value,
        };
        replay.check_migrated_row(from, row, to, row).unwrap();
        let last_key =
            encode_bare_with_layout(&(SccpNetworkV1::TonTestnet, 256_u32), WireLayout::Compact)
                .unwrap();
        let last = Row {
            key: &last_key,
            ..row
        };
        let rows = [row, last];
        replay.check_migrated_table(from, [], to, []).unwrap();
        replay.check_migrated_table(from, rows, to, rows).unwrap();
        for bad in [[last, row], [row, row]] {
            assert_eq!(
                replay.check_migrated_table(from, bad, to, bad),
                Err(MigrationError::InvalidOrder)
            );
        }
        assert_eq!(
            replay.check_migrated_table(from, rows, to, [row]),
            Err(MigrationError::InvalidTarget)
        );
        assert_eq!(
            replay.check_migrated_table(from, [row], to, rows),
            Err(MigrationError::InvalidTarget)
        );
        for (a, b) in [(to, to), (from, from), (to, from)] {
            assert_eq!(
                replay.check_migrated_table(a, [], b, []),
                Err(MigrationError::UnknownTable)
            );
            assert_eq!(
                replay.check_migrated_row(a, row, b, row),
                Err(MigrationError::UnknownTable)
            );
        }
        for altered in [
            Row {
                key: &key[1..],
                ..row
            },
            Row {
                value: &value[1..],
                ..row
            },
        ] {
            assert_eq!(
                replay.check_migrated_row(from, row, to, altered),
                Err(MigrationError::InvalidTarget)
            );
        }
    }

    #[test]
    fn governed_cutover_keeps_timed_ovn_closed_after_anonymous_activation() {
        use crate::runtime::{blocking_restriction, catalog::additions};
        let catalog = release_catalog().unwrap();
        let mut known = catalog.definitions.clone();
        let network = network();
        let mut current = catalog.baseline.clone();
        for (height, addition) in [
            (1, additions::PARLIAMENT_ANONYMOUS),
            (2, additions::RUNTIME_LIFECYCLE),
        ] {
            let activated = catalog
                .activation(addition.module, &current, &known, network, height, [1; 32])
                .unwrap()
                .apply(&current, &known)
                .unwrap();
            known.extend(activated.published);
            current = activated.selection;
        }
        let start = build(
            catalog,
            &current,
            &known,
            |_| None,
            network,
            MigrationStep::Start,
            3,
            [2; 32],
        )
        .unwrap();
        let applied = start.apply(&current, &known).unwrap();
        known.extend(applied.published);
        let copying = applied.selection;
        let complete = MigrationRecordV1 {
            status: MigrationStatusV1::Complete(3),
            stages: 1,
            ..MigrationRecordV1::started(3)
        };
        let pair = LAYOUTS
            .iter()
            .find(|p| TIMED_OVN_ADMISSION_WIRE_IDS.contains(&p.installed))
            .unwrap();
        let creator = copying
            .bindings
            .iter()
            .find(|b| b.wire_id == pair.installed)
            .unwrap()
            .interface;
        let submit = copying
            .bindings
            .iter()
            .find(|b| b.wire_id == TIMED_OVN_ADMISSION_WIRE_IDS[1])
            .unwrap()
            .interface;
        let mut bad = known.clone();
        let Definition::Interface(contract) = bad.get_mut(&creator).unwrap() else {
            panic!("installed interface");
        };
        contract.contract_statement[0] ^= 1;
        copying.check_closure(&bad).unwrap();
        let cut = |root: &RootSelectionV1, published: &Definitions| {
            build(
                catalog,
                root,
                published,
                |_| Some(&complete),
                network,
                MigrationStep::CutOver,
                4,
                [3; 32],
            )
        };
        assert!(cut(&copying, &bad).is_err());
        for removed in [creator, submit] {
            let mut open = copying.clone();
            open.restrictions.retain(|r| r.definition != removed);
            assert!(cut(&open, &known).is_err());
        }
        for kind in [
            RestrictionKindV1::AdmissionClosed,
            RestrictionKindV1::CompletionOnly,
            RestrictionKindV1::Disabled,
        ] {
            let mut predecessor = copying.clone();
            predecessor
                .restrictions
                .iter_mut()
                .find(|r| r.definition == creator)
                .unwrap()
                .restriction = kind.at(1);
            let applied = cut(&predecessor, &known)
                .unwrap()
                .apply(&predecessor, &known)
                .unwrap();
            let next = applied.selection;
            let successor = next
                .bindings
                .iter()
                .find(|b| b.wire_id == pair.successor)
                .unwrap();
            assert_eq!(
                blocking_restriction(&next, &successor.interface, 4),
                Some(kind.at(4))
            );
            assert_eq!(
                blocking_restriction(&next, &submit, 4),
                blocking_restriction(&copying, &submit, 3)
            );
            assert!(next.active.binary_search(&creator).is_err());
            let mut published = known.clone();
            published.extend(applied.published);
            SuccessorReplay::bind(&next, &published, network, 4).unwrap();
            assert!(catalog.unsupported(&next).is_some());
        }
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
