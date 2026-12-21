//! Verify the exact migration prefix before either snapshot generation can serve game rows.

use super::*;
use crate::runtime::stock_replay;
use iroha_data_model::runtime::obligation::MigrationStatusV1;

pub(super) fn validate(cut: &impl WorldReadOnly, field: &str) -> Result<(), StateRestoreError> {
    let invalid = |reason: &str| {
        StateRestoreError::Serialization(json::Error::InvalidField {
            field: field.to_owned(),
            message: reason.to_owned(),
        })
    };
    let selection = cut.runtime_selection();
    let selected = stock_replay::selected(selection);
    let source = cut.game_sessions();
    let successor = cut.replay_game_sessions();
    let stock = iroha_data_model::game::stock_replay_profile_id_v1();
    for (id, row) in source.iter() {
        if id != &row.session_id
            || row.profile_id != row.manifest.profile_id
            || row.profile_id == stock
        {
            return Err(invalid(
                "invalid original session or Stock replay in the original table",
            ));
        }
    }
    let catalog = crate::runtime::release_catalog().map_err(StateRestoreError::RuntimeCatalog)?;
    let (migration, descriptor) =
        match catalog.migration_definition(stock_replay::MIGRATION, selection) {
            Ok(entry) => entry,
            // Releases without the migration still read their original game rows.
            Err(_) if !selected && successor.is_empty() => return Ok(()),
            Err(error) => return Err(StateRestoreError::RuntimeCatalog(error)),
        };
    if catalog.unsupported_stock(selection).is_some() {
        return Err(invalid("unsupported game session selection"));
    }
    let installed = |id| selection.installed_storage.binary_search(id).is_ok();
    let active = selection.active.binary_search(&migration).is_ok();
    let source_installed = descriptor.from.iter().all(installed);
    let record = if selected && !source_installed {
        // Retirement ends the migration's services dependency. A later services
        // upgrade must still see the unique completed record under its original ID.
        let mut history = cut.runtime_migrations().iter().filter(|(id, _)| {
            catalog
                .migration(id)
                .is_some_and(|code| code.module == stock_replay::MIGRATION)
        });
        let record = history.next().map(|(_, record)| record);
        if history.next().is_some() {
            return Err(invalid("multiple game session migration records"));
        }
        record
    } else {
        cut.runtime_migrations().get(&migration)
    };
    let Some(record) = record else {
        if active || selected || !successor.is_empty() {
            return Err(invalid(
                "game session migration is missing its committed record",
            ));
        }
        return Ok(());
    };
    let cursor = stock_replay::after(&record.cursor).map_err(|error| match error {
        crate::execution_attempt::ExecutionAttemptError::Rejected(_) => {
            invalid("invalid game session migration cursor")
        }
        crate::execution_attempt::ExecutionAttemptError::Deferred(original) => {
            StateRestoreError::ExecutionDeferred(original)
        }
    })?;
    let drained = matches!(record.status, MigrationStatusV1::Drained(_));
    if !descriptor.to.iter().all(installed)
        || (!drained && (!active || !source_installed))
        || (drained && !source.is_empty())
        || (selected && (!record.staged() || record.barrier_holds()))
        || (!selected && !record.barrier_holds())
    {
        return Err(invalid(
            "game session migration status disagrees with selection or storage",
        ));
    }
    if selected {
        // Readers and writers have moved. Old rows can now lag the successor until
        // drained, but their immutable identities must still refer to those sessions.
        for (id, old) in source.iter() {
            if successor.get(id).is_none_or(|new| {
                new.session_id != *id
                    || new.network_id != old.network_id
                    || new.custody != old.custody
                    || new.asset_definition != old.asset_definition
                    || new.manifest_hash != old.manifest_hash
                    || new.stake != old.stake
                    || new.payout_scale != old.payout_scale
            }) {
                return Err(invalid(
                    "draining game session lacks its exact successor identity",
                ));
            }
        }
        return Ok(());
    }

    // The barrier covers the entire table after Complete, including keys written
    // beyond the final cursor. A paused or faulted stage still owns its exact prefix.
    let mut copies = successor.iter();
    for (id, old) in source.iter() {
        if !record.staged() && cursor.as_ref().is_none_or(|last| id > last) {
            break;
        }
        if copies
            .next()
            .is_none_or(|(key, new)| key != id || !new.matches_predecessor(old))
        {
            return Err(invalid("staged game session differs from its original row"));
        }
    }
    if copies.next().is_some() {
        return Err(invalid(
            "staged game session lies outside the committed prefix",
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "deserialize_world_game_session_tests.rs"]
mod tests;
