//! Deterministic byte reservations for the single execution-output collection.
//!
//! A reservation plan accounts for every prospective output's terminal row
//! before any invocation runs. Unused callback slots can be released only by
//! the execution owner after actual eligibility checks. This arithmetic neither
//! authenticates eligibility nor reserves host allocations or non-output wire
//! metadata. Core must supply frozen policy, bound matching before allocation,
//! admit a feasible plan, and fit all associated effects before applying State.
//! The complete executed-wire limit is checked separately by the block setter.

use super::execution_output::{ExecutionOutputV1, governance_start_row_count_v1};
#[cfg(any(test, feature = "transparent_api"))]
pub use super::output_staging::{SealedProposal, SealedResult, StagedResult, WriterImage};
use crate::governance::anonymous_ballot::{
    CASTING_CLOCK_ROW_MAX_BYTES_V1, GOVERNANCE_START_OUTPUT_BYTES_V1,
    GOVERNANCE_START_OUTPUT_ROWS_V1, GOVERNANCE_START_PRELUDE_ROWS_V1,
    GOVERNANCE_START_ROW_MAX_BYTES_V1, GOVERNANCE_START_ROWS_PER_ITEM_V1,
    GovernanceBlockStartEventV1, GovernanceBlockStartOutputV1, LIFECYCLE_RECEIPT_ROW_MAX_BYTES_V1,
};

#[path = "output_terminal_ceilings.rs"]
mod terminal_ceilings;
pub use terminal_ceilings::ExecutionOutputTerminalCeilings;

#[path = "output_network_run.rs"]
mod network_run;
pub use network_run::{MeasuredNetworkRow, NetworkRunAdmission};

#[cfg(all(test, feature = "transparent_api"))]
std::thread_local! {
    /// Last step of ordered installation validation, shared by both setters.
    pub(super) static OUTPUT_VALIDATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Explicit applying-policy bounds; there is no unlimited or default policy.
///
/// Row accounting is the sum of complete canonical row frames. It is not a
/// claim that their sum equals the nested block wire length. The independent
/// complete-wire ceiling includes inputs, framing and all execution metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecutionOutputLimits {
    /// Maximum number of top-level output rows in one carrier.
    pub max_outputs: u32,
    /// Maximum canonical frame length of any individual output row.
    pub max_output_bytes: u64,
    /// Maximum sum of canonical output-row frame lengths.
    pub max_total_output_bytes: u64,
    /// Maximum complete canonical executed `SignedBlockWire` length.
    pub max_executed_wire_bytes: u64,
}

impl ExecutionOutputLimits {
    /// Check finite, ordered limits before using the policy.
    ///
    /// # Errors
    /// Rejects zero limits or individual/aggregate limits above their parent.
    pub fn validate(&self) -> Result<(), String> {
        if self.max_outputs == 0
            || self.max_output_bytes == 0
            || self.max_total_output_bytes == 0
            || self.max_executed_wire_bytes == 0
            || self.max_output_bytes > self.max_total_output_bytes
            || self.max_total_output_bytes > self.max_executed_wire_bytes
        {
            return Err("execution output limits must be finite, nonzero and ordered".into());
        }
        Ok(())
    }

    /// Check that the complete executed wire can hold the governance-start partition beside
    /// every execution row the policy allows: the wire ceiling exceeds the execution-row
    /// byte total by at least [`GOVERNANCE_START_OUTPUT_BYTES_V1`]. A root may install the
    /// anonymous Parliament family only under such a policy.
    ///
    /// # Errors
    /// Rejects an invalid policy, and one whose wire ceiling leaves no room for the partition.
    pub fn validate_governance_start_room(&self) -> Result<(), String> {
        self.validate()?;
        if self.max_executed_wire_bytes - self.max_total_output_bytes
            < GOVERNANCE_START_OUTPUT_BYTES_V1
        {
            return Err(
                "executed wire ceiling cannot hold the governance-start partition beside the execution rows"
                    .into(),
            );
        }
        Ok(())
    }

    /// Check exact row-frame costs without constructing encoded output buffers.
    ///
    /// `max_outputs`, `max_output_bytes` and `max_total_output_bytes` bound the Network,
    /// Pipeline and Time rows. Leading governance block-start rows are a separate partition:
    /// they are measured against [`GOVERNANCE_START_OUTPUT_ROWS_V1`],
    /// [`GOVERNANCE_START_OUTPUT_BYTES_V1`] and the cap of each row's event, and count
    /// towards no execution-row limit. The complete executed wire bounds both.
    ///
    /// This is an allocated-value check, not an ingress allocation guard or
    /// pre-execution capacity reservation. It does not validate row authority.
    ///
    /// # Errors
    /// Rejects invalid policy, too many rows, encoding errors or exceeded bounds.
    pub fn validate_outputs(&self, outputs: &[ExecutionOutputV1]) -> Result<(), String> {
        #[cfg(all(test, feature = "transparent_api"))]
        OUTPUT_VALIDATIONS.set(OUTPUT_VALIDATIONS.get() + 1);
        self.validate()?;
        let governance_rows = governance_start_row_count_v1(outputs);
        if governance_rows > GOVERNANCE_START_OUTPUT_ROWS_V1 as usize {
            return Err("governance block-start rows exceed their partition".into());
        }
        if u64::try_from(outputs.len() - governance_rows).map_err(|_| "output count exceeds u64")?
            > u64::from(self.max_outputs)
        {
            return Err("execution output count exceeds applying policy".into());
        }
        let mut governance_total = 0_u64;
        let mut total = 0_u64;
        for (index, output) in outputs.iter().enumerate() {
            let bytes = output_bytes(output)?;
            if let ExecutionOutputV1::GovernanceBlockStart(row) = output {
                if index >= governance_rows {
                    return Err("governance block-start output follows an execution row".into());
                }
                if bytes > row.row_cap_bytes() {
                    return Err("governance block-start output exceeds its row cap".into());
                }
                governance_total = governance_total
                    .checked_add(bytes)
                    .filter(|total| *total <= GOVERNANCE_START_OUTPUT_BYTES_V1)
                    .ok_or("governance block-start rows exceed their byte partition")?;
                continue;
            } else if bytes > self.max_output_bytes {
                return Err("execution output row exceeds applying byte policy".into());
            }
            total = total
                .checked_add(bytes)
                .ok_or("execution output byte sum overflows u64")?;
            if total > self.max_total_output_bytes {
                return Err("execution output aggregate exceeds applying byte policy".into());
            }
        }
        Ok(())
    }
}

/// Canonical top-level output phases, in row order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionOutputPhase {
    /// The governance block-start pass, before any input executes. Its rows have their own
    /// partition ([`GovernanceStartOutputBudgetV1`]) and no terminal reservation.
    GovernanceStart,
    /// Exact immutable network-input prefix.
    Network,
    /// Isolated callbacks for actual prefix events and `BlockApproved`.
    Pipeline,
    /// Actual scheduled Time occurrences.
    Time,
}

impl ExecutionOutputPhase {
    /// The slot of the phase in the three terminal reservations; `None` for the
    /// governance-start phase, which reserves a partition instead.
    fn terminal_index(self) -> Option<usize> {
        match self {
            Self::GovernanceStart => None,
            Self::Network => Some(0),
            Self::Pipeline => Some(1),
            Self::Time => Some(2),
        }
    }

    /// The terminal slot of an execution phase.
    #[cfg(test)]
    fn index(self) -> usize {
        self.terminal_index().expect("an execution phase")
    }

    /// The phase of `output`.
    #[must_use]
    pub fn of(output: &ExecutionOutputV1) -> Self {
        match output {
            ExecutionOutputV1::GovernanceBlockStart(_) => Self::GovernanceStart,
            ExecutionOutputV1::C10(output) => match &output.source {
                super::execution_output::ExecutionSourceC10V1::Network(_) => Self::Network,
                super::execution_output::ExecutionSourceC10V1::Pipeline { .. } => Self::Pipeline,
                super::execution_output::ExecutionSourceC10V1::Time { .. } => Self::Time,
            },
            ExecutionOutputV1::Network(_) | ExecutionOutputV1::NetworkWithLifecycle(_) => {
                Self::Network
            }
            ExecutionOutputV1::Pipeline(_) | ExecutionOutputV1::PipelineWithLifecycle(_) => {
                Self::Pipeline
            }
            ExecutionOutputV1::Time(_) | ExecutionOutputV1::TimeWithLifecycle(_) => Self::Time,
        }
    }
}

/// Upper bounds established by the execution owner before invocation work.
///
/// Core must prove both the candidate count and terminal-row byte ceiling from
/// the actual source, trigger registry and applying policy. A caller-provided
/// scalar does not establish those facts. This type performs no allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecutionOutputPhaseReservation {
    /// Prospective invocations in this phase, including later revalidation skips.
    pub count: u32,
    /// Maximum complete canonical frame length of one bounded terminal row.
    pub terminal_bytes_per_output: u64,
}

/// Conservative carrier envelope derived before network-input selection.
///
/// Every selected network input may produce a pipeline event, followed by one
/// `BlockApproved` event. Each event may select every eligible existing pipeline
/// registration. Time has a separate finite invocation ceiling. Nested callbacks
/// stay in their enclosing row and do not create additional top-level outputs.
/// Core must derive the registry and terminal-byte bounds from authenticated
/// applying State and must reject registration/policy changes that make even one
/// admitted input impossible to carry. This descriptor grants no such authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecutionOutputEnvelope {
    /// Existing pipeline registrations that could become eligible within a block.
    /// Include disabled registrations if earlier work can enable them.
    pub pipeline_candidates_per_event: u32,
    /// Applying-policy maximum for the bounded Time matcher.
    pub max_time_invocations: u32,
    /// Canonical terminal-row frame ceilings in Network, Pipeline, Time order.
    /// The Network bound must cover every admitted source index encoding.
    pub terminal_bytes: [u64; 3],
}

impl ExecutionOutputEnvelope {
    /// Determine the largest network batch whose complete fallback plan fits.
    ///
    /// Zero means the caller cannot admit a network input under this envelope;
    /// it is not authority to retry an already accepted input forever. Registry
    /// admission and policy transitions must preserve a positive minimum, while
    /// candidate assembly selects no more than this count and all other limits.
    ///
    /// # Errors
    /// Rejects invalid policy, false zero/row ceilings and arithmetic overflow.
    pub fn maximum_network_inputs(&self, limits: &ExecutionOutputLimits) -> Result<u32, String> {
        limits.validate()?;
        let [network, pipeline, time] = self.terminal_bytes;
        if network == 0
            || network > limits.max_output_bytes
            || (self.pipeline_candidates_per_event == 0) != (pipeline == 0)
            || (self.max_time_invocations == 0) != (time == 0)
            || pipeline > limits.max_output_bytes
            || time > limits.max_output_bytes
        {
            return Err("execution output envelope has invalid terminal ceilings".into());
        }
        let pipeline_count = u64::from(self.pipeline_candidates_per_event);
        let time_count = u64::from(self.max_time_invocations);
        let base_count = pipeline_count
            .checked_add(time_count)
            .ok_or("execution output envelope count overflows u64")?;
        let per_input_count = pipeline_count + 1;
        let base_pipeline_bytes = pipeline_count
            .checked_mul(pipeline)
            .ok_or("pipeline terminal byte envelope overflows u64")?;
        let base_bytes = time_count
            .checked_mul(time)
            .and_then(|bytes| bytes.checked_add(base_pipeline_bytes))
            .ok_or("internal terminal byte envelope overflows u64")?;
        let per_input_bytes = base_pipeline_bytes
            .checked_add(network)
            .ok_or("per-input terminal byte envelope overflows u64")?;
        let Some(count_room) = u64::from(limits.max_outputs).checked_sub(base_count) else {
            return Ok(0);
        };
        let Some(byte_room) = limits.max_total_output_bytes.checked_sub(base_bytes) else {
            return Ok(0);
        };
        u32::try_from((count_room / per_input_count).min(byte_room / per_input_bytes))
            .map_err(|_| "admissible network count exceeds u32".into())
    }

    /// Build the complete fallback plan for one selected network batch.
    ///
    /// This reserves the conservative event product without allocating that
    /// product. Actual nonmatching/revalidated callbacks release unused slots.
    ///
    /// # Errors
    /// Rejects infeasible selection or a count that cannot be represented.
    pub fn reservations(
        &self,
        network_inputs: u32,
        limits: &ExecutionOutputLimits,
    ) -> Result<[ExecutionOutputPhaseReservation; 3], String> {
        if network_inputs > self.maximum_network_inputs(limits)? {
            return Err("network batch exceeds its complete terminal output envelope".into());
        }
        let pipeline = u64::from(network_inputs)
            .checked_add(1)
            .and_then(|events| events.checked_mul(u64::from(self.pipeline_candidates_per_event)))
            .and_then(|count| u32::try_from(count).ok())
            .ok_or("pipeline candidate count exceeds u32")?;
        let counts = [network_inputs, pipeline, self.max_time_invocations];
        let phases = std::array::from_fn(|index| ExecutionOutputPhaseReservation {
            count: counts[index],
            terminal_bytes_per_output: if counts[index] == 0 {
                0
            } else {
                self.terminal_bytes[index]
            },
        });
        // Also reject an infeasible internal-only base when the computed maximum
        // is zero. No ownership or allocation is retained by this validation.
        ExecutionOutputBudget::new(*limits, phases)?;
        Ok(phases)
    }
}

/// One transient capacity owner for a complete carrier output sequence.
///
/// The owner is deliberately non-Clone and nonserializable. A live reservation
/// mutably borrows it, so no second invocation can spend the same capacity.
/// Dropping an unfinished reservation poisons the owner; it cannot silently
/// release an obligation and allow a partial carrier to be sealed.
#[derive(Debug)]
#[expect(
    missing_copy_implementations,
    reason = "capacity reservations must have one owner; copying would permit double spending"
)]
pub struct ExecutionOutputBudget {
    limits: ExecutionOutputLimits,
    remaining: [ExecutionOutputPhaseReservation; 3],
    remaining_terminal_bytes: u64,
    committed_bytes: u64,
    committed_outputs: u32,
    phase: usize,
    in_flight: bool,
    abandoned: bool,
}

impl ExecutionOutputBudget {
    /// Reserve all possible terminal rows before executing the first invocation.
    ///
    /// The array is Network, Pipeline, Time. This preflight must run before
    /// source acceptance/selection becomes irreversible. It cannot repair an
    /// already accepted atomic group whose minimum output cannot fit a carrier.
    ///
    /// # Errors
    /// Rejects invalid limits, overflowing costs and infeasible terminal plans.
    pub fn new(
        limits: ExecutionOutputLimits,
        phases: [ExecutionOutputPhaseReservation; 3],
    ) -> Result<Self, String> {
        limits.validate()?;
        let mut count = 0_u32;
        let mut bytes = 0_u64;
        for phase in phases {
            if (phase.count == 0) != (phase.terminal_bytes_per_output == 0)
                || phase.terminal_bytes_per_output > limits.max_output_bytes
            {
                return Err("terminal reservation has invalid count or row bound".into());
            }
            count = count
                .checked_add(phase.count)
                .ok_or("terminal output count overflows u32")?;
            bytes = bytes
                .checked_add(
                    u64::from(phase.count)
                        .checked_mul(phase.terminal_bytes_per_output)
                        .ok_or("terminal reservation byte product overflows u64")?,
                )
                .ok_or("terminal reservation byte sum overflows u64")?;
        }
        if count > limits.max_outputs || bytes > limits.max_total_output_bytes {
            return Err("complete terminal output plan cannot fit applying policy".into());
        }
        Ok(Self {
            limits,
            remaining: phases,
            remaining_terminal_bytes: bytes,
            committed_bytes: 0,
            committed_outputs: 0,
            phase: 0,
            in_flight: false,
            abandoned: false,
        })
    }

    /// Check that `phase` may act now and return its terminal slot.
    fn check_phase(&self, phase: ExecutionOutputPhase) -> Result<usize, String> {
        if self.abandoned || self.in_flight {
            return Err("execution output reservation is unfinished or abandoned".into());
        }
        let index = phase
            .terminal_index()
            .ok_or("governance block-start rows have no terminal reservation")?;
        if index < self.phase || self.remaining[..index].iter().any(|p| p.count != 0) {
            return Err("execution output phase bypasses unresolved prior obligations".into());
        }
        Ok(index)
    }

    /// Release callback slots proven uninvoked by the actual execution owner.
    ///
    /// Network inputs cannot be skipped. This does not independently prove a
    /// callback was ineligible; canonical replay must reproduce every skip.
    ///
    /// # Errors
    /// Rejects network skips, phase inversions and release beyond reserved count.
    pub fn skip_uninvoked(
        &mut self,
        phase: ExecutionOutputPhase,
        count: u32,
    ) -> Result<(), String> {
        let index = self.check_phase(phase)?;
        if phase == ExecutionOutputPhase::Network || count > self.remaining[index].count {
            return Err("cannot skip a network input or an unreserved callback".into());
        }
        let slot = &mut self.remaining[index];
        let bytes = u64::from(count)
            .checked_mul(slot.terminal_bytes_per_output)
            .ok_or("skipped output byte product overflows u64")?;
        self.remaining_terminal_bytes = self
            .remaining_terminal_bytes
            .checked_sub(bytes)
            .ok_or("skipped output bytes exceed remaining reservation")?;
        slot.count -= count;
        self.phase = index;
        Ok(())
    }

    /// Acquire one invocation's exact bounded terminal before executing its body.
    ///
    /// The terminal must use the canonical output-limit rejection constructor.
    /// The returned reservation owns it, so oversized success never requires
    /// constructing its failure after capacity is exhausted.
    ///
    /// # Errors
    /// Rejects a malformed terminal, absent slot, phase inversion or false bound.
    pub fn begin(
        &mut self,
        terminal: ExecutionOutputV1,
    ) -> Result<ExecutionOutputReservation<'_>, String> {
        let index = self.check_phase(ExecutionOutputPhase::of(&terminal))?;
        if !terminal.is_output_limit_rejection() {
            return Err("reservation requires an exact bounded output-limit terminal".into());
        }
        let slot = self.remaining[index];
        let bytes = output_bytes(&terminal)?;
        if slot.count == 0 || bytes > slot.terminal_bytes_per_output {
            return Err("actual terminal exceeds its pre-admitted reservation".into());
        }
        self.remaining_terminal_bytes = self
            .remaining_terminal_bytes
            .checked_sub(slot.terminal_bytes_per_output)
            .ok_or("terminal reservation accounting underflows")?;
        self.remaining[index].count -= 1;
        self.phase = index;
        // Keep this fact on the owner as well as the linear guard. Even a
        // forgotten guard must not make its invocation disappear at sealing.
        self.in_flight = true;
        Ok(ExecutionOutputReservation {
            owner: self,
            terminal: Some(terminal),
            terminal_bytes: bytes,
            terminal_ceiling_bytes: slot.terminal_bytes_per_output,
            finished: false,
        })
    }

    /// Require every admitted slot to have a terminal or a proven callback skip.
    ///
    /// Returns the exact retained row count and canonical row-frame byte sum.
    /// This says nothing about non-output block metadata or actual State work.
    ///
    /// # Errors
    /// Rejects abandoned execution or remaining unowned terminal obligations.
    pub fn finish(self) -> Result<(u32, u64), String> {
        if self.abandoned
            || self.in_flight
            || self.remaining.iter().any(|phase| phase.count != 0)
            || self.remaining_terminal_bytes != 0
        {
            return Err("cannot seal unresolved execution output obligations".into());
        }
        Ok((self.committed_outputs, self.committed_bytes))
    }
}

/// One pre-body terminal reservation; dropping it invalidates its carrier owner.
#[derive(Debug)]
pub struct ExecutionOutputReservation<'a> {
    owner: &'a mut ExecutionOutputBudget,
    terminal: Option<ExecutionOutputV1>,
    terminal_bytes: u64,
    // Full State-derived rejection envelope; a lifecycle failure-policy witness
    // can exceed the smaller preowned healthy-output-limit row.
    terminal_ceiling_bytes: u64,
    finished: bool,
}

/// Decision made before applying an invocation's transactional effects.
#[derive(Debug)]
pub enum ReservedExecutionOutput {
    /// The actual output fits while preserving every later terminal reservation.
    Accepted(ExecutionOutputV1),
    /// Roll back the attempted invocation and retain this pre-reserved failure.
    ///
    /// This is deterministic output-capacity exhaustion, not an action defect
    /// or host allocation failure. It must not automatically quarantine a
    /// healthy callback because earlier work consumed the shared surplus.
    OutputLimit(ExecutionOutputV1),
}

impl ExecutionOutputReservation<'_> {
    /// Bind the preowned diagnostic to the selected C10 source before a disposition is retained.
    /// Reuses the original allocations and checks the actual canonical bound.
    ///
    /// # Errors
    /// Returns an error if the applying policy did not fund the C10 terminal.
    pub fn select_c10(&mut self) -> Result<(), String> {
        let row = self
            .terminal
            .take()
            .ok_or("terminal ownership disappeared")?
            .into_c10_output_limit()?;
        let bytes = output_bytes(&row)?;
        if bytes > self.terminal_ceiling_bytes {
            return Err("C10 terminal exceeds its profile-aware reservation".into());
        }
        self.terminal = Some(row);
        self.terminal_bytes = bytes;
        Ok(())
    }

    /// Retain an actual Network rejection without changing its economic disposition.
    ///
    /// The execution owner has already dropped the rejected business overlay and
    /// staged its independently determined fee fragment. It may apply the fee
    /// only after this receipt-bearing row is funded. Oversized error
    /// details use a distinct bounded diagnostic, never healthy `OutputLimit`.
    /// This projection must not be used to choose fees, misconduct or work charges.
    ///
    /// # Errors
    /// Rejects a non-Network or successful row, rejected business side channels,
    /// an origin substitution, encoding failure or accounting contradiction.
    pub fn finish_network_rejection(
        mut self,
        actual: ExecutionOutputV1,
    ) -> Result<ExecutionOutputV1, String> {
        use super::execution_output::NETWORK_REJECTION_DIAGNOSTIC_OMITTED;
        use crate::transaction::error::TransactionRejectionReason;

        if actual.network_index().is_none() {
            return Err("rejection settlement requires a Network output".into());
        }
        if actual.result().is_ok()
            || !actual.result().batch_transfer_outcomes().is_empty()
            || !actual.completions().is_empty()
            || actual
                .trigger_lifecycle()
                .is_some_and(|trace| !trace.effects().is_empty())
        {
            return Err("rejection settlement retains successful business output".into());
        }
        let terminal = self
            .terminal
            .as_mut()
            .ok_or("terminal ownership disappeared")?;
        if !same_origin(terminal, &actual) {
            return Err("rejection differs from its reserved Network source".into());
        }
        let actual_bytes = output_bytes(&actual)?;
        let actual_total = self
            .owner
            .committed_bytes
            .checked_add(actual_bytes)
            .and_then(|sum| sum.checked_add(self.owner.remaining_terminal_bytes));
        if actual_bytes <= self.owner.limits.max_output_bytes
            && actual_total.is_some_and(|sum| sum <= self.owner.limits.max_total_output_bytes)
        {
            return match self.finish(actual)? {
                ReservedExecutionOutput::Accepted(row) => Ok(row),
                ReservedExecutionOutput::OutputLimit(_) => {
                    Err("fitting rejection lost its exact output budget".into())
                }
            };
        }
        let (error, fee) = match terminal {
            ExecutionOutputV1::Network(network)
            | ExecutionOutputV1::NetworkWithLifecycle(
                super::execution_output::NetworkExecutionOutputV2 {
                    execution: network, ..
                },
            ) => {
                let Err(TransactionRejectionReason::LimitCheck(error)) = &mut network.result.0
                else {
                    return Err("Network terminal lost its bounded diagnostic".into());
                };
                (error, &mut network.result.2)
            }
            ExecutionOutputV1::C10(row)
                if matches!(
                    row.source,
                    super::execution_output::ExecutionSourceC10V1::Network(_)
                ) =>
            {
                let Err(crate::ivm_c10::TransactionRejectionReasonC10V1::LimitCheck(error)) =
                    &mut row.result.0
                else {
                    return Err("C10 Network terminal lost its bounded diagnostic".into());
                };
                (error, &mut row.result.2)
            }
            _ => return Err("rejection has no Network terminal".into()),
        };
        // Reuse the already allocated terminal string. The shorter diagnostic
        // has the same enum/layout and cannot need more capacity than its owner.
        if NETWORK_REJECTION_DIAGNOSTIC_OMITTED.len() > error.reason.len() {
            return Err("rejection diagnostic exceeds its reserved terminal".into());
        }
        error.reason.clear();
        error.reason.push_str(NETWORK_REJECTION_DIAGNOSTIC_OMITTED);
        // Retain every actual charge in the bounded fallback too. This bounded
        // clone follows the portable receipt limit; no error text is cloned.
        if let Some(receipt) = actual.result().nexus_fee_receipt() {
            if norito::canonical_frame_len(receipt).map_err(|error| error.to_string())?
                > super::consensus::MAX_NEXUS_FEE_RECEIPT_BYTES
            {
                return Err("rejection Nexus receipt exceeds portable bound".into());
            }
            *fee = Some(receipt.clone());
        }
        self.terminal_bytes = output_bytes(terminal)?;
        let total = self
            .owner
            .committed_bytes
            .checked_add(self.terminal_bytes)
            .and_then(|sum| sum.checked_add(self.owner.remaining_terminal_bytes));
        if (terminal.trigger_lifecycle().is_some()
            && self.terminal_bytes > self.terminal_ceiling_bytes)
            || self.terminal_bytes > self.owner.limits.max_output_bytes
            || total.is_none_or(|sum| sum > self.owner.limits.max_total_output_bytes)
        {
            return Err("actual rejection fee receipt has no funded terminal".into());
        }
        match self.finish(actual)? {
            ReservedExecutionOutput::Accepted(row) | ReservedExecutionOutput::OutputLimit(row) => {
                Ok(row)
            }
        }
    }

    /// Retain a real Pipeline or Time rejection without changing its disposition.
    ///
    /// Core must decide rollback and quarantine/retry effects from the original
    /// typed error first. A fitting row is retained exactly. Otherwise the two
    /// already allocated terminal reason strings hold a shorter, distinct
    /// diagnostic, with no new reservation and no healthy-overflow classification.
    /// Structural checks do not authenticate the action, execution or effects.
    ///
    /// # Errors
    /// Rejects a successful/non-internal row, healthy-overflow terminal, malformed
    /// failure root/completion, applied receipts, substituted origin, encoding
    /// error or a fallback larger than its preowned terminal. Refusal abandons
    /// this reservation and prevents the budget from sealing.
    pub fn finish_internal_rejection(
        mut self,
        actual: ExecutionOutputV1,
    ) -> Result<ExecutionOutputV1, String> {
        use super::execution_output::{
            INTERNAL_REJECTION_DIAGNOSTIC_OMITTED, TriggerFailureRootV1,
        };
        use crate::{
            events::trigger_completed::TriggerCompletedOutcome,
            transaction::error::TransactionRejectionReason,
        };

        if matches!(actual, ExecutionOutputV1::C10(_)) {
            return self.finish_c10_internal_rejection(actual);
        }
        if matches!(
            &actual,
            ExecutionOutputV1::PipelineWithLifecycle(_) | ExecutionOutputV1::TimeWithLifecycle(_)
        ) {
            return self.finish_internal_lifecycle_rejection(actual);
        }
        let (trigger, root, completions) = match &actual {
            ExecutionOutputV1::Pipeline(output) => (
                &output.invocation.trigger,
                &output.failure_root,
                &output.completions,
            ),
            ExecutionOutputV1::Time(output) => (
                &output.invocation.trigger,
                &output.failure_root,
                &output.completions,
            ),
            ExecutionOutputV1::Network(_)
            | ExecutionOutputV1::NetworkWithLifecycle(_)
            | ExecutionOutputV1::PipelineWithLifecycle(_)
            | ExecutionOutputV1::TimeWithLifecycle(_)
            | ExecutionOutputV1::GovernanceBlockStart(_)
            | ExecutionOutputV1::C10(_) => {
                return Err("internal rejection requires a Pipeline or Time output".into());
            }
        };
        if actual.result().is_ok()
            || !actual.result().batch_transfer_outcomes().is_empty()
            || !matches!(
                root,
                Some(
                    TriggerFailureRootV1::DeclaredInstructionProjection(_)
                        | TriggerFailureRootV1::ReturnedBeforeRollback(_)
                        | TriggerFailureRootV1::OmittedAfterRejection
                )
            )
            || !matches!(completions.as_slice(), [completion]
                if completion.callback_index == 0
                    && completion.trigger_id == trigger.trigger_id
                    && matches!(completion.outcome, TriggerCompletedOutcome::Failure(_)))
            || (matches!(root, Some(TriggerFailureRootV1::OmittedAfterRejection))
                && !actual.is_internal_rejection_diagnostic_omitted())
        {
            return Err("internal rejection retains invalid business output or diagnostics".into());
        }
        let terminal = self
            .terminal
            .as_mut()
            .ok_or("terminal ownership disappeared")?;
        if !same_origin(terminal, &actual) {
            return Err("internal rejection differs from its reserved invocation".into());
        }
        if !terminal.is_output_limit_rejection() {
            return Err("internal rejection lost its preowned terminal".into());
        }
        let (result, root, completions) = match terminal {
            ExecutionOutputV1::Pipeline(output) => (
                &mut output.result,
                &mut output.failure_root,
                &mut output.completions,
            ),
            ExecutionOutputV1::Time(output) => (
                &mut output.result,
                &mut output.failure_root,
                &mut output.completions,
            ),
            ExecutionOutputV1::Network(_)
            | ExecutionOutputV1::NetworkWithLifecycle(_)
            | ExecutionOutputV1::PipelineWithLifecycle(_)
            | ExecutionOutputV1::TimeWithLifecycle(_)
            | ExecutionOutputV1::GovernanceBlockStart(_)
            | ExecutionOutputV1::C10(_) => {
                return Err("internal rejection has no internal terminal".into());
            }
        };
        let Err(TransactionRejectionReason::LimitCheck(error)) = &mut result.0 else {
            return Err("internal terminal lost its bounded result".into());
        };
        let [completion] = completions.as_mut_slice() else {
            return Err("internal terminal lost its root completion".into());
        };
        let TriggerCompletedOutcome::Failure(reason) = &mut completion.outcome else {
            return Err("internal terminal lost its bounded completion".into());
        };
        if INTERNAL_REJECTION_DIAGNOSTIC_OMITTED.len() > error.reason.len()
            || INTERNAL_REJECTION_DIAGNOSTIC_OMITTED.len() > reason.len()
        {
            return Err("internal rejection diagnostic exceeds its preowned strings".into());
        }
        error.reason.clear();
        error.reason.push_str(INTERNAL_REJECTION_DIAGNOSTIC_OMITTED);
        reason.clear();
        reason.push_str(INTERNAL_REJECTION_DIAGNOSTIC_OMITTED);
        *root = Some(TriggerFailureRootV1::OmittedAfterRejection);
        let bytes = output_bytes(terminal)?;
        if bytes > self.terminal_bytes {
            return Err("internal rejection exceeds its preowned terminal bytes".into());
        }
        self.terminal_bytes = bytes;
        match self.finish(actual)? {
            ReservedExecutionOutput::Accepted(row) | ReservedExecutionOutput::OutputLimit(row) => {
                Ok(row)
            }
        }
    }

    /// Settle a lifecycle-bearing real rejection without discarding policy effects.
    ///
    /// Core must first validate the complete carrier, authenticate the failed
    /// invocation and stage (not commit) its policy transaction. This budget
    /// check does not authenticate policy semantics or fund host allocation.
    fn finish_internal_lifecycle_rejection(
        mut self,
        actual: ExecutionOutputV1,
    ) -> Result<ExecutionOutputV1, String> {
        use super::execution_output::{TriggerFailureRootV1, TriggerLifecycleOriginV1};
        use crate::events::trigger_completed::TriggerCompletedOutcome;

        let (trigger, root, completions, trace) = match &actual {
            ExecutionOutputV1::PipelineWithLifecycle(row) => (
                &row.execution.invocation.trigger,
                &row.execution.failure_root,
                &row.execution.completions,
                &row.trigger_lifecycle,
            ),
            ExecutionOutputV1::TimeWithLifecycle(row) => (
                &row.execution.invocation.trigger,
                &row.execution.failure_root,
                &row.execution.completions,
                &row.trigger_lifecycle,
            ),
            _ => return Err("lifecycle rejection requires an internal lifecycle output".into()),
        };
        if actual.result().is_ok()
            || !actual.result().batch_transfer_outcomes().is_empty()
            || actual.result().nexus_fee_receipt().is_some()
            || !actual.result().contract_events().is_empty()
            || !matches!(
                root,
                Some(
                    TriggerFailureRootV1::DeclaredInstructionProjection(_)
                        | TriggerFailureRootV1::ReturnedBeforeRollback(_)
                        | TriggerFailureRootV1::OmittedAfterRejection
                )
            )
            || !matches!(completions.as_slice(), [completion]
                if completion.callback_index == 0
                    && completion.trigger_id == trigger.trigger_id
                    && matches!(completion.outcome, TriggerCompletedOutcome::Failure(_)))
            || (matches!(root, Some(TriggerFailureRootV1::OmittedAfterRejection))
                && !actual.is_internal_rejection_diagnostic_omitted())
            || trace.effects().iter().any(|effect| {
                effect.trigger_id != trigger.trigger_id
                    || !matches!(
                        &effect.origin,
                        TriggerLifecycleOriginV1::InvocationPolicy {
                            callback_index: 0,
                            ..
                        }
                    )
            })
        {
            return Err(
                "lifecycle rejection retains invalid body output or policy ownership".into(),
            );
        }
        let terminal = self
            .terminal
            .as_ref()
            .ok_or("terminal ownership disappeared")?;
        if !same_origin(terminal, &actual) || !terminal.is_output_limit_rejection() {
            return Err("lifecycle rejection differs from its preowned healthy terminal".into());
        }
        let actual_bytes = output_bytes(&actual)?;
        let actual_total = self
            .owner
            .committed_bytes
            .checked_add(actual_bytes)
            .and_then(|sum| sum.checked_add(self.owner.remaining_terminal_bytes));
        if actual_bytes <= self.owner.limits.max_output_bytes
            && actual_total.is_some_and(|sum| sum <= self.owner.limits.max_total_output_bytes)
        {
            return match self.finish(actual)? {
                ReservedExecutionOutput::Accepted(row) => Ok(row),
                ReservedExecutionOutput::OutputLimit(_) => {
                    Err("fitting lifecycle rejection lost its budget".into())
                }
            };
        }

        // The oversized diagnostic may be discarded, but all committed policy
        // evidence is moved into the already allocated matching terminal.
        // No Action/vector clone or fallback to Complete[] is allowed here.
        let mut projected = self
            .terminal
            .take()
            .ok_or("terminal ownership disappeared")?;
        let (result, root, completions) = match (&mut projected, actual) {
            (
                ExecutionOutputV1::PipelineWithLifecycle(dst),
                ExecutionOutputV1::PipelineWithLifecycle(src),
            ) => {
                dst.trigger_lifecycle = src.trigger_lifecycle;
                (
                    &mut dst.execution.result,
                    &mut dst.execution.failure_root,
                    &mut dst.execution.completions,
                )
            }
            (
                ExecutionOutputV1::TimeWithLifecycle(dst),
                ExecutionOutputV1::TimeWithLifecycle(src),
            ) => {
                dst.trigger_lifecycle = src.trigger_lifecycle;
                (
                    &mut dst.execution.result,
                    &mut dst.execution.failure_root,
                    &mut dst.execution.completions,
                )
            }
            _ => return Err("lifecycle rejection substituted its carrier version".into()),
        };
        omit_internal_rejection_diagnostic(result, root, completions)?;
        let bytes = output_bytes(&projected)?;
        let total = self
            .owner
            .committed_bytes
            .checked_add(bytes)
            .and_then(|sum| sum.checked_add(self.owner.remaining_terminal_bytes));
        if bytes > self.terminal_ceiling_bytes
            || bytes > self.owner.limits.max_output_bytes
            || total.is_none_or(|sum| sum > self.owner.limits.max_total_output_bytes)
        {
            return Err("complete lifecycle rejection exceeds its pre-admitted ceiling".into());
        }
        self.commit_retained_output(bytes)?;
        Ok(projected)
    }

    /// Preserve the exact C10 failure policy when bounded output omits its full diagnostic.
    fn finish_c10_internal_rejection(
        mut self,
        actual: ExecutionOutputV1,
    ) -> Result<ExecutionOutputV1, String> {
        use super::execution_output::{
            ExecutionSourceC10V1 as Source, TriggerFailureRootV1 as Root, TriggerLifecycleOriginV1,
        };
        use crate::{
            events::trigger_completed::TriggerCompletedOutcome,
            ivm_c10::TransactionRejectionReasonC10V1,
        };
        let ExecutionOutputV1::C10(src) = &actual else {
            return Err("missing C10 output".into());
        };
        let (trigger, root) = match &src.source {
            Source::Pipeline {
                invocation,
                failure_root,
            } => (&invocation.trigger, failure_root),
            Source::Time {
                invocation,
                failure_root,
            } => (&invocation.trigger, failure_root),
            Source::Network(_) => {
                return Err("internal C10 rejection requires an internal source".into());
            }
        };
        if src.result.0.is_ok()
            || !src.result.1.is_empty()
            || src.result.2.is_some()
            || !src.result.3.is_empty()
            || !matches!(
                root,
                Some(
                    Root::DeclaredInstructionProjection(_)
                        | Root::ReturnedBeforeRollback(_)
                        | Root::OmittedAfterRejection
                )
            )
            || (matches!(root, Some(Root::OmittedAfterRejection))
                && !actual.is_internal_rejection_diagnostic_omitted())
            || !matches!(src.completions.as_slice(), [c] if c.callback_index == 0 && c.trigger_id == trigger.trigger_id && matches!(c.outcome, TriggerCompletedOutcome::Failure(_)))
            || src.trigger_lifecycle.as_ref().is_some_and(|trace| {
                trace.effects().iter().any(|effect| {
                    effect.trigger_id != trigger.trigger_id
                        || !matches!(
                            effect.origin,
                            TriggerLifecycleOriginV1::InvocationPolicy {
                                callback_index: 0,
                                ..
                            }
                        )
                })
            })
        {
            return Err(
                "C10 internal rejection retains invalid body output or policy ownership".into(),
            );
        }
        if self.fits(&actual)? {
            return match self.finish(actual)? {
                ReservedExecutionOutput::Accepted(row) => Ok(row),
                ReservedExecutionOutput::OutputLimit(_) => {
                    Err("fitting C10 rejection lost its budget".into())
                }
            };
        }
        let mut projected = self
            .terminal
            .take()
            .ok_or("terminal ownership disappeared")?;
        if !projected.is_output_limit_rejection() {
            return Err("C10 rejection lost its preowned terminal".into());
        }
        let (ExecutionOutputV1::C10(dst), ExecutionOutputV1::C10(src)) = (&mut projected, actual)
        else {
            return Err("C10 rejection substituted its output family".into());
        };
        let root = match &mut dst.source {
            Source::Pipeline { failure_root, .. } | Source::Time { failure_root, .. } => {
                failure_root
            }
            Source::Network(_) => {
                return Err("internal C10 rejection has no internal terminal".into());
            }
        };
        let Err(TransactionRejectionReasonC10V1::LimitCheck(error)) = &mut dst.result.0 else {
            return Err("C10 terminal lost its bounded result".into());
        };
        omit_internal_strings(error, root, &mut dst.completions)?;
        dst.trigger_lifecycle = src.trigger_lifecycle;
        let bytes = output_bytes(&projected)?;
        let limit = self
            .owner
            .committed_bytes
            .checked_add(bytes)
            .and_then(|v| v.checked_add(self.owner.remaining_terminal_bytes));
        if bytes > self.terminal_ceiling_bytes
            || bytes > self.owner.limits.max_output_bytes
            || limit.is_none_or(|total| total > self.owner.limits.max_total_output_bytes)
        {
            return Err("C10 internal rejection exceeds its pre-admitted ceiling".into());
        }
        self.commit_retained_output(bytes)?;
        Ok(projected)
    }

    /// Whether the actual row fits without consuming any later terminal reservation.
    /// # Errors
    /// The source differs from this reservation or its canonical size cannot be measured.
    pub fn fits(&self, actual: &ExecutionOutputV1) -> Result<bool, String> {
        let terminal = self
            .terminal
            .as_ref()
            .ok_or("terminal ownership disappeared")?;
        if !same_origin(terminal, actual) {
            return Err("execution output differs from its reserved invocation".into());
        }
        let bytes = output_bytes(actual)?;
        let total = self
            .owner
            .committed_bytes
            .checked_add(bytes)
            .and_then(|sum| sum.checked_add(self.owner.remaining_terminal_bytes));
        Ok(bytes <= self.owner.limits.max_output_bytes
            && total.is_some_and(|sum| sum <= self.owner.limits.max_total_output_bytes))
    }

    /// Retain a Time output-limit terminal with its independently captured native
    /// progress debit after the complete business overlay has rolled back.
    /// # Errors
    /// A substituted source, nonterminal, or complete policy exceeding the original
    /// pre-admitted rejection ceiling is refused before State may apply.
    pub fn finish_output_limit_policy(
        mut self,
        actual: ExecutionOutputV1,
    ) -> Result<ExecutionOutputV1, String> {
        if !actual.is_output_limit_rejection() || !self.fits(&actual)? {
            return Err("output-limit progress policy has no funded terminal".into());
        }
        let bytes = output_bytes(&actual)?;
        if bytes > self.terminal_ceiling_bytes {
            return Err("output-limit progress policy exceeds its reserved ceiling".into());
        }
        self.commit_retained_output(bytes)?;
        Ok(actual)
    }

    /// Consume the pre-reserved healthy terminal after rolling back all work.
    /// # Errors
    /// Returns accounting/ownership failures; never discards committed effects.
    pub fn rollback_to_terminal(mut self) -> Result<ReservedExecutionOutput, String> {
        let terminal = self
            .terminal
            .take()
            .ok_or("terminal ownership disappeared")?;
        self.commit_retained_output(self.terminal_bytes)?;
        Ok(ReservedExecutionOutput::OutputLimit(terminal))
    }

    /// Resolve an attempted invocation before its effects become applied.
    ///
    /// An oversized actual row is replaced by the already-owned terminal. The
    /// caller must roll back State and every receipt/witness/completion side
    /// channel before publishing `OutputLimit`. Allocation/encoding failure is
    /// a local refusal; it is never converted into a ledger rejection here.
    /// Oversized genuine internal lifecycle rejections must instead use typed
    /// rejection settlement so their complete committed policy trace survives.
    ///
    /// # Errors
    /// Rejects an origin substitution, oversized genuine internal lifecycle
    /// rejection, encoding error or arithmetic contradiction.
    pub fn finish(mut self, actual: ExecutionOutputV1) -> Result<ReservedExecutionOutput, String> {
        let terminal = self
            .terminal
            .as_ref()
            .ok_or("terminal ownership disappeared")?;
        if !same_origin(terminal, &actual) {
            return Err("execution output differs from its reserved invocation".into());
        }
        let bytes = output_bytes(&actual)?;
        let total = self
            .owner
            .committed_bytes
            .checked_add(bytes)
            .and_then(|sum| sum.checked_add(self.owner.remaining_terminal_bytes));
        let fits = bytes <= self.owner.limits.max_output_bytes
            && total.is_some_and(|sum| sum <= self.owner.limits.max_total_output_bytes);
        let (output, selected_bytes) = if fits {
            (ReservedExecutionOutput::Accepted(actual), bytes)
        } else {
            // Real internal lifecycle rejection may retain committed retry or
            // quarantine effects. Only typed rejection settlement may omit its
            // diagnostic; healthy Complete[] would erase the policy evidence.
            if matches!(
                &actual,
                ExecutionOutputV1::PipelineWithLifecycle(_)
                    | ExecutionOutputV1::TimeWithLifecycle(_)
            ) && !actual.result().is_ok()
                && !actual.is_output_limit_rejection()
            {
                return Err(
                    "oversized internal lifecycle rejection requires typed settlement".into(),
                );
            }
            (
                ReservedExecutionOutput::OutputLimit(
                    self.terminal
                        .take()
                        .ok_or("terminal ownership disappeared")?,
                ),
                self.terminal_bytes,
            )
        };
        self.commit_retained_output(selected_bytes)?;
        Ok(output)
    }

    // Called only after origin, carrier, complete byte bounds and reservation
    // ownership have been checked. Accounting is shared by both settlement paths.
    fn commit_retained_output(&mut self, selected_bytes: u64) -> Result<(), String> {
        self.owner.committed_bytes = self
            .owner
            .committed_bytes
            .checked_add(selected_bytes)
            .ok_or("retained output byte sum overflows u64")?;
        self.owner.committed_outputs = self
            .owner
            .committed_outputs
            .checked_add(1)
            .ok_or("retained output count overflows u32")?;
        self.owner.in_flight = false;
        self.finished = true;
        Ok(())
    }
}

impl Drop for ExecutionOutputReservation<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.owner.abandoned = true;
        }
    }
}

/// Rows and complete row bytes a positioned Parliament item may emit, known before the item
/// mutates anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GovernanceStartItemCeilingV1 {
    /// The compact receipt alone.
    Receipt,
    /// The receipt, then one richer ballot output: a published sealed list, a casting
    /// opening or a ballot closure.
    ReceiptAndOutput,
}

impl GovernanceStartItemCeilingV1 {
    /// The most rows the item emits.
    #[must_use]
    pub const fn rows(self) -> u32 {
        match self {
            Self::Receipt => 1,
            Self::ReceiptAndOutput => GOVERNANCE_START_ROWS_PER_ITEM_V1,
        }
    }

    /// The most complete row bytes the item emits.
    #[must_use]
    pub const fn bytes(self) -> u64 {
        match self {
            Self::Receipt => LIFECYCLE_RECEIPT_ROW_MAX_BYTES_V1,
            Self::ReceiptAndOutput => {
                LIFECYCLE_RECEIPT_ROW_MAX_BYTES_V1 + GOVERNANCE_START_ROW_MAX_BYTES_V1
            }
        }
    }
}

/// Why the governance-start partition refused rows.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GovernanceStartOutputBudgetErrorV1 {
    /// The node could not allocate room for the rows: a local refusal, never a verdict.
    #[error("governance block-start rows cannot be allocated")]
    Allocation,
    /// The rows are not ones their owner may emit here, or exceed what it reserved.
    #[error("{0}")]
    Refused(&'static str),
    /// A row could not be encoded or validated.
    #[error("{0}")]
    Invalid(String),
}

/// The governance-start output partition of one block: the sole owner of its rows.
///
/// The partition is reserved when the block starts, before the pass mutates anything:
/// [`GOVERNANCE_START_OUTPUT_ROWS_V1`] rows and [`GOVERNANCE_START_OUTPUT_BYTES_V1`] complete
/// row bytes, of which [`GOVERNANCE_START_PRELUDE_ROWS_V1`] casting-clock rows stay reserved
/// for the mandatory prelude until [`Self::close_prelude`]. The owner of an item asks
/// [`Self::fits`] with the item's ceiling before it mutates State, and a refusal defers the
/// item: admission after a successful `fits` cannot fail for capacity. Every limit is
/// measured on the complete [`ExecutionOutputV1`] row frame.
///
/// The owner is neither clonable nor serializable: one block has one partition.
#[derive(Debug)]
pub struct GovernanceStartOutputBudgetV1 {
    rows: Vec<ExecutionOutputV1>,
    bytes: u64,
    prelude_reserved: u32,
}

impl Default for GovernanceStartOutputBudgetV1 {
    fn default() -> Self {
        Self::new()
    }
}

impl GovernanceStartOutputBudgetV1 {
    /// Reserve the partition of one block, the mandatory prelude rows included.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            rows: Vec::new(),
            bytes: 0,
            prelude_reserved: GOVERNANCE_START_PRELUDE_ROWS_V1,
        }
    }

    /// Rows the partition holds or still reserves for the prelude.
    fn held_rows(&self) -> u64 {
        u64::try_from(self.rows.len())
            .unwrap_or(u64::MAX)
            .saturating_add(u64::from(self.prelude_reserved))
    }

    /// Complete row bytes the partition holds or still reserves for the prelude.
    fn held_bytes(&self) -> u64 {
        self.bytes.saturating_add(
            u64::from(self.prelude_reserved).saturating_mul(CASTING_CLOCK_ROW_MAX_BYTES_V1),
        )
    }

    /// Whether an item with `ceiling` fits beside the rows held and the prelude rows still
    /// reserved. The first positioned item of a block always fits.
    #[must_use]
    pub fn fits(&self, ceiling: GovernanceStartItemCeilingV1) -> bool {
        self.held_rows().saturating_add(u64::from(ceiling.rows()))
            <= u64::from(GOVERNANCE_START_OUTPUT_ROWS_V1)
            && self.held_bytes().saturating_add(ceiling.bytes()) <= GOVERNANCE_START_OUTPUT_BYTES_V1
    }

    /// The complete row of `output` and its bytes, within the cap of its event.
    fn row(
        output: GovernanceBlockStartOutputV1,
    ) -> Result<(ExecutionOutputV1, u64), GovernanceStartOutputBudgetErrorV1> {
        use GovernanceStartOutputBudgetErrorV1::{Invalid, Refused};
        output
            .validate()
            .map_err(|error| Invalid(error.to_string()))?;
        let cap = output.row_cap_bytes();
        let row = ExecutionOutputV1::GovernanceBlockStart(output);
        let bytes = output_bytes(&row).map_err(Invalid)?;
        if bytes > cap {
            return Err(Refused("a governance block-start row exceeds its cap"));
        }
        Ok((row, bytes))
    }

    /// Admit one casting-clock row of the mandatory prelude into its reserved slot.
    ///
    /// # Errors
    /// The row is not a casting clock, the prelude is closed or has no slot left, or the row
    /// exceeds its cap. None of these is a capacity deferral: the pass is abandoned.
    pub fn admit_prelude(
        &mut self,
        output: GovernanceBlockStartOutputV1,
    ) -> Result<(), GovernanceStartOutputBudgetErrorV1> {
        use GovernanceStartOutputBudgetErrorV1::{Allocation, Refused};
        if !matches!(
            output.event,
            GovernanceBlockStartEventV1::CastingClockEstablished(_)
        ) {
            return Err(Refused("the prelude admits casting clocks only"));
        }
        if self.prelude_reserved == 0 {
            return Err(Refused(
                "the casting-clock prelude exceeds its reserved rows",
            ));
        }
        let (row, bytes) = Self::row(output)?;
        self.rows.try_reserve(1).map_err(|_| Allocation)?;
        self.prelude_reserved -= 1;
        self.bytes = self.bytes.saturating_add(bytes);
        self.rows.push(row);
        Ok(())
    }

    /// Release the prelude rows the prelude did not use: it has run, and the positioned
    /// items may use what is left.
    pub fn close_prelude(&mut self) {
        self.prelude_reserved = 0;
    }

    /// Admit the rows one positioned item emitted, in emission order: its receipt first.
    /// The owner checked [`Self::fits`] with `ceiling` before the item mutated State.
    ///
    /// # Errors
    /// The prelude is still open, the rows are not those of one item within `ceiling`, a
    /// row exceeds its cap, or the partition cannot hold them. None of these is a capacity
    /// deferral: the pass is abandoned.
    pub fn admit_item(
        &mut self,
        ceiling: GovernanceStartItemCeilingV1,
        outputs: Vec<GovernanceBlockStartOutputV1>,
    ) -> Result<(), GovernanceStartOutputBudgetErrorV1> {
        use GovernanceStartOutputBudgetErrorV1::{Allocation, Refused};
        if self.prelude_reserved != 0 {
            return Err(Refused("a positioned item precedes the end of the prelude"));
        }
        let Some(first) = outputs.first() else {
            return Err(Refused("a positioned item emits its receipt"));
        };
        if u64::try_from(outputs.len()).unwrap_or(u64::MAX) > u64::from(ceiling.rows())
            || !first.event.is_receipt()
            || first.anchor.pass_anchor().is_none()
            || outputs[1..]
                .iter()
                .any(|output| output.event.is_receipt() || output.anchor != first.anchor)
        {
            return Err(Refused(
                "a positioned item emits its receipt, then at most one output",
            ));
        }
        let mut rows = Vec::new();
        rows.try_reserve_exact(outputs.len())
            .map_err(|_| Allocation)?;
        self.rows
            .try_reserve(outputs.len())
            .map_err(|_| Allocation)?;
        let mut bytes = self.bytes;
        for output in outputs {
            let (row, row_bytes) = Self::row(output)?;
            bytes = bytes.saturating_add(row_bytes);
            rows.push(row);
        }
        if self
            .held_rows()
            .saturating_add(u64::try_from(rows.len()).unwrap_or(u64::MAX))
            > u64::from(GOVERNANCE_START_OUTPUT_ROWS_V1)
            || bytes > GOVERNANCE_START_OUTPUT_BYTES_V1
        {
            return Err(Refused(
                "a positioned item exceeds the capacity its owner checked",
            ));
        }
        self.bytes = bytes;
        self.rows.append(&mut rows);
        Ok(())
    }

    /// The rows held, in emission order.
    #[must_use]
    pub fn rows(&self) -> &[ExecutionOutputV1] {
        &self.rows
    }

    /// Complete row bytes held.
    #[must_use]
    pub const fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Consume the partition into its rows, in emission order, and their complete bytes.
    #[must_use]
    pub fn finish(self) -> (Vec<ExecutionOutputV1>, u64) {
        (self.rows, self.bytes)
    }
}

fn output_bytes(output: &ExecutionOutputV1) -> Result<u64, String> {
    u64::try_from(
        output
            .budget_frame_len()
            .map_err(|error| error.to_string())?,
    )
    .map_err(|_| "canonical output frame length exceeds u64".into())
}

fn same_origin(left: &ExecutionOutputV1, right: &ExecutionOutputV1) -> bool {
    match (left, right) {
        (ExecutionOutputV1::C10(left), ExecutionOutputV1::C10(right)) => {
            use super::execution_output::ExecutionSourceC10V1 as Source;
            left.trigger_lifecycle.is_some() == right.trigger_lifecycle.is_some()
                && match (&left.source, &right.source) {
                    (Source::Network(a), Source::Network(b)) => a == b,
                    (
                        Source::Pipeline { invocation: a, .. },
                        Source::Pipeline { invocation: b, .. },
                    ) => a == b,
                    (Source::Time { invocation: a, .. }, Source::Time { invocation: b, .. }) => {
                        a == b
                    }
                    _ => false,
                }
        }
        (ExecutionOutputV1::Network(left), ExecutionOutputV1::Network(right)) => {
            left.input_index == right.input_index
        }
        (ExecutionOutputV1::Pipeline(left), ExecutionOutputV1::Pipeline(right)) => {
            left.invocation == right.invocation
        }
        (ExecutionOutputV1::Time(left), ExecutionOutputV1::Time(right)) => {
            left.invocation == right.invocation
        }
        (
            ExecutionOutputV1::NetworkWithLifecycle(left),
            ExecutionOutputV1::NetworkWithLifecycle(right),
        ) => left.execution.input_index == right.execution.input_index,
        (
            ExecutionOutputV1::PipelineWithLifecycle(left),
            ExecutionOutputV1::PipelineWithLifecycle(right),
        ) => left.execution.invocation == right.execution.invocation,
        (
            ExecutionOutputV1::TimeWithLifecycle(left),
            ExecutionOutputV1::TimeWithLifecycle(right),
        ) => left.execution.invocation == right.execution.invocation,
        _ => false,
    }
}

/// Rewrite only the diagnostic fields of a preowned internal healthy terminal.
/// The caller retains the exact lifecycle policy trace and authenticates scope.
fn omit_internal_rejection_diagnostic(
    result: &mut crate::transaction::signed::TransactionResult,
    root: &mut Option<super::execution_output::TriggerFailureRootV1>,
    completions: &mut [super::execution_output::InvocationCompletionV1],
) -> Result<(), String> {
    let Err(crate::transaction::error::TransactionRejectionReason::LimitCheck(error)) =
        &mut result.0
    else {
        return Err("internal terminal lost its bounded result".into());
    };
    omit_internal_strings(error, root, completions)
}

fn omit_internal_strings(
    error: &mut crate::transaction::error::TransactionLimitError,
    root: &mut Option<super::execution_output::TriggerFailureRootV1>,
    completions: &mut [super::execution_output::InvocationCompletionV1],
) -> Result<(), String> {
    use super::execution_output::{INTERNAL_REJECTION_DIAGNOSTIC_OMITTED, TriggerFailureRootV1};
    use crate::events::trigger_completed::TriggerCompletedOutcome;
    let [completion] = completions else {
        return Err("internal terminal lost its root completion".into());
    };
    let TriggerCompletedOutcome::Failure(reason) = &mut completion.outcome else {
        return Err("internal terminal lost its bounded completion".into());
    };
    if INTERNAL_REJECTION_DIAGNOSTIC_OMITTED.len() > error.reason.len()
        || INTERNAL_REJECTION_DIAGNOSTIC_OMITTED.len() > reason.len()
    {
        return Err("internal rejection diagnostic exceeds its preowned strings".into());
    }
    error.reason.clear();
    error.reason.push_str(INTERNAL_REJECTION_DIAGNOSTIC_OMITTED);
    reason.clear();
    reason.push_str(INTERNAL_REJECTION_DIAGNOSTIC_OMITTED);
    *root = Some(TriggerFailureRootV1::OmittedAfterRejection);
    Ok(())
}

#[cfg(test)]
#[path = "output_budget_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "output_budget_lifecycle_tests.rs"]
mod lifecycle_tests;
