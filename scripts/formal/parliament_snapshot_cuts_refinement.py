#!/usr/bin/env python3
"""Lower the restored current/predecessor World validation and its original error paths."""
import argparse
import json
from pathlib import Path

from parliament_activation_rust import capture
from sumeragi_rust_source import _source_code, read_body

ROOT = Path(__file__).resolve().parents[2]
OUTPUT = ROOT / "formal/lean/ParliamentUpgrade/SnapshotCutsSource.lean"
RESTORE = "crates/iroha_core/src/state/deserialize_world.rs"
STATE = "crates/iroha_core/src/state.rs"

CUTS = """
    pub(crate) fn validate_parliament_anonymous_tables(
        world: &World, chain: &iroha_model_base::chain::ChainId,
        network: &iroha_data_model::NetworkId, height: u64,
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<(), MergeLedgerCommitError> {
        use super::parliament_anonymous_tables::{AnonymousTablesRestoreError, validate_cut, validate_runtime_enactment_blocks,};
        let refused = |cut: &'static str| {
            move |error| match error {
                AnonymousTablesRestoreError::Invalid(reason) => {
                    MergeLedgerCommitError::ExecutionStatePublication(format!(
                        "restored {cut} anonymous Parliament tables: {reason}"
                    ))
                }
                AnonymousTablesRestoreError::Authority(reason) => {
                    MergeLedgerCommitError::ExecutionDeferred(reason)
                }
                AnonymousTablesRestoreError::Local(error) => {
                    iroha_logger::warn!(%error, cut,
                        "restore defers: the node cannot rebuild an anonymous Parliament seal or board"
                    );
                    MergeLedgerCommitError::ExecutionDeferred(
                        ivm::error::ExecutionDeferral::VerifierArtifactsUnavailable.into(),
                    )
                }
            }
        };
        {
            let current = world.view();
            validate_runtime_enactment_blocks(&current, budget)
                .and_then(|()| validate_cut(&current, chain, network, height))
                .map_err(refused($current:literal))?;
        }
        let previous = world.try_block_and_revert(budget).map_err(StateStorageAdmissionError::World)?;
        validate_runtime_enactment_blocks(&previous, budget)
            .and_then(|()| validate_cut(&previous, chain, network, height.saturating_sub($step:literal)))
            .map_err(refused($predecessor:literal))
    }
"""

REVERT = """
    pub fn try_block_and_revert(
        &self, execution_budget: &iroha_allocation::AllocationBudget,
    ) -> Result<WorldBlock<'_>, mv::storage::AdmittedStorageError> {
        build_world_block!(self, mv::BlockMode::Replace, execution_budget)
    }
"""

# Match the offline component reader explicitly. It admits a World under the
# caller's budget and cannot supply a certified State or a height to build_state.
MODULE = """
    pub(crate) mod deserialize {
        use iroha_model_base::domain::DomainId;
        use iroha_model_base::peer::PeerId;
        use iroha_model_base::topology::DataSpaceId;
        use iroha_model_base::topology::LaneId;
        include!("state/deserialize_core.rs");
        include!("state/deserialize_world.rs");
        $(#[doc = $_world_doc:literal])*
        pub(super) fn reopen_taira_world(
            input: &str,
            budget: &iroha_allocation::AllocationBudget,
        ) -> Result<World, StateRestoreError> {
            let ivm = IVM::new(0);
            let map = SnapshotJsonMap::parse_admitted(input, "world", canonical_world_field_order(), budget)?;
            parse_world_for_chain(
                budget, map, &IvmSeed { ivm: &ivm, _marker: PhantomData $(,)? }, None $(,)?
            )
        }
    }
"""

# The question-mark after replacement acquisition uses this derived conversion.
MERGE_ERROR = """
    #[derive(Debug, ThisError)]
    pub enum MergeLedgerCommitError {
        $(#[doc = $_view_doc:literal])* #[error(transparent)]
        StateView(#[from] StateViewError),
        $(#[doc = $_custody_doc:literal])* #[error("local native lane custody admission failed: {0}")]
        NativeLaneCustodyAdmission(#[source] iroha_data_model::sumeragi_lanes::LaneStateAdmissionError),
        $(#[doc = $_world_doc:literal])* #[error(transparent)]
        StateStorageAdmission(#[from] StateStorageAdmissionError),
        $($_other_variants:tt)*
    }
"""

# The complete prefix prevents conditional execution, early success, shadowed inputs, or
# height substitution before Parliament validation. Later State construction is outside the rule.
BUILD = """
fn build_state(
    inputs: BuildStateInputs,
    allow_durable_recovery: bool,
    emergency_fast: bool,
) -> Result<Box<State>, MergeLedgerCommitError> {
    let BuildStateInputs {
        execution_budget,
        lane_manifests,
        canonical_runtime,
        native_execution_tip,
        world,
        block_hashes,
        transactions,
        commit_topology,
        prev_commit_topology,
        ivm,
        nexus,
        chain_id,
        network_id,
        nexus_runtime_restored_from_snapshot,
        kura,
        query_handle,
        #[cfg(feature = "telemetry")]
        telemetry,
    } = inputs;
    let native_execution_tip = match native_execution_tip {
        Some(original) => original,
        None => native_execution_tip::empty_cell(&execution_budget)?,
    };
    crate::smartcontracts::isi::multisig::validate_persisted_proposals(
        &world.view(),
        Some(&network_id),
    )
    .map_err(|error| match error {
        crate::execution_attempt::ExecutionAttemptError::Rejected(error) => {
            MergeLedgerCommitError::ExecutionStatePublication(format!(
                "restored multisig occurrence is not bound to the selected network: {error}"
            ))
        }
        crate::execution_attempt::ExecutionAttemptError::Deferred(reason) => {
            MergeLedgerCommitError::ExecutionDeferred(reason)
        }
    })?;
    #[cfg(feature = "telemetry")]
    let telemetry_seed = telemetry.clone();
    validate_no_standalone_governance_state_for_typed_proposals_v1(&world).map_err(|error| {
        MergeLedgerCommitError::ExecutionStatePublication(format!(
            "restored standalone governance state is invalid: {error}"
        ))
    })?;
    validate_restored_crypto_policy(&world, block_hashes.committed_height())?;
    let initial_crypto = iroha_config::parameters::actual::Crypto::default();
    let da_receipt_cursors =
        PublicationRwLock::try_new(DaReceiptCursorIndex::default(), &execution_budget)
            .map_err(StateStorageAdmissionError::World)?;
    let da_shard_cursors =
        PublicationRwLock::try_new(DaShardCursorIndex::default(), &execution_budget)
            .map_err(StateStorageAdmissionError::World)?;
    let restored_height = u64::try_from(block_hashes.committed_height()).map_err(|error| {
        MergeLedgerCommitError::ExecutionStatePublication(format!(
            "restored committed height does not fit the Parliament height domain: {error}"
        ))
    })?;
    crate::smartcontracts::isi::sorafs_moderation::validate_persisted_moderation_schema_v1(
        &world.view(),
    )
    .map_err(|error| {
        MergeLedgerCommitError::ExecutionStatePublication(format!(
            "incompatible persisted SoraFS moderation V1 policy/appeal/anchor/case state; regenerate first-release genesis and snapshots: {error}"
        ))
    })?;
    {
        let committed_block_hashes = block_hashes.view();
        let world_view = world.view();
        crate::smartcontracts::isi::sorafs_moderation::validate_persisted_moderation_anchor_history_v1(
            &world_view,
            &committed_block_hashes,
        )
        .map_err(|error| {
            MergeLedgerCommitError::ExecutionStatePublication(format!(
                "restored SoraFS moderation sortition anchors are not bound to committed block history: {error}"
            ))
        })?;
    }
    validate_sorafs_authority_versions(&world, &network_id, restored_height, &execution_budget)?;
    validate_parliament_anonymous_tables(
        &world,
        &chain_id,
        &network_id,
        restored_height,
        &execution_budget,
    )?;
    $($_after_validation:tt)*
}
"""


def sources():
    restore = (ROOT / RESTORE).read_text()
    code = _source_code(restore)
    state = (ROOT / STATE).read_text()
    state_code = _source_code(state)
    return {
        "cuts": read_body(restore, code, "pub(crate) fn validate_parliament_anonymous_tables(", None, RESTORE),
        "build": read_body(restore, code, "fn build_state(", None, RESTORE),
        "revert": read_body(state, state_code, "pub fn try_block_and_revert(", "World", STATE),
        "module_owner": read_body(state, state_code, "pub(crate) mod deserialize", None, STATE),
        "merge_error": read_body(state, state_code,
                                 "#[derive(Debug, ThisError)] pub enum MergeLedgerCommitError", None, STATE),
    }


def generate(items):
    patterns = {"cuts": CUTS, "build": BUILD, "revert": REVERT, "module_owner": MODULE, "merge_error": MERGE_ERROR}
    values = capture({name: (pattern, items[name]) for name, pattern in patterns.items()})
    current, prior = (json.loads(values[key]) for key in ("current", "predecessor"))
    if not isinstance(current, str) or not isinstance(prior, str) or not values["step"].isdecimal():
        raise ValueError("unsupported Rust cut name or u64 decrement")
    return f'''/-! Generated from the restored World validation in Core. The common cut type projects
the current read view and the replacement overlay to the same World observations. -/
-- Rust: {RESTORE}::pub(crate) fn validate_parliament_anonymous_tables(
-- Rust: crates/iroha_core/src/state/parliament_anonymous_tables.rs::pub(super) fn validate_runtime_enactment_blocks(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/runtime_enactment.rs::pub fn validate_ordered(
-- Rust: {RESTORE}::fn build_state(
-- Rust: {STATE}::pub fn try_block_and_revert(

namespace ParliamentUpgrade.SnapshotCuts

inductive CutFault (D L : Type) where
  | invalid (reason : String)
  | authority (original : D)
  | local (error : L)
  deriving Repr, DecidableEq

inductive Failure (D E : Type) where
  | statePublication (reason : String)
  | executionDeferred (original : D)
  | worldStorage (original : E)
  deriving Repr, DecidableEq

/-- Core logs the local error and returns the generic verifier deferral. -/
def refused (unavailable : D) (cut : String) : CutFault D L → Failure D E
  | .invalid reason => .statePublication ("restored " ++ cut ++ " anonymous Parliament tables: " ++ reason)
  | .authority original => .executionDeferred original
  | .local _ => .executionDeferred unavailable

/-- `rollback` denotes the admitted replacement overlay of `world` under its original
budget. Each `check` denotes receipt admission on this cut under the same original
budget followed on success by its attempt and board checks. Both see the chain and
network that came with this snapshot. Nat subtraction
on projected u64 heights gives Rust's saturation at genesis. -/
def validate (view : W → C) (rollback : W → B → Except E C)
    (check : C → Chain → Network → Nat → Except (CutFault D L) Unit)
    (unavailable : D) (world : W) (chain : Chain) (network : Network) (height : Nat) (budget : B) :
    Except (Failure D E) Unit :=
  match check (view world) chain network height with
  | .error err => .error (refused unavailable {json.dumps(current)} err)
  | .ok () => match rollback world budget with
    | .error err => .error (.worldStorage err)
    | .ok prior => match check prior chain network (height - {int(values["step"])}) with
      | .error err => .error (refused unavailable {json.dumps(prior)} err)
      | .ok () => .ok ()

end ParliamentUpgrade.SnapshotCuts
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    args = parser.parse_args()
    output = generate(sources())
    if args.write:
        OUTPUT.write_text(output)
    elif output != OUTPUT.read_text():
        parser.exit(1, "SnapshotCutsSource.lean differs from Core snapshot validation\n")
    print("Checked the current and replacement snapshot cut validation.")


if __name__ == "__main__":
    main()
