//! Cold inspection of a complete candidate using the same typed storage decoders
//! as Strict recovery. This module has no Kura writer or authenticated tip.
//! The ordinary successor certificate walk and keyed State check remain required.

use super::super::deserialize::{StateRestoreError, taira_cold};
use iroha_allocation::AllocationBudget;
use norito::json;

/// A source-independent refusal suitable for an operator log. No decoder messages,
/// user-provided field names, addresses or original values cross this boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("cold inspection {code} ({field})")]
pub struct ColdError {
    code: u32,
    field: &'static str,
}

impl ColdError {
    pub(in crate::state) const fn new(code: u32, field: &'static str) -> Self {
        Self { code, field }
    }

    /// Failure category. Codes in the 400 range indicate local resource refusal.
    #[must_use]
    pub const fn code(&self) -> u32 {
        self.code
    }

    /// A name from the compiled schema or a fixed group label.
    #[must_use]
    pub const fn field(&self) -> &'static str {
        self.field
    }

    pub(in crate::state) fn decode(error: StateRestoreError) -> Self {
        use StateRestoreError as E;
        match error {
            E::Serialization(
                json::Error::InvalidField { field, .. } | json::Error::MissingField { field },
            ) => {
                let mut pieces = field.split('.');
                let (state, world) = schema();
                let first = pieces.next().unwrap_or_default();
                let member = if first == "state" {
                    pieces.next().unwrap_or_default()
                } else {
                    first
                };
                let name = if member == "world" {
                    let nested = pieces.next().unwrap_or_default();
                    world
                        .iter()
                        .copied()
                        .find(|&m| m == nested)
                        .unwrap_or("world")
                } else {
                    state
                        .iter()
                        .chain(world)
                        .copied()
                        .find(|&m| m == member)
                        .unwrap_or("state")
                };
                Self::new(201, name)
            }
            E::Serialization(_) => Self::new(202, "state"),
            E::Parameters(_) => Self::new(203, "parameters"),
            E::Sccp(_) => Self::new(204, "sccp"),
            E::RuntimeUnsupported(_) | E::RuntimeSupport(_) | E::RuntimeCatalog(_) => {
                Self::new(205, "runtime_selection")
            }
            E::SuccessorRequired { .. } | E::NativeExecutionReplayRequired => {
                Self::new(206, "native_execution_tip")
            }
            _ => Self::new(400, "state"),
        }
    }
}

/// A storage readback in disposable memory. There is no executable tip, block
/// proposal, certificate or writable State in this value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ColdReadback {
    /// Source block count and transaction membership height.
    pub height: u64,
    /// Current accounts.
    pub accounts: u64,
    /// Current asset rows.
    pub assets: u64,
    /// Number of rows covered by the recomputed World accumulator, when selected.
    pub entries: Option<u64>,
    /// World-only digest when selected. A keyed State must use its authenticated
    /// successor, including State-level fields and node policy cells.
    pub world_root: Option<[u8; 32]>,
    /// Whether this selection demands a certified complete keyed State.
    pub keyed: bool,
}

/// Snapshot field names in canonical writer order, before runtime omissions.
#[must_use]
pub fn schema() -> (&'static [&'static str], &'static [&'static str]) {
    taira_cold::schema()
}

/// Determine absent top-level members and children of nested owners for a
/// canonical runtime selection cell. Retained content requires explicit migration.
///
/// # Errors
/// Rejects noncanonical selection bytes or unsupported storage definitions.
pub fn omitted(selection: &str) -> Result<Vec<(&'static str, Option<&'static str>)>, ColdError> {
    taira_cold::omitted(selection)
}

fn checked_input(input: &[u8]) -> Result<&str, ColdError> {
    if !crate::snapshot::validate_taira_snapshot_resources(input) {
        return Err(ColdError::new(207, "state"));
    }
    std::str::from_utf8(input).map_err(|_| ColdError::new(208, "state"))
}

/// Decode each storage field independently for migration diagnostics, allowing
/// unrelated codec failures to be found in one pass. Only [`inspect`] checks
/// combined invariants. Neither operation authorizes execution.
///
/// # Errors
/// Returns a top-level error when the bounded source index itself cannot be read.
pub fn inspect_fields(
    input: &[u8],
    budget: &AllocationBudget,
) -> Result<Vec<ColdError>, ColdError> {
    taira_cold::inspect_fields(checked_input(input)?, budget)
}

/// Read the complete current-format envelope in isolation. Supply the ledger
/// height and hash independently from the authenticated original archive.
/// Local tip and undo claims are checked structurally and remain untrusted.
///
/// # Errors
/// Refuses an incomplete, inconsistent or unsupported projection. Runtime
/// catalogs requiring a configured baseline must use the normal configured
/// recovery path. This diagnostic cannot derive operator policy from a snapshot.
pub fn inspect(
    input: &[u8],
    expected_height: u64,
    expected_block: [u8; 32],
    budget: &AllocationBudget,
) -> Result<ColdReadback, ColdError> {
    taira_cold::inspect(
        checked_input(input)?,
        expected_height,
        expected_block,
        budget,
    )
}

#[cfg(test)]
mod tests;
