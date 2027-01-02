//! Block payloads of the Sumeragi driver (`specs/sumeragi.md` §3.2, §6.10).
//!
//! A payload is the exact wire of an *unsigned, resultless* iroha block proposal: the certified
//! core header binds its bytes, so it needs no block signature. Every proposal must carry
//! at least one transaction. An empty builder result means there is no includable work;
//! it never authorizes a block, including at later views or during replay.
//!
//! The leader's builder peeks at the queue (it never removes transactions), keeps the queue's
//! FIFO order within each partition, and fills the block up to the payload byte cap and the
//! on-chain transaction cap. A bounded ballot prefix gets first use of its reserved capacity.

use std::{borrow::Borrow, num::NonZeroUsize, time::Duration};

#[cfg(test)]
use iroha_primitives::time::TimeSource;

mod gas_budget;

use self::gas_budget::{GasBudget, GasNeed};
use super::lanes::routing::{GLOBAL_LANE, RoutingInputs, read_routing_root_scope};
use crate::{
    block::{BlockBuilder, ValidBlock},
    execution_attempt::ExecutionAttemptError,
    queue::{Queue, QueuedTransaction},
    state::{State, StateReadOnly, WorldReadOnly, compute_confidential_feature_digest},
    tx::AcceptedTransaction,
};
use iroha_data_model::{
    block::{BlockExecutionContextBundle, SignedBlock},
    nexus::DataSpaceCatalog,
    parameter::{
        Parameters,
        system::{TransactionInclusionRoute, TransactionNeverIncludable},
    },
    sumeragi_lanes::{SumeragiLaneMerge, SumeragiLaneMergeSection, SumeragiLaneState},
};
use iroha_model_base::topology::LaneId;

/// Hard bound on the FIFO window and on the lease retained by one proposal.
pub const MAX_QUEUE_SCAN: NonZeroUsize = NonZeroUsize::new(32_768).expect("non-zero");

/// Encoded bytes of the private payments that may wait for a later block because this one has
/// no room for them.
///
/// Only a few of them leave the queue with each block, and they share its memory with
/// everybody. Without a bound a flood could fill it and keep ordinary transactions out. Further
/// payments are packed at once: they fail, pay their fees and are gone. This is local packing
/// policy, no block validity.
const MAX_WAITING_PRIVATE_BYTES: usize = 1024 * 1024;

/// Preserve the small-block lookahead for deferred or differently routed inputs.
/// Grow only for a proposal that can actually use more slots. The scan is local
/// packing policy and never limits validation of a received block.
pub(super) fn queue_scan_limit(slots: usize) -> NonZeroUsize {
    NonZeroUsize::new(slots.clamp(4_096, MAX_QUEUE_SCAN.get())).expect("positive window")
}

/// Largest framed transaction a proposer of the committed chain can select for a transaction
/// routed to `lane`: the committed transaction cap, bounded by the selection budget of the
/// proposers that can carry it (`Parameters::max_includable_transaction_bytes`). Lane zero is
/// carried by the global proposer only. A native lane adds its own proposer's budget. Under a
/// complete committed policy, the transaction cap plus the global proposer reserve fits the
/// global payload limit, so every admitted input fits the full global selection budget. A
/// smaller lane budget or the remaining space in a global proposal can still defer selection.
/// Global rescue of a stalled lane (`specs/sumeragi_lanes.md` §6.4) checks that available budget
/// in [`select`]. The lane budget is the payload limit pinned by the lane's committed record;
/// a later lane-policy change does not move it. A transaction without a route, or routed to a
/// lane without a committed record, is given the global budget.
///
/// The underlying helper also handles raw authoring parameters before complete policy
/// validation. An unvalidated combination can describe a transaction that only the lane
/// budget carries; that does not establish an admissible chain above the full global budget.
#[must_use]
pub fn max_includable_transaction_bytes_on_route(
    parameters: &Parameters,
    lanes: &SumeragiLaneState,
    lane: Option<LaneId>,
) -> u64 {
    parameters.max_includable_transaction_bytes(inclusion_route(lanes, lane))
}

/// The proposers that carry a transaction routed to `lane`, from the committed lane records.
fn inclusion_route(lanes: &SumeragiLaneState, lane: Option<LaneId>) -> TransactionInclusionRoute {
    lane.filter(|lane| *lane != GLOBAL_LANE)
        .and_then(|lane| lanes.lane(lane))
        .map_or(TransactionInclusionRoute::Global, |record| {
            TransactionInclusionRoute::NativeLane {
                max_block_bytes: record.params.max_block_bytes,
            }
        })
}

/// Decide whether a proposer of the committed chain in `world` can include `transaction` at
/// global height `height`. Queue admission refuses a transaction no proposer can select,
/// because [`select`] and the lane builder would only skip it until it expires.
///
/// A transaction within the global budget needs no route or lane policy read. Complete
/// committed policy makes every cap-valid transaction fit that full budget. The route
/// fallback also handles raw authoring parameters before coherence validation: a larger
/// input needs a native lane whose budget carries it. That unvalidated input has no global
/// rescue and expires if the lane stalls, closes or loses its route before carrying it.
/// The raw selector verdict does not establish an admissible committed policy.
///
/// # Errors
/// `Rejected` when the transaction is larger than the budget of every proposer on its route;
/// `Deferred` when the committed root scope, lane policy or route cannot be read with local
/// resources. A deferred assessment is neither an admission nor a rejection.
pub fn check_includable_transaction<W: WorldReadOnly>(
    world: &W,
    dataspaces: &DataSpaceCatalog,
    ledger_time_ms: u64,
    height: u64,
    transaction: &AcceptedTransaction<'_>,
) -> Result<(), ExecutionAttemptError<TransactionNeverIncludable>> {
    let encoded_bytes = u64::try_from(transaction.encoded_len()).unwrap_or(u64::MAX);
    let parameters = world.parameters();
    let Err(global) =
        parameters.check_signed_transaction_bytes(encoded_bytes, TransactionInclusionRoute::Global)
    else {
        return Ok(());
    };
    let Some(policy) = super::lanes::lane_policy(world).map_err(ExecutionAttemptError::Deferred)?
    else {
        return Err(ExecutionAttemptError::Rejected(global));
    };
    let lanes = world.sumeragi_lanes();
    let inputs = RoutingInputs {
        root_scope: read_routing_root_scope(world).map_err(ExecutionAttemptError::Deferred)?,
        policy: Some(&policy),
        lanes,
        dataspaces,
        world,
        ledger_time_ms,
    };
    let lane = inputs
        .route(transaction, height)
        .map_err(ExecutionAttemptError::Deferred)?;
    parameters
        .check_signed_transaction_bytes(encoded_bytes, inclusion_route(lanes, lane))
        .map_err(ExecutionAttemptError::Rejected)
}

/// Why a payload could not be built or decoded.
#[derive(Debug, thiserror::Error)]
pub enum PayloadError {
    /// No transaction can justify creating a block.
    #[error("block proposal must contain at least one transaction")]
    EmptyBlock,
    /// The canonical block time overflows.
    #[error("canonical block time overflows")]
    TimeOverflow,
    /// Original queued work is waiting for the local proposer clock; retry without new input.
    #[error("ClockAhead: queued input is newer than the proposer clock")]
    ClockAhead,
    /// The block could not be encoded.
    #[error("block encoding failed: {0}")]
    Encode(String),
    /// Original parent-state staking preparation failed.
    #[error("staking effect preparation failed: {0}")]
    Staking(String),
    /// Original local evidence or stake-index preparation refusal, retaining its release owner.
    #[error("staking effect preparation deferred: {0}")]
    StakingPreparation(#[source] crate::state::EvidencePreparationError),
    /// Original State acquisition refusal before preparing staking effects.
    #[error("staking State acquisition deferred: {0}")]
    StakingAdmission(#[source] crate::state::StateAdmissionError),
    /// Original local forgery recheck refusal, retaining its physical preparation owner.
    #[error("SCCP forgery proposal preparation failed: {0}")]
    SccpForgeryPreparation(#[source] crate::state::StateStorageAdmissionError),
    /// Original move-only pairing allocator cause from the SCCP proposer recheck.
    #[error("SCCP forgery proposal verification deferred: {0}")]
    SccpForgeryDeferred(#[source] crate::execution_attempt::ExecutionDeferred),
    /// The original versioned decoder refused this unfinished local attempt.
    #[error("payload decoding was refused by local resources: {0}")]
    DecodeResource(crate::execution_attempt::ExecutionDeferred),
    /// Original parent participation preparation failed; no local QC is execution input.
    #[error("parent service preparation failed: {0}")]
    ParentService(String),
    /// Original committed routing or parent service could not be read with local resources.
    #[error("payload routing deferred: {0}")]
    RoutingDeferred(#[from] crate::execution_attempt::ExecutionDeferred),
    /// The payload bytes are not a canonical block proposal.
    #[error("payload is not a canonical block proposal: {0}")]
    NotCanonical(String),
    /// Original source/control custody failed independently of authenticated payload bytes.
    #[error("payload signature custody invariant failed: {0}")]
    SignatureCustodyInvariant(String),
}

fn staking_preparation_error(mut error: eyre::Report) -> PayloadError {
    use crate::execution_attempt::ExecutionAttemptError;

    if !cfg!(all(test, sumeragi_core_mutation = "HC49")) {
        error = match error.downcast::<crate::state::EvidencePreparationError>() {
            Ok(original) => return PayloadError::StakingPreparation(original),
            Err(error) => error,
        };
        error = match error.downcast::<crate::state::StateAdmissionError>() {
            Ok(original) => return PayloadError::StakingAdmission(original),
            Err(error) => error,
        };
        error = match error.downcast::<crate::state::MergeLedgerCommitError>() {
            Ok(original) => {
                use crate::state::{MergeLedgerCommitError, StateAdmissionError};
                return match original {
                    MergeLedgerCommitError::StateStorageAdmission(original) => {
                        PayloadError::StakingAdmission(StateAdmissionError::Storage(original))
                    }
                    MergeLedgerCommitError::BlockHashAdmission(original) => {
                        PayloadError::StakingAdmission(StateAdmissionError::History(original))
                    }
                    MergeLedgerCommitError::MembershipAdmission(original) => {
                        PayloadError::StakingAdmission(StateAdmissionError::Membership(original))
                    }
                    MergeLedgerCommitError::ExecutionDeferred(original) => {
                        PayloadError::RoutingDeferred(original)
                    }
                    other => PayloadError::Staking(other.to_string()),
                };
            }
            Err(error) => error,
        };
    }
    error = match error.downcast::<ExecutionAttemptError<String>>() {
        Ok(ExecutionAttemptError::Deferred(original)) => {
            return PayloadError::RoutingDeferred(original);
        }
        Ok(ExecutionAttemptError::Rejected(reason)) => return PayloadError::Staking(reason),
        Err(error) => error,
    };
    error = match error
        .downcast::<ExecutionAttemptError<iroha_data_model::isi::error::InstructionExecutionError>>(
        ) {
        Ok(ExecutionAttemptError::Deferred(original)) => {
            return PayloadError::RoutingDeferred(original);
        }
        Ok(ExecutionAttemptError::Rejected(reason)) => {
            return PayloadError::Staking(reason.to_string());
        }
        Err(error) => error,
    };
    error = match error.downcast::<super::evidence::EvidenceAdmissionError>() {
        Ok(super::evidence::EvidenceAdmissionError::Policy(ExecutionAttemptError::Deferred(
            original,
        ))) => return PayloadError::RoutingDeferred(original),
        Ok(other) => return PayloadError::Staking(other.to_string()),
        Err(error) => error,
    };
    PayloadError::Staking(error.to_string())
}

/// Inputs of one nonempty block assembly.
#[derive(Clone, Copy, Debug)]
pub struct Assembly<'a> {
    /// The committed parent block.
    pub parent: &'a SignedBlock,
    /// The view the block is (first) proposed in (`origin_view`).
    pub view: u64,
    /// The chain's block cadence (`ChainParams.block_time`).
    pub cadence: Duration,
    /// One captured proposer clock reading, rounded down to milliseconds. The authenticated
    /// proposal time is at least this reading and the committed parent/input time floor.
    pub proposed_time: Duration,
}

/// Build the unsigned proposal carrying `transactions` (in order) over `assembly.parent`,
/// reading the DA policy and confidential-feature digest from the committed `state`.
///
/// Deterministic in its explicit inputs: the authenticated time is the maximum of the
/// proposed time and the parent/cadence, lane and signed-input floors. Followers and replay
/// consume that original authenticated timestamp; they never restamp from their clocks.
///
/// # Errors
/// There are no transactions, or the canonical block time overflows.
pub fn assemble(
    state: &State,
    assembly: Assembly<'_>,
    transactions: &[AcceptedTransaction<'static>],
) -> Result<SignedBlock, PayloadError> {
    assemble_with_merges(state, assembly, transactions, &MergeProposal::default())
}

/// The lane merges a leader proposes (`specs/sumeragi_lanes.md` §4.2).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MergeProposal {
    /// The merged ranges, lanes ascending.
    pub merges: Vec<SumeragiLaneMerge>,
    /// Input slots the fresh merged blocks reserve (`lanes::merge::MergeBudget`): each takes
    /// its transactions or its executed bytes in slots, whichever is larger.
    pub transactions: usize,
    /// One millisecond after the latest creation time among those transactions.
    pub time_floor_ms: u64,
}

/// Assemble the block's own transactions and its lane merges (`specs/sumeragi_lanes.md` §4.2)
/// without beacon control, which is supplied separately in the native header. Merged lane
/// blocks are work: a block may carry merges alone.
///
/// # Errors
/// There are neither transactions nor merges, or the canonical block time overflows.
pub fn assemble_with_merges(
    state: &State,
    assembly: Assembly<'_>,
    transactions: &[AcceptedTransaction<'static>],
    merges: &MergeProposal,
) -> Result<SignedBlock, PayloadError> {
    assemble_with_parent_service(state, assembly, transactions, merges, None, true)
}

/// Same assembly kernel borrowing the original worker's already funded native source.
pub(crate) fn assemble_with_parent_service(
    state: &State,
    assembly: Assembly<'_>,
    transactions: &[impl Borrow<AcceptedTransaction<'static>> + Sync],
    merges: &MergeProposal,
    parent_service: Option<&super::certified_chain::ParentServicePreparation>,
    include_da: bool,
) -> Result<SignedBlock, PayloadError> {
    if transactions.is_empty() && merges.merges.is_empty() {
        return Err(PayloadError::EmptyBlock);
    }
    let proposed = Duration::from_millis(
        u64::try_from(assembly.proposed_time.as_millis())
            .map_err(|_| PayloadError::TimeOverflow)?,
    );
    let parent_time = assembly.parent.header().creation_time();
    let minimum = parent_time
        .checked_add(assembly.cadence)
        .ok_or(PayloadError::TimeOverflow)?;
    // The merge section already supplies an original canonical clock floor. Include it
    // before the expensive State/parent-certificate build, while leaving the final
    // canonical check below intact. No section means no merge-derived time authority.
    let minimum = if merges.merges.is_empty() {
        minimum
    } else {
        minimum.max(Duration::from_millis(merges.time_floor_ms))
    };
    let build = |time: Duration| -> Result<SignedBlock, PayloadError> {
        build_at(
            state,
            assembly,
            transactions,
            merges,
            time,
            parent_service,
            include_da,
        )
    };
    let first = build(minimum.max(proposed))?;
    let required = ValidBlock::sumeragi_block_time_floor(&first, parent_time, assembly.cadence)
        .map_err(|_| PayloadError::TimeOverflow)?
        .max(proposed);
    if required == first.header().creation_time() {
        Ok(first)
    } else {
        build(required)
    }
}

/// Recheck selected forgery inputs against the exact committed parent before capturing
/// the Queue payload lease. Dropping a stale input changes the canonical clock, so every
/// retained forgery is rechecked after any removal. The accepted objects keep their order
/// and ownership; no transaction graph is copied, and a queue precheck is never reused.
/// A local refusal aborts this attempt without removing any input from the Queue itself.
pub(crate) fn recheck_sccp_forgery_for_proposal(
    view: &crate::state::StateView<'_>,
    assembly: Assembly<'_>,
    selected: &mut Vec<impl Borrow<AcceptedTransaction<'static>>>,
    merges: &MergeProposal,
) -> Result<(), PayloadError> {
    use crate::smartcontracts::isi::sccp::admission;

    let committed_time_ms = crate::smartcontracts::isi::sccp::hold::committed_time_ms(view)
        .map_err(|error| PayloadError::SignatureCustodyInvariant(error.to_string()))?;
    let next_height = u64::try_from(view.height())
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    loop {
        // Empty and ordinary selections need no extra original-history or pairing work.
        if !selected.iter().any(|transaction| {
            admission::exempt_class_of_entrypoint(
                view.world(),
                transaction.borrow().entrypoint(),
                committed_time_ms,
                next_height,
            ) == Some(admission::SccpExemptClassV1::ForgeryEvidence)
        }) {
            return Ok(());
        }
        let minimum = assembly
            .parent
            .header()
            .creation_time()
            .checked_add(assembly.cadence)
            .ok_or(PayloadError::TimeOverflow)?;
        let minimum = if merges.merges.is_empty() {
            minimum
        } else {
            minimum.max(Duration::from_millis(merges.time_floor_ms))
        };
        let proposed = Duration::from_millis(
            u64::try_from(assembly.proposed_time.as_millis())
                .map_err(|_| PayloadError::TimeOverflow)?,
        );
        let time = crate::block::creation_time_after_inputs(
            minimum.max(proposed),
            selected.iter().map(|tx| tx.borrow().entrypoint()),
        )
        .ok_or(PayloadError::TimeOverflow)?;
        let time_ms = u64::try_from(time.as_millis()).map_err(|_| PayloadError::TimeOverflow)?;
        let budget = view.execution_budget();
        let before = selected.len();
        let mut refusal = None;
        let mut kept_forgery = false;
        selected.retain(|transaction| {
            let transaction = transaction.borrow();
            if refusal.is_some()
                || admission::exempt_class_of_entrypoint(
                    view.world(),
                    transaction.entrypoint(),
                    committed_time_ms,
                    next_height,
                ) != Some(admission::SccpExemptClassV1::ForgeryEvidence)
            {
                return true;
            }
            // The current-parent selector enforces this same quota. Keep it here as well
            // for direct candidate callers; a second valid forgery is not block work.
            if kept_forgery {
                return false;
            }
            match current_sccp_forgery(view, assembly.parent, transaction, time_ms, &budget) {
                Ok(true) => {
                    kept_forgery = true;
                    true
                }
                Ok(false) => false,
                Err(error) => {
                    refusal = Some(error);
                    true
                }
            }
        });
        if let Some(original) = refusal {
            return Err(original);
        }
        if selected.len() == before {
            return Ok(());
        }
    }
}

/// Recheck progress carriers at the exact proposed time after every input removal.
/// A fresh view can advance authenticated time while retaining the original signed inputs.
pub(crate) fn recheck_progress_for_proposal(
    view: &crate::state::StateView<'_>,
    assembly: Assembly<'_>,
    selected: &mut Vec<impl Borrow<AcceptedTransaction<'static>>>,
    merges: &MergeProposal,
    wall_time: Duration,
) -> Result<(), PayloadError> {
    use crate::smartcontracts::isi::sccp::keepalive;
    let wall_ms = u64::try_from(wall_time.as_millis()).map_err(|_| PayloadError::TimeOverflow)?;
    loop {
        let before = selected.len();
        recheck_sccp_forgery_for_proposal(view, assembly, selected, merges)?;
        let minimum = assembly
            .parent
            .header()
            .creation_time()
            .checked_add(assembly.cadence)
            .ok_or(PayloadError::TimeOverflow)?;
        let minimum = if merges.merges.is_empty() {
            minimum
        } else {
            minimum.max(Duration::from_millis(merges.time_floor_ms))
        };
        let proposed = Duration::from_millis(
            u64::try_from(assembly.proposed_time.as_millis())
                .map_err(|_| PayloadError::TimeOverflow)?,
        );
        #[cfg(not(all(test, sumeragi_core_mutation = "HC384")))]
        let minimum = minimum.max(proposed);
        #[cfg(all(test, sumeragi_core_mutation = "HC384"))]
        let _ = proposed;
        let time = crate::block::creation_time_after_inputs(
            minimum,
            selected.iter().map(|tx| tx.borrow().entrypoint()),
        )
        .ok_or(PayloadError::TimeOverflow)?;
        let time_ms = u64::try_from(time.as_millis()).map_err(|_| PayloadError::TimeOverflow)?;
        let height = assembly.parent.header().height().get().saturating_add(1);
        let policy = keepalive::clock_parameters(view.world())
            .map_err(|error| PayloadError::ParentService(error.into()))?;
        let due = keepalive::due(
            view.world(),
            view.native_execution_tip()
                .map(|tip| tip.creation_time_ms()),
            height,
            time_ms,
        );
        let fresh = !keepalive::needs_fresh_carrier(time_ms, wall_ms, policy.due_work_max_lag_ms);
        let mut kept = false;
        selected.retain(|transaction| {
            let Some(payload) = keepalive::payload(transaction.borrow().entrypoint()) else {
                return true;
            };
            if keepalive::count(&payload.instructions) == 0 {
                return true;
            }
            let retain = !kept
                && due == Ok(true)
                && fresh
                && keepalive::proposable(transaction.borrow().entrypoint()).is_some();
            kept |= retain;
            retain
        });
        if selected.len() != before {
            continue;
        }
        if !selected.is_empty() || !merges.merges.is_empty() {
            match keepalive::stale_due_work(
                view.world(),
                view.native_execution_tip()
                    .map(|tip| tip.creation_time_ms()),
                height,
                time_ms,
                wall_ms,
                false,
            ) {
                Ok(false) => {}
                Ok(true) => {
                    return Err(PayloadError::ParentService(
                        "StaleDueWork: awaiting a fresh keeper carrier".into(),
                    ));
                }
                Err(error) => return Err(PayloadError::ParentService(error.to_string())),
            }
        }
        return Ok(());
    }
}

/// Check one signed carrier without granting a reusable verification or execution receipt.
/// Only authenticated protocol rejection permits this proposal attempt to skip its row.
fn current_sccp_forgery(
    view: &crate::state::StateView<'_>,
    parent: &SignedBlock,
    transaction: &AcceptedTransaction<'_>,
    time_ms: u64,
    budget: &iroha_allocation::AllocationBudget,
) -> Result<bool, PayloadError> {
    use crate::smartcontracts::isi::sccp::forgery;
    use iroha_data_model::{isi::sccp::SubmitSccpForgeryEvidenceV1, transaction::Executable};

    let invalid_source = || {
        PayloadError::SccpForgeryPreparation(crate::state::StateStorageAdmissionError::SccpForgery(
            crate::state::sccp_forgery_custody::ForgeryStorageError::Invalid,
        ))
    };
    let evidence = transaction
        .external()
        .and_then(|signed| {
            let Executable::Instructions(instructions) = signed.instructions() else {
                return None;
            };
            let [only] = instructions.as_ref() else {
                return None;
            };
            only.as_any().downcast_ref::<SubmitSccpForgeryEvidenceV1>()
        })
        .ok_or_else(invalid_source)?;
    match forgery::verify_for_proposal(view, parent, evidence, time_ms, budget) {
        Ok(()) => Ok(true),
        Err(error) if error.is_protocol_rejection() => Ok(false),
        Err(error) => Err(error.into_local_refusal().map_or_else(
            |_| invalid_source(),
            |original| match original {
                forgery::ForgeryLocalRefusal::Storage(original) => {
                    PayloadError::SccpForgeryPreparation(original)
                }
                forgery::ForgeryLocalRefusal::Execution(original) => {
                    PayloadError::SccpForgeryDeferred(original)
                }
            },
        )),
    }
}

/// Smallest own selection whose proposal graph is built beside the parent check.
const MIN_OVERLAPPED_INPUTS: usize = 256;

/// Run `job` on one worker of `pool` while the calling thread runs `work`, and join both.
/// Without a usable pool the calling thread runs `job` and then `work`; a busy pool is waited
/// for. `job` reads only its captures and the caller's address profile, so its value does not
/// depend on the thread.
fn join_worker<T: Send, U>(
    pool: Option<&rayon::ThreadPool>,
    job: impl FnOnce() -> T + Send,
    work: impl FnOnce() -> U,
) -> (T, U) {
    use iroha_data_model::account::address::{ChainDiscriminantGuard, chain_discriminant};

    let unscoped = || {
        norito::core::unmetered_encode_root()
            && norito::core::effective_decode_flags().is_none()
            && !norito::core::prepaid_validation_active()
    };
    let Some(pool) = pool.filter(|pool| {
        pool.current_num_threads() > 1 && rayon::current_thread_index().is_none() && unscoped()
    }) else {
        let value = job();
        return (value, work());
    };
    let profile = chain_discriminant();
    let mut job = Some(job);
    let mut value = None;
    let other = pool.in_place_scope(|scope| {
        scope.spawn(|_| {
            // A worker waiting inside another codec scope leaves the job to the caller.
            if unscoped()
                && let Some(job) = job.take()
            {
                let _profile = ChainDiscriminantGuard::enter(profile);
                value = Some(job());
            }
        });
        work()
    });
    let value = match (value, job) {
        (Some(value), _) => value,
        (None, Some(job)) => job(),
        (None, None) => unreachable!("a started job returns its value or unwinds"),
    };
    (value, other)
}

fn build_at(
    state: &State,
    assembly: Assembly<'_>,
    transactions: &[impl Borrow<AcceptedTransaction<'static>> + Sync],
    merges: &MergeProposal,
    time: Duration,
    parent_service: Option<&super::certified_chain::ParentServicePreparation>,
    include_da: bool,
) -> Result<SignedBlock, PayloadError> {
    #[cfg(test)]
    work_tests::record_build_at();
    let height = assembly.parent.header().height().get().saturating_add(1);
    let nexus = state.nexus_snapshot();
    let view = state.view();
    let npos = view
        .world()
        .sumeragi_npos_parameters()
        .map_err(|error| match error {
            crate::execution_attempt::ExecutionAttemptError::Rejected(error) => {
                PayloadError::Staking(error)
            }
            crate::execution_attempt::ExecutionAttemptError::Deferred(reason) => {
                PayloadError::RoutingDeferred(reason)
            }
        })?
        .is_some();
    let confidential = compute_confidential_feature_digest(view.world(), view.zk(), height);
    let routing = super::lanes::routing::RoutingSnapshot::of(&view)?;
    let inputs = routing.inputs(view.world());
    let contexts = transactions
        .iter()
        .map(|tx| {
            let tx = tx.borrow();
            let route = inputs.execution_route(tx, height)?.ok_or_else(|| {
                PayloadError::NotCanonical("committed execution route is unavailable".into())
            })?;
            Ok(iroha_data_model::block::ExternalExecutionContext::new(
                tx.hash_as_entrypoint(),
                route.lane_id,
                route.dataspace_id,
            ))
        })
        .collect::<Result<Vec<_>, PayloadError>>()?;
    let da = if include_da {
        let lanes = contexts
            .iter()
            .map(|context| context.lane_id)
            .chain(merges.merges.iter().map(|merge| merge.lane));
        crate::da::proposal_queue::select(state, &view, height, lanes).unwrap_or_else(|error| {
            iroha_logger::warn!(height, %error, "failed to read local DA proposal queue");
            None
        })
    } else {
        None
    };
    drop(view);
    let mut execution_context = BlockExecutionContextBundle::new(contexts);
    if !merges.merges.is_empty() {
        execution_context.lane_merge = Some(SumeragiLaneMergeSection {
            merges: merges.merges.clone(),
            time_floor_ms: merges.time_floor_ms,
            merged_count: 0,
        });
    }
    let (da_commitments, da_pins) = match da {
        Some((records, pins)) => (Some(records), Some(pins)),
        None => (None, None),
    };
    let policies = crate::da::active_proof_policy_bundle_at_height(&nexus, height);
    let build_proposal = move || {
        let builder =
            BlockBuilder::network_proposal(transactions, assembly.view, assembly.parent, time)?
                .with_da_commitments(da_commitments)
                .with_da_pin_intents(da_pins)
                .with_da_proof_policies(Some(policies))
                .with_confidential_features((!confidential.is_empty()).then_some(confidential))
                .with_execution_context(
                    (!execution_context.is_empty()).then_some(execution_context),
                );
        Some(builder.into_network_proposal())
    };
    let parent_original = || {
        let view = state.view();
        parent_service
            .map_or_else(
                || {
                    super::certified_chain::CertifiedChain::new_for_parent_service(&view).and_then(
                        |reader| {
                            reader.parent_service_proposal_original(
                                assembly.parent,
                                state.pipeline_parallelism().pool(),
                            )
                        },
                    )
                },
                |prepared| prepared.proposal_original(&view, assembly.parent),
            )
            .map_err(|error| match error {
                super::certified_chain::ParentServiceError::Deferred(reason) => {
                    PayloadError::RoutingDeferred(reason)
                }
                error => PayloadError::ParentService(error.to_string()),
            })
    };
    // The proposal graph and the parent check read separate immutable inputs. Their errors
    // keep the order of the serial path: proposal, then staking effects, then parent.
    let (proposal, parent_original) = if height > 2 {
        let pool = state
            .pipeline_parallelism()
            .pool()
            .filter(|_| transactions.len() >= MIN_OVERLAPPED_INPUTS);
        let (proposal, original) = join_worker(pool.as_deref(), build_proposal, parent_original);
        (proposal, Some(original))
    } else {
        (build_proposal(), None)
    };
    let mut proposal = proposal.ok_or(PayloadError::TimeOverflow)?;
    let mut effects = if npos {
        let header = proposal.header();
        Some(
            super::penalties::PenaltyApplier::new(state, None)
                .derive_npos_consensus_effects(&header)
                .map_err(staking_preparation_error)?,
        )
    } else {
        None
    };
    if let Some(original) = parent_original {
        effects
            .get_or_insert_with(Default::default)
            .parent_service_commit_qc = Some(original?);
    }
    proposal.set_npos_consensus_effects(effects);
    Ok(proposal)
}

/// Whether the canonical proposal carries transactions or certified lane merge work.
fn has_work(block: &SignedBlock) -> bool {
    block.has_consensus_work()
}

/// The payload bytes of `block`: its canonical resultless proposal wire.
///
/// # Errors
/// The block carries no work or cannot be encoded.
pub fn encode(block: &SignedBlock) -> Result<Vec<u8>, PayloadError> {
    if !has_work(block) {
        return Err(PayloadError::EmptyBlock);
    }
    let len = block
        .resultless_proposal_wire_len()
        .map_err(|error| PayloadError::Encode(error.to_string()))?;
    let mut wire = Vec::with_capacity(len);
    write_reserved_proposal(block, len, &mut wire)
        .map_err(|error| PayloadError::Encode(error.to_string()))?;
    Ok(wire)
}

/// Fill a caller's exact reservation without allocating a second wire image.
/// The length is only a storage hint. A miss goes through the ordinary writer
/// so a stale hint cannot change the canonical bytes or the original errors.
pub(super) fn write_reserved_proposal(
    block: &SignedBlock,
    len: usize,
    wire: &mut Vec<u8>,
) -> Result<(), norito::Error> {
    if wire.is_empty() && len <= wire.capacity() {
        wire.resize(len, 0);
        if block.try_write_resultless_proposal_wire_into(wire) {
            return Ok(());
        }
        wire.clear();
    }
    block.write_resultless_proposal_wire(wire)
}

/// Decode a non-empty payload: the canonical wire of an unsigned, resultless proposal without
/// a certificate. The canonical decoder streams its encoding against the original bytes.
///
/// # Errors
/// The bytes do not decode, are not canonical, carry a result, a certificate or a signature,
/// or the decoded block has no consensus work. Local decoder resource refusal remains
/// [`PayloadError::DecodeResource`], rather than a deterministic property of the bytes.
pub fn decode(payload: &[u8]) -> Result<SignedBlock, PayloadError> {
    let block = iroha_data_model::block::decode_framed_signed_block(payload).map_err(|error| {
        match crate::execution_attempt::canonical_decode_attempt_error(error, |error| {
            PayloadError::NotCanonical(error.to_string())
        }) {
            crate::execution_attempt::ExecutionAttemptError::Deferred(reason) => {
                PayloadError::DecodeResource(reason)
            }
            crate::execution_attempt::ExecutionAttemptError::Rejected(error) => error,
        }
    })?;
    require_proposal(block)
}

/// Decode the original funded payload using the canonical walk and retained signature/certificate owners.
/// Other transaction/result children remain an explicit preparation obligation.
pub(crate) fn decode_prepared(
    payload: &iroha_allocation::ChargedBuffer<u8>,
    decoder: &mut iroha_data_model::block::PreparedSignedBlockSignaturesDecode,
) -> Result<SignedBlock, PayloadError> {
    use iroha_data_model::block::{
        BlockSignatureCustodyError, PreparedSignatureBlockError,
        commit_certificate::CertificateCustodyError,
    };
    use iroha_data_model::consensus::{NposPenaltyActionsCustodyError, ParentServiceCustodyError};
    use iroha_data_model::da::commitment::{DaCommitmentCustodyError, DaProofPolicyCustodyError};
    use iroha_data_model::da::pin_intent::DaPinIntentCustodyError;
    use norito::core::{PreparedDecodeError, SequenceSpan};
    let block = decoder
        .decode(
            payload,
            SequenceSpan {
                start: 0,
                end: payload.as_slice().len(),
            },
            norito::canonical_decode_limits(payload.as_slice().len()),
        )
        .map_err(|error| {
            // Only actual canonical byte failures can become deterministic proposal rejection.
            let canonical = matches!(
                &error,
                PreparedSignatureBlockError::ParentService(ParentServiceCustodyError::Decode(_))
                    | PreparedSignatureBlockError::Frame(_)
                    | PreparedSignatureBlockError::Certificate(CertificateCustodyError::Decode(_))
                    | PreparedSignatureBlockError::Policy(DaProofPolicyCustodyError::Decode(_))
                    | PreparedSignatureBlockError::PenaltyActions(
                        NposPenaltyActionsCustodyError::Decode(_)
                    )
                    | PreparedSignatureBlockError::PinIntents(
                        DaPinIntentCustodyError::Decode(_)
                            | DaPinIntentCustodyError::Signature(
                                iroha_crypto::PreparedCryptoDecodeError::Signature(_)
                            )
                    )
                    | PreparedSignatureBlockError::Commitments(
                        DaCommitmentCustodyError::Decode(_)
                            | DaCommitmentCustodyError::Signature(
                                iroha_crypto::PreparedCryptoDecodeError::Signature(_)
                            )
                    )
                    | PreparedSignatureBlockError::Decode(
                        PreparedDecodeError::Codec(_)
                            | PreparedDecodeError::Destination(BlockSignatureCustodyError::Decode(
                                _
                            ))
                    )
            );
            match crate::execution_attempt::prepared_signature_block_attempt_error(
                error,
                |reason| {
                    if canonical {
                        PayloadError::NotCanonical(reason)
                    } else {
                        PayloadError::SignatureCustodyInvariant(reason)
                    }
                },
            ) {
                crate::execution_attempt::ExecutionAttemptError::Deferred(original) => {
                    PayloadError::DecodeResource(original)
                }
                crate::execution_attempt::ExecutionAttemptError::Rejected(error) => error,
            }
        })?;
    require_proposal(block)
}

fn require_proposal(block: SignedBlock) -> Result<SignedBlock, PayloadError> {
    if !has_work(&block) {
        return Err(PayloadError::EmptyBlock);
    }
    if !block.is_resultless_proposal() {
        return Err(PayloadError::NotCanonical(
            "carries a result or a commit certificate".into(),
        ));
    }
    if block.signatures().next().is_some() {
        return Err(PayloadError::NotCanonical(
            "carries a block signature".into(),
        ));
    }
    // The framed decoder already authenticated every canonical byte in place.
    // Re-encoding here would allocate another unfunded full payload and frame.
    // TODO: fund all remaining transaction/result children from the original State pool.
    Ok(block)
}

/// Select queued transactions after the view's committed parent (FIFO per partition,
/// peeked, never removed),
/// within `max_bytes` of transaction bytes, the on-chain transaction cap and the FASTPQ source
/// policy's Network input cap less `merges.transactions`. The original view supplies routing,
/// scheduling and forgery authority; queued rows are neither removed nor granted a receipt.
/// Candidates are inspected through shared queue handles; only the selected inputs are copied.
/// Fresh inputs routed to a native lane are selected by that lane; the global
/// chain selects direct inputs and rescues inputs whose lane has stalled. A rescue is
/// subject to the same `max_bytes`: a lane input larger than the global budget is skipped.
/// Forgery evidence is reverified against this original committed parent before spending
/// block capacity. Later inputs can change the canonical time, so the builder must still
/// call `recheck_sccp_forgery_for_proposal` before capturing its final Queue lease.
///
/// # Errors
/// Preserves local routing, original-history and forgery preparation refusals. Such errors
/// leave every queued input resident and cannot become a transaction rejection.
/// `wall_time` is one captured proposer clock reading; future signed inputs remain queued.
pub fn select(
    view: &crate::state::StateView<'_>,
    queue: &std::sync::Arc<Queue>,
    max_bytes: usize,
    merges: &MergeProposal,
    wall_time: Duration,
) -> Result<Vec<AcceptedTransaction<'static>>, PayloadError> {
    let selected = select_with_input_limit(view, queue, max_bytes, usize::MAX, merges, wall_time)?;
    Ok(selected
        .transactions
        .iter()
        .map(|tx| tx.as_accepted().clone())
        .collect())
}

/// Local packing observations at selection, before the progress recheck and wire fit.
/// The queue can change during the scan. Only the selected inputs enter the proposal.
pub(super) struct FreshSelection {
    pub(super) transactions: Vec<QueuedTransaction>,
    pub(super) slots: usize,
    /// Eligible handles materialized, including lookahead in the last visited chunk.
    pub(super) candidates: usize,
    pub(super) inspected: usize,
    pub(super) byte_skips: usize,
    pub(super) bytes: usize,
}

/// Keep the original Queue shells through rechecks, lease capture and proposal sizing.
/// The input hint applies after reserving capacity for mandatory merges.
pub(super) fn select_with_input_limit(
    view: &crate::state::StateView<'_>,
    queue: &std::sync::Arc<Queue>,
    max_bytes: usize,
    input_limit: usize,
    merges: &MergeProposal,
    wall_time: Duration,
) -> Result<FreshSelection, PayloadError> {
    use crate::smartcontracts::isi::sccp::admission::{
        SccpExemptBlockBudgetV1, SccpExemptClassV1, exempt_class_of_entrypoint,
    };
    use crate::smartcontracts::isi::sccp::{
        keepalive,
        verifier_budget::{SccpVerifierBudgetV1, signed_instructions},
    };
    use iroha_data_model::transaction::PrivacySubmissionRefV1;
    let block_parameters = view.world().parameters().block();
    // The next block executes under the FASTPQ source policy frozen at its start (the
    // committed one): proposal packing honours its Network input cap, as validation does.
    let fastpq_inputs = block_parameters
        .fastpq_source()
        .maximum_network_inputs(block_parameters.execution_output())
        .map_or(0, |inputs| usize::try_from(inputs).unwrap_or(usize::MAX));
    let hard_slots = usize::try_from(block_parameters.max_transactions().get())
        .unwrap_or(usize::MAX)
        .min(fastpq_inputs)
        .saturating_sub(merges.transactions);
    let max_transactions = hard_slots.min(input_limit.saturating_sub(merges.transactions));
    let mut selection = FreshSelection {
        transactions: Vec::new(),
        slots: max_transactions,
        candidates: 0,
        inspected: 0,
        byte_skips: 0,
        bytes: 0,
    };
    // Zero in the queue API selects the shared FIFO. A proposal with no
    // usable input slots must not advance any cursor or schedule a retry.
    if max_transactions == 0 {
        return Ok(selection);
    }
    let Some(mut pending) =
        queue.pending_input_window(view, queue_scan_limit(max_transactions), max_transactions)
    else {
        return Ok(selection);
    };
    // The global chain sequences lane 0; transactions routed to a lane reach it through that
    // lane's merged blocks (`specs/sumeragi_lanes.md` §5).
    let routing = super::lanes::routing::RoutingSnapshot::of(view)?;
    let height = u64::try_from(view.height())
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let inputs = routing.inputs(view.world());
    let mut literals = super::lanes::routing::QueueLiterals::default();
    let mut selected = Vec::<QueuedTransaction>::new();
    let mut bytes = 0usize;
    let mut wire_reserved = 0usize;
    let committed_time_ms = crate::smartcontracts::isi::sccp::hold::committed_time_ms(view)
        .map_err(|error| PayloadError::SignatureCustodyInvariant(error.to_string()))?;
    let mut sccp_budget = SccpExemptBlockBudgetV1::new(view.world());
    let mut verifier_budget = SccpVerifierBudgetV1::new(&view.zk().sccp, view.execution_budget());
    let mut gas_budget = GasBudget::new(crate::state::gas_limit_from_parameters(
        view.world().parameters(),
    ));
    let privacy_limits = view.world().privacy_consensus_policy().current_limits;
    let mut private_room = privacy_limits.max_actions_per_block as usize;
    let mut private_waiting = 0usize;
    let mut forgery_selected = false;
    let mut future_input = false;
    let mut original_parent = None;
    let budget = view.execution_budget();
    let newest_keepalive = pending
        .keepalive_candidates()
        .filter_map(|transaction| {
            let payload = keepalive::proposable(transaction.entrypoint())?;
            (Duration::from_millis(payload.creation_time_ms)
                <= wall_time.saturating_add(view.world().parameters().sumeragi().max_clock_drift())
                && payload.creation_time_ms.checked_add(1).is_some_and(|time| {
                    keepalive::due(view.world(), committed_time_ms, height, time) == Ok(true)
                }))
            .then_some((payload.creation_time_ms, transaction.hash_as_entrypoint()))
        })
        .max()
        .map(|(_, hash)| hash);
    while selected.len() < selection.slots {
        let transaction = match pending.next_candidate() {
            Ok(Some(transaction)) => transaction,
            Ok(None) => break,
            // A failed continuation withdraws the whole selection, including
            // the previously visited prefix, as in an eager Queue scan.
            Err(_) => {
                selection.candidates = pending.candidates();
                return Ok(selection);
            }
        };
        selection.inspected += 1;
        let Some(lane) =
            inputs.route_with_literals(transaction.as_accepted(), height, &mut literals)?
        else {
            continue;
        };
        // Rescue after 2A global block times supplies the committed load
        // that closes a stalled lane (§6.4).
        if !inputs.global_candidate(lane, transaction.entrypoint().creation_time_ms()) {
            continue;
        }
        // The bounded offer precedes ordinary work. Debit its complete wire
        // ceiling, including framing, even if this exact carrier is shorter.
        // Empty reservations are immediately available to the ordinary FIFO.
        let ballot = matches!(
            transaction.entrypoint(),
            iroha_data_model::transaction::TransactionEntrypoint::AnonymousBallot(_)
        );
        let cost = if ballot {
            iroha_data_model::governance::anonymous_ballot::ANONYMOUS_BALLOT_ENTRYPOINT_WIRE_MAX_BYTES_V1
                .max(transaction.encoded_len())
        } else {
            transaction.encoded_len()
        };
        let Some(next) = wire_reserved.checked_add(cost).filter(|n| *n <= max_bytes) else {
            selection.byte_skips += 1;
            continue;
        };
        // CT3 is local proposal pacing, never transaction invalidity. An eligible
        // future input must arm retry even when it is the final input on an idle chain.
        if !cfg!(all(test, sumeragi_core_mutation = "HC259"))
            && transaction
                .entrypoint()
                .creation_time_ms()
                .is_some_and(|created| Duration::from_millis(created) > wall_time)
        {
            future_input = true;
            continue;
        }
        let class = exempt_class_of_entrypoint(
            view.world(),
            transaction.entrypoint(),
            committed_time_ms,
            height,
        );
        if keepalive::payload(transaction.entrypoint())
            .is_some_and(|payload| keepalive::count(&payload.instructions) != 0)
            && newest_keepalive != Some(transaction.hash_as_entrypoint())
        {
            continue;
        }
        if class == Some(SccpExemptClassV1::ForgeryEvidence) {
            if forgery_selected {
                continue;
            }
            if original_parent.is_none() {
                let parent_height = NonZeroUsize::new(view.height()).ok_or_else(|| {
                    PayloadError::ParentService(
                        "forgery selection requires the original committed parent".into(),
                    )
                })?;
                original_parent = Some(
                    view.canonical_history()
                        .executed_block(parent_height, |_, _| Ok(()))
                        .map_err(|error| match error {
                            ExecutionAttemptError::Deferred(original) => {
                                PayloadError::RoutingDeferred(original)
                            }
                            ExecutionAttemptError::Rejected(error) => {
                                PayloadError::ParentService(error.to_string())
                            }
                        })?,
                );
            }
            let parent = original_parent.as_ref().ok_or_else(|| {
                PayloadError::ParentService("original forgery parent was not retained".into())
            })?;
            let scheduled = view
                .world()
                .consensus_schedule()
                .ready(height)
                .map_err(|error| PayloadError::ParentService(error.to_string()))?;
            let minimum = parent
                .header()
                .creation_time()
                .checked_add(Duration::from_millis(scheduled.params.block_time_ms))
                .ok_or(PayloadError::TimeOverflow)?;
            let minimum = if merges.merges.is_empty() {
                minimum
            } else {
                minimum.max(Duration::from_millis(merges.time_floor_ms))
            };
            let proposed = Duration::from_millis(
                u64::try_from(wall_time.as_millis()).map_err(|_| PayloadError::TimeOverflow)?,
            );
            let time = crate::block::creation_time_after_inputs(
                minimum.max(proposed),
                selected
                    .iter()
                    .map(|chosen| chosen.entrypoint())
                    .chain(std::iter::once(transaction.entrypoint())),
            )
            .ok_or(PayloadError::TimeOverflow)?;
            let time_ms =
                u64::try_from(time.as_millis()).map_err(|_| PayloadError::TimeOverflow)?;
            if !current_sccp_forgery(view, parent, transaction.as_accepted(), time_ms, &budget)? {
                // A now-genuine/duplicate/expired row spends neither bytes, transaction
                // count nor SCCP quota. It retains its original Queue custody.
                continue;
            }
        }
        // A private payment or a proof beyond the limits of the block would be committed as a
        // failure although the next block can still execute it. A transaction with more payments
        // than one may hold fails in every block, so it takes the room of the largest valid one.
        let payments = signed_instructions(transaction.entrypoint())
            .filter_map(PrivacySubmissionRefV1::from_instruction)
            .take(privacy_limits.max_actions_per_transaction as usize)
            .count();
        if payments > private_room {
            let waiting = private_waiting + transaction.encoded_len();
            if waiting <= MAX_WAITING_PRIVATE_BYTES {
                private_waiting = waiting;
                continue;
            }
        }
        // Work beyond the block's gas or verifier limits would be committed as a failure
        // although the next block can still execute it.
        let Some(gas) = queue.admitted_gas(&transaction.hash_as_entrypoint()) else {
            // The transaction left the queue after this window was read.
            continue;
        };
        let gas = GasNeed::new(transaction.entrypoint(), class, gas);
        if !gas_budget.fits(&gas)
            || !sccp_budget.admit(class)
            || !verifier_budget.admit(transaction.entrypoint(), class)
        {
            continue;
        }
        gas_budget.take(&gas);
        private_room = private_room.saturating_sub(payments);
        forgery_selected |= class == Some(SccpExemptClassV1::ForgeryEvidence);
        wire_reserved = next;
        bytes += transaction.encoded_len();
        selected.push(transaction);
        if ballot {
            // Like mandatory merges, an actually packed reserved ballot can
            // consume the last slot of the advisory sizing hint. Keep its one
            // ordinary probe. Nothing increases the hard or wire caps, and
            // no unused reservation can inflate the optional work allowance.
            selection.slots = selection.slots.max((selected.len() + 1).min(hard_slots));
        }
    }
    if selected.is_empty() && merges.merges.is_empty() && future_input {
        return Err(PayloadError::ClockAhead);
    }
    // Inputs run in this order and a block whose Keepalive fails is invalid: the chosen
    // Keepalive runs first and the other inputs keep their order.
    if let Some(at) = newest_keepalive.and_then(|hash| {
        selected
            .iter()
            .position(|transaction| transaction.hash_as_entrypoint() == hash)
    }) {
        selected[..=at].rotate_right(1);
    }
    selection.candidates = pending.candidates();
    selection.bytes = bytes;
    selection.transactions = selected;
    Ok(selection)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU64;

    use iroha_data_model::{
        block::{BlockHeader, builder::BlockBuilder as WireBlockBuilder},
        isi::Log,
        level::Level,
        transaction::{FeePaymentIntent, TransactionBuilder},
    };
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};

    #[test]
    fn original_staking_policy_read_owner_survives_payload_and_block_adapters() {
        use crate::execution_attempt::ExecutionAttemptError;
        use crate::{
            state::{World, WorldReadOnly},
            sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
        };
        use iroha_data_model::{
            isi::error::InstructionExecutionError,
            parameter::{
                Parameter,
                system::{SumeragiConsensusMode, SumeragiNposParameters},
            },
        };
        let mut config = TestChainConfig::new(World::new(), 1_000);
        config.consensus_mode = SumeragiConsensusMode::Npos;
        config.genesis_parameters.push(Parameter::Custom(
            SumeragiNposParameters::default().into_custom_parameter(),
        ));
        let chain = CertifiedTestChain::start(config).unwrap();
        let view = chain.state().view();
        let policy = view.world().sumeragi_npos_parameters().unwrap();
        for boundary in ["payload", "block"] {
            let error = norito::with_decode_limits_scope(
                norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 64),
                || view.world().sumeragi_npos_parameters(),
            )
            .unwrap_err()
            .map_rejection(|message| InstructionExecutionError::InvariantViolation(message.into()));
            let ExecutionAttemptError::Deferred(expected) = &error else {
                panic!("original decoder must refuse: {error:?}");
            };
            let expected = expected
                .decode_refusal()
                .expect("genuine captured policy decoder")
                .clone();
            let report = eyre::Report::new(error).wrap_err("original staking preparation");
            if boundary == "payload" {
                let payload = staking_preparation_error(report);
                assert!(
                    matches!(&payload, PayloadError::RoutingDeferred(actual)
                    if actual.decode_refusal() == Some(&expected)),
                    "payload erased original policy refusal: {payload:?}"
                );
            } else {
                let block = crate::block::BlockValidationError::from_npos_application_error(
                    report,
                    "validation",
                );
                assert!(
                    matches!(&block, crate::block::BlockValidationError::ExecutionDeferred(actual)
                    if actual.decode_refusal() == Some(&expected)),
                    "validation erased original policy refusal: {block:?}"
                );
            }
        }
        assert_eq!(view.world().sumeragi_npos_parameters().unwrap(), policy);
    }

    #[test]
    fn encode_rejects_a_merge_suffix_larger_than_the_input_sequence() {
        use iroha_data_model::{
            block::{BlockExecutionContextBundle, ExternalExecutionContext},
            sumeragi_finality::test_fixtures::NativeFinalityFixture,
            sumeragi_lanes::{SumeragiLaneMerge, SumeragiLaneMergeSection},
        };
        use iroha_model_base::topology::{DataSpaceId, LaneId};

        let fixture = NativeFinalityFixture::start("invalid-payload-projection");
        let source = fixture.block_with_submitted_work(fixture.next_header());
        let input = source.external_transactions().next().unwrap().clone();
        let mut context = BlockExecutionContextBundle::new(vec![ExternalExecutionContext::new(
            input.hash_as_entrypoint(),
            LaneId::new(0),
            DataSpaceId::new(0),
        )]);
        context.lane_merge = Some(SumeragiLaneMergeSection {
            merges: vec![SumeragiLaneMerge {
                lane: LaneId::new(16),
                incarnation: [1; 32],
                from: 1,
                to: 2,
                tip_hash: [2; 32],
                tip_result: [3; 32],
            }],
            time_floor_ms: 0,
            merged_count: 2,
        });
        let mut builder = WireBlockBuilder::new(source.header());
        builder.push_transaction(input);
        builder.set_execution_context(Some(context));
        let malformed = builder.build(iroha_data_model::block::BlockSignatures::default());
        assert!(matches!(encode(&malformed), Err(PayloadError::Encode(_))));
    }

    #[test]
    fn decode_rejects_garbage_and_empty() {
        assert!(matches!(decode(&[]), Err(PayloadError::NotCanonical(_))));
        assert!(matches!(
            decode(&[1, 2, 3, 4]),
            Err(PayloadError::NotCanonical(_))
        ));
    }

    #[test]
    fn canonical_wire_cannot_hide_a_zero_transaction_block() {
        let block = WireBlockBuilder::new(BlockHeader::new(
            NonZeroU64::new(2).unwrap(),
            None,
            None,
            1,
            0,
        ))
        .build(iroha_data_model::block::BlockSignatures::default());
        let bytes = block.encode_wire().expect("canonical empty proposal");
        assert!(
            !bytes.is_empty(),
            "the transport payload itself is nonempty"
        );
        assert!(matches!(decode(&bytes), Err(PayloadError::EmptyBlock)));
        assert!(matches!(encode(&block), Err(PayloadError::EmptyBlock)));
    }

    #[test]
    fn assembly_refuses_empty_work_before_reading_state() {
        let state = State::new_for_testing(
            crate::state::World::new(),
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        );
        let parent = WireBlockBuilder::new(BlockHeader::new(
            NonZeroU64::new(1).unwrap(),
            None,
            None,
            1,
            0,
        ))
        .build(iroha_data_model::block::BlockSignatures::default());
        assert!(matches!(
            assemble(
                &state,
                Assembly {
                    parent: &parent,
                    view: 10,
                    cadence: Duration::from_millis(100),
                    proposed_time: std::time::Duration::ZERO,
                },
                &[]
            ),
            Err(PayloadError::EmptyBlock)
        ));
        assert_eq!(state.view().height(), 0);
    }

    #[test]
    fn canonical_nonempty_proposal_roundtrips_without_synthesized_work() {
        let mut builder = WireBlockBuilder::new(BlockHeader::new(
            NonZeroU64::new(2).unwrap(),
            None,
            None,
            1,
            0,
        ));
        let transaction = TransactionBuilder::new(
            iroha_data_model::NetworkId::from_genesis_hash(
                iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(
                    b"payload-test-network",
                )),
            ),
            ALICE_ID.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "payload transaction".to_owned())])
        .sign(ALICE_KEYPAIR.private_key());
        builder.push_transaction(transaction);
        let block = builder.build(iroha_data_model::block::BlockSignatures::default());
        let bytes = encode(&block).expect("nonempty proposal");
        assert_eq!(bytes, block.encode_wire().unwrap());
        let decoded = decode(&bytes).expect("canonical nonempty proposal");
        assert_eq!(decoded.network_entrypoint_count(), 1);
        assert_eq!(decoded.encode_wire().unwrap(), bytes);
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert!(matches!(
            decode(&trailing),
            Err(PayloadError::NotCanonical(_))
        ));
        let mut truncated = bytes.clone();
        truncated.pop();
        assert!(matches!(
            decode(&truncated),
            Err(PayloadError::NotCanonical(_))
        ));
        assert!(matches!(
            decode(&bytes[1..]),
            Err(PayloadError::NotCanonical(_))
        ));
    }
    #[test]
    fn signed_native_lane_policy_drives_direct_global_context_without_queue_override() {
        use crate::sumeragi::test_chain::{CertifiedTestChain, TestChainConfig};
        use iroha_crypto::{Algorithm, KeyPair};
        use iroha_data_model::{
            account::{Account, AccountId},
            isi::Register,
            parameter::Parameter,
            sumeragi_lanes::{
                SumeragiFixedLane, SumeragiLaneMember, SumeragiLanePolicy, SumeragiLaneRoute,
            },
        };
        use iroha_model_base::{
            peer::PeerId,
            topology::{DataSpaceId, LaneId},
        };
        let user = KeyPair::from_seed(vec![0x51; 32], Algorithm::Ed25519);
        let account = AccountId::new(user.public_key().clone());
        let mut committee = (0x61..=0x64)
            .map(|seed| {
                let key = KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal);
                SumeragiLaneMember {
                    peer: PeerId::new(key.public_key().clone()),
                    pop: iroha_crypto::bls_normal_pop_prove(key.private_key()).unwrap(),
                }
            })
            .collect::<Vec<_>>();
        committee.sort();
        let policy = SumeragiLanePolicy {
            da_layout: iroha_sumeragi::availability::recommended_data_availability_layout(),
            anchor_freshness: 4,
            max_merge_blocks: 8,
            stall_window: 1000,
            lane_params: iroha_data_model::parameter::system::SumeragiParameters::default(),
            fixed: vec![SumeragiFixedLane {
                lane: LaneId::new(2),
                dataspace: DataSpaceId::UNIVERSAL,
                committee,
            }],
            routes: vec![SumeragiLaneRoute {
                lane: LaneId::new(2),
                account: Some(account.to_string()),
                instruction: None,
            }],
            autoscale: None,
        };
        let mut config = TestChainConfig::new(crate::state::World::new(), 1000);
        config
            .genesis_instructions
            .push(Register::account(Account::new(account.clone())).into());
        config
            .genesis_parameters
            .push(Parameter::Custom(policy.into_custom_parameter()));
        let mut chain = CertifiedTestChain::start(config).unwrap();
        chain.commit_at(2000, Vec::new());
        chain.commit_at(3000, Vec::new());
        let view = chain.state().view();
        assert!(
            view.world()
                .sumeragi_lanes()
                .lane(LaneId::new(2))
                .unwrap()
                .admits_anchor(3)
        );
        let parent = view
            .latest_block()
            .expect("completed original State read")
            .unwrap();
        let mut builder = TransactionBuilder::new(
            chain.network_id(),
            account,
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "direct rescue".to_owned())]);
        builder.set_creation_time(Duration::from_millis(3000));
        let (_, clock) = TimeSource::new_mock(Duration::from_millis(3001));
        let accepted = AcceptedTransaction::accept_with_time_source(
            builder.sign(user.private_key()),
            &chain.network_id(),
            Duration::from_secs(1),
            view.world().parameters().transaction(),
            &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                iroha_crypto::Algorithm::Ed25519,
                iroha_crypto::Algorithm::Secp256k1,
            ])
            .expect("this stateless fixture explicitly selects Ed25519 and Secp256k1"),
            &clock,
        )
        .unwrap();
        drop(view);
        let proposal = assemble(
            chain.state(),
            Assembly {
                parent: &parent,
                view: 0,
                cadence: Duration::from_millis(1),
                proposed_time: std::time::Duration::ZERO,
            },
            &[accepted],
        )
        .unwrap();
        let contexts = &proposal.execution_context().unwrap().external;
        assert_eq!(contexts.len(), 1);
        assert_eq!(contexts[0].lane_id, LaneId::new(2));
        assert_eq!(contexts[0].dataspace_id, DataSpaceId::UNIVERSAL);
        assert_eq!(contexts[0].routing_plan_legs.len(), 1);
        assert!(
            proposal.lane_merge().is_none(),
            "a direct rescue carries no fabricated lane certificate"
        );
        assert_eq!(decode(&encode(&proposal).unwrap()).unwrap(), proposal);
    }
}

#[cfg(test)]
#[path = "payload/work_tests.rs"]
mod work_tests;

#[cfg(test)]
#[path = "payload/resource_contract_tests.rs"]
mod resource_contract_tests;

#[cfg(test)]
#[path = "payload/forgery_tests.rs"]
mod forgery_tests;
