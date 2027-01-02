//! Admission, installation, publication and restore share the casting guarantees of §3.6 and §3.10.
//! Read the proposed global budgets at their actual cadence. Each live attempt reserves
//! one slot across both juries, even before either of its boards exists.

use iroha_data_model::{
    governance::anonymous_ballot::BallotCapacityCommitmentV1,
    parameter::{
        Parameters, ParliamentBallotParametersV1,
        system::BLOCK_PAYLOAD_NON_TRANSACTION_RESERVE_BYTES,
    },
    runtime::definition::RootSelectionV1,
};
use mv::storage::StorageReadOnly;

use super::world_pass::{AnonymousPassWorldErrorV1 as PassError, committed_ballot_parameters};
use crate::state::{StateStorageAdmissionError, WorldReadOnly};

/// Until installation a root without an explicit policy need not reserve any ballot
/// slots. Check the actual activation cut, including changes made during notice.
/// Only a completed policy check can lapse the change. A local refusal aborts the
/// disposable block-start overlay, leaving the same scheduled row for retry.
pub(crate) fn installation_lapse(
    world: &impl WorldReadOnly,
    current: &RootSelectionV1,
    successor: &RootSelectionV1,
    height: u64,
) -> Result<Option<&'static str>, StateStorageAdmissionError> {
    let unsupported = |reason| StateStorageAdmissionError::UnsupportedRuntime { height, reason };
    let installs_parliament = !crate::runtime::parliament_anonymous_installed(current)
        .map_err(unsupported)?
        && crate::runtime::parliament_anonymous_installed(successor).map_err(unsupported)?;
    let enables_polls = |root| {
        crate::runtime::application_polls_enabled(root)
            .map_err(|error| unsupported(error.to_string()))
    };
    if !installs_parliament && (enables_polls(current)? || !enables_polls(successor)?) {
        return Ok(None);
    }
    match validated_parameters(world) {
        Ok(_) => Ok(None),
        Err(PassError::Policy(reason)) => Ok(Some(reason)),
        Err(PassError::Execution(original)) => match original.decode_refusal() {
            Some(refusal) => Err(StateStorageAdmissionError::RuntimeSupportDecode(
                refusal.clone(),
            )),
            None => Err(unsupported(original.to_string())),
        },
        Err(PassError::Storage(original)) => Err(original),
        Err(other) => Err(unsupported(other.to_string())),
    }
}

/// Check the current policy against the same obligations as a proposed successor.
pub(crate) fn validated_parameters(
    world: &(impl WorldReadOnly + ?Sized),
) -> Result<ParliamentBallotParametersV1, PassError> {
    let next = world
        .consensus_schedule()
        .entries()
        .get(1)
        .map(|slot| slot.params().max_block_bytes);
    validated_successor(world, world.parameters(), next)
}

/// Validate the prepared graph before publication. The due index is bounded by the
/// admission ceiling and reconstructed from the attempt tables before restore uses it.
pub(crate) fn validated_successor(
    world: &(impl WorldReadOnly + ?Sized),
    successor: &Parameters,
    next_block_bytes: Option<u32>,
) -> Result<ParliamentBallotParametersV1, PassError> {
    let ballot = committed_ballot_parameters(successor)?;
    let cadence = successor.sumeragi().block_cadence_ms.get();
    ballot.validate(cadence).map_err(|_| {
        PassError::Policy("insufficient Parliament casting capacity at this cadence")
    })?;
    if super::qualification::qualified_record()
        .is_some_and(|record| !record.parameter_bounds.contains(&ballot))
    {
        return Err(PassError::Policy(
            "ballot policy exceeds the qualified envelope",
        ));
    }
    let due = world.parliament_anonymous_due();
    if due.len() > usize::from(ballot.max_nonterminal_attempts) {
        return Err(PassError::Policy(
            "ballot cap is below the number of live attempts",
        ));
    }
    let next = BallotCapacityCommitmentV1::from_parameters(&ballot, cadence);
    let block = successor.block();
    let output = block.execution_output();
    // The signed source and output policies have already passed structural admission.
    // A failure to measure their canonical terminal ceilings is local, never a vote.
    let inputs = block
        .fastpq_source()
        .maximum_network_inputs(output)
        .map_err(|_| {
            PassError::Execution(ivm::error::ExecutionDeferral::LocalInvariantViolation.into())
        })?;
    if u64::from(next.reserved_ballot_slots_per_block)
        > block.max_transactions().get().min(u64::from(inputs))
    {
        return Err(PassError::Policy(
            "Parliament ballot reservations exceed the effective input cap",
        ));
    }
    // The current graph governs h+2, while the previously scheduled h+1 remains
    // effective. The signed genesis graph itself establishes both successor slots.
    // Resource coherence authenticates the schedule separately on publication and restore.
    let bytes = successor.sumeragi().max_block_bytes.get();
    for cap in std::iter::once(bytes).chain(next_block_bytes) {
        if next.reserved_ballot_wire_bytes_per_block
            > u64::from(cap.saturating_sub(BLOCK_PAYLOAD_NON_TRANSACTION_RESERVE_BYTES))
            || output.validate_block_bytes(cap).is_err()
        {
            return Err(PassError::Policy(
                "Parliament ballot reservations exceed the effective wire cap",
            ));
        }
    }
    let attempts = world.parliament_anonymous_attempts();
    for (id, _) in due.iter() {
        let attempt = attempts
            .get(id)
            .filter(|attempt| !attempt.is_terminal())
            .ok_or(PassError::World(
                "a reserved Parliament attempt is missing or terminal",
            ))?;
        let Some(binding) = &attempt.policy().binding else {
            continue;
        };
        let held = &binding.capacity_commitment;
        if next.block_cadence_ms != held.block_cadence_ms
            || next.max_verification_reservations_per_block
                < held.max_verification_reservations_per_block
            || next.max_verifier_input_bytes_per_block < held.max_verifier_input_bytes_per_block
        {
            return Err(PassError::Policy(
                "a live Parliament ballot would lose its reserved capacity",
            ));
        }
        // A higher K may fit the new window while overbooking a shorter frozen window.
        next.validate(binding.casting_window_ms).map_err(|_| {
            PassError::Policy("a frozen Parliament casting window cannot serve the proposed cap")
        })?;
    }
    Ok(ballot)
}
