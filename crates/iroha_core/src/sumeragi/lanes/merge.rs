//! The global chain's lane merge (`specs/sumeragi_lanes.md` §4.2–§4.3).
//!
//! A global block names, per lane, the next contiguous certified lane heights
//! ([`SumeragiLaneMerge`]). [`expand`] checks those references against the committed lane state
//! and the node's lane stores, and turns the merged lane blocks into the entrypoints the block
//! executes after its own transactions: lanes ascending, lane heights ascending, batch order.
//!
//! A merged transaction that the global chain must not execute is dropped from the executed
//! block with no effect and no fee: it is carried by a stale lane block, routed to another lane
//! at this height, already committed or earlier in the block, or not admissible in a block at
//! this height. Every such rule reads the committed pre-state and the block alone, so every
//! honest node executes the same entrypoints. Only a malformed reference (a lane that is not
//! active, a gap, an oversized range, a tip that differs from the lane's committed block, or
//! more work than the block's input slots, `MergeBudget`) makes the global block invalid.
//! A fresh lane block too large for any global block is merged without effect.

use crate::execution_attempt::ExecutionAttemptError as Attempt;

use std::{borrow::Cow, collections::BTreeMap, time::Duration};

use iroha_allocation::{AllocationBudget, ChargedBuffer, ChargedBufferError};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    block::{ExternalExecutionContext, SignedBlock},
    parameter::execution_output::MERGED_INPUT_OVERHEAD_BYTES,
    sumeragi_lanes::{
        SumeragiLaneMerge, SumeragiLanePolicy, SumeragiLaneRecord, SumeragiLaneState,
    },
    transaction::{SignedTransaction, TransactionEntrypoint},
};
use iroha_model_base::topology::LaneId;
use iroha_sumeragi::types::Hash32;

use super::{LaneBatch, ProposalReadScope, lane_policy, routing::GLOBAL_LANE};
pub use crate::sumeragi::payload::MergeProposal;
use crate::{
    state::{
        State, StateReadOnly, StateReadOnlyWithTransactions, StateView, WorldReadOnly,
        is_stable_state_view_generation,
    },
    tx::{AcceptedTransaction, HeldBlockInputs},
};

/// A committed lane block as the node's lane store holds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommittedLaneBlock {
    /// Core block hash.
    pub block_hash: Hash32,
    /// Certified result `R`.
    pub result: Hash32,
    /// The authenticated `len(payload)` of the lane block header: an upper bound on the bytes
    /// its merged transactions occupy in the executed global block (§4.2).
    pub payload_len: u32,
    /// The decoded payload; `None` when a (Byzantine) lane committee certified bytes that are
    /// not a lane batch — such a block is merged without effect.
    pub batch: Option<LaneBatch>,
}

/// The node's committed lane blocks: the lane stores of the lane instances it follows.
pub trait LaneBlockSource: Send + Sync {
    /// The committed tip height of incarnation `incarnation` of `lane`, or `None` if the node
    /// does not follow it.
    ///
    /// # Errors
    /// Storage corruption, I/O, unresolved authenticated authority or resource refusal.
    fn tip(
        &self,
        lane: LaneId,
        incarnation: &[u8; 32],
    ) -> Result<Option<u64>, Attempt<std::io::Error>>;
    /// The committed block at `height`.
    ///
    /// # Errors
    /// Storage corruption, I/O, unresolved authenticated authority or resource refusal.
    fn block(
        &self,
        lane: LaneId,
        incarnation: &[u8; 32],
        height: u64,
    ) -> Result<Option<CommittedLaneBlock>, Attempt<std::io::Error>>;
    /// Read local proposal work under the exact caller-owned request. A refusal keeps that
    /// request's original job; actual historical readers use `block` independently.
    ///
    /// # Errors
    /// Storage, authentication, original-pool refusal or another live request owns the slot.
    fn proposal_block(
        &self,
        lane: LaneId,
        incarnation: &[u8; 32],
        height: u64,
        request: &ProposalReadScope,
    ) -> Result<Option<CommittedLaneBlock>, Attempt<std::io::Error>>;
    /// Read an incoming proposal's exact committed frame under its original request.
    /// This grants no tip or local selection authority to read-only replay sources.
    ///
    /// # Errors
    /// Original storage, authentication, pool refusal or another live request owns the slot.
    fn execution_block(
        &self,
        lane: LaneId,
        incarnation: &[u8; 32],
        height: u64,
        request: &ProposalReadScope,
    ) -> Result<Option<CommittedLaneBlock>, Attempt<std::io::Error>>;
    /// Wait for one incoming proposal's referenced height under that same request.
    /// Refused recovery remains owned by this request, not implicit historical demand.
    ///
    /// # Errors
    /// Original storage, authentication, pool refusal or another live request owns the slot.
    fn execution_wait_for(
        &self,
        lane: LaneId,
        incarnation: &[u8; 32],
        height: u64,
        timeout: Duration,
        request: &ProposalReadScope,
    ) -> Result<bool, Attempt<std::io::Error>>;
    /// Finish bounded cancellation cleanup after the original proposal owner is dropped.
    /// Implementations may release only cancelled proposal interest, never historical work.
    /// This lifecycle hook performs no native I/O and does not wait for a read lock.
    fn release_cancelled_proposal_reads(&self);

    /// Block until the committed tip reaches `height` or `timeout` passes; whether it did.
    ///
    /// # Errors
    /// Store recovery could not complete; failure is never reported as a missing height.
    fn wait_for(
        &self,
        lane: LaneId,
        incarnation: &[u8; 32],
        height: u64,
        timeout: Duration,
    ) -> Result<bool, Attempt<std::io::Error>>;
}

/// A node that follows no lane.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoLanes;

impl LaneBlockSource for NoLanes {
    fn tip(
        &self,
        _lane: LaneId,
        _incarnation: &[u8; 32],
    ) -> Result<Option<u64>, Attempt<std::io::Error>> {
        Ok(None)
    }
    fn block(
        &self,
        _lane: LaneId,
        _incarnation: &[u8; 32],
        _height: u64,
    ) -> Result<Option<CommittedLaneBlock>, Attempt<std::io::Error>> {
        Ok(None)
    }
    fn proposal_block(
        &self,
        _: LaneId,
        _: &[u8; 32],
        _: u64,
        _: &ProposalReadScope,
    ) -> Result<Option<CommittedLaneBlock>, Attempt<std::io::Error>> {
        Ok(None)
    }
    fn execution_block(
        &self,
        _: LaneId,
        _: &[u8; 32],
        _: u64,
        _: &ProposalReadScope,
    ) -> Result<Option<CommittedLaneBlock>, Attempt<std::io::Error>> {
        Ok(None)
    }
    fn execution_wait_for(
        &self,
        _: LaneId,
        _: &[u8; 32],
        _: u64,
        _: Duration,
        _: &ProposalReadScope,
    ) -> Result<bool, Attempt<std::io::Error>> {
        Ok(false)
    }
    fn release_cancelled_proposal_reads(&self) {}
    fn wait_for(
        &self,
        _lane: LaneId,
        _incarnation: &[u8; 32],
        _height: u64,
        _timeout: Duration,
    ) -> Result<bool, Attempt<std::io::Error>> {
        Ok(false)
    }
}

/// Why a global block's lane merge cannot be expanded.
#[derive(Debug, thiserror::Error)]
pub enum MergeError {
    /// The same State published a new cut; reacquire the exact proposal and lane inputs.
    #[error(
        "lane source publication changed ({authenticated_generation} -> {observed_generation})"
    )]
    SourceChanged {
        /// Generation bound by the original lane expansion.
        authenticated_generation: u64,
        /// Generation observed at its next source check.
        observed_generation: u64,
    },
    /// Original State reader refusal, preserving its actual physical release source.
    #[error(transparent)]
    StateView(#[from] crate::state::StateViewError),
    /// Original routing State could not be read locally; the certified input remains retryable.
    #[error("lane routing deferred: {0}")]
    RoutingDeferred(#[from] crate::execution_attempt::ExecutionDeferred),
    /// Original merge scratch refused its finite operation budget; retain the exact proposal.
    #[error("lane merge resource deferred: {0}")]
    ResourceDeferred(crate::execution_attempt::ExecutionDeferred),
    /// Local storage failed; this does not prove that a peer's global block is invalid.
    #[error("lane storage failed: {0}")]
    Storage(#[source] Attempt<std::io::Error>),
    /// The node has not committed the referenced lane blocks yet: execution waits.
    #[error("lane blocks are not available yet: {0}")]
    Pending(String),
    /// The merge is malformed: the global block is invalid.
    #[error("invalid lane merge: {0}")]
    Invalid(String),
}

/// What the lane step of a global block reads (§4.3 step 4, §6.1).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaneStepInput {
    /// Elastic IDs in the authenticated parent used for routing this block. Execution
    /// can replace the policy before the lane step runs, even without a merge section.
    pub parent_elastic: Option<std::ops::Range<LaneId>>,
    /// The block's merges.
    pub merges: Vec<SumeragiLaneMerge>,
    /// Executed transactions per carrying lane (lane `0`: the block's own).
    pub executed: BTreeMap<LaneId, u64>,
    /// The block's own transactions routed to another lane, per lane (§6.4).
    pub rescued: BTreeMap<LaneId, u64>,
    /// The block's creation time (ms since the Unix epoch).
    pub time_ms: u64,
}

/// Source-bound merged entrypoints and lane step from one exact original proposal.
/// Only `expand` can create it; it cannot move to another proposal, State, or publication.
pub struct Expansion<'state> {
    state: &'state State,
    generation: u64,
    source: iroha_crypto::HashOf<iroha_data_model::block::BlockHeader>,
    entrypoints: Vec<TransactionEntrypoint>,
    contexts: Vec<ExternalExecutionContext>,
    step: LaneStepInput,
    // Refused global inputs prevent both duplicate hashing and root materialization.
    held: HeldBlockInputs,
}
impl std::fmt::Debug for Expansion<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Expansion")
            .field("generation", &self.generation)
            .field("source", &self.source)
            .field("entrypoints", &self.entrypoints)
            .field("contexts", &self.contexts)
            .field("step", &self.step)
            .finish_non_exhaustive()
    }
}
impl Expansion<'_> {
    /// Refuse a local receiver substitution or publication change before interpreting peer work.
    pub(crate) fn validate_publication(&self, state: &State) -> Result<(), MergeError> {
        if !std::ptr::eq(self.state, state) {
            return Err(MergeError::Pending(
                "expansion differs from original State owner".into(),
            ));
        }
        let observed_generation = state.state_view_generation();
        if !is_stable_state_view_generation(self.generation, observed_generation) {
            return Err(MergeError::SourceChanged {
                authenticated_generation: self.generation,
                observed_generation,
            });
        }
        Ok(())
    }
    /// Consume the original expansion after native proposal-wire validation, preserving
    /// the original proposal on refusal and moving the exact lane step into execution.
    /// A held input leaves the original proposal intact. Its refusal must go to the
    /// static gate before execution and can never stand for an empty lane suffix.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    pub(crate) fn apply(
        mut self,
        proposal: SignedBlock,
        state: &State,
        generation: u64,
    ) -> Result<(SignedBlock, LaneStepInput, HeldBlockInputs), (SignedBlock, MergeError)> {
        if let Err(error) = self.validate_publication(state) {
            return Err((proposal, error));
        }
        if !is_stable_state_view_generation(self.generation, generation) {
            return Err((
                proposal,
                MergeError::SourceChanged {
                    authenticated_generation: self.generation,
                    observed_generation: generation,
                },
            ));
        }
        if proposal.hash() != self.source {
            return Err((
                proposal,
                MergeError::Invalid("expansion differs from original proposal".into()),
            ));
        }
        if proposal.lane_merge().is_none() {
            if !self.entrypoints.is_empty()
                || !self.contexts.is_empty()
                || !self.step.merges.is_empty()
            {
                return Err((
                    proposal,
                    MergeError::Invalid("expansion invents an unsigned merge".into()),
                ));
            }
            return Ok((proposal, self.step, self.held));
        }
        // Recheck the borrowed inputs of the exact consuming proposal. The expansion
        // owns no transferable permission to hash. with_merged_entrypoints hashes the
        // entire prefix and replaces its original Merkle root, even for an empty suffix.
        if self.held.is_empty() {
            let view = state.query_view();
            let Some(checked) = crate::block::ValidBlock::gate_inputs_before_validation(
                &proposal,
                &view,
                state.pipeline_parallelism().pool().as_deref(),
            ) else {
                return Err((
                    proposal,
                    MergeError::RoutingDeferred(
                        ivm::error::ExecutionDeferral::CryptoAdmissionPolicyUnavailable.into(),
                    ),
                ));
            };
            if proposal.header().height().get() > 2
                && let Err(reason) =
                    crate::block::ValidBlock::validate_proposal_commitments_after_gate(
                        &proposal,
                        Some(&checked),
                    )
            {
                return Err((proposal, MergeError::Invalid(reason)));
            }
            self.held = checked.into_refusals();
        }
        if !self.held.is_empty() {
            // Preserve the structural failures of with_merged_entrypoints. All lane
            // candidates and reads have already been checked, but no execution may run.
            if !proposal.is_resultless_proposal() {
                return Err((
                    proposal,
                    MergeError::Invalid(
                        "only a resultless proposal takes merged entrypoints".into(),
                    ),
                ));
            }
            if proposal.execution_context().is_none_or(|context| {
                context.external.len() != proposal.external_entrypoint_count()
            }) {
                return Err((
                    proposal,
                    MergeError::Invalid(
                        "existing contexts do not align with the entrypoints".into(),
                    ),
                ));
            }
            return Ok((proposal, self.step, self.held));
        }
        match proposal.with_merged_entrypoints(self.entrypoints, self.contexts) {
            Ok(executed) => Ok((executed, self.step, self.held)),
            Err((proposal, _merged, _contexts, reason)) => {
                Err((proposal, MergeError::Invalid(reason.to_owned())))
            }
        }
    }
}

/// The transactions a global block may execute at most: the on-chain transaction cap and the
/// execution output's network input capacity.
pub(super) fn block_capacity(world: &impl WorldReadOnly) -> usize {
    let parameters = world.parameters().block();
    let inputs = parameters
        .fastpq_source()
        .maximum_network_inputs(parameters.execution_output())
        .map_or(0, |inputs| usize::try_from(inputs).unwrap_or(usize::MAX));
    usize::try_from(parameters.max_transactions().get())
        .unwrap_or(usize::MAX)
        .min(inputs)
}

/// The input slots of one global block (`specs/sumeragi_lanes.md` §4.2). Each own transaction
/// takes one slot; a fresh merged lane block takes [`MergeBudget::frame_cost`] slots, so the
/// merged bytes never exceed the executed-wire room a full proposal and full outputs leave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MergeBudget {
    /// Slots of the block: [`block_capacity`].
    pub(super) capacity: usize,
    /// Executed-wire bytes of merged work one slot carries.
    pub(super) slot_bytes: u64,
}

impl MergeBudget {
    /// Bound extra routing work to four block widths, even on a saturated
    /// lane-only page. The ordinary candidate scan keeps its full lookahead.
    pub(super) fn direct_scan_limit(self) -> std::num::NonZeroUsize {
        crate::sumeragi::payload::queue_scan_limit(self.capacity).min(
            std::num::NonZeroUsize::new(self.capacity.saturating_mul(4))
                .unwrap_or(std::num::NonZeroUsize::MIN),
        )
    }

    /// A local packing hint for ordinary Global work sharing a block with
    /// certified lanes. Count only ready, directly routed inputs on this page.
    /// A hint neither authorizes execution nor advances the Global FIFO cursor.
    pub(super) fn direct_share<'a>(
        self,
        inputs: &super::routing::RoutingInputs<'a, impl WorldReadOnly>,
        height: u64,
        pending: &[crate::queue::QueuedTransaction],
        now: Duration,
        literals: &mut super::routing::QueueLiterals<'a>,
    ) -> Result<usize, crate::execution_attempt::ExecutionDeferred> {
        let lanes = inputs
            .lanes
            .lanes
            .iter()
            .filter(|record| record.admits_anchor(height.saturating_sub(1)))
            .count();
        if lanes == 0 || self.capacity < 2 || cfg!(all(test, sumeragi_core_mutation = "HC1039")) {
            return Ok(0);
        }
        let share = self.capacity.div_ceil(lanes.saturating_add(1));
        let mut direct = 0;
        for tx in pending.iter().take(self.direct_scan_limit().get()) {
            let created = tx.entrypoint().creation_time_ms();
            if matches!(tx.entrypoint(), TransactionEntrypoint::AnonymousBallot(_))
                || created.is_some_and(|ms| Duration::from_millis(ms) > now)
            {
                continue;
            }
            if let Some(lane) = inputs.route_with_literals(tx.as_accepted(), height, literals)?
                && inputs.global_candidate(lane, created)
            {
                direct += 1;
                if direct == share {
                    break;
                }
            }
        }
        Ok(direct)
    }

    /// The budget of the global block at `height` over the committed `world`: the
    /// executed-wire room ([`ExecutionOutputPolicyV1::merged_wire_budget`] at the block's
    /// scheduled `max_block_bytes`) divided evenly among [`block_capacity`] slots. `None`
    /// while `height` has no scheduled parameters.
    ///
    /// [`ExecutionOutputPolicyV1::merged_wire_budget`]:
    ///     iroha_data_model::parameter::execution_output::ExecutionOutputPolicyV1::merged_wire_budget
    pub(super) fn at(world: &impl WorldReadOnly, height: u64) -> Option<Self> {
        let max_block_bytes = world
            .consensus_schedule()
            .get(height)?
            .params()
            .max_block_bytes;
        let merged_bytes = world
            .parameters()
            .block()
            .execution_output()
            .merged_wire_budget(max_block_bytes);
        Some(Self::new(block_capacity(world), merged_bytes))
    }

    fn new(capacity: usize, merged_bytes: u64) -> Self {
        let slot_bytes = u64::try_from(capacity)
            .ok()
            .filter(|slots| *slots != 0)
            .map_or(0, |slots| merged_bytes / slots);
        Self {
            capacity,
            slot_bytes,
        }
    }

    /// Target for fresh lane frames and additional merge work. Give the
    /// verified ballot partition its reserved slots and keep one direct input
    /// opportunity alongside it. This never reprices an already certified
    /// frame or changes the validation budget or bytes per slot.
    pub(super) fn fresh_capacity(self, slots: usize) -> usize {
        if slots == 0 {
            self.capacity
        } else {
            self.capacity.saturating_sub(slots.saturating_add(1))
        }
    }

    /// Slots a fresh merged lane block with `transactions` inputs and lane payload length
    /// `payload_len` takes: its inputs, or its executed bytes (`payload_len` and
    /// [`MERGED_INPUT_OVERHEAD_BYTES`] per input) in slots, whichever is larger. A block without
    /// inputs adds no executed bytes and takes none.
    pub(super) fn frame_cost(self, transactions: usize, payload_len: u64) -> usize {
        if transactions == 0 {
            return 0;
        }
        let bytes = u64::try_from(transactions)
            .unwrap_or(u64::MAX)
            .saturating_mul(MERGED_INPUT_OVERHEAD_BYTES)
            .saturating_add(payload_len);
        let byte_slots = if self.slot_bytes == 0 {
            usize::MAX
        } else {
            usize::try_from(bytes.div_ceil(self.slot_bytes)).unwrap_or(usize::MAX)
        };
        transactions.max(byte_slots)
    }

    /// Slots the transactions of the fresh merged lane `block` with `batch` take, or `None`
    /// when they cannot fit even an otherwise empty global block: such a block is merged
    /// without effect, like a stale one, so no certified lane block stalls its lane.
    pub(super) fn slots(self, block: &CommittedLaneBlock, batch: &LaneBatch) -> Option<usize> {
        let cost = self.frame_cost(batch.transactions.len(), u64::from(block.payload_len));
        // SPEC: §13.4 HC820 — a frame too large for any global block is merged without effect.
        (cost <= self.capacity || cfg!(all(test, sumeragi_core_mutation = "HC820"))).then_some(cost)
    }
}
/// Check the merge references of `proposal` (global height `h`) against the committed
/// pre-state and the node's lane stores, waiting up to `wait` for lane blocks, and expand them.
/// The exact State owner and stable publication are retained before releasing the read view.
///
/// # Errors
/// [`MergeError::Pending`] while referenced lane blocks are not committed locally;
/// [`MergeError::Invalid`] for a malformed merge.
/// [`MergeError::Storage`] preserves local storage/authority/resource failures unchanged.
pub fn expand<'state>(
    state: &'state State,
    proposal: &SignedBlock,
    source: &dyn LaneBlockSource,
    wait: Duration,
    request: &mut ProposalReadScope,
) -> Result<Expansion<'state>, MergeError> {
    expand_for_validation(
        state,
        proposal,
        source,
        wait,
        request,
        HeldBlockInputs::default(),
    )
}

/// Preserve the driver's original gate refusals through every lane check, without
/// imposing them before any independent source, routing, capacity or timing check.
pub(crate) fn expand_for_validation<'state>(
    state: &'state State,
    proposal: &SignedBlock,
    source: &dyn LaneBlockSource,
    wait: Duration,
    request: &mut ProposalReadScope,
    held: HeldBlockInputs,
) -> Result<Expansion<'state>, MergeError> {
    let budget = state.ivm_execution_budget();
    budget.with_deferred_refund_notifications(|_| {
        let publication = state.view_publication_release();
        let generation = state.state_view_generation();
        let view = state.try_view_once()?;
        let expanded = expand_from_view(
            state, generation, &view, proposal, source, wait, request, held,
        );
        drop(view);
        if !is_stable_state_view_generation(generation, state.state_view_generation()) {
            return Err(MergeError::StateView(crate::state::StateViewError::Busy(
                publication,
            )));
        }
        expanded
    })
}

#[allow(clippy::too_many_arguments)]
fn expand_from_view<'state>(
    state: &'state State,
    generation: u64,
    view: &StateView<'_>,
    proposal: &SignedBlock,
    source: &dyn LaneBlockSource,
    wait: Duration,
    request: &mut ProposalReadScope,
    mut held: HeldBlockInputs,
) -> Result<Expansion<'state>, MergeError> {
    let height = proposal.header().height().get();
    let time_ms = u64::try_from(proposal.header().creation_time().as_millis()).unwrap_or(u64::MAX);
    let lanes = view.world().sumeragi_lanes();
    let routing = super::routing::RoutingSnapshot::of(view).map_err(MergeError::RoutingDeferred)?;
    let policy = routing.policy();
    let inputs = routing.inputs(view.world());
    let own = proposal.external_entrypoints_slice();
    let mut step = LaneStepInput {
        parent_elastic: policy
            .and_then(|policy| policy.autoscale.as_ref())
            .map(|scale| scale.min_lane..scale.max_lane_exclusive),
        time_ms,
        ..LaneStepInput::default()
    };
    step.executed
        .insert(GLOBAL_LANE, u64::try_from(own.len()).unwrap_or(u64::MAX));
    // The block's gate over its own signed inputs, before routing derives any digest from
    // one (`specs/account_id_commitment.md` section 9.4, D2). Only an input it covers is
    // routed. With the caller's held refusals, or with no gate (an unreadable policy, which
    // the merge below or validation refuses at its own place), no own signed input is
    // routed: such a block is never accepted, so its rescue counts are never used.
    let checked = if held.is_empty() && (routing.has_lanes() || proposal.lane_merge().is_some()) {
        crate::block::ValidBlock::gate_inputs_before_validation(
            proposal,
            view,
            state.pipeline_parallelism().pool().as_deref(),
        )
    } else {
        None
    };
    if routing.has_lanes() {
        for entrypoint in own {
            if !own_input_covered(entrypoint, checked.as_ref()) {
                continue;
            }
            let accepted = AcceptedTransaction::new_unchecked_entrypoint(Cow::Borrowed(entrypoint));
            let lane = inputs.route(&accepted, height)?.ok_or_else(|| {
                MergeError::Invalid("concrete dataspace has no active native execution lane".into())
            })?;
            if lane != GLOBAL_LANE {
                *step.rescued.entry(lane).or_default() += 1;
            }
        }
    }
    let Some(section) = proposal.lane_merge() else {
        // The fresh gate's refusals are the block's held refusals without a merge too, so the
        // rescue counts above and static validation see the same refusals.
        if let Some(inputs) = checked {
            held = inputs.into_refusals();
        }
        return Ok(Expansion {
            state,
            generation,
            source: proposal.hash(),
            entrypoints: Vec::new(),
            contexts: Vec::new(),
            step,
            held,
        });
    };
    if section.merged_count != 0 {
        return Err(MergeError::Invalid(
            "a proposal carries merged entrypoints".into(),
        ));
    }
    if section.merges.is_empty() {
        return Err(MergeError::Invalid("an empty merge section".into()));
    }
    let Some(policy) = policy else {
        return Err(MergeError::Invalid("the chain has no lane policy".into()));
    };
    request
        .admit(&state.ivm_execution_budget())
        .map_err(MergeError::Storage)?;
    let blocks = load(
        &section.merges,
        lanes,
        policy,
        height,
        source,
        wait,
        request,
    )?;
    step.merges.clone_from(&section.merges);
    let budget = MergeBudget::at(view.world(), height).ok_or_else(|| {
        MergeError::Pending(format!(
            "global height {height} has no scheduled parameters"
        ))
    })?;
    // Candidates: the transactions of fresh merged blocks that fit a global block, in
    // execution order. Own transactions and those blocks must fit the block's input slots.
    let mut slots = own.len();
    let mut candidates = Vec::new();
    for (lane, stale, block) in blocks {
        let Some(cost) = block
            .batch
            .as_ref()
            .filter(|_| !stale)
            .and_then(|batch| budget.slots(&block, batch))
        else {
            continue;
        };
        slots = slots.saturating_add(cost);
        let transactions = block.batch.into_iter().flat_map(|batch| batch.transactions);
        candidates.extend(transactions.map(|tx| (lane, tx)));
    }
    // SPEC: §13.4 HC818 — expansion bounds merged work by input slots, not inputs alone.
    let slots = if cfg!(all(test, sumeragi_core_mutation = "HC818")) {
        own.len().saturating_add(candidates.len())
    } else {
        slots
    };
    if slots > budget.capacity {
        return Err(MergeError::Invalid(
            "the merged work exceeds the block's input slots".into(),
        ));
    }
    let floor = candidates
        .iter()
        .map(|(_, tx)| time_floor(std::slice::from_ref(tx)))
        .max()
        .unwrap_or(0);
    if floor != section.time_floor_ms {
        return Err(MergeError::Invalid(format!(
            "the merge time floor is {} ms, not {floor} ms",
            section.time_floor_ms
        )));
    }
    // Certified lane candidates are independent of the proposed global prefix.
    // Keep the full original scratch charge and all candidate checks, even when
    // the prefix is refused. No candidate in that case can ever be materialized.
    let admission = Admissibility::of(view)?;
    // Each candidate's own checks before its identity (time, L, W1 to W4, bundle and A)
    // run before anything hashes or routes it. A refused candidate is dropped unhashed.
    let mut identities = MergeIdentityIndex::new(
        own,
        &candidates,
        |tx| admission.checks_before_identity(tx, proposal),
        &state.ivm_execution_budget(),
        checked.as_ref(),
    )?;
    if let Some(inputs) = checked {
        held = inputs.into_refusals();
    } else if held.is_empty() {
        return Err(MergeError::RoutingDeferred(
            ivm::error::ExecutionDeferral::CryptoAdmissionPolicyUnavailable.into(),
        ));
    }
    let mut expansion = Expansion {
        state,
        generation,
        source: proposal.hash(),
        entrypoints: Vec::new(),
        contexts: Vec::new(),
        step,
        held,
    };
    for (index, (lane, tx)) in candidates.into_iter().enumerate() {
        // A candidate refused before its identity was never hashed: drop it. A signerless
        // ballot executes on lane zero of the global chain only, so one a lane block carried
        // is dropped there like any other inadmissible merged input
        // (`specs/parliament_private_ballot_design.md` §3.6).
        let Some(cached) = identities.candidates.as_slice()[index] else {
            continue;
        };
        let accepted = AcceptedTransaction::new_unchecked_entrypoint(Cow::Borrowed(&tx));
        let hash = cached.carrier;
        if inputs.route(&accepted, height)? != Some(lane)
            || view.has_entrypoint(hash)
            || cached
                .replay_alias
                .is_some_and(|alias| view.has_entrypoint(alias))
            || !admission.admits(&tx, proposal)?
        {
            continue;
        }
        if !identities.admit(cached.work) {
            continue;
        }
        // `load` verified the range against this exact committed incarnation; routing
        // above independently checked that this transaction still belongs to its lane.
        // Its execution scope is the source lane's pinned dataspace. Re-evaluating the
        // retired Nexus policy here would silently turn an actual lane into lane zero.
        let record = lanes.lane(lane).ok_or_else(|| {
            MergeError::Invalid(format!(
                "lane {lane}: admitted source has no committed record"
            ))
        })?;
        expansion.contexts.push(ExternalExecutionContext::new(
            hash,
            record.lane,
            record.dataspace,
        ));
        let original = tx;
        let original = if cfg!(all(test, sumeragi_core_mutation = "HC344")) {
            match original {
                TransactionEntrypoint::SealedReveal(reveal) => {
                    TransactionEntrypoint::External(reveal.signed_transaction)
                }
                original => original,
            }
        } else {
            original
        };
        expansion.entrypoints.push(original);
        *expansion.step.executed.entry(lane).or_default() += 1;
    }
    Ok(expansion)
}

/// Whether an own input of the proposal may be routed or hashed in the merge: a signed input
/// (an external transaction or a reveal's inner transaction) only if `prefix`, the block's gate
/// over the proposal's own signed inputs, covered it; a sealed commitment or a ballot always.
fn own_input_covered(
    entrypoint: &TransactionEntrypoint,
    prefix: Option<&crate::tx::BlockInputsChecked<'_>>,
) -> bool {
    match entrypoint {
        TransactionEntrypoint::External(tx) => prefix.is_some_and(|gate| gate.covers(tx)),
        TransactionEntrypoint::SealedReveal(reveal) => {
            prefix.is_some_and(|gate| gate.covers(reveal.signed_transaction()))
        }
        TransactionEntrypoint::SealedCommitment(_) | TransactionEntrypoint::AnonymousBallot(_) => {
            true
        }
    }
}

/// The work identity checked by global static validation. This is distinct from
/// the original carrier hash retained in `LaneResult` and Expansion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum MergeWorkIdentity {
    Signed(HashOf<SignedTransaction>),
    Commitment(Hash),
    AnonymousBallot(HashOf<TransactionEntrypoint>),
}
impl MergeWorkIdentity {
    fn of(entrypoint: &TransactionEntrypoint) -> Self {
        match entrypoint {
            TransactionEntrypoint::AnonymousBallot(_) => Self::AnonymousBallot(entrypoint.hash()),
            TransactionEntrypoint::External(signed) => Self::Signed(signed.hash()),
            TransactionEntrypoint::SealedReveal(reveal) => {
                Self::Signed(reveal.signed_transaction().hash())
            }
            TransactionEntrypoint::SealedCommitment(commitment) => {
                Self::Commitment(*commitment.commitment())
            }
        }
    }
}

/// Hash each canonical identity once before admission. The replay alias exists
/// only for reveals and is the same signed external identity used by State admission.
#[derive(Clone, Copy)]
struct MergeCandidateIdentity {
    carrier: HashOf<TransactionEntrypoint>,
    work: MergeWorkIdentity,
    replay_alias: Option<HashOf<TransactionEntrypoint>>,
}

/// Fixed original-budget scratch: linear source hashing, in-place O(N log N)
/// key ordering and logarithmic lookups. No key or backing grows during admission.
///
/// Only inputs whose checks before identity passed are hashed: an own signed input the
/// prefix gate covered, and a candidate that `gate` admits
/// ([`Admissibility::checks_before_identity`]). Every other candidate has no identity.
struct MergeIdentityIndex {
    rows: ChargedBuffer<(MergeWorkIdentity, bool)>,
    candidates: ChargedBuffer<Option<MergeCandidateIdentity>>,
}
impl MergeIdentityIndex {
    fn new(
        own: &[TransactionEntrypoint],
        candidates: &[(LaneId, TransactionEntrypoint)],
        mut gate: impl FnMut(&TransactionEntrypoint) -> Result<bool, MergeError>,
        budget: &AllocationBudget,
        prefix: Option<&crate::tx::BlockInputsChecked<'_>>,
    ) -> Result<Self, MergeError> {
        let count = own.len().checked_add(candidates.len()).ok_or_else(|| {
            MergeError::ResourceDeferred(iroha_allocation::AllocationRefusal::DemandOverflow.into())
        })?;
        let mut rows = ChargedBuffer::new(count, budget).map_err(merge_buffer_refusal)?;
        let mut cached =
            ChargedBuffer::new(candidates.len(), budget).map_err(merge_buffer_refusal)?;
        for entrypoint in own {
            if own_input_covered(entrypoint, prefix) {
                rows.push_reserved((MergeWorkIdentity::of(entrypoint), true));
            }
        }
        for (_, entrypoint) in candidates {
            if !gate(entrypoint)? {
                cached.push_reserved(None);
                continue;
            }
            let identity = MergeWorkIdentity::of(entrypoint);
            let replay_alias = match entrypoint {
                TransactionEntrypoint::SealedReveal(reveal) => {
                    Some(reveal.signed_transaction().hash_as_entrypoint())
                }
                TransactionEntrypoint::External(_)
                | TransactionEntrypoint::SealedCommitment(_)
                | TransactionEntrypoint::AnonymousBallot(_) => None,
            };
            cached.push_reserved(Some(MergeCandidateIdentity {
                carrier: entrypoint.hash(),
                work: identity,
                replay_alias,
            }));
            rows.push_reserved((identity, false));
        }
        rows.as_mut_slice().sort_unstable_by_key(|row| row.0);
        let mut unique = 0;
        for index in 0..rows.as_slice().len() {
            let row = rows.as_slice()[index];
            if unique > 0 && rows.as_slice()[unique - 1].0 == row.0 {
                rows.as_mut_slice()[unique - 1].1 |= row.1;
            } else {
                rows.as_mut_slice()[unique] = row;
                unique += 1;
            }
        }
        rows.truncate(unique);
        Ok(Self {
            rows,
            candidates: cached,
        })
    }

    fn admit(&mut self, identity: MergeWorkIdentity) -> bool {
        let index = self
            .rows
            .as_slice()
            .binary_search_by_key(&identity, |row| row.0)
            .expect("every candidate identity was retained before admission");
        let seen = &mut self.rows.as_mut_slice()[index].1;
        if *seen {
            return false;
        }
        *seen = true;
        true
    }
}

fn merge_buffer_refusal(error: ChargedBufferError) -> MergeError {
    MergeError::ResourceDeferred(match error {
        ChargedBufferError::Admission(original) => original.into(),
        ChargedBufferError::Allocator { .. } => {
            ivm::error::ExecutionDeferral::AllocationUnavailable.into()
        }
    })
}

/// The lanes whose own stores a proposer of global `height` asks for certified blocks. The
/// start-up check of the node uses this selection, so it covers every store a proposal can
/// depend on. [`propose`] has the same condition in its own text, which the reviewed
/// `Sumeragi.LaneLiveness` model pins: change both together.
pub(in crate::sumeragi) fn mergeable(
    lanes: &SumeragiLaneState,
    height: u64,
) -> impl Iterator<Item = &SumeragiLaneRecord> {
    lanes
        .lanes
        .iter()
        .filter(move |record| height > record.active_from && !merge_window_closed(record, height))
}

/// The original retirement carrier may still merge a prefix. A settlement hold
/// keeps the record visible beyond that carrier without extending the window.
fn merge_window_closed(record: &SumeragiLaneRecord, height: u64) -> bool {
    !cfg!(all(test, sumeragi_core_mutation = "HC894"))
        && record.retirement_height().is_some_and(|end| height > end)
}

/// The next merge rotation includes draining lanes until their final carrier.
pub(super) fn in_merge_rotation(record: &SumeragiLaneRecord, height: u64) -> bool {
    height > record.active_from && !merge_window_closed(record, height)
}

/// The merges a leader proposes at global height `height` over the committed state `view`
/// (§4.2): per active lane, the next contiguous blocks its local store has committed, up to
/// `max_merge_blocks` and the block's input slots (`MergeBudget`), and the slots they
/// reserve. Lanes take turns filling the slots (rotating by height) so none starves; the
/// merges themselves are listed in ascending lane order. A fresh block too large for any
/// global block takes no slot: it is merged without effect.
///
/// `mergeable` names the same lanes to the start-up check: change both conditions together.
///
/// # Errors
/// Local storage, unavailable authenticated authority or resource refusal. Scheduler callers
/// may retry `WouldBlock`; errors must not silently remove an otherwise eligible merge.
pub fn propose<V: StateReadOnly>(
    view: &V,
    source: &dyn LaneBlockSource,
    height: u64,
    request: &mut ProposalReadScope,
) -> Result<MergeProposal, Attempt<std::io::Error>> {
    let Some(policy) = lane_policy(view.world()).map_err(|reason| {
        if cfg!(all(test, sumeragi_core_mutation = "HC51")) {
            Attempt::Rejected(std::io::Error::from(std::io::ErrorKind::WouldBlock))
        } else {
            Attempt::Deferred(reason)
        }
    })?
    else {
        return Ok(MergeProposal::default());
    };
    let lanes = view.world().sumeragi_lanes();
    let active = lanes
        .lanes
        .iter()
        .filter(|record| in_merge_rotation(record, height))
        .collect::<Vec<_>>();
    if active.is_empty() {
        return Ok(MergeProposal::default());
    }
    // A height without scheduled parameters has no proposal; its caller refuses to build.
    let Some(budget) = MergeBudget::at(view.world(), height) else {
        return Ok(MergeProposal::default());
    };
    let capacity = budget.capacity;
    let fresh_capacity = capacity.saturating_sub(request.direct_inputs.unwrap_or_default());
    request.admit(&view.execution_budget())?;
    let start = usize::try_from(height % u64::try_from(active.len()).unwrap_or(1)).unwrap_or(0);
    // Each authenticated frame costs a read even when its inputs have gone stale.
    // Growing the backlog on every retry can exhaust the fixed build deadline
    // indefinitely. A fresh replacement narrows the total prefix, preserving
    // the rotating first lane's full input capacity for at least one frame.
    // Never change the prefix budget on a retry of the same build request.
    let per_lane = u64::from(policy.max_merge_blocks);
    let mut remaining =
        if request.build_view == 0 || cfg!(all(test, sumeragi_core_mutation = "HC883")) {
            u64::MAX
        } else {
            per_lane
                .checked_shr(u32::try_from(request.build_view).unwrap_or(u32::MAX))
                .unwrap_or(0)
                .max(1)
        };
    let mut used = 0usize;
    let mut time_floor_ms = 0u64;
    let mut merges = Vec::new();
    for offset in 0..active.len() {
        if remaining == 0 {
            break;
        }
        let record = active[(start + offset) % active.len()];
        let Some(from) = record.merged.height.checked_add(1) else {
            continue;
        };
        let Some(tip) = source.tip(record.lane, &record.incarnation)? else {
            continue;
        };
        let last = tip.min(record.merged.height.saturating_add(per_lane.min(remaining)));
        let mut end = None;
        for lane_height in from..=last {
            let Some(block) =
                source.proposal_block(record.lane, &record.incarnation, lane_height, request)?
            else {
                break;
            };
            let fresh = block
                .batch
                .as_ref()
                .filter(|batch| !record.is_stale(batch.anchor_height, height));
            let fitting = fresh.and_then(|batch| Some((budget.slots(&block, batch)?, batch)));
            let (cost, fresh) = match fitting {
                // SPEC: §13.4 HC817 — the builder reserves a frame's bytes, not its inputs alone.
                Some((_, batch)) if cfg!(all(test, sumeragi_core_mutation = "HC817")) => {
                    (batch.transactions.len(), batch.transactions.as_slice())
                }
                Some((cost, batch)) => (cost, batch.transactions.as_slice()),
                None => (0, &[][..]),
            };
            // Honor the first indivisible certified frame even when it was
            // created before the reservation. Leave the rest of the prefix
            // in its lane for later heights. Stale frames still cost no slots.
            let next = used.saturating_add(cost);
            if next > capacity || (used != 0 && cost != 0 && next > fresh_capacity) {
                break;
            }
            used = next;
            time_floor_ms = time_floor_ms.max(time_floor(fresh));
            // Only the certified tip enters the proposal. Release this decoded batch
            // before the next frame's independent authentication and decode.
            end = Some((lane_height, block.block_hash.0, block.result.0));
        }
        if let Some((to, tip_hash, tip_result)) = end {
            remaining -= to - record.merged.height;
            merges.push(SumeragiLaneMerge {
                lane: record.lane,
                incarnation: record.incarnation,
                from,
                to,
                tip_hash,
                tip_result,
            });
        }
    }
    merges.sort_by_key(|merge| merge.lane);
    Ok(MergeProposal {
        merges,
        transactions: used,
        time_floor_ms,
    })
}

/// One millisecond after the latest creation time among `transactions` (`0` for none).
fn time_floor(transactions: &[TransactionEntrypoint]) -> u64 {
    transactions
        .iter()
        .filter_map(TransactionEntrypoint::creation_time_ms)
        .map(|created| created.saturating_add(1))
        .max()
        .unwrap_or(0)
}

/// Check each merge against the committed lane records and load its blocks from the node's lane
/// stores: `(lane, stale, block)` in execution order.
fn load(
    merges: &[SumeragiLaneMerge],
    lanes: &SumeragiLaneState,
    policy: &SumeragiLanePolicy,
    height: u64,
    source: &dyn LaneBlockSource,
    wait: Duration,
    request: &ProposalReadScope,
) -> Result<Vec<(LaneId, bool, CommittedLaneBlock)>, MergeError> {
    let invalid =
        |lane: LaneId, reason: &str| MergeError::Invalid(format!("lane {lane}: {reason}"));
    // Check the entire list before consulting storage. A missing earlier
    // prefix must not mask a later reference past its retirement carrier.
    let mut previous: Option<LaneId> = None;
    for merge in merges {
        let lane = merge.lane;
        if previous.is_some_and(|previous| previous >= lane) {
            return Err(invalid(lane, "merges are not in ascending lane order"));
        }
        previous = Some(lane);
        let Some(record) = lanes.lane(lane) else {
            return Err(invalid(lane, "no such lane"));
        };
        if record.incarnation != merge.incarnation {
            return Err(invalid(lane, "another incarnation"));
        }
        if height <= record.active_from {
            return Err(invalid(lane, "the lane is not active yet"));
        }
        if merge_window_closed(record, height) {
            return Err(invalid(lane, "the lane merge window has closed"));
        }
        if record.merged.height.checked_add(1) != Some(merge.from) || merge.is_empty() {
            return Err(invalid(
                lane,
                "the range does not continue the merged frontier",
            ));
        }
        if merge.len() > u64::from(policy.max_merge_blocks) {
            return Err(invalid(lane, "the range exceeds max_merge_blocks"));
        }
    }
    let mut blocks = Vec::new();
    for merge in merges {
        let lane = merge.lane;
        let record = lanes
            .lane(lane)
            .ok_or_else(|| invalid(lane, "no such lane"))?;
        if !source
            .execution_wait_for(lane, &merge.incarnation, merge.to, wait, request)
            .map_err(MergeError::Storage)?
        {
            return Err(MergeError::Pending(format!(
                "lane {lane} has not committed height {}",
                merge.to
            )));
        }
        for lane_height in merge.from..=merge.to {
            let Some(block) = source
                .execution_block(lane, &merge.incarnation, lane_height, request)
                .map_err(MergeError::Storage)?
            else {
                return Err(MergeError::Pending(format!(
                    "lane {lane} block {lane_height} is not in the local store"
                )));
            };
            if lane_height == merge.to
                && (block.block_hash.0 != merge.tip_hash || block.result.0 != merge.tip_result)
            {
                return Err(invalid(lane, "the tip is not the lane's committed block"));
            }
            let stale = block
                .batch
                .as_ref()
                .is_none_or(|batch| record.is_stale(batch.anchor_height, height));
            blocks.push((lane, stale, block));
        }
    }
    Ok(blocks)
}

/// The per-transaction checks a block applies (`ValidBlock` static validation): a merged
/// transaction failing one is dropped instead of invalidating the global block.
struct Admissibility<'policy> {
    network: iroha_data_model::NetworkId,
    max_clock_drift: Duration,
    limits: iroha_data_model::parameter::TransactionParameters,
    policy: &'policy iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
}

impl<'policy> Admissibility<'policy> {
    fn of(view: &'policy StateView<'_>) -> Result<Self, MergeError> {
        let parameters = view.world().transaction_admission_parameters();
        let policy = parameters.require_crypto_policy().map_err(|_| {
            MergeError::RoutingDeferred(
                ivm::error::ExecutionDeferral::CryptoAdmissionPolicyUnavailable.into(),
            )
        })?;
        Ok(Self {
            network: *view.network_id(),
            max_clock_drift: parameters.sumeragi().max_clock_drift(),
            limits: parameters.transaction(),
            policy,
        })
    }

    /// The candidate's checks that precede its identity at the block's creation time
    /// (`specs/account_id_commitment.md` section 9.4, D2): its creation time, then for a
    /// signed transaction or a reveal's inner transaction the checks before step S (the
    /// envelope checks, L, W1 to W4 with the bundle checks, and A), for a sealed commitment
    /// its checks before its key is decoded. No lane carries a ballot, so one is refused here,
    /// unhashed. `Ok(false)` drops the candidate; a local refusal defers the merge.
    fn checks_before_identity(
        &self,
        tx: &TransactionEntrypoint,
        block: &SignedBlock,
    ) -> Result<bool, MergeError> {
        let now = block.header().creation_time();
        if tx
            .creation_time_ms()
            .is_some_and(|created| Duration::from_millis(created) >= now)
        {
            return Ok(false);
        }
        let verdict = match tx {
            TransactionEntrypoint::AnonymousBallot(_) => return Ok(false),
            TransactionEntrypoint::External(signed) => AcceptedTransaction::pre_signature_checks(
                crate::tx::Candidate::bare(signed),
                &self.network,
                self.max_clock_drift,
                self.limits,
                self.policy,
                now,
            )
            .map(drop),
            TransactionEntrypoint::SealedReveal(reveal) => {
                AcceptedTransaction::pre_signature_checks(
                    crate::tx::Candidate::bare(reveal.signed_transaction()),
                    &self.network,
                    self.max_clock_drift,
                    self.limits,
                    self.policy,
                    now,
                )
                .map(drop)
            }
            TransactionEntrypoint::SealedCommitment(commitment) => {
                crate::tx::sealed_commitment_checks_before_identity(
                    commitment,
                    &self.network,
                    self.policy,
                )
            }
        };
        match verdict {
            Ok(()) => Ok(true),
            Err(error) => match error.into_execution_deferred() {
                Ok(original) => Err(MergeError::RoutingDeferred(original)),
                Err(_completed) => Ok(false),
            },
        }
    }

    /// Full admission of a candidate whose checks before identity passed
    /// ([`Self::checks_before_identity`]), at the block's creation time.
    fn admits(&self, tx: &TransactionEntrypoint, block: &SignedBlock) -> Result<bool, MergeError> {
        let now = block.header().creation_time();
        if tx
            .creation_time_ms()
            .is_some_and(|created| Duration::from_millis(created) >= now)
        {
            return Ok(false);
        }
        match AcceptedTransaction::accept_borrowed_entrypoint_at_time(
            tx,
            &self.network,
            self.max_clock_drift,
            self.limits,
            self.policy,
            now,
            None,
        ) {
            Ok(_) => {}
            Err(error) => match error.into_execution_deferred() {
                Ok(original) => return Err(MergeError::RoutingDeferred(original)),
                Err(_completed) => return Ok(false),
            },
        }
        match tx {
            TransactionEntrypoint::SealedCommitment(commitment) => {
                Ok(commitment.payload().reveal_after_height > block.header().height().get())
            }
            TransactionEntrypoint::External(_) | TransactionEntrypoint::SealedReveal(_) => Ok(true),
            // No lane carries a ballot: a merged one is never admitted.
            TransactionEntrypoint::AnonymousBallot(_) => Ok(false),
        }
    }
}

#[cfg(test)]
#[path = "merge_tests.rs"]
mod tests;

#[cfg(test)]
pub(crate) use tests::with_original_lane_merge_fixture;
#[cfg(test)]
pub(in crate::sumeragi) use tests::{
    advance_retirement, assert_original_burn, paid_instruction, retirement_fixture,
};

#[cfg(test)]
#[path = "merge_storage_tests.rs"]
mod storage_tests;
