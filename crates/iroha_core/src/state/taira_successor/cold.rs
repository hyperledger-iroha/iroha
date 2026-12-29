//! Cold inspection of a complete candidate using the same typed storage decoders
//! as Strict recovery. This module has no Kura writer or authenticated tip.
//! The ordinary successor certificate walk and keyed State check remain required.

use super::super::deserialize::{StateRestoreError, taira_cold};
use iroha_allocation::AllocationBudget;
use iroha_config::parameters::actual::SnapshotResourcePolicy;
use norito::json;
use std::num::NonZeroUsize;

mod rows;
pub use rows::{open_table, opens_with_identifier_policy};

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
                // Derived indexes and checks spanning multiple stores have
                // no corresponding snapshot member. Keep their categories
                // fixed even if a decoder adds a private key to the path.
                let code = match field.strip_prefix("state.").unwrap_or(&field) {
                    "lane_manifests" => 253,
                    "world.numeric_ledgers" => 254,
                    "world.validator_committee" => 255,
                    "world.global_beacon" => 256,
                    "world.instruction_payloads" => 257,
                    "world.privacy_state" => 258,
                    "world.private_swap_state" => 259,
                    "world.private_settlement_state" => 260,
                    "world.resource_policy" | "world.resource_policy.revert" => 261,
                    "uaid_accounts" => 262,
                    "account_scope_directory" | "world.account_scope_directory" => 263,
                    "kaigi_relay_registry" => 264,
                    "kaigi_account_dependencies" => 265,
                    "asset_definition_domains" => 266,
                    "world.consensus_schedule" => 267,
                    "world.game_partitions" => 268,
                    "world.sumeragi_amx_participant" => 269,
                    _ => 201,
                };
                Self::new(code, name)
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

    // Identify the restore phase even when a nested failure has no
    // schema field. Never expose formatted diagnostics or unknown paths.
    pub(in crate::state) fn phase(error: StateRestoreError, fallback: u32) -> Self {
        // These envelopes are checked while DecodedStorage is assembled,
        // before DecodedServices. Their labels do not name top-level stores.
        // Classify only fixed labels, never include a rejected key or value.
        use crate::state::sccp_snapshot_state::SccpRestoreError;
        if fallback == 270
            && let StateRestoreError::Serialization(json::Error::InvalidField { field, message })
            | StateRestoreError::Sccp(SccpRestoreError::Json(json::Error::InvalidField {
                field,
                message,
            })) = &error
        {
            let category = match field.strip_prefix("state.sccp.").unwrap_or(field.as_str()) {
                "validation_fee_rewards.rights.blocks" => 272,
                "validation_fee_rewards.rights.revert" => 273,
                "validation_fee_rewards.service_height.blocks" => 274,
                "validation_fee_rewards.service_height.revert" => 275,
                "state.service_state" if message.starts_with("invalid current pricing:") => 276,
                "state.service_state" if message.starts_with("invalid predecessor pricing:") => 277,
                "state.service_state" => 278,
                "sccp_committee_generations" => 279,
                "sccp_forgery_offences" | "sccp_forgery_max_generation" => 280,
                "sccp_anchor_chunks"
                | "sccp_block_leaves"
                | "sccp_block_commitments"
                | "sccp_history_leaves" => 281,
                "sccp_outbound_messages" | "sccp_outbound_by_nonce" => 282,
                "sccp_control_messages"
                | "sccp_fast_pauses"
                | "sccp_fast_pause_suspended_until_ms"
                | "sccp_fast_pause_rounds" => 283,
                "sccp_routes" | "sccp_destination_words" | "sccp_governance_revisions" => 284,
                "sccp_inbound_messages" | "sccp_pending_counts" => 285,
                "sccp_reconciliations"
                | "sccp_reconciliation_proven"
                | "sccp_pending_refund_amount" => 286,
                "sccp_light_clients" => 287,
                "sccp_light_client_sets" => 288,
                "sccp_light_client_checkpoints"
                | "sccp_light_client_stride_index"
                | "sccp_light_client_profiles" => 289,
                _ => 0,
            };
            if category != 0
                && (category >= 279 || matches!(&error, StateRestoreError::Serialization(_)))
            {
                return Self::new(category, if category >= 279 { "sccp" } else { "world" });
            }
        }
        let mut result = Self::decode(error);
        if result.code == 201 && matches!(result.field, "world" | "state") {
            result.code = fallback;
        }
        result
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

/// What a node must allow in its settings to read a State at its start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapshotNeeds {
    /// `snapshot.max_payload_bytes` and `snapshot.max_read_buffer_bytes`.
    pub payload_bytes: usize,
    /// `snapshot.resources.max_decode_items`.
    pub decode_items: usize,
    /// `snapshot.resources.max_transient_bytes`. Program bytes count about five times here.
    pub transient_bytes: usize,
}

/// Count what a seat must allow to read this State.
///
/// Depth, strings and blobs are checked with the limits of `seat`. The other values are counted,
/// so that the caller can compare them with the settings, with room for the next block, and can
/// name the setting and the value.
///
/// # Errors
/// Refuses more than 4 GiB, a damaged envelope, and a depth, string or blob above `seat`.
pub fn needs(input: &[u8], seat: SnapshotResourcePolicy) -> Result<SnapshotNeeds, ColdError> {
    let offline = crate::snapshot::taira_offline_resources();
    let policy = SnapshotResourcePolicy {
        max_decode_items: offline.max_decode_items,
        max_transient_bytes: offline.max_transient_bytes,
        ..seat
    };
    crate::snapshot::taira_snapshot_needs(input, NonZeroUsize::MAX, policy)
        .ok_or_else(|| ColdError::new(207, "state"))
}

fn checked_input(input: &[u8]) -> Result<&str, ColdError> {
    let policy = crate::snapshot::taira_offline_resources();
    if !crate::snapshot::validate_taira_snapshot_resources(input, NonZeroUsize::MAX, policy) {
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

/// Identify independent native contract persistence refusals on a disposable
/// World. An empty result is not a successful restore. No State, signed content,
/// paths or governance authority can be obtained from this supplementary check.
///
/// # Errors
/// Refuses malformed envelopes and fields before calling the domain validators.
pub fn inspect_contract_fields(
    input: &[u8],
    budget: &AllocationBudget,
) -> Result<Vec<ColdError>, ColdError> {
    taira_cold::inspect_contract_fields(checked_input(input)?, budget).map_err(ColdError::decode)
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
