//! The once-per-block dispatch of the governance block-start pass (`specs/sccp.md` §4.7.2;
//! `specs/parliament_private_ballot_design.md` §12.3 slice 3).
//!
//! The pass runs on the global chain's ordinary carrier only, after S0 and the pause-panel
//! draw. Parliament's items run exactly on a root whose selection installs the anonymous
//! family; on every other root the pass holds SCCP's items alone and no governance-start
//! partition exists. The pass's outputs and `governance_due_applied` stay with the block:
//! the output seal commits the rows ahead of every execution row, and dropping the block
//! discards them with its State.
//!
//! A refusal the node cannot decide defers the block and is never a verdict on it.
//!
//! Parliament ballots require [`StateBlock::parliament_pass_ran`]. An ordinary global
//! block can also carry application polls, whose windows use ledger time alone.
//!
//! `governance::parliament_anonymous::world_pass` and `ballot_input` exercise the pass and the
//! ballots it opens windows for on seeded World rows. The four-validator case
//! `four_validators_activate_the_anonymous_ballot_candidate_and_replay`
//! (`integration_tests/tests/governed_activation.rs`) drives this dispatch from the governed
//! activation through the seal, the opening, the successor-block clock, signerless ballots,
//! the closure and full restarts, and replays the certified rows independently.
//!
//! TODO(design §12.3, slice 5): no real-peer test drives a G3 enactment through this dispatch.

use iroha_data_model::{
    block::consensus::SumeragiRootScope,
    governance::{
        anonymous_ballot::{RuntimeEnactmentReceiptV1, RuntimeEnactmentResultsV1},
        types::BeaconSessionId,
    },
};
use mv::storage::StorageReadOnly as _;

use super::{
    StateBlock, StateBlockStartError, StateReadOnly as _, StateTransaction, WorldReadOnly,
};
use crate::{
    governance::parliament_anonymous::{
        AnonymousSortitionPulseV1,
        pass::GovernancePassErrorV1,
        world_pass::{
            AnonymousPassWorldErrorV1, GovernanceOwnerErrorV1, ParliamentPassInputsV1,
            SelectedResultOwner, run_governance_pass,
        },
    },
    smartcontracts::isi::sccp::governance_clock::SccpPassOwnerV1,
};

/// Run the governance block-start pass of `state` once, with `before_enactments` between
/// G2c and G3. A block that is not one of the global chain runs `before_enactments` alone.
///
/// # Errors
/// The refusal of the pass or of `before_enactments`. A local refusal is a deferral
/// ([`StateBlockStartError::Storage`] or [`StateBlockStartError::ExecutionDeferred`]).
pub(super) fn run<E: std::fmt::Debug>(
    state: &mut StateBlock<'_>,
    before_enactments: impl FnOnce(&mut StateBlock<'_>) -> Result<(), StateBlockStartError<E>>,
) -> Result<(), StateBlockStartError<E>> {
    if state.sumeragi_schedule.original_root_scope() != Some(SumeragiRootScope::Global) {
        return before_enactments(state);
    }
    run_on_global_chain(state, before_enactments)?;
    if crate::governance::application_poll::selected(&state.world) {
        use crate::governance::application_poll;
        // Parent time prevents a large timestamp jump from retiring a poll
        // that was still open when the proposer selected its inputs.
        let cutoff = state
            .native_execution_tip()
            .map_or(0, |tip| tip.creation_time_ms());
        let due = application_poll::due(&state.world, cutoff);
        if !due.is_empty() {
            let mut tx = state
                .try_transaction()
                .map_err(StateBlockStartError::Storage)?;
            application_poll::retire(&mut tx, due).map_err(|()| {
                StateBlockStartError::ExecutionDeferred(
                    ivm::error::ExecutionDeferral::VerifierArtifactsUnavailable.into(),
                )
            })?;
            tx.apply();
        }
    }
    // Never mark a probe, a lane, a child root or a failed block start as a poll carrier.
    state.application_poll_carrier = crate::governance::application_poll::selected(&state.world);
    Ok(())
}

/// [`run`] for a block of the global chain: the root's selection decides whether
/// Parliament's items exist.
///
/// # Errors
/// As [`run`].
pub(crate) fn run_on_global_chain<E: std::fmt::Debug>(
    state: &mut StateBlock<'_>,
    before_enactments: impl FnOnce(&mut StateBlock<'_>) -> Result<(), StateBlockStartError<E>>,
) -> Result<(), StateBlockStartError<E>> {
    // SPEC: §13.4 HC803 — Parliament's items run only where the selection installs them.
    let installed = crate::runtime::parliament_anonymous_installed(state.world.runtime_selection())
        .map_err(StateBlockStartError::Policy)?
        || cfg!(all(test, sumeragi_core_mutation = "HC803"));
    let parliament = installed.then(|| {
        let pulses = committed_pulses(state);
        ParliamentPassInputsV1 {
            pulse_at: move |slot: u64| pulses.iter().find(|pulse| pulse.height == slot).copied(),
            parent_time_ms: state
                .native_execution_tip()
                .map(|tip| tip.creation_time_ms()),
        }
    });
    let mut sccp = SccpPassOwnerV1::<E>::default();
    let report = run_governance_pass(state, parliament, &mut sccp, before_enactments)
        .map_err(start_error)?;
    require_committed_enactments(&state.world, &report.runtime_enactments)
        .map_err(StateBlockStartError::Policy)?;
    state.governance_due_applied = report.governance_due_applied();
    if installed {
        state.governance_start_outputs = Some(report.rows);
    }
    Ok(())
}

/// The authenticated native pulse of every slot an active attempt awaits at or below this
/// block's height: the pulse this block carries at its own height, which entered World in
/// the pristine stage, or one an earlier block committed. The same slot lookup as
/// the driver binds each draw to the authenticated PQ opening or the original
/// threshold signature. A missing or invalid pulse leaves the generation waiting.
fn committed_pulses(state: &StateBlock<'_>) -> Vec<AnonymousSortitionPulseV1> {
    use crate::governance::parliament::{ParliamentPlanWorldV1 as _, WorldPlanInputsV1};

    let height = state._curr_block.height().get();
    let network_id = *state.network_id();
    let session = BeaconSessionId::for_network_v1(&network_id);
    let inputs = WorldPlanInputsV1 {
        world: &state.world,
        network_id: &network_id,
    };
    let mut slots: Vec<u64> = state
        .world
        .parliament_anonymous_due
        .iter()
        .filter_map(|(id, _)| state.world.parliament_anonymous_attempts.get(id))
        .flat_map(|attempt| attempt.awaiting_slots())
        .filter(|slot| *slot <= height)
        .collect();
    slots.sort_unstable();
    slots.dedup();
    slots
        .into_iter()
        .filter_map(|slot| {
            let (pulse_id, output) = inputs.verified_pulse(session, slot)?;
            Some(AnonymousSortitionPulseV1 {
                beacon_session_id: session,
                height: slot,
                pulse_id,
                output,
            })
        })
        .collect()
}

/// Seal the G3 results of this block's pass: every receipt the selected result owner admitted is
/// exactly the row its effect's transaction committed to
/// `world.parliament_anonymous_runtime_enactments`. That table is canonical World State, so
/// the certified World state root of the block's result (`R`) binds each receipt; the native
/// block outputs stay closed. A disagreement is never produced by this release: the block is
/// abandoned. No root reaches a receipt yet: no compiled services profile selects the owner
/// and no production certificate exists without P1.
pub(crate) fn require_committed_enactments(
    world: &(impl WorldReadOnly + ?Sized),
    receipts: &[RuntimeEnactmentReceiptV1],
) -> Result<(), String> {
    // SPEC/N14: an admitted G3 receipt is published only as its committed World row.
    let committed = world.parliament_anonymous_runtime_enactments();
    for receipt in receipts {
        if committed.get(&receipt.governance_attempt_id) != Some(receipt) {
            return Err(format!(
                "governance block-start pass: runtime enactment receipt of {:?} is not its \
                 committed World row",
                receipt.governance_attempt_id
            ));
        }
    }
    Ok(())
}

/// The block-start refusal of a pass that did not complete.
fn start_error<E: std::fmt::Debug>(
    error: GovernancePassErrorV1<GovernanceOwnerErrorV1<StateBlockStartError<E>>>,
) -> StateBlockStartError<E> {
    match error {
        GovernancePassErrorV1::Owner(GovernanceOwnerErrorV1::Foreign(error)) => error,
        GovernancePassErrorV1::Owner(GovernanceOwnerErrorV1::Parliament(error)) => {
            parliament_error(error)
        }
        GovernancePassErrorV1::Policy(reason) => StateBlockStartError::Policy(reason.into()),
        cursor => StateBlockStartError::Policy(format!("governance block-start pass: {cursor:?}")),
    }
}

/// The block-start refusal of a Parliament item. A refusal the node cannot decide (World
/// storage admission, its proof profile, a pinned frame, the verifier backend or an
/// allocation) defers the block; any other refusal of a listed item abandons it.
pub(crate) fn parliament_error<E: std::fmt::Debug>(
    error: AnonymousPassWorldErrorV1,
) -> StateBlockStartError<E> {
    use ivm::error::ExecutionDeferral;

    // SPEC: §13.4 HC805 — a local refusal defers the block and is never a verdict.
    let local = error.is_local() && !cfg!(all(test, sumeragi_core_mutation = "HC805"));
    match error {
        AnonymousPassWorldErrorV1::Storage(error) if local => StateBlockStartError::Storage(error),
        AnonymousPassWorldErrorV1::Execution(original) if local => StateBlockStartError::ExecutionDeferred(original),
        AnonymousPassWorldErrorV1::Receipt(
            iroha_data_model::governance::anonymous_ballot::AnonymousBallotCodecErrorV1::DecodeUnavailable(original),
        ) if local => StateBlockStartError::ExecutionDeferred(original.into()),
        AnonymousPassWorldErrorV1::Output(_) | AnonymousPassWorldErrorV1::Results(_) if local => {
            StateBlockStartError::ExecutionDeferred(ExecutionDeferral::AllocationUnavailable.into())
        }
        _ if local => StateBlockStartError::ExecutionDeferred(
            ExecutionDeferral::VerifierArtifactsUnavailable.into(),
        ),
        error => StateBlockStartError::Policy(format!("governance block-start pass: {error}")),
    }
}

impl StateTransaction<'_, '_> {
    /// Publish a G3 receipt and its original child after all State owners authorize apply.
    /// An admission refusal drops the still-private child with its effect and terminal row.
    pub(crate) fn publish_parliament_enactment(
        mut self,
        _selected: &SelectedResultOwner,
        receipt: RuntimeEnactmentReceiptV1,
        results: &mut RuntimeEnactmentResultsV1,
    ) -> Result<(), AnonymousPassWorldErrorV1> {
        use crate::smartcontracts::isi::triggers::set::lifecycle_journal::LifecycleJournalFailure;
        use AnonymousPassWorldErrorV1 as Error;
        if let Err(reason) = self.prepare_apply() {
            self.require_storage_admission().map_err(Error::Storage)?;
            self.ensure_execution_ready().map_err(Error::Execution)?;
            return Err(match self.world.triggers.lifecycle_failure() {
                Some(LifecycleJournalFailure::OutputLimit(_)) => Error::World(reason),
                Some(LifecycleJournalFailure::Allocation(_)) => {
                    Error::Execution(ivm::ExecutionDeferral::AllocationUnavailable.into())
                }
                _ => Error::Execution(ivm::ExecutionDeferral::LocalInvariantViolation.into()),
            });
        }
        results.admit(receipt).map_err(Error::Results)?;
        self.apply_prepared();
        Ok(())
    }
}

impl StateBlock<'_> {
    /// `governance_due_applied` of this block's pass (`specs/sccp.md` §4.7.2, K2): the
    /// prelude established a casting clock or at least one G1–G3 item was processed.
    pub(crate) fn governance_due_applied(&self) -> bool {
        self.governance_due_applied
    }

    /// Whether this block's pass ran Parliament's items: the block belongs to the global
    /// chain's ordinary carrier and its root's selection installs the anonymous family.
    /// Only such a block may decide a Parliament ballot
    /// (`specs/parliament_private_ballot_design.md` §3.6 and §12.3 slice 4).
    pub(crate) fn parliament_pass_ran(&self) -> bool {
        self.governance_start_outputs.is_some()
    }

    /// The governance block-start rows this block's pass emitted, in emission order; `None`
    /// when the block reserves no governance-start partition.
    #[cfg(test)]
    pub(crate) fn governance_start_rows(
        &self,
    ) -> Option<&[iroha_data_model::block::execution_output::ExecutionOutputV1]> {
        self.governance_start_outputs
            .as_ref()
            .map(iroha_data_model::block::output_budget::GovernanceStartOutputBudgetV1::rows)
    }
}

#[cfg(test)]
mod tests {
    use iroha_data_model::{
        block::output_budget::GovernanceStartOutputBudgetErrorV1,
        governance::anonymous_ballot::{
            AnonymousBallotCodecErrorV1, RuntimeEnactmentResultsErrorV1,
        },
    };

    use super::*;
    use crate::smartcontracts::isi::sccp::test_support::{blank_state, header};

    #[test]
    fn the_seal_binds_each_admitted_receipt_to_its_committed_world_row() {
        use iroha_data_model::governance::types::GovernanceAttemptStatusV1;
        let receipt = RuntimeEnactmentReceiptV1 {
            anchor: iroha_data_model::governance::GovernanceAnchorV1 {
                height: 5,
                position: 0,
                timestamp_ms: 300_000,
            },
            governance_attempt_id: iroha_data_model::governance::types::GovernanceAttemptId::new(
                [4; 32],
            ),
            status: GovernanceAttemptStatusV1::Enacted,
            stage: iroha_data_model::governance::types::GovernanceStageV1::default(),
            attempt_state_digest: [4; 64].into(),
        };
        let world = crate::state::World::new();
        assert!(require_committed_enactments(&world.view(), &[]).is_ok());
        assert!(
            require_committed_enactments(&world.view(), &[receipt]).is_err(),
            "an admitted receipt without its committed row never seals"
        );
        let mut block = world.block();
        block
            .parliament_anonymous_runtime_enactments
            .insert(receipt.governance_attempt_id, receipt);
        block.commit();
        assert!(require_committed_enactments(&world.view(), &[receipt]).is_ok());
        for changed in [
            RuntimeEnactmentReceiptV1 {
                status: GovernanceAttemptStatusV1::Superseded,
                ..receipt
            },
            RuntimeEnactmentReceiptV1 {
                attempt_state_digest: [5; 64].into(),
                ..receipt
            },
            RuntimeEnactmentReceiptV1 {
                anchor: iroha_data_model::governance::GovernanceAnchorV1 {
                    position: 1,
                    ..receipt.anchor
                },
                ..receipt
            },
        ] {
            assert!(
                require_committed_enactments(&world.view(), &[changed]).is_err(),
                "a receipt that differs from its committed row never seals"
            );
        }
    }

    #[test]
    fn a_local_refusal_defers_the_block_and_a_verdict_abandons_it() {
        for local in [
            AnonymousPassWorldErrorV1::Output(GovernanceStartOutputBudgetErrorV1::Allocation),
            AnonymousPassWorldErrorV1::Receipt(AnonymousBallotCodecErrorV1::FrameLayout(
                "a pinned frame the node cannot produce",
            )),
            AnonymousPassWorldErrorV1::Results(RuntimeEnactmentResultsErrorV1::Allocation),
        ] {
            assert!(local.is_local());
            assert!(
                matches!(
                    parliament_error::<()>(local),
                    StateBlockStartError::ExecutionDeferred(_)
                ),
                "a local refusal of the governance pass defers the block and is never a verdict"
            );
        }
        for verdict in [
            AnonymousPassWorldErrorV1::World("tables that disagree"),
            AnonymousPassWorldErrorV1::Policy("a committed parameter that does not decode"),
            AnonymousPassWorldErrorV1::Output(GovernanceStartOutputBudgetErrorV1::Refused(
                "rows beyond the checked capacity",
            )),
            AnonymousPassWorldErrorV1::Results(RuntimeEnactmentResultsErrorV1::Capacity),
            AnonymousPassWorldErrorV1::Results(RuntimeEnactmentResultsErrorV1::DuplicateAttempt),
        ] {
            assert!(!verdict.is_local());
            assert!(matches!(
                parliament_error::<()>(verdict),
                StateBlockStartError::Policy(_)
            ));
        }
    }

    #[test]
    fn a_block_outside_the_global_chain_runs_the_baseline_enactments_alone() {
        // A block without a native schedule request has no root scope: no pass, no
        // partition, and the step before the enactments still runs exactly once.
        let state = blank_state();
        let mut block = state.block(header(2));
        let mut calls = 0;
        run::<()>(&mut block, |_| {
            calls += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(calls, 1);
        assert!(!block.governance_due_applied());
        assert!(block.governance_start_rows().is_none());
        assert!(
            !block.parliament_pass_ran(),
            "a block outside the global chain has no board to decide a ballot against"
        );
    }

    #[test]
    fn the_global_chain_of_a_root_without_the_family_reserves_no_partition() {
        let state = blank_state();
        let mut block = state.block(header(2));
        let mut calls = 0;
        run_on_global_chain::<()>(&mut block, |_| {
            calls += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(calls, 1);
        assert!(!block.governance_due_applied());
        assert!(
            block.governance_start_rows().is_none(),
            "a root whose selection does not install the anonymous family reserves no governance-start partition"
        );
        assert!(!block.parliament_pass_ran());
    }
}
