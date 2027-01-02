//! Shared progress carriers for committed scheduled Time outputs and SCCP due work.
//!
//! Heartbeat eligibility always borrows the original parent. Parliament's terms come from
//! their owner: its due predicate on a committed World (`parliament_iface::governance_due`),
//! or `governance_due_applied` of the pass a block actually ran.

use super::eligibility::{Current, EligibilityRead};
use crate::state::{StateTransaction, WorldReadOnly};
use iroha_crypto::Algorithm;
use iroha_data_model::{
    account::AccountId,
    isi::{chain::Keepalive, error::InstructionExecutionError},
    parameter::governance_clock::GovernanceClockParametersV1,
    transaction::{Executable, TransactionEntrypoint, TransactionPayload},
};

/// The Parliament due-work observation could not be made: the root selection or the
/// Parliament tables cannot be read as a due set. Never an empty due set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("Parliament G1–G3 due-work observation is unavailable")]
pub struct DueWorkUnavailable;

/// Read the shared policy for a nonmutating progress observation.
/// # Errors
/// An unreadable observation is unavailable. Consensus execution uses
/// `checked_clock_parameters` to retain the original retry owner.
pub fn clock_parameters(
    world: &(impl WorldReadOnly + ?Sized),
) -> Result<GovernanceClockParametersV1, &'static str> {
    checked_clock_parameters(world).map_err(|_| "governance clock policy is unavailable")
}

/// One canonical policy decoder for the shared cursor, latency and progress observations.
/// # Errors
/// Preserves the original local codec refusal. Only an absent policy uses the default.
pub(crate) fn checked_clock_parameters(
    world: &(impl WorldReadOnly + ?Sized),
) -> Result<
    GovernanceClockParametersV1,
    crate::execution_attempt::ExecutionAttemptError<InstructionExecutionError>,
> {
    let parameters = world.parameters();
    let policy: GovernanceClockParametersV1 = parameters
        .custom()
        .get(GovernanceClockParametersV1::parameter_id())
        .map(|parameter| {
            if parameter.id() != GovernanceClockParametersV1::parameter_id() {
                return Err(InstructionExecutionError::InvariantViolation(
                    "invalid governance clock identity".into(),
                )
                .into());
            }
            crate::runtime::change_set::anonymous::policy(parameter, 256)
        })
        .transpose()?
        .unwrap_or_default();
    #[cfg(all(test, sumeragi_core_mutation = "HC304"))]
    let policy = GovernanceClockParametersV1 {
        governance_block_start_work_units: 64,
        ..policy
    };
    policy
        .validate(
            parameters.sumeragi().max_clock_drift_ms(),
            parameters.sumeragi().block_cadence_ms.get(),
        )
        .map_err(|reason| InstructionExecutionError::InvariantViolation(reason.into()))?;
    Ok(policy)
}

/// The exact standalone shared carrier executable.
#[must_use]
pub fn is_standalone(executable: &Executable) -> bool {
    matches!(executable, Executable::Instructions(instructions)
        if matches!(instructions.as_ref(), [only] if only.as_any().is::<Keepalive>()))
}

/// Count all direct Keepalive instructions, including malformed mixed transactions.
pub(crate) fn count(executable: &Executable) -> usize {
    match executable {
        Executable::Instructions(instructions) => instructions
            .iter()
            .filter(|isi| isi.as_any().is::<Keepalive>())
            .count(),
        _ => 0,
    }
}

/// Borrow the exact signed payload of an executable Network source.
pub(crate) fn payload(input: &TransactionEntrypoint) -> Option<&TransactionPayload> {
    match input {
        TransactionEntrypoint::External(signed) => Some(signed.payload()),
        TransactionEntrypoint::SealedReveal(reveal) => Some(reveal.signed_transaction().payload()),
        TransactionEntrypoint::SealedCommitment(_) | TransactionEntrypoint::AnonymousBallot(_) => {
            None
        }
    }
}

/// K3/K5 signed shape: one Keepalive, an Ed25519 authority, canonical empty fee intent and
/// neither metadata nor attachments.
#[must_use]
pub fn valid_shape(payload: &TransactionPayload) -> bool {
    if cfg!(all(test, sumeragi_core_mutation = "HC279")) {
        return is_standalone(&payload.instructions);
    }
    is_standalone(&payload.instructions)
        && payload.authority.single_key_algorithm() == Ok(Algorithm::Ed25519)
        && payload.fee_payment.sponsor_program().is_none()
        && payload.fee_payment.charge_limits().is_empty()
        && payload.fee_payment.gas_limit().is_none()
        && payload.metadata.is_empty()
        && payload.attachments.is_none()
}

/// Borrow the payload of a Keepalive that a proposer may choose: a direct external input of
/// the exact signed shape.
pub(crate) fn proposable(input: &TransactionEntrypoint) -> Option<&TransactionPayload> {
    match input {
        TransactionEntrypoint::External(signed) => {
            Some(signed.payload()).filter(|payload| valid_shape(payload))
        }
        _ => None,
    }
}

/// Parent-state SCCP heartbeat predicate, independent of this height's finalizer outcome.
pub(crate) fn heartbeat_due(source: &(impl EligibilityRead + ?Sized), time_ms: u64) -> bool {
    let Some(parameters) = source.parameters() else {
        return false;
    };
    let Some((start_ms, degraded_run)) = source.heartbeat_facts() else {
        return false;
    };
    (degraded_run < 2 || cfg!(all(test, sumeragi_core_mutation = "HC278")))
        && start_ms
            .checked_add(parameters.committee_heartbeat_ms)
            .is_some_and(|due| time_ms >= due || cfg!(all(test, sumeragi_core_mutation = "HC312")))
}

/// Observe the shared due predicate against an original parent. `governance` supplies
/// Parliament's terms and is asked only when no SCCP or scheduled term holds: the due
/// predicate of a committed World, or `governance_due_applied` of the block's own pass (K2).
pub(crate) fn due_from(
    source: &(impl EligibilityRead + ?Sized),
    committed_time_ms: Option<u64>,
    next_height: u64,
    time_ms: u64,
    governance: impl FnOnce() -> Result<bool, DueWorkUnavailable>,
) -> Result<bool, DueWorkUnavailable> {
    if (source.fast_pause_due() && !cfg!(all(test, sumeragi_core_mutation = "HC313")))
        || heartbeat_due(source, time_ms)
        || source
            .reconciliation_due_at_ms()
            .is_some_and(|due| due <= time_ms)
        || committed_time_ms
            .and_then(|since| source.scheduled_progress_at_ms(since, next_height))
            .is_some_and(|due| due <= time_ms)
    {
        return Ok(true);
    }
    governance()
}

/// Read shared admission/proposer due work from one committed World observation.
/// # Errors
/// Preserves unavailable Parliament work instead of treating it as an empty due set.
pub fn due(
    world: &impl WorldReadOnly,
    committed_time_ms: Option<u64>,
    next_height: u64,
    time_ms: u64,
) -> Result<bool, DueWorkUnavailable> {
    due_from(
        &Current(world),
        committed_time_ms,
        next_height,
        time_ms,
        || super::parliament_iface::governance_due(world, committed_time_ms, next_height, time_ms),
    )
}

/// [`due`] on a committed World its caller has already authenticated as the global chain's.
///
/// The governance pass of a block runs Parliament's items on the root scope authenticated
/// for that execution (`specs/sccp.md` §4.7.2), so an executor that holds that scope asks
/// Parliament on that root directly. The committed scope metadata is not decoded again: the
/// observation charges the caller's decode budget nothing for it, and a refused scope read
/// cannot be taken for a root without Parliament work.
/// # Errors
/// As [`due`].
pub(crate) fn due_on_global_root(
    world: &impl WorldReadOnly,
    committed_time_ms: Option<u64>,
    next_height: u64,
    time_ms: u64,
) -> Result<bool, DueWorkUnavailable> {
    due_from(
        &Current(world),
        committed_time_ms,
        next_height,
        time_ms,
        || {
            super::parliament_iface::governance_due_on_global_root(
                world,
                committed_time_ms,
                next_height,
                time_ms,
            )
        },
    )
}

/// Original current SCCP heartbeat deadline, when repeated degraded heights permit it.
#[must_use]
pub fn next_heartbeat_at_ms(world: &(impl WorldReadOnly + ?Sized)) -> Option<u64> {
    let source = Current(world);
    let parameters = source.parameters()?;
    let (start, degraded) = source.heartbeat_facts()?;
    (degraded < 2)
        .then(|| start.checked_add(parameters.committee_heartbeat_ms))
        .flatten()
}

/// Earliest open reconciliation deadline from the original ordered due index.
#[must_use]
pub fn next_reconciliation_at_ms(world: &(impl WorldReadOnly + ?Sized)) -> Option<u64> {
    Current(world).reconciliation_due_at_ms()
}

/// Earliest committed scheduled Time output; PreCommit callbacks never create carriers.
/// Missing parent time cannot establish scheduled eligibility.
#[must_use]
pub fn next_scheduled_at_ms(
    world: &(impl WorldReadOnly + ?Sized),
    committed_time_ms: Option<u64>,
    next_height: u64,
) -> Option<u64> {
    committed_time_ms.and_then(|since| Current(world).scheduled_progress_at_ms(since, next_height))
}

/// Parliament's next-governance-progress time on the committed parent `world` for the
/// candidate block at `next_height` (design §9): the least block time at which Parliament's
/// terms of [`due`] hold, `Some(0)` for work due at any time, or `None` while only a pulse or
/// a transaction can make Parliament work due. The keeper staggers it by `rank · 1 000 ms`.
/// # Errors
/// Preserves unavailable Parliament work instead of treating it as no deadline.
pub fn next_governance_at_ms(
    world: &impl WorldReadOnly,
    committed_time_ms: Option<u64>,
    next_height: u64,
) -> Result<Option<u64>, DueWorkUnavailable> {
    super::parliament_iface::next_governance_progress_at_ms(world, committed_time_ms, next_height)
}

/// Earliest independently known SCCP or scheduled progress deadline, even after degraded
/// heartbeats stop. Parliament's deadline is [`next_governance_at_ms`], kept apart because its
/// observation can be unavailable, as [`due`] asks Parliament only after these terms.
#[must_use]
pub fn next_progress_at_ms(
    world: &(impl WorldReadOnly + ?Sized),
    committed_time_ms: Option<u64>,
    next_height: u64,
) -> Option<u64> {
    next_heartbeat_at_ms(world)
        .into_iter()
        .chain(next_reconciliation_at_ms(world))
        .chain(Current(world).fast_pause_due().then_some(0))
        .chain(next_scheduled_at_ms(world, committed_time_ms, next_height))
        .min()
}

/// K5 admission before ordinary fee handling, including one pending key per authority.
/// # Errors
/// Rejects malformed, future, no-longer-due or dependency-unavailable carriers.
#[expect(
    clippy::result_large_err,
    reason = "SCCP refusal retains the original execution or validation owner without allocating during rejection"
)]
pub fn admit(
    world: &impl WorldReadOnly,
    payload: &TransactionPayload,
    committed_time_ms: Option<u64>,
    next_height: u64,
    wall_ms: u64,
) -> Result<Option<super::admission::SccpAdmissionKeysV1>, super::admission::SccpAdmissionRejectV1>
{
    use super::admission::{SccpAdmissionKeysV1, SccpAdmissionRejectV1, SccpExemptClassV1};
    if count(&payload.instructions) == 0 {
        return Ok(None);
    }
    if !valid_shape(payload) {
        return Err(SccpAdmissionRejectV1::new(
            "Keepalive requires one standalone Ed25519 instruction and empty authority fee intent",
        ));
    }
    if payload.creation_time_ms
        > wall_ms.saturating_add(world.parameters().sumeragi().max_clock_drift_ms())
    {
        return Err(SccpAdmissionRejectV1::new(
            "Keepalive creation exceeds local clock plus committed drift",
        ));
    }
    let candidate = payload
        .creation_time_ms
        .checked_add(1)
        .ok_or_else(|| SccpAdmissionRejectV1::new("Keepalive creation time overflows"))?;
    let due = if cfg!(all(test, sumeragi_core_mutation = "HC314")) {
        Ok(true)
    } else {
        due(world, committed_time_ms, next_height, candidate)
    };
    match due {
        Ok(true) => Ok(Some(
            SccpAdmissionKeysV1::new(SccpExemptClassV1::Keepalive)
                .with_exclusive(&payload.authority),
        )),
        Ok(false) => Err(SccpAdmissionRejectV1::new("Keepalive is no longer due")),
        Err(error) => Err(SccpAdmissionRejectV1::new(error.to_string())),
    }
}

/// K1 block-wide carrier count, regardless of instruction or transaction result.
pub(crate) fn check_count(count: usize) -> Result<(), &'static str> {
    if count > 1 && !cfg!(all(test, sumeragi_core_mutation = "HC277")) {
        Err("DuplicateKeepalive")
    } else {
        Ok(())
    }
}

/// CT5 applies only to an uncertified global candidate whose timestamp is too stale.
/// # Errors
/// Returns the original unavailable dependency if stale work cannot yet be classified.
pub fn stale_due_work(
    world: &impl WorldReadOnly,
    committed_time_ms: Option<u64>,
    next_height: u64,
    time_ms: u64,
    wall_ms: u64,
    certified: bool,
) -> Result<bool, DueWorkUnavailable> {
    ProgressClock::capture(world, committed_time_ms, next_height, time_ms)?
        .is_stale(wall_ms, certified)
}

/// Fixed-size observation of the original parent used again after execution and on retries.
/// It borrows no candidate writes and grants no certified-execution authority.
#[derive(Clone, Copy)]
pub(crate) struct ProgressClock {
    time_ms: u64,
    maximum_lag_ms: u64,
    due: Result<bool, DueWorkUnavailable>,
}

impl ProgressClock {
    /// Observe the committed parent `world`, whose root scope [`due`] reads from its
    /// committed metadata.
    pub(crate) fn capture(
        world: &impl WorldReadOnly,
        committed_time_ms: Option<u64>,
        next_height: u64,
        time_ms: u64,
    ) -> Result<Self, DueWorkUnavailable> {
        Self::observe(world, time_ms, || {
            due(world, committed_time_ms, next_height, time_ms)
        })
    }

    /// [`Self::capture`] for an executor that already authenticated `world` as the global
    /// chain's committed parent ([`due_on_global_root`]): its pre-validation reads decode the
    /// committed root scope once, in routing, where a refusal keeps its typed owner.
    pub(crate) fn capture_on_global_root(
        world: &impl WorldReadOnly,
        committed_time_ms: Option<u64>,
        next_height: u64,
        time_ms: u64,
    ) -> Result<Self, DueWorkUnavailable> {
        Self::observe(world, time_ms, || {
            due_on_global_root(world, committed_time_ms, next_height, time_ms)
        })
    }

    /// Read the committed clock parameters of `world`, then make its due `observation`.
    fn observe(
        world: &impl WorldReadOnly,
        time_ms: u64,
        observation: impl FnOnce() -> Result<bool, DueWorkUnavailable>,
    ) -> Result<Self, DueWorkUnavailable> {
        let clock = clock_parameters(world).map_err(|_| DueWorkUnavailable)?;
        Ok(Self {
            time_ms,
            maximum_lag_ms: clock.due_work_max_lag_ms,
            due: observation(),
        })
    }

    pub(crate) fn is_stale(
        &self,
        wall_ms: u64,
        certified: bool,
    ) -> Result<bool, DueWorkUnavailable> {
        if (certified && !cfg!(all(test, sumeragi_core_mutation = "HC282")))
            || cfg!(all(test, sumeragi_core_mutation = "HC281"))
        {
            return Ok(false);
        }
        if wall_ms.saturating_sub(self.time_ms) <= self.maximum_lag_ms {
            return Ok(false);
        }
        self.due
    }
}

/// K4 refresh threshold for an already-due candidate. The keeper owns fresh signatures.
#[must_use]
pub fn needs_fresh_carrier(candidate_ms: u64, wall_ms: u64, maximum_lag_ms: u64) -> bool {
    !cfg!(all(test, sumeragi_core_mutation = "HC280"))
        && wall_ms.saturating_sub(candidate_ms) > maximum_lag_ms / 2
}

/// Execute only the exact admitted direct source; the instruction itself has no effects.
/// # Errors
/// Rejects callback, nested, substituted or replayed carrier execution.
pub fn execute(
    _: Keepalive,
    _: &AccountId,
    state: &mut StateTransaction<'_, '_>,
) -> Result<(), InstructionExecutionError> {
    state.consume_direct_keepalive()
}

#[cfg(test)]
mod tests;
