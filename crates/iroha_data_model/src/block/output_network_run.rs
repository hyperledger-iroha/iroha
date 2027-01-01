//! Accounting for consecutive successful Network rows prepared before their commit.
//!
//! One row is measured away from its budget owner. The owner then checks every
//! row in input order against the same bounds as an individual reservation. The
//! check changes nothing, so a run that does not fit can still execute one input
//! at a time. Only an unchanged owner accepts the resulting counters.

use super::{
    ExecutionOutputBudget, ExecutionOutputLimits, ExecutionOutputPhase,
    ExecutionOutputPhaseReservation, output_bytes,
};
use crate::block::execution_output::{
    ExecutionOutputV1, NetworkExecutionOutputV2, TriggerLifecycleEffectsV1,
};

/// One successful Network row with its own canonical length and that of its terminal.
///
/// Only measurement constructs it. The row cannot change while it is retained,
/// so neither length can describe another output.
#[derive(Debug)]
pub struct MeasuredNetworkRow {
    row: ExecutionOutputV1,
    bytes: u64,
    terminal_bytes: u64,
}

impl MeasuredNetworkRow {
    /// Measure one successful row and the bounded terminal of the same input.
    ///
    /// # Errors
    /// Rejects a row that is not a successful ordinary Network output, or one
    /// whose canonical length cannot be measured.
    pub fn measure(row: ExecutionOutputV1) -> Result<Self, String> {
        let index = match &row {
            ExecutionOutputV1::Network(output) => output.input_index,
            ExecutionOutputV1::NetworkWithLifecycle(output) => output.execution.input_index,
            _ => return Err("a measured run holds ordinary Network rows only".into()),
        };
        if !row.result().is_ok() {
            return Err("a measured run holds successful Network rows only".into());
        }
        let terminal = ExecutionOutputV1::network_output_limit_rejection(index);
        let terminal = match (terminal, row.trigger_lifecycle().is_some()) {
            (ExecutionOutputV1::Network(execution), true) => {
                ExecutionOutputV1::NetworkWithLifecycle(NetworkExecutionOutputV2 {
                    execution,
                    trigger_lifecycle: TriggerLifecycleEffectsV1::Complete {
                        effects: Vec::new(),
                    },
                })
            }
            (terminal, _) => terminal,
        };
        Ok(Self {
            bytes: output_bytes(&row)?,
            terminal_bytes: output_bytes(&terminal)?,
            row,
        })
    }

    /// Borrow the immutable measured row.
    #[must_use]
    pub const fn row(&self) -> &ExecutionOutputV1 {
        &self.row
    }

    /// Release the row to its canonical destination after the run is committed.
    #[must_use]
    pub fn into_row(self) -> ExecutionOutputV1 {
        self.row
    }
}

/// Counters after a complete run, bound to the limits and counters it was
/// checked against.
#[derive(Debug, PartialEq, Eq)]
#[expect(
    missing_copy_implementations,
    reason = "one checked run may advance its owner only once"
)]
pub struct NetworkRunAdmission {
    before: RunCounters,
    after: RunCounters,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RunCounters {
    limits: ExecutionOutputLimits,
    network: ExecutionOutputPhaseReservation,
    remaining_terminal_bytes: u64,
    committed_bytes: u64,
    committed_outputs: u32,
}

impl ExecutionOutputBudget {
    fn run_counters(&self, index: usize) -> RunCounters {
        RunCounters {
            limits: self.limits,
            network: self.remaining[index],
            remaining_terminal_bytes: self.remaining_terminal_bytes,
            committed_bytes: self.committed_bytes,
            committed_outputs: self.committed_outputs,
        }
    }

    /// Check a run exactly as successive begin and finish calls would account it.
    ///
    /// `None` means that some row would exceed an output bound. Its individual
    /// execution then selects the canonical output-limit result. This check does
    /// not change the owner.
    ///
    /// # Errors
    /// Rejects an unfinished or misordered owner and a row whose terminal
    /// exceeds its reservation.
    pub fn check_network_run(
        &self,
        rows: impl IntoIterator<Item = impl core::borrow::Borrow<MeasuredNetworkRow>>,
    ) -> Result<Option<NetworkRunAdmission>, String> {
        let index = self.check_phase(ExecutionOutputPhase::Network)?;
        let before = self.run_counters(index);
        let mut after = before;
        let slot = before.network.terminal_bytes_per_output;
        for row in rows {
            let row = row.borrow();
            if after.network.count == 0 || row.terminal_bytes > slot {
                return Err("actual terminal exceeds its pre-admitted reservation".into());
            }
            after.network.count -= 1;
            after.remaining_terminal_bytes = after
                .remaining_terminal_bytes
                .checked_sub(slot)
                .ok_or("terminal reservation accounting underflows")?;
            let total = after
                .committed_bytes
                .checked_add(row.bytes)
                .and_then(|sum| sum.checked_add(after.remaining_terminal_bytes));
            if row.bytes > self.limits.max_output_bytes
                || total.is_none_or(|sum| sum > self.limits.max_total_output_bytes)
            {
                return Ok(None);
            }
            // The checked total above already bounds this smaller sum.
            after.committed_bytes += row.bytes;
            after.committed_outputs = after
                .committed_outputs
                .checked_add(1)
                .ok_or("retained output count overflows u32")?;
        }
        Ok(Some(NetworkRunAdmission { before, after }))
    }

    /// Advance the unchanged owner past one checked run.
    ///
    /// # Errors
    /// Rejects an owner that changed after the check, or one with other limits.
    pub fn commit_network_run(&mut self, admission: NetworkRunAdmission) -> Result<(), String> {
        let index = self.check_phase(ExecutionOutputPhase::Network)?;
        if self.run_counters(index) != admission.before {
            return Err("execution output owner changed after its run was checked".into());
        }
        let after = admission.after;
        self.remaining[index] = after.network;
        self.remaining_terminal_bytes = after.remaining_terminal_bytes;
        self.committed_bytes = after.committed_bytes;
        self.committed_outputs = after.committed_outputs;
        self.phase = index;
        Ok(())
    }
}

#[cfg(test)]
#[path = "output_network_run_tests.rs"]
mod tests;
