//! Recompute the installed or governed owner of each retained envelope and leaf.
//! This verifies a selection's codecs, never the authenticity of the supplied cut.

use super::*;
use crate::{
    execution_attempt::canonical_decode_attempt_error,
    runtime::{
        blocking_restriction,
        layout_upgrade::{MigrationError, Row},
        migration::MigrationResult,
    },
};

type SelectedTables = BTreeMap<DefinitionId, (DefinitionId, &'static Table)>;

/// Inspect the exact successor layouts selected by a caller-authenticated root.
/// This is a read-only replay tool. It grants neither activation nor execution
/// support, proves no membership and cannot validate a signature or a vote.
pub struct SuccessorReplay<'view> {
    selection: &'view RootSelectionV1,
    network: NetworkId,
    tables: SelectedTables,
}

impl<'view> SuccessorReplay<'view> {
    /// Bind the post-cutover instruction and storage identities once for a cut.
    /// Use a different binding for the undo cut. The caller authenticates the
    /// selection, published definitions, network and height together.
    ///
    /// # Errors
    /// Reject incomplete, substituted or mixed owner families, including a
    /// staging selection where the new rows are not yet authoritative.
    pub fn bind(
        selection: &'view RootSelectionV1,
        published: &impl DefinitionLookup,
        network: NetworkId,
        height: u64,
    ) -> Result<Self, CatalogError> {
        if !migration::lifecycle_installed(selection) {
            return Err(fail("migration lifecycle is not installed"));
        }
        let tables = check_selection(
            release_catalog()?,
            selection,
            published,
            MigrationStep::Retire,
            height,
        )?;
        Ok(Self {
            selection,
            network,
            tables,
        })
    }

    /// Check the canonical payload of a retained envelope under its original
    /// selected binding. No fallback to the installed grammar is possible.
    /// This checks framing only. Execution must still resolve restrictions,
    /// credentials and obligations at the original position.
    ///
    /// # Errors
    /// Reject the wrong interface, owner, wire or grammar. Local refusal keeps
    /// its retry carrier.
    pub fn check_instruction(
        &self,
        interface: DefinitionId,
        implementation: DefinitionId,
        wire: &str,
        frame: &[u8],
    ) -> MigrationResult<()> {
        let pair = LAYOUTS
            .iter()
            .find(|pair| pair.successor == wire)
            .ok_or("not a governed successor wire")?;
        let bindings = &self.selection.bindings;
        let index = bindings
            .binary_search_by(|binding| binding.wire_id.as_str().cmp(wire))
            .map_err(|_| "successor wire is not bound")?;
        if bindings[index].interface != interface
            || bindings[index].implementation != implementation
        {
            return Err("successor binding mismatch".into());
        }
        norito::core::classify_decode_attempt(|| pair.validate(wire, frame))
            .map_err(|error| canonical_decode_attempt_error(error, |cause| cause.to_string()))
    }

    /// Replay a copy or mirror against the exact pair of compact snapshot
    /// leaves. Inspect the source cut at copy time, before any later mutation.
    ///
    /// # Errors
    /// Reject an unrelated storage identity, altered key or changed value.
    /// Preserve drain requirements and local resource refusals.
    pub fn check_migrated_row(
        &self,
        from: DefinitionId,
        source: Row<'_>,
        to: DefinitionId,
        target: Row<'_>,
    ) -> Result<(), MigrationError> {
        self.check_migrated_table(from, [source], to, [target])
    }

    /// Replay ordered, authenticated snapshot ranges at the cutover boundary,
    /// after the last mirrored write and before any successor writes or drains.
    /// The caller proves range coverage. This checks equality of the supplied
    /// ranges in one pass with no accumulated row or key collection.
    ///
    /// # Errors
    /// Reject the wrong source or destination even for an empty range. Reject
    /// duplicated, unordered, missing or extra rows and any failed projection.
    pub fn check_migrated_table<'source, 'target>(
        &self,
        from: DefinitionId,
        sources: impl IntoIterator<Item = Row<'source>>,
        to: DefinitionId,
        targets: impl IntoIterator<Item = Row<'target>>,
    ) -> Result<(), MigrationError> {
        let &(original, table) = self.tables.get(&to).ok_or(MigrationError::UnknownTable)?;
        if original != from {
            return Err(MigrationError::UnknownTable);
        }
        let mut targets = targets.into_iter();
        let mut previous = None;
        for source in sources {
            if let Some(key) = previous
                && !(table.compare)(key, source.key)?.is_lt()
            {
                return Err(MigrationError::InvalidOrder);
            }
            let target = targets.next().ok_or(MigrationError::InvalidTarget)?;
            if source.key != target.key
                || (table.transform)(&self.network, table.source, source.key, source.value)?
                    != target.value
            {
                return Err(MigrationError::InvalidTarget);
            }
            previous = Some(source.key);
        }
        if targets.next().is_some() {
            return Err(MigrationError::InvalidTarget);
        }
        Ok(())
    }
}

// A closed graph is necessary but does not bind a substituted descriptor to
// the bytes of its compiled identity. Recompute every non-catalog publication
// selected by the candidate, including native owners without direct bindings.
pub(super) fn check_selection(
    catalog: &ReleaseCatalog,
    current: &RootSelectionV1,
    published: &impl DefinitionLookup,
    step: MigrationStep,
    height: u64,
) -> Result<SelectedTables, CatalogError> {
    current.check_closure(published)?;
    let after = step == MigrationStep::Retire;
    let mut expected = Definitions::new();
    let mut tables = BTreeMap::new();
    let mut storage = Replacements::new();
    let mut interfaces = Replacements::new();
    let mut draining = None;
    let mut cutover = None;
    for table in TABLES {
        let (from, destination, program) =
            storage_program(catalog, current.services_profile, table)?;
        let installed = current.installed_storage.binary_search(&from).is_ok();
        if (!after && !installed)
            || draining
                .replace(installed)
                .is_some_and(|before| installed != before)
            || published.definition(&from) != catalog.definitions.get(&from)
        {
            return Err(fail("inconsistent installed storage cohort"));
        }
        if step == MigrationStep::Start {
            continue;
        }
        let to = declare(&mut expected, destination)?;
        let migration = program.id()?;
        if current.installed_storage.binary_search(&to).is_err()
            || current.active.binary_search(&migration).is_ok() != installed
        {
            return Err(fail("inconsistent successor storage cohort"));
        }
        if installed {
            declare(&mut expected, program)?;
            if after {
                let Some(RestrictionV1::CompletionOnly(at)) =
                    blocking_restriction(current, &migration, height)
                else {
                    return Err(fail("missing cutover restriction"));
                };
                if cutover.replace(at).is_some_and(|first| at != first) {
                    return Err(fail("migration cohort did not cut over together"));
                }
            }
        }
        storage.insert(from, to);
        tables.insert(to, (from, table));
    }
    for pair in LAYOUTS {
        let (source, target) = target_interface(catalog, pair)?;
        let (wire, inactive, interface) = if after {
            let target = declare(&mut expected, target)?;
            interfaces.insert(source, target);
            (pair.successor, pair.installed, target)
        } else {
            (pair.installed, pair.successor, source)
        };
        if published.definition(&source) != catalog.definitions.get(&source)
            || current.bindings.iter().any(|b| b.wire_id == inactive)
            || !current
                .bindings
                .iter()
                .any(|b| b.wire_id == wire && b.interface == interface)
        {
            return Err(fail(format!("unexpected selected layout for {wire}")));
        }
    }
    if after {
        for (&id, descriptor) in &catalog.definitions {
            if let Definition::Implementation(owner) = descriptor
                && owner.services_profile == current.services_profile
                && matches!(owner.code, ImplementationCodeV1::Native { .. })
                && published.definition(&id) == Some(descriptor)
                && let Some(target) = target_owner(id, owner, &storage, &interfaces)?
            {
                if current.active.binary_search(&id).is_ok() {
                    return Err(fail("a predecessor owner survived cutover"));
                }
                declare(&mut expected, target)?;
            }
        }
    }
    for id in [
        &current.kernel,
        &current.commitment_profile,
        &current.services_profile,
    ]
    .into_iter()
    .chain(&current.active)
    .chain(&current.installed_storage)
    {
        let descriptor = expected.get(id).or_else(|| catalog.definitions.get(id));
        if descriptor.is_none() || descriptor != published.definition(id) {
            return Err(fail(format!("unrecognized selected descriptor {id}")));
        }
    }
    if catalog
        .world_storage
        .get("world.parliament_anonymous_attempts")
        .is_some_and(|id| current.installed_storage.binary_search(id).is_ok())
    {
        for installed in TIMED_OVN_ADMISSION_WIRE_IDS {
            let wire = LAYOUTS
                .iter()
                .find(|p| after && p.installed == installed)
                .map_or(installed, |p| p.successor);
            if current.bindings.iter().any(|b| {
                b.wire_id == wire && blocking_restriction(current, &b.interface, height).is_none()
            }) {
                return Err(fail(
                    "anonymous Parliament requires closed timed-OVN admission",
                ));
            }
        }
    }
    Ok(tables)
}
