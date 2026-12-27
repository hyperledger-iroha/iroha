//! Selected destination reservations and source exports retain their original completion graphs.

use iroha_crypto::Hash;
use iroha_data_model::{
    game_partition::{GAME_PARTITION_MAX_RECEIPTS, GAME_PARTITION_MAX_UNITS, GamePartitionStateV1},
    isi::{InstructionBox, error::InstructionExecutionError as Error, game_partition::*},
    runtime::{
        definition::{DefinitionLookup, RootSelectionV1},
        native_game::{
            NativeGameRoleV1 as Role, NativeGameTransferV1 as Record, SERVICE, SERVICE_CLOSURE,
        },
        obligation::CompletionCaptureV1,
    },
};
use mv::storage::StorageReadOnly as _;

use super::{change_set::PublishedDefinitions, execution::NativeExecution, obligations::Step};
use crate::state::{StateTransaction, WorldReadOnly, WorldTransaction};

fn refused(reason: impl core::fmt::Display) -> Error {
    Error::InvariantViolation(format!("native game capture: {reason}").into())
}

/// Whether this root selects the immutable reservation and final-ACK service.
pub(crate) fn enabled(selection: &RootSelectionV1) -> Result<bool, String> {
    // Only the release constant is immutable. Resolve the selected profile on every call.
    static REFERENCE: std::sync::LazyLock<[u8; 32]> =
        std::sync::LazyLock::new(|| Hash::new(SERVICE_CLOSURE).into());
    super::release_catalog()
        .map_err(|error| error.to_string())?
        .service_enabled(selection.services_profile, SERVICE, *REFERENCE)
        .map_err(|error| error.to_string())
}

fn wires(role: Role) -> Vec<String> {
    let mut wires = match role {
        Role::Destination => vec![
            ImportReservedGameUnitV1::WIRE_ID.into(),
            CancelReservedGameUnitImportV1::WIRE_ID.into(),
        ],
        Role::Source => vec![
            ExportReservedGameUnitV1::WIRE_ID.into(),
            CancelGameUnitExportRequestV1::WIRE_ID.into(),
            AcknowledgeGameUnitImportV1::WIRE_ID.into(),
        ],
    };
    wires.sort();
    wires
}

fn validate_capture(role: Role, capture: &CompletionCaptureV1) -> Result<(), Error> {
    capture.validate().map_err(refused)?;
    let mut expected = wires(role);
    expected.sort();
    if !capture.host_profiles.is_empty()
        || !capture
            .terminal_effects()
            .eq(expected.iter().map(String::as_str))
    {
        return Err(refused(
            "native transfer capture differs from its exact role closure",
        ));
    }
    Ok(())
}

fn ensure_execution(
    world: &WorldTransaction<'_, '_>,
    capture: &CompletionCaptureV1,
) -> Result<(), Error> {
    let lookup = PublishedDefinitions(&world.runtime_definitions);
    let expected = capture
        .execution_selection(world.runtime_selection.canonical(), &lookup)
        .map_err(refused)?;
    if let Some(reason) = capture
        .broken_by(&expected, world.runtime_selection.get(), &lookup)
        .map_err(refused)?
    {
        return Err(refused(reason));
    }
    Ok(())
}

/// Prepare native-only custody before either capacity reservation or irreversible source removal.
pub(crate) fn prepare(
    tx: &StateTransaction<'_, '_>,
    role: Role,
) -> Result<CompletionCaptureV1, Error> {
    if !enabled(tx.world.runtime_selection.canonical()).map_err(refused)? {
        return Err(refused(
            "destination-reserved transfer service is not selected",
        ));
    }
    let opening_wire = match role {
        Role::Source => RequestGameUnitExportV1::WIRE_ID,
        Role::Destination => ReserveGameUnitImportV1::WIRE_ID,
    };
    let canonical = tx.world.runtime_selection.canonical();
    let binding = canonical
        .bindings
        .iter()
        .find(|binding| binding.wire_id == opening_wire)
        .ok_or_else(|| refused("native game opening is not selected"))?;
    for id in [binding.interface, binding.implementation] {
        if let Some(restriction) = super::blocking_restriction(canonical, &id, tx.block_height()) {
            return Err(
                iroha_data_model::runtime::lifecycle::RuntimeRejectionV1::DefinitionRestricted {
                    definition: id,
                    restriction,
                }
                .into(),
            );
        }
    }
    let definitions = PublishedDefinitions(&tx.world.runtime_definitions);
    let mut native_selection = canonical.clone();
    native_selection.active.retain(|id| {
        !matches!(
            definitions.definition(id),
            Some(iroha_data_model::runtime::definition::DefinitionDescriptorV1::HostProfile(_))
        )
    });
    let capture = CompletionCaptureV1::capture(
        &native_selection,
        &definitions,
        &wires(role),
        tx.block_height(),
    )
    .map_err(refused)?;
    // Reservation, proof validation and ACK perform no contract calls. Retaining unrelated
    // host profiles would give this native completion authority it does not need.
    validate_capture(role, &capture)?;
    ensure_execution(&tx.world, &capture)?;
    Ok(capture)
}

/// Verify the native handler is running the exact original completion before any writes.
pub(crate) fn guard(tx: &StateTransaction<'_, '_>, row: &Record) -> Result<(), Error> {
    row.validate_shape().map_err(refused)?;
    let capture = row
        .capture
        .as_ref()
        .ok_or_else(|| refused("transfer has already completed"))?;
    validate_capture(row.role, capture)?;
    ensure_execution(&tx.world, capture)
}

/// Select an admitted reservation/import or source ACK before current-binding authorization.
pub(crate) fn prepare_execution(
    tx: &StateTransaction<'_, '_>,
    instruction: &InstructionBox,
) -> Result<Option<NativeExecution>, Error> {
    if !enabled(tx.world.runtime_selection.canonical()).map_err(refused)? {
        return Ok(None);
    }
    let (id, role) = if let Some(import) = instruction
        .as_any()
        .downcast_ref::<ImportReservedGameUnitV1>()
    {
        (
            import.proof.record.reservation.transfer_id(),
            Role::Destination,
        )
    } else if let Some(ack) = instruction
        .as_any()
        .downcast_ref::<AcknowledgeGameUnitImportV1>()
    {
        (ack.proof.record.transfer_id, Role::Source)
    } else if let Some(export) = instruction
        .as_any()
        .downcast_ref::<ExportReservedGameUnitV1>()
    {
        (export.proof.record.transfer_id(), Role::Source)
    } else if let Some(cancel) = instruction
        .as_any()
        .downcast_ref::<CancelGameUnitExportRequestV1>()
    {
        (cancel.transfer_id, Role::Source)
    } else if let Some(cancel) = instruction
        .as_any()
        .downcast_ref::<CancelReservedGameUnitImportV1>()
    {
        (cancel.proof.record.intent.transfer_id(), Role::Destination)
    } else {
        return Ok(None);
    };
    let Some(row) = tx.world.runtime_game_transfers.get(&id) else {
        return Ok(None);
    };
    row.validate_shape().map_err(refused)?;
    if row.role != role {
        return Err(refused("completion addresses the other root's custody"));
    }
    if let Some(capture) = &row.capture {
        validate_capture(row.role, capture)?;
    }
    Ok(row.capture.as_ref().map(|capture| NativeExecution {
        capture: capture.clone(),
        step: if instruction.as_any().is::<ExportReservedGameUnitV1>() {
            Step::Continue
        } else {
            Step::Complete
        },
    }))
}

/// Existing destinations reserve both active-unit and identity capacity until actual import.
/// Every selected partition mutation must preserve those commitments.
pub(crate) fn check_partition_capacity(
    world: &impl WorldReadOnly,
    candidate: &GamePartitionStateV1,
) -> Result<(), Error> {
    check_capacity_after(world, candidate, None)
}

/// Check a prepared partition after the exact original row completes its reserved step.
pub(crate) fn check_capacity_after(
    world: &impl WorldReadOnly,
    candidate: &GamePartitionStateV1,
    completing: Option<Hash>,
) -> Result<(), Error> {
    if !enabled(world.runtime_selection()).map_err(refused)? {
        return Ok(());
    }
    let reservations: Vec<_> = world
        .runtime_game_transfers()
        .iter()
        .filter(|(id, row)| {
            row.role == Role::Destination
                && row.capture.is_some()
                && row.intent.world_id == candidate.world_id
                && completing != Some(**id)
        })
        .map(|(_, row)| &row.intent.unit)
        .collect();
    if candidate.imported.len() + reservations.len() > GAME_PARTITION_MAX_RECEIPTS {
        return Err(refused(
            "import receipt capacity is held by original reservations",
        ));
    }
    if candidate.units.len() + reservations.len() > GAME_PARTITION_MAX_UNITS {
        return Err(refused(
            "active capacity is held by original import reservations",
        ));
    }
    let unknown = reservations
        .iter()
        .filter(|unit| {
            !candidate
                .known_units
                .iter()
                .any(|known| known.unit_id == unit.unit_id)
        })
        .count();
    if candidate.known_units.len() + unknown > GAME_PARTITION_MAX_RECEIPTS {
        return Err(refused(
            "identity capacity is held by original import reservations",
        ));
    }
    let source_requests = world
        .runtime_game_transfers()
        .iter()
        .filter(|(id, row)| {
            row.role == Role::Source
                && row.capture.is_some()
                && row.export.is_none()
                && row.intent.world_id == candidate.world_id
                && completing != Some(**id)
        })
        .count();
    if candidate.exports.len() + source_requests > GAME_PARTITION_MAX_RECEIPTS {
        return Err(refused(
            "source receipt capacity is held by original export requests",
        ));
    }
    Ok(())
}

/// An admitted source request locks only its original unexported unit, never a later return.
pub(crate) fn ensure_unlocked(
    world: &impl WorldReadOnly,
    world_id: Hash,
    unit_id: Hash,
) -> Result<(), Error> {
    if world.runtime_game_transfers().iter().any(|(_, row)| {
        row.role == Role::Source
            && row.capture.is_some()
            && row.export.is_none()
            && row.intent.world_id == world_id
            && row.intent.unit.unit_id == unit_id
    }) {
        return Err(refused(
            "original unit is locked by an admitted export request",
        ));
    }
    Ok(())
}

/// Validate every selected custody row and its authentic local correspondence during restore.
pub(crate) fn validate_persistence(world: &impl WorldReadOnly) -> Result<(), Error> {
    let selected = enabled(world.runtime_selection()).map_err(refused)?;
    let mut counts = std::collections::BTreeMap::<Hash, usize>::new();
    let mut reservations = std::collections::BTreeSet::new();
    let mut source_locks = std::collections::BTreeSet::new();
    for (id, row) in world.runtime_game_transfers().iter() {
        if !selected {
            return Err(refused(
                "transfer custody exists without its selected service",
            ));
        }
        row.validate().map_err(refused)?;
        if *id != row.intent.transfer_id() {
            return Err(refused("transfer key differs from original reservation"));
        }
        let partition = world
            .game_partitions()
            .get(&row.intent.world_id)
            .ok_or_else(|| refused("transfer has no authoritative partition"))?;
        let r = &row.intent;
        let (local, remote) = match row.role {
            Role::Source => (r.source, r.destination),
            Role::Destination => (r.destination, r.source),
        };
        if local != partition.local_instance
            || r.kernel_hash != partition.kernel_hash
            || !partition
                .peers
                .iter()
                .any(|peer| peer.tracker.instance == remote)
        {
            return Err(refused(
                "transfer differs from local world, kernel or registered peer",
            ));
        }
        let count = counts.entry(r.world_id).or_default();
        *count += 1;
        if *count > GAME_PARTITION_MAX_RECEIPTS {
            return Err(refused("transfer proof retention bound"));
        }
        match row.role {
            Role::Source if row.export.is_some() => {
                let export = &row.export.as_ref().expect("validated source shape").export;
                if !partition.exports.contains(export) {
                    return Err(refused("source transfer lost its permanent tombstone"));
                }
            }
            Role::Source if row.capture.is_some() => {
                let mut prior = r.unit.clone();
                prior.sequence -= 1; // Intrinsic validation required a positive export sequence.
                if !source_locks.insert((r.world_id, r.unit.unit_id))
                    || !partition.units.contains(&prior)
                {
                    return Err(refused(
                        "admitted source request lost its exact original unit lock",
                    ));
                }
            }
            Role::Source => {} // Authenticated pre-export cancellation leaves a permanent identity.
            Role::Destination if row.capture.is_some() => {
                if !reservations.insert((r.world_id, r.unit.unit_id))
                    || partition
                        .units
                        .iter()
                        .any(|unit| unit.unit_id == r.unit.unit_id)
                    || partition.known_units.iter().any(|known| {
                        known.unit_id == r.unit.unit_id && known.sequence >= r.unit.sequence
                    })
                {
                    return Err(refused(
                        "pending reservation conflicts with original unit custody",
                    ));
                }
            }
            Role::Destination if row.acknowledgement.is_some() => {
                if !partition.imported.contains(
                    &row.export
                        .as_ref()
                        .expect("validated import shape")
                        .export
                        .receipt_id(),
                ) {
                    return Err(refused(
                        "completed reservation lost its permanent import receipt",
                    ));
                }
            }
            Role::Destination => {} // Exact certified source cancellation released the reservation.
        }
        if let Some(capture) = &row.capture {
            validate_capture(row.role, capture)?;
            capture
                .execution_selection(
                    world.runtime_selection(),
                    &PublishedDefinitions(world.runtime_definitions()),
                )
                .map_err(refused)?;
        }
    }
    for (_, partition) in world.game_partitions().iter() {
        check_partition_capacity(world, partition)?;
    }
    Ok(())
}

/// Original native closures of still-pending destinations and source acknowledgements.
pub(crate) fn live_captures(world: &WorldTransaction<'_, '_>) -> Vec<(CompletionCaptureV1, usize)> {
    let mut captures = std::collections::BTreeMap::new();
    for (_, row) in world.runtime_game_transfers.iter() {
        if let Some(capture) = &row.capture {
            *captures.entry(capture.clone()).or_default() += 1;
        }
    }
    captures.into_iter().collect()
}

/// Reject removing any completion context until the original certified terminal transition.
pub(crate) fn closure_gap(
    before: &RootSelectionV1,
    after: &RootSelectionV1,
    definitions: &impl DefinitionLookup,
    captures: &[(CompletionCaptureV1, usize)],
) -> Option<String> {
    captures.iter().find_map(|(capture, count)| {
        let context = match capture.execution_selection(after, definitions) {
            Ok(context) => context,
            Err(error) => return Some(format!("{count} pending native game transfers: {error}")),
        };
        match capture.broken_by(before, &context, definitions) {
            Ok(Some(error)) => Some(format!("{count} pending native game transfers: {error}")),
            Err(error) => Some(error.to_string()),
            Ok(None) => None,
        }
    })
}

/// Activation cannot adopt unproved old transfers; retirement cannot discard original custody.
pub(crate) fn check_transition(
    world: &impl WorldReadOnly,
    before: &RootSelectionV1,
    after: &RootSelectionV1,
) -> Result<(), String> {
    let before_enabled = enabled(before)?;
    let after_enabled = enabled(after)?;
    if before_enabled {
        validate_persistence(world).map_err(|error| error.to_string())?;
    }
    let catalog = super::release_catalog().map_err(|error| error.to_string())?;
    let storage = catalog
        .additions
        .iter()
        .find(|a| a.module == super::catalog::additions::NATIVE_GAME_CAPTURE.module)
        .and_then(|a| a.storage.get("world.runtime_game_transfers"));
    if let Some(storage) = storage {
        if after_enabled != after.installed_storage.binary_search(storage).is_ok() {
            return Err("native game service and transfer table must be selected together".into());
        }
    } else if before_enabled || after_enabled {
        return Err("native game service has no compiled transfer table".into());
    }
    if !before_enabled
        && after_enabled
        && world
            .game_partitions()
            .iter()
            .any(|(_, partition)| !partition.exports.is_empty() || !partition.imported.is_empty())
    {
        return Err(
            "native game activation cannot invent reservations for earlier transfers".into(),
        );
    }
    if before_enabled && !after_enabled && world.runtime_game_transfers().iter().next().is_some() {
        return Err(
            "native game transfer proof/tombstone storage remains authoritative after completion"
                .into(),
        );
    }
    for (_, row) in world.runtime_game_transfers().iter() {
        if let Some(capture) = &row.capture {
            let context = capture
                .execution_selection(after, &PublishedDefinitions(world.runtime_definitions()))
                .map_err(|error| error.to_string())?;
            if let Some(reason) = capture
                .broken_by(
                    before,
                    &context,
                    &PublishedDefinitions(world.runtime_definitions()),
                )
                .map_err(|error| error.to_string())?
            {
                return Err(reason);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_without_game_capture_does_not_block_unrelated_transitions() {
        crate::runtime::catalog::test_catalog::with_additions(&[], || {
            let world = crate::state::World::new();
            let view = world.view();
            let selection = view.runtime_selection();
            assert!(!enabled(selection).unwrap());
            assert_eq!(check_transition(&view, selection, selection), Ok(()));
        });
    }
}
