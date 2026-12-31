//! The node's executor for the Sumeragi driver: executes blocks on the committed [`State`],
//! applies committed blocks and builds payloads (`specs/sumeragi.md` §4, §6.10, §12.2,
//! §12.3 O3/O4).
//!
//! State allows one writer at a time and an executed overlay borrows the state, so all work
//! runs on one dedicated thread that owns the state and keeps at most **one live overlay**
//! (the most recent execution). [`StateExecutor`] is the driver-facing handle: it forwards
//! each call to that thread and waits for the answer.
//!
//! - `execute` runs only on the applied tip (the core requests an execution once its parent's
//!   `CommitBlock` was emitted, and the driver applies in order); otherwise it answers `None`
//!   and the driver parks the request (never `Failed` for that).
//! - Local storage and admission refusals retain their typed source for retry. Consuming
//!   panics require recovery; completed semantic rejection is `Invalid`, a deterministic
//!   verdict every honest node reaches.
//! - `prepare` pins the original matching overlay, capture and one certified staged frame until
//!   publication. A missing speculative overlay may execute again only before preparation.
//! - `commit` retains that owner on reversible durable-authorization refusal. Once the one-shot
//!   State apply begins, any failure requires recovery; the worker cannot re-execute or retry
//!   partially consumed publication. Successful repeated completion emits no duplicate events.

/// Move-only authority issued inside the original native execution worker.
/// No decoder, clone or public constructor can recreate this proof of origin.
pub(crate) struct NativeExecutionAuthorization {
    state: usize,
    tip: crate::state::native_execution_tip::NativeExecutionTipRecord,
    parent: Option<(Hash32, Hash32)>,
    telemetry_origin: CommitTelemetryOrigin,
}

/// Local observations of an authenticated execution; never protocol authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CommitTelemetryOrigin {
    /// A newly committed execution emits its transition observations once.
    Forward,
    /// Startup re-execution restores gauges without recounting historical transitions.
    HistoricalReplay,
}
impl NativeExecutionAuthorization {
    /// The startup module can transfer only its own original signed-genesis execution.
    pub(super) fn from_genesis(
        original: super::startup::GenesisExecutionAuthorization<'_, '_>,
    ) -> Self {
        let (state, tip, telemetry_origin) = original.into_parts();
        Self {
            state,
            tip,
            parent: None,
            telemetry_origin,
        }
    }

    /// Observe the local origin retained beside this exact execution authorization.
    pub(crate) fn telemetry_origin(&self) -> CommitTelemetryOrigin {
        self.telemetry_origin
    }

    /// Return fixed claims only for the exact State that owns the execution.
    pub(crate) fn for_state(
        &self,
        state: &State,
    ) -> Result<
        (
            crate::state::native_execution_tip::NativeExecutionTipRecord,
            Option<(Hash32, Hash32)>,
        ),
        String,
    > {
        if self.state != std::ptr::from_ref(state) as usize {
            return Err("native execution authorization belongs to another State".into());
        }
        Ok((self.tip, self.parent))
    }
}

use std::{
    collections::BTreeMap,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, mpsc},
    thread::JoinHandle,
    time::Duration,
};

use iroha_data_model::{
    account::AccountId,
    block::{BlockHeader as IrohaHeader, CommitCertificate, SignedBlock},
    events::EventBox,
    parameter::system::ConsensusMode,
    transaction::TransactionEntrypoint,
};
use iroha_model_base::peer::PeerId;
use iroha_sumeragi::{
    api::{ApplicationControlContext, ControlWitnessContext, ExecOutcome},
    availability::{AvailabilityFrame, AvailableBody, PayloadBytes},
    message::{ApplicationControl, Qc},
    types::{AppliedConfig, ControlWitness, Hash32, PublicKey},
};

use super::{
    block_store::{StagedBlock, Staging},
    commitment::{CertifiedResultV1, encode_result_preimage, execution_result, result_of_preimage},
    driver::{
        ProposalStage, ProposalTiming,
        traits::{Executor, PublicationDeferral, PublicationError},
    },
    lanes,
    network_topology::Topology,
    payload::{self, Assembly},
    proposal_admission::ProposalInputs,
    schedule::{self, CompletedExecution, CompletedResult},
};
use crate::{
    EventsSender,
    block::{BlockValidationError, CommittedBlock, ValidBlock},
    query::native_context_archive::{
        NativeContextArchive, NativeContextArchiveError, PreparedNativeContext,
    },
    queue::Queue,
    state::{
        NativeLaneStateProof, NativeLaneStateProofError, State, StateBlock, StateReadOnly,
        WorldReadOnly,
    },
};

/// Borrow only a retryable refusal while the original shared proof error stays in its phase.
/// Invalid source, encoder failures and scratch demand above the hard pool ceiling remain recovery.
fn original_lane_proof_deferral(
    error: &NativeLaneStateProofError,
) -> Option<crate::execution_attempt::ExecutionDeferred> {
    if !error.is_local_refusal() {
        return None;
    }
    match error {
        NativeLaneStateProofError::Scratch(original) => Some(preparation::buffer_refusal(original)),
        NativeLaneStateProofError::Decode(original) => {
            crate::execution_attempt::canonical_decode_deferral(original)
        }
        _ => None,
    }
}

/// Payload bytes kept free for the block's non-transaction fields when selecting. The data
/// model owns the reserve so queue admission and SDK preflight use the same value.
const PAYLOAD_OVERHEAD: usize =
    iroha_data_model::parameter::system::BLOCK_PAYLOAD_NON_TRANSACTION_RESERVE_BYTES as usize;

/// What the executor thread needs.
#[derive(Clone)]
pub struct ExecutorContext {
    /// The node's state.
    pub state: Arc<State>,
    /// Local Unix clock for proposal pacing and uncertified execution deferral only.
    /// Certified execution, apply and replay never use it for a deterministic verdict.
    pub time_source: iroha_primitives::time::TimeSource,
    /// Mandatory original-pool archive of complete context values from each native execution.
    pub native_context_archive: Arc<NativeContextArchive>,
    /// The transaction queue (peeked by the builder, cleaned after apply); `None` until the
    /// node attaches it ([`StateExecutor::attach_queue`]), e.g. during startup replay.
    pub queue: Option<Arc<Queue>>,
    /// Hand-off of executed blocks to the block store.
    pub staging: Staging,
    /// Pipeline and state events of applied blocks.
    pub events: EventsSender,
    /// The genesis account.
    pub genesis_account: AccountId,
    /// The chain's consensus mode.
    pub consensus_mode: ConsensusMode,
    /// Immutable execution scope from this root's independently authenticated signed genesis.
    pub root_scope: iroha_data_model::block::consensus::SumeragiRootScope,
    /// The applied tip: its height and core block hash.
    pub applied: (u64, Hash32),
    /// The driver's cryptography: the keys of each newly scheduled committee are admitted
    /// (their proofs of possession verified) as blocks commit.
    pub crypto: Option<Arc<super::crypto::BlsCrypto>>,
    /// The applied tip published to the node's lane instances (`specs/sumeragi_lanes.md` §3.2).
    pub applied_watch: Arc<crate::sumeragi::lanes::global::AppliedWatch>,
    /// The node's committed lane blocks, which merged global blocks execute (§4.3).
    pub lane_blocks: Arc<dyn crate::sumeragi::lanes::merge::LaneBlockSource>,
}

/// Configured `SoraFS` archives captured from the exact committed State before apply completes.
///
/// The executor owns live capture. A provider-local capacity or I/O failure transfers
/// insertion to the certified recovery worker and fences assignment readers. Native
/// execution, finality and reputation refusals keep their original retry ownership.
#[derive(Clone, Default)]
pub struct FinalizedArchives {
    /// Finalized provider assignments and completions.
    pub provider_ingest:
        Option<Arc<crate::query::provider_ingest_finalized::ProviderIngestFinalizedArchiveV1>>,
    /// Finalized provider reputation state.
    pub reputation: Option<Arc<crate::query::reputation_finalized::ReputationFinalizedArchive>>,
}

impl FinalizedArchives {
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn capture(&self, view: &impl StateReadOnly) -> Result<(), PublicationError> {
        use crate::query::{
            provider_ingest_finalized::ProviderIngestFinalizedArchiveErrorV1 as ProviderError,
            reputation_finalized::ReputationFinalizedArchiveError as ReputationError,
        };
        if let Some(archive) = &self.provider_ingest {
            archive
                .capture_for_executor(view)
                .map_err(|error| match error {
                    ProviderError::Deferred(original) => {
                        archive_publication_deferral(original.into())
                    }
                    ProviderError::IndexBusy { wait } => {
                        archive_publication_deferral(PublicationDeferral::ProviderArchiveBusy(wait))
                    }
                    error => PublicationError::Retryable(format!(
                        "provider-ingest archive capture failed: {error}"
                    )),
                })?;
        }
        if let Some(archive) = &self.reputation {
            archive
                .capture_certified_view(view, view.kura())
                .map_err(|error| match error {
                    ReputationError::Deferred(original) => {
                        archive_publication_deferral(original.into())
                    }
                    ReputationError::IndexBusy { wait } => archive_publication_deferral(
                        PublicationDeferral::ReputationArchiveBusy(wait),
                    ),
                    error => PublicationError::Retryable(format!(
                        "reputation archive capture failed: {error}"
                    )),
                })?;
        }
        Ok(())
    }
}

fn archive_publication_deferral(original: PublicationDeferral) -> PublicationError {
    // HC64: a diagnostic must not replace the actual history pool or index release owner.
    if cfg!(all(test, sumeragi_core_mutation = "HC64")) {
        PublicationError::Retryable(original.to_string())
    } else {
        PublicationError::Deferred(original)
    }
}

/// One admitted backing follows the same certified inputs through both Queue operations.
type PublicationHashes =
    iroha_allocation::ChargedBuffer<iroha_crypto::HashOf<TransactionEntrypoint>>;

/// One State publication awaiting durable archive capture and its remaining notifications.
struct PendingCommit {
    event_block: iroha_data_model::block::SharedSignedBlock,
    telemetry_origin: CommitTelemetryOrigin,
    native_contexts: PreparedNativeContext,
    state_hash: iroha_crypto::HashOf<IrohaHeader>,
    queue: Option<Arc<Queue>>,
    hashes: PublicationHashes,
    events: Vec<EventBox>,
    state_events: Vec<EventBox>,
}

impl PendingCommit {
    // Publication pins Live through archive completion. Keep one original header,
    // signed availability source, configuration and QC even across a refused write.
    fn matches(&self, live: Option<&Live<'_>>, block: &AvailableBody, qc: &Qc) -> bool {
        live.is_some_and(|live| {
            live.header == *block.header()
                && live.availability == *block.availability()
                && live.source == *block.source()
                && matches!(&live.phase, PublicationPhase::Published { staged, qc: original, .. }
                    if original == qc && iroha_data_model::block::SharedSignedBlock::ptr_eq(
                        &self.event_block, &staged.executed))
        })
    }

    #[cfg(test)]
    fn event_count(&self) -> usize {
        self.events.len() + self.state_events.len()
    }
}

/// Read-only original witness inspection with an explicit reconstructed-tamper seam.
/// The testing control cannot extract or mutate charged original wire allocations.
#[cfg(any(test, feature = "iroha-core-tests"))]
pub struct WitnessInspection<'borrow>(&'borrow mut crate::state::CapturedExecWitness);
#[cfg(any(test, feature = "iroha-core-tests"))]
impl WitnessInspection<'_> {
    /// Borrow the wire currently offered to the same native production checks.
    pub fn wire(&self) -> &iroha_data_model::block::consensus::ExecWitness {
        self.0.wire()
    }
    /// Visit the original invocation census and complete quantity tapes retained by this Worker.
    /// The test consumer cannot replace an entry or retain a borrow beyond the inspection.
    pub fn fastpq_originals_for_testing(
        &self,
        entries: impl FnOnce(&[iroha_data_model::fastpq::FastpqSourceExecutionEntryV1]),
        mut statement: impl FnMut(
            &iroha_data_model::fastpq::FastpqOrdinarySourceStatementLeafV1,
            &iroha_data_model::fastpq::FastpqExecutionEffectsV1,
        ),
    ) -> Result<(), String> {
        self.0.verify_source_binding()?;
        entries(self.0.source_entries());
        for i in 0..self.0.leaves().len() {
            let original = self.0.quantity_entry(i).map_err(|e| format!("{e:?}"))?;
            statement(original.leaf(), original.effects());
        }
        Ok(())
    }

    /// Borrow the retained owner itself, for the production checks that take it.
    /// An offered tamper stays visible through it: the owner hashes offered bytes afresh.
    #[cfg(test)]
    pub(crate) fn captured(&self) -> &crate::state::CapturedExecWitness {
        self.0
    }
    /// Reconstruct and alter an offered wire, retaining the funded original separately.
    /// This test injection never lends mutable original buffers or creates authority.
    pub fn offer_reconstructed_tamper(
        &mut self,
        alter: impl FnOnce(&mut iroha_data_model::block::consensus::ExecWitness),
    ) {
        self.0.offer_reconstructed_tamper_for_test(alter);
    }
}
#[cfg(any(test, feature = "iroha-core-tests"))]
impl std::ops::Deref for WitnessInspection<'_> {
    type Target = iroha_data_model::block::consensus::ExecWitness;
    fn deref(&self) -> &Self::Target {
        self.wire()
    }
}

/// Borrowed original Worker execution for component assertions and refusal controls.
///
/// This view grants no certificate or publication capability. Mutating any sealed source
/// makes the production preparation boundary reject that same retained execution.
#[cfg(any(test, feature = "iroha-core-tests"))]
pub struct PendingExecutionView<'borrow, 'state> {
    /// The exact originally executed carrier before a certificate is attached.
    pub block: &'borrow mut ValidBlock,
    /// The original overlay retained by the Worker.
    pub state: &'borrow mut StateBlock<'state>,
    /// The exact witness retained with the original R.
    pub witness: WitnessInspection<'borrow>,
}

/// Immutable observation of the actual certificate-authorized publication overlay.
/// No source mutation or publication capability is exposed by this test view.
#[cfg(any(test, feature = "iroha-core-tests"))]
pub struct PreparedExecutionView<'borrow, 'state> {
    /// The exact originally executed carrier with its native certificate.
    pub block: &'borrow CommittedBlock,
    /// The original prepared overlay whose projected snapshot will be published.
    pub state: &'borrow StateBlock<'state>,
    /// The original execution witness, retained with certified R.
    pub witness: &'borrow iroha_data_model::block::consensus::ExecWitness,
}

#[cfg(any(test, feature = "iroha-core-tests"))]
type PreparedInspection = Box<
    dyn for<'borrow, 'state> FnOnce(Result<PreparedExecutionView<'borrow, 'state>, String>) + Send,
>;

#[cfg(any(test, feature = "iroha-core-tests"))]
type PendingInspection = Box<
    dyn for<'borrow, 'state> FnOnce(Result<PendingExecutionView<'borrow, 'state>, String>) + Send,
>;

#[expect(
    clippy::large_enum_variant,
    reason = "Variants retain their original paid owners across suspension and retry without new unbudgeted allocations."
)]
enum Request {
    TakeFinalizedFastpqSource(
        super::certified_chain::AuthenticatedExecutionBlock,
        mpsc::SyncSender<Result<crate::fastpq::finalized_source::FinalizedFastpqSource, String>>,
    ),
    #[cfg(test)]
    PreparePublicationForInspection(AvailableBody, Qc, mpsc::SyncSender<Result<(), String>>),
    #[cfg(any(test, feature = "iroha-core-tests"))]
    InspectPending(Hash32, PendingInspection),
    #[cfg(any(test, feature = "iroha-core-tests"))]
    InspectPrepared(Hash32, PreparedInspection),
    Execute(
        AvailableBody,
        Hash32,
        bool,
        mpsc::SyncSender<Result<Option<ExecOutcome>, PublicationError>>,
    ),
    Discard(u64, Vec<Hash32>),
    Prepare(
        AvailableBody,
        Qc,
        CommitTelemetryOrigin,
        mpsc::SyncSender<Result<Option<Hash32>, PublicationError>>,
    ),
    Commit(
        AvailableBody,
        Qc,
        mpsc::SyncSender<Result<AppliedConfig, PublicationError>>,
    ),
    Replay(
        AvailableBody,
        Qc,
        mpsc::SyncSender<Result<(), PublicationError>>,
    ),
    ExecutedResult(Hash32, mpsc::SyncSender<Result<CertifiedResultV1, String>>),
    Build(
        u64,
        u64,
        u32,
        u32,
        mpsc::SyncSender<
            Result<Option<iroha_sumeragi::proposal_admission::BuiltPayload>, PublicationError>,
        >,
    ),
    RecoverProposalAdmission(
        AvailableBody,
        mpsc::SyncSender<
            Result<iroha_sumeragi::proposal_admission::ProposalAdmission, PublicationError>,
        >,
    ),
    BuildControl(
        ControlWitnessContext,
        mpsc::SyncSender<Result<ControlWitness, PublicationError>>,
    ),
    DriveControl(
        ApplicationControlContext,
        mpsc::SyncSender<Result<Option<ApplicationControl>, PublicationError>>,
    ),
    ReceiveControl(
        PublicKey,
        ApplicationControl,
        mpsc::SyncSender<Result<(), PublicationError>>,
    ),
    AttachBeacon {
        instance: Hash32,
        local_validator: Option<iroha_sumeragi::types::PublicKey>,
        signer: Option<Arc<dyn crate::beacon::GlobalThresholdBeaconPartialSignerV1>>,
        reply: mpsc::SyncSender<
            Result<super::epoch_beacon::producer::NativeBeaconReadiness, PublicationError>,
        >,
    },
    Reject(u64, u64, Hash32),
    TimeToNextBlock(mpsc::SyncSender<Option<Duration>>),
    AttachQueue(Arc<Queue>, mpsc::SyncSender<Result<(), &'static str>>),
    AttachFinalizedArchives(FinalizedArchives, mpsc::SyncSender<Result<(), String>>),
}

/// Only the exact verified frame and payload from this State pool may enter execution.
#[expect(
    clippy::result_large_err,
    reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
)]
fn require_body_admission(
    body: &AvailableBody,
    budget: &iroha_allocation::AllocationBudget,
) -> Result<(), PublicationError> {
    if !body.admitted_to(budget) {
        return Err(PublicationError::RecoveryRequired(
            "available body belongs to another State pool".into(),
        ));
    }
    Ok(())
}

/// The driver-facing owner of the executor thread.
///
/// Dropping a caller-owned handle closes request admission and waits for the original worker
/// to finish accepted work and release its State, storage and archive owners. Constructors
/// never give the worker a request sender or this handle, and synchronous calls retain the
/// handle through their reply. Defensive self-destruction closes admission without joining
/// the current thread; canonical callers cannot transfer their borrowed owner that way.
pub struct StateExecutor {
    /// The same pool as the worker, checked before retaining a queued certificate.
    execution_budget: iroha_allocation::AllocationBudget,
    requests: Option<mpsc::SyncSender<Request>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for StateExecutor {
    fn drop(&mut self) {
        // Disconnect before joining: both receive paths stop after the original queued
        // requests drain. No request cancellation, publication shortcut or new signal is used.
        drop(self.requests.take());
        if let Some(thread) = self.thread.take() {
            if thread.thread().id() == std::thread::current().id() {
                // Canonical callers never move the owner into its worker. If a private
                // callback does so, its current stack must return before the worker can exit.
                // Closing admission is still necessary; joining ourselves would deadlock.
                return;
            }
            if thread.join().is_err() {
                iroha_logger::error!("sumeragi state executor panicked during shutdown");
            }
        }
    }
}

impl StateExecutor {
    /// Drop and join this fixture's actual worker before reconstructing startup replay.
    /// The inert handle carries no sender and cannot retain or replace an execution owner.
    #[cfg(test)]
    pub(super) fn retire_worker_for_testing(&mut self) {
        let retired = Self {
            execution_budget: self.execution_budget.clone(),
            requests: None,
            thread: None,
        };
        drop(std::mem::replace(self, retired));
    }

    /// Move the one already-published original witness to complete-effect work.
    /// The caller must retain actual native execution authority; this performs no
    /// proof dispatch and accepts no advertised roots or replacement witness.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "TODO: connect finalized-source proof dispatch only after durable artifact admission; move the exact native-certified original witness once"
        )
    )]
    pub(crate) fn take_finalized_fastpq_source(
        &self,
        native: super::certified_chain::AuthenticatedExecutionBlock,
    ) -> Result<crate::fastpq::finalized_source::FinalizedFastpqSource, String> {
        self.call(|reply| Request::TakeFinalizedFastpqSource(native, reply))
            .unwrap_or_else(|| Err("original execution Worker stopped".into()))
    }

    /// Finalize the durable original metadata while a real history writer refuses visibility.
    /// The same prepared owner remains available for immutable inspection and ordinary retry.
    #[cfg(test)]
    pub(crate) fn prepare_publication_for_inspection(
        &self,
        block: &AvailableBody,
        qc: &Qc,
    ) -> Result<(), String> {
        self.call(|reply| {
            Request::PreparePublicationForInspection(block.clone(), qc.clone(), reply)
        })
        .ok_or_else(|| "original execution Worker stopped".to_owned())?
    }

    /// Spawn the executor thread.
    ///
    /// # Errors
    /// The thread could not be spawned.
    pub fn spawn(context: ExecutorContext) -> std::io::Result<Self> {
        Self::spawn_with_local_observations(context, false)
    }

    /// Same serialized canonical executor, with process-only diagnostic writes
    /// suppressed on its own physical thread. No signing or queue is attached.
    pub(crate) fn spawn_isolated_replay(context: ExecutorContext) -> std::io::Result<Self> {
        if !context.state.kura().is_temporary_staging() || context.queue.is_some() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "isolated replay requires temporary Kura and no submission queue",
            ));
        }
        Self::spawn_with_local_observations(context, true)
    }

    fn spawn_with_local_observations(
        context: ExecutorContext,
        isolated: bool,
    ) -> std::io::Result<Self> {
        // One serialized worker can retain at most one waiting request. The driver
        // already owns bounded control ingress and the original publication retry.
        let (requests, rx) = mpsc::sync_channel(1);
        let execution_budget = context.state.ivm_execution_budget();
        #[cfg(test)]
        let exit_hook = shutdown_tests::take_exit_hook();
        let thread =
            super::threads::sumeragi_thread_builder("sumeragi-state-exec").spawn(move || {
                let _observations = isolated.then(crate::status::isolate_replay_observations);
                run(&context, &rx);
                #[cfg(test)]
                if let Some(exit_hook) = exit_hook {
                    exit_hook();
                }
                drop(context);
            })?;
        Ok(Self {
            execution_budget,
            requests: Some(requests),
            thread: Some(thread),
        })
    }

    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub(crate) fn inspect_pending<R: Send + 'static>(
        &self,
        block_hash: Hash32,
        inspect: impl for<'borrow, 'state> FnOnce(PendingExecutionView<'borrow, 'state>) -> R
        + Send
        + 'static,
    ) -> Result<R, String> {
        self.call(|reply| {
            Request::InspectPending(
                block_hash,
                Box::new(move |original| {
                    let result = original.and_then(|original| {
                        catch_unwind(AssertUnwindSafe(|| inspect(original)))
                            .map_err(|_| "pending execution inspection panicked".to_owned())
                    });
                    let _ = reply.send(result);
                }),
            )
        })
        .ok_or_else(|| "original execution Worker stopped".to_owned())?
    }

    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub(crate) fn inspect_prepared<R: Send + 'static>(
        &self,
        block_hash: Hash32,
        inspect: impl for<'borrow, 'state> FnOnce(PreparedExecutionView<'borrow, 'state>) -> R
        + Send
        + 'static,
    ) -> Result<R, String> {
        self.call(|reply| {
            Request::InspectPrepared(
                block_hash,
                Box::new(move |original| {
                    let result = original.and_then(|original| {
                        catch_unwind(AssertUnwindSafe(|| inspect(original)))
                            .map_err(|_| "prepared execution inspection panicked".to_owned())
                    });
                    let _ = reply.send(result);
                }),
            )
        })
        .ok_or_else(|| "original execution Worker stopped".to_owned())?
    }

    fn call<T>(&self, request: impl FnOnce(mpsc::SyncSender<T>) -> Request) -> Option<T> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.requests.as_ref()?.send(request(tx)).ok()?;
        rx.recv().ok()
    }
}

impl StateExecutor {
    /// Bind the Queue used for proposal admission, fee release and applied input cleanup.
    /// Reattaching the same owner invalidates cached proposals.
    ///
    /// # Errors
    /// The worker has stopped or already belongs to a different Queue.
    pub fn attach_queue(&self, queue: Arc<Queue>) -> Result<(), &'static str> {
        self.call(|reply| Request::AttachQueue(queue, reply))
            .ok_or("executor stopped before Queue attachment")?
    }

    /// Attach the configured archives once, after replay and before starting the driver.
    /// This synchronously captures the reconciled tip before the executor acknowledges binding;
    /// the replayed tip published by startup replay is that tip, not an execution.
    ///
    /// # Errors
    /// The executor is unavailable, already bound, recovering or executing beyond the applied
    /// tip, or the exact tip cannot be captured.
    pub fn attach_finalized_archives(&self, archives: FinalizedArchives) -> Result<(), String> {
        self.call(|reply| Request::AttachFinalizedArchives(archives, reply))
            .unwrap_or_else(|| Err("executor thread stopped".into()))
    }

    /// Attach the actual runtime beacon custodian once before the driver starts.
    /// Startup replay consumes the signed witness and needs no local producer.
    ///
    /// # Errors
    /// A producer is already attached or the serialized executor stopped.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    pub(crate) fn attach_beacon(
        &self,
        instance: Hash32,
        local_validator: Option<iroha_sumeragi::types::PublicKey>,
        signer: Option<Arc<dyn crate::beacon::GlobalThresholdBeaconPartialSignerV1>>,
    ) -> Result<super::epoch_beacon::producer::NativeBeaconReadiness, PublicationError> {
        self.call(|reply| Request::AttachBeacon {
            instance,
            local_validator,
            signer,
            reply,
        })
        .unwrap_or_else(|| Err(control::stopped()))
    }

    /// Re-apply a block Kura already holds (startup replay): execute it on the applied tip
    /// and require the certified result. The caller must admit any decoded witness to the
    /// original State pool before this retained handoff; `KuraBlockStore` does that explicitly.
    /// Exact retries acknowledge the worker's original completion after its heavy execution
    /// owner retires; changed certificates or sources cannot reuse that acknowledgement.
    ///
    /// # Errors
    /// The block does not re-execute to its certified result, or a local failure retaining
    /// its original release source. A terminal publication failure requires recovery.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    pub fn replay(
        &mut self,
        block: &AvailableBody,
        commit_qc: &Qc,
    ) -> Result<(), PublicationError> {
        require_body_admission(block, &self.execution_budget)?;

        self.call(|reply| Request::Replay(block.clone(), commit_qc.clone(), reply))
            .unwrap_or_else(|| Err(control::stopped()))
    }

    /// Prepare the exact certified replay before its isolated Kura append. The
    /// original startup replay then consumes this same historical execution owner.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    pub(crate) fn prepare_replay(
        &mut self,
        block: &AvailableBody,
        commit_qc: &Qc,
    ) -> Result<Option<Hash32>, PublicationError> {
        self.prepare_with_origin(block, commit_qc, CommitTelemetryOrigin::HistoricalReplay)
    }

    /// The execution result the retained execution of `block_hash` produced, for diagnosing a
    /// replayed block whose result differs from its certificate (`iroha3d --check-replay`).
    /// Read only: the execution, its overlay and its publication phase are unchanged.
    ///
    /// # Errors
    /// No execution of `block_hash` is retained, or the worker stopped.
    pub(crate) fn executed_result(&self, block_hash: Hash32) -> Result<CertifiedResultV1, String> {
        self.call(|reply| Request::ExecutedResult(block_hash, reply))
            .unwrap_or_else(|| Err("original execution Worker stopped".into()))
    }

    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn prepare_with_origin(
        &mut self,
        block: &AvailableBody,
        commit_qc: &Qc,
        origin: CommitTelemetryOrigin,
    ) -> Result<Option<Hash32>, PublicationError> {
        require_body_admission(block, &self.execution_budget)?;

        self.call(|reply| Request::Prepare(block.clone(), commit_qc.clone(), origin, reply))
            .unwrap_or_else(|| {
                Err(PublicationError::RecoveryRequired(
                    "executor thread stopped".into(),
                ))
            })
    }
}

impl Executor for StateExecutor {
    fn execute(
        &mut self,
        block: &AvailableBody,
        block_hash: &Hash32,
        certified: bool,
    ) -> Result<Option<ExecOutcome>, PublicationError> {
        require_body_admission(block, &self.execution_budget)?;
        self.call(|reply| Request::Execute(block.clone(), *block_hash, certified, reply))
            .unwrap_or_else(|| {
                Err(PublicationError::RecoveryRequired(
                    "executor thread stopped".into(),
                ))
            })
    }

    fn discard(&mut self, height: u64, keep: &[Hash32]) {
        if let Some(requests) = &self.requests {
            let _ = requests.send(Request::Discard(height, keep.to_vec()));
        }
    }

    fn prepare(
        &mut self,
        block: &AvailableBody,
        commit_qc: &Qc,
    ) -> Result<Option<Hash32>, PublicationError> {
        self.prepare_with_origin(block, commit_qc, CommitTelemetryOrigin::Forward)
    }

    fn commit(
        &mut self,
        block: &AvailableBody,
        commit_qc: &Qc,
    ) -> Result<AppliedConfig, PublicationError> {
        require_body_admission(block, &self.execution_budget)?;

        self.call(|reply| Request::Commit(block.clone(), commit_qc.clone(), reply))
            .unwrap_or_else(|| {
                Err(PublicationError::RecoveryRequired(
                    "executor thread stopped".into(),
                ))
            })
    }

    fn build(
        &mut self,
        height: u64,
        view: u64,
        max_bytes: u32,
        exec_budget_ms: u32,
    ) -> Result<Option<iroha_sumeragi::proposal_admission::BuiltPayload>, PublicationError> {
        self.call(|reply| Request::Build(height, view, max_bytes, exec_budget_ms, reply))
            .unwrap_or_else(|| {
                Err(PublicationError::RecoveryRequired(
                    "payload builder stopped".into(),
                ))
            })
    }

    fn recover_proposal_admission(
        &mut self,
        body: &AvailableBody,
    ) -> Result<iroha_sumeragi::proposal_admission::ProposalAdmission, PublicationError> {
        require_body_admission(body, &self.execution_budget)?;
        self.call(|reply| Request::RecoverProposalAdmission(body.clone(), reply))
            .unwrap_or_else(|| {
                Err(PublicationError::RecoveryRequired(
                    "proposal admission worker stopped".into(),
                ))
            })
    }

    fn build_control_witness(
        &mut self,
        context: &ControlWitnessContext,
    ) -> Result<ControlWitness, PublicationError> {
        self.call(|reply| Request::BuildControl(*context, reply))
            .unwrap_or_else(|| Err(control::stopped()))
    }

    fn drive_control(
        &mut self,
        context: &ApplicationControlContext,
    ) -> Result<Option<ApplicationControl>, PublicationError> {
        self.call(|reply| Request::DriveControl(*context, reply))
            .unwrap_or_else(|| Err(control::stopped()))
    }

    fn receive_application_control(
        &mut self,
        from: &PublicKey,
        message: &ApplicationControl,
    ) -> Result<(), PublicationError> {
        self.call(|reply| Request::ReceiveControl(from.clone(), message.clone(), reply))
            .unwrap_or_else(|| Err(control::stopped()))
    }

    fn reject(&mut self, height: u64, view: u64, block_hash: &Hash32) {
        if let Some(requests) = &self.requests {
            let _ = requests.send(Request::Reject(height, view, *block_hash));
        }
    }

    fn time_to_next_block(&mut self) -> Option<Duration> {
        self.call(Request::TimeToNextBlock).flatten()
    }
}

/// A read handle into the exact funded World graph; cloning a decoded epoch is forbidden here.
struct ScheduledAuthority {
    schedule: schedule::RetainedConsensusSchedule,
    height: u64,
}
impl ScheduledAuthority {
    fn from_view(view: &(impl StateReadOnly + ?Sized), height: u64) -> Option<Self> {
        let schedule = view.world().consensus_schedule();
        schedule.ready(height).ok()?;
        Some(Self {
            schedule: schedule.clone(),
            height,
        })
    }
}
impl std::ops::Deref for ScheduledAuthority {
    type Target = schedule::ScheduledConfig;
    fn deref(&self) -> &Self::Target {
        self.schedule
            .ready(self.height)
            .expect("immutable ready slot checked at acquisition")
    }
}

/// Original completed execution inputs advance once through proof and result preparation.
#[expect(
    clippy::large_enum_variant,
    reason = "Variants retain their original paid owners across suspension and retry without new unbudgeted allocations."
)]
enum FinishingPhase {
    ContextProof {
        inputs: CompletedExecution,
        refusal: Option<NativeLaneStateProofError>,
    },
    Ready(CompletedResult),
    /// A one-shot deterministic transition failed or unwound; only recovery may release it.
    Consuming,
}
impl FinishingPhase {
    fn ready(&self) -> Option<&iroha_allocation::RetainedPayload<CertifiedResultV1>> {
        match self {
            Self::Ready(commitment) => Some(commitment),
            Self::ContextProof { .. } | Self::Consuming => None,
        }
    }
}

/// One completed execution retained while its proof or result encoding awaits local resources.
/// No retry of either phase re-executes transactions or creates another overlay.
struct Finishing<'s> {
    progress_clock: Option<crate::smartcontracts::isi::sccp::keepalive::ProgressClock>,
    block_hash: Hash32,
    height: u64,
    header: iroha_sumeragi::message::BlockHeader,
    availability: AvailabilityFrame,
    source: iroha_sumeragi::availability::AvailabilitySource,
    valid: ValidBlock,
    signature_decode: SignatureDecodeAttempt,
    due_work_max_lag_ms: u64,
    max_clock_drift_ms: u64,
    encoded_preimage: Option<iroha_allocation::ChargedBuffer<u8>>,
    admission: Option<iroha_allocation::ChargedShared<prepare_admission::NativePrepareAdmission>>,
    overlay: Box<StateBlock<'s>>,
    witness: crate::state::CapturedExecWitness,
    phase: FinishingPhase,
    applied_config: AppliedConfig,
    committee: Vec<PeerId>,
    events: Vec<EventBox>,
    /// Original typed source of the latest refusal; never a cached invalid verdict.
    encoding_refusal: Option<super::commitment::ResultPreimageError>,
    native_contexts: Option<PreparedNativeContext>,
    archive_refusal: Option<NativeContextArchiveError>,
}

/// The executed overlay of one block.
struct Live<'s> {
    // Publication debits and retires the same Queue across physical and archive refusals.
    publication_queue: Option<Arc<Queue>>,
    signature_decode: SignatureDecodeAttempt,
    admission: iroha_allocation::ChargedShared<prepare_admission::NativePrepareAdmission>,
    telemetry_origin: Option<CommitTelemetryOrigin>,
    native_contexts: Option<PreparedNativeContext>,
    block_hash: Hash32,
    height: u64,
    header: iroha_sumeragi::message::BlockHeader,
    availability: AvailabilityFrame,
    source: iroha_sumeragi::availability::AvailabilitySource,
    phase: PublicationPhase,
    overlay: Option<Box<StateBlock<'s>>>,
    witness: Option<crate::state::CapturedExecWitness>,
    result: Hash32,
    /// Complete original canonical epoch result and its exact source-bound allocation ledger.
    /// Retained for custody through the same Live lifetime and field drop order, even when
    /// shipping execution no longer reads its value after encoding the original preimage.
    _commitment: CompletedResult,
    applied_config: AppliedConfig,
    committee: Vec<PeerId>,
    events: Vec<EventBox>,
}

#[cfg(test)]
impl Live<'_> {
    /// Borrow the retained canonical result for original-custody assertions.
    fn commitment(&self) -> &iroha_allocation::RetainedPayload<CertifiedResultV1> {
        let Self {
            _commitment: commitment,
            ..
        } = self;
        commitment
    }
}

/// The one original execution's progress; no phase reconstructs a predecessor owner.
enum PublicationPhase {
    Executed {
        valid: ValidBlock,
        preimage: iroha_allocation::ChargedBuffer<u8>,
    },
    /// Each successful encoding remains owned while a later allocation is refused.
    EncodingCertificate {
        valid: WitnessedBlock,
        preimage: iroha_allocation::ChargedBuffer<u8>,
        header_wire: Option<iroha_allocation::ChargedBuffer<u8>>,
        qc_wire: Option<iroha_allocation::ChargedBuffer<u8>>,
        availability_wire: Option<iroha_allocation::ChargedBuffer<u8>>,
        qc: Qc,
        refusal: Option<super::commitment::ResultPreimageError>,
    },
    /// All four original byte allocations await shared-control admission.
    Certifying {
        valid: WitnessedBlock,
        hashes: Option<PublicationHashes>,
        parts: Option<iroha_data_model::block::ChargedCertificateParts>,
        qc: Qc,
        refusal: Option<iroha_data_model::block::CertificateAdmissionError>,
    },
    Prepared {
        hashes: PublicationHashes,
        committed: CommittedBlock,
        staged: StagedBlock,
        prepared_wire: PreparedWireIdentity,
        qc: Qc,
        state_events: Option<Vec<EventBox>>,
    },
    /// A conversion or consuming apply is in progress; unwind requires recovery.
    Consuming,
    Published {
        staged: StagedBlock,
        prepared_wire: PreparedWireIdentity,
        qc: Qc,
    },
}

#[path = "executor_control.rs"]
mod control;
mod preparation;
mod prepare_admission;
#[cfg(test)]
#[path = "executor/prepare_admission_tests.rs"]
mod prepare_admission_tests;
mod proposal_publication;
pub(super) mod witnessed_block;
use witnessed_block::{PreparedWireIdentity, WitnessedBlock};
pub(crate) mod publication;
mod replay;

/// Exact validation identity permitting transaction isolation; a control refusal never sets it.
#[derive(Clone, Copy)]
struct QuarantineContext {
    height: u64,
    view: u64,
    block_hash: Hash32,
    _pulse_context: iroha_data_model::consensus::GlobalThresholdBeaconPulseContextV1,
}

mod payload_owner;
mod proposal_sizing;
use payload_owner::{CompletedPayload, OriginalPayloadScope};

struct GlobalPayloadSource {
    block: SignedBlock,
    pending_inputs: Option<ProposalInputs>,
}

impl super::driver::payload_build::PayloadSourcePreparation for GlobalPayloadSource {
    type Error = iroha_data_model::block::BlockSignatureCustodyError;

    fn prepared_for(&self, budget: &iroha_allocation::AllocationBudget) -> bool {
        self.block.is_resultless_proposal()
            && self.block.signatures().len() == 0
            && self.block.signatures_admitted_to(budget)
    }

    fn prepare_for(
        &mut self,
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<(), Self::Error> {
        self.block.prepare_local_unsigned_signature_custody(budget)
    }
}

type GlobalPayloadPreparationError = super::driver::payload_build::SourcePreparationError<
    iroha_data_model::block::BlockSignatureCustodyError,
>;

struct GlobalPayloadBuild {
    scope: OriginalPayloadScope,
    job: super::driver::payload_build::PayloadBuild<GlobalPayloadSource>,
    /// Exact original pre-wire refusal; survives retry with this same source and job.
    preparation_refusal: Option<GlobalPayloadPreparationError>,
    /// First captured publication owner is reused with this exact paid source.
    proposal_admission: Option<iroha_sumeragi::proposal_admission::ProposalAdmission>,
}

/// Own the exact authenticated source, partial leaves and completed decoded proposal.
/// Decoding custody grants no State, schedule, execution or finality authority.
struct SignatureDecodeAttempt {
    block_hash: Hash32,
    source: AvailableBody,
    decoder: iroha_data_model::block::PreparedSignedBlockSignaturesDecode,
    decoded: Option<SignedBlock>,
    /// An original returned graph cannot be reused after an unfinished or mismatched projection.
    returned_refusal: Option<ReturnedDecodedRefusal>,
    /// Completed leg graphs and decoder controls from this exact original proposal.
    amx_legs: Option<super::amx::NativeAmxLegPreparations>,
    /// Original captured UID binding rows and decoder prefixes survive overlay rollback.
    uid_bindings: Option<crate::state::asset_uid::binding_custody::retry::BindingPreparations>,
    /// State-pool credits this job's refused attempt kept from its own refunds, its
    /// rollback included. The job's next attempt spends them first; dropping them
    /// returns them to the pool.
    /// Keep this owner even before the first deferred reclamation returns.
    rollback_credits: Option<iroha_allocation::RetainedAttemptCredits>,
    parent_service: super::certified_chain::ParentServicePreparation,
    /// Original parent receipt and signed genesis survive pristine overlay retries.
    successor_context: super::certified_chain::SuccessorContextPreparation,
    /// Original policy decoder counters are admitted before disposable World state.
    policy_decode_controls: Option<crate::execution_attempt::PolicyDecodeControls>,
}

/// Original failure retained beside the same graph after the validator returned ownership.
enum ReturnedDecodedRefusal {
    Codec(norito::Error),
    SourceMismatch,
}

impl SignatureDecodeAttempt {
    /// Complete the sole canonical decode once; retries borrow only that exact original graph.
    fn original_decoded(
        &mut self,
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<&SignedBlock, payload::PayloadError> {
        if !self.decoder.belongs_to(budget) {
            return Err(payload::PayloadError::SignatureCustodyInvariant(
                "completed proposal decoder belongs to another original pool".into(),
            ));
        }
        let Some(source) = self.source.payload().charged_source(budget) else {
            return Err(payload::PayloadError::SignatureCustodyInvariant(
                "completed proposal has no original State-funded source".into(),
            ));
        };
        if let Some(refusal) = &self.returned_refusal {
            let reason = match refusal {
                ReturnedDecodedRefusal::Codec(error) => {
                    format!("original returned proposal projection is unfinished: {error}")
                }
                ReturnedDecodedRefusal::SourceMismatch => {
                    "original returned proposal differs from its authenticated source".into()
                }
            };
            return Err(payload::PayloadError::SignatureCustodyInvariant(reason));
        }
        // A completed graph remains owned by this attempt; a retry must not reconstruct it.
        #[cfg(all(test, sumeragi_core_mutation = "HC130"))]
        {
            self.decoded = None;
        }
        let decoder = &mut self.decoder;
        let decoded = &mut self.decoded;
        // One immutable borrow of the original input: the decode and all custody
        // checks share one whole-input digest; each still checks pool, address and span.
        iroha_data_model::block::PreparedSignedBlockSignaturesDecode::with_input_borrow(
            source,
            || -> Result<(), payload::PayloadError> {
                if decoded.is_none() {
                    *decoded = Some(payload::decode_prepared(source, decoder)?);
                }
                let original = decoded.as_ref().expect("completed original decode");
                // This rechecks the original address, length, whole-wire hash and pool, without
                // reentering the canonical field walker or issuing new decode counters.
                let original_control = decoder
                    .retains_signature_custody(source, original)
                    .map_err(|error| {
                        payload::PayloadError::SignatureCustodyInvariant(error.to_string())
                    })?;
                // HC131 mutates only this physical-control obligation. The same source,
                // pool, canonical wire and current authority checks remain mandatory.
                if (!cfg!(all(test, sumeragi_core_mutation = "HC131")) && !original_control)
                    || !original.signatures_admitted_to(budget)
                {
                    return Err(payload::PayloadError::SignatureCustodyInvariant(
                        "completed proposal lost its original signature custody".into(),
                    ));
                }
                let original_actions = decoder
                    .retains_npos_penalty_action_custody(source, original)
                    .map_err(|error| {
                        payload::PayloadError::SignatureCustodyInvariant(error.to_string())
                    })?;
                if !cfg!(all(test, sumeragi_core_mutation = "HC458")) && !original_actions {
                    return Err(payload::PayloadError::SignatureCustodyInvariant(
                        "completed proposal lost its original penalty-action custody".into(),
                    ));
                }
                let original_evidence = decoder
                    .retains_npos_evidence_custody(source, original)
                    .map_err(|error| {
                        payload::PayloadError::SignatureCustodyInvariant(error.to_string())
                    })?;
                if !cfg!(all(test, sumeragi_core_mutation = "HC919")) && !original_evidence {
                    return Err(payload::PayloadError::SignatureCustodyInvariant(
                        "completed proposal lost its original evidence custody".into(),
                    ));
                }
                let original_parent = decoder
                    .retains_parent_service_custody(source, original)
                    .map_err(|error| {
                        payload::PayloadError::SignatureCustodyInvariant(error.to_string())
                    })?;
                if !cfg!(all(test, sumeragi_core_mutation = "HC460")) && !original_parent {
                    return Err(payload::PayloadError::SignatureCustodyInvariant(
                        "completed proposal lost its original parent-QC custody".into(),
                    ));
                }
                Ok(())
            },
        )?;
        Ok(self.decoded.as_ref().expect("completed original decode"))
    }

    /// Recover only the actual block returned by the consuming production validator.
    /// Its canonical projection must match the immutable original available wire exactly.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn retain_validation_return(
        &mut self,
        original: SignedBlock,
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<(), PublicationError> {
        // The callsite takes this slot immediately before validation. It cannot replace
        // or drop another completed owner while the validator holds the original graph.
        debug_assert!(self.decoded.is_none());
        let original = match original.into_resultless_proposal() {
            Ok(original) => original,
            Err((original, error)) => {
                let reason = format!("original returned proposal projection: {error}");
                self.decoded = Some(original);
                self.returned_refusal = Some(ReturnedDecodedRefusal::Codec(error));
                return Err(PublicationError::RecoveryRequired(reason));
            }
        };
        self.decoded = Some(original);
        if !self.decoder.belongs_to(budget) {
            self.returned_refusal = Some(ReturnedDecodedRefusal::SourceMismatch);
            return Err(PublicationError::RecoveryRequired(
                "returned proposal decoder belongs to another original pool".into(),
            ));
        }
        let Some(source) = self.source.payload().charged_source(budget) else {
            self.returned_refusal = Some(ReturnedDecodedRefusal::SourceMismatch);
            return Err(PublicationError::RecoveryRequired(
                "returned proposal has no original State-funded source".into(),
            ));
        };
        let original = self.decoded.as_ref().expect("original validation return");
        let matches = match original.matches_resultless_proposal_wire(source.as_slice()) {
            Ok(matches) => matches,
            Err(error) => {
                let reason = format!("original returned proposal source comparison: {error}");
                self.returned_refusal = Some(ReturnedDecodedRefusal::Codec(error));
                return Err(PublicationError::RecoveryRequired(reason));
            }
        };
        if !matches || !original.signatures_admitted_to(budget) {
            self.returned_refusal = Some(ReturnedDecodedRefusal::SourceMismatch);
            return Err(PublicationError::RecoveryRequired(
                "returned proposal differs from its original authenticated source or pool".into(),
            ));
        }
        // Check the same ordinary decoder's source identity without entering the retry
        // path, walking fields again, or replacing the returned graph.
        match self.decoder.retains_signature_custody(source, original) {
            Ok(original_control)
                if original_control || cfg!(all(test, sumeragi_core_mutation = "HC131")) =>
            {
                let original_actions = self
                    .decoder
                    .retains_npos_penalty_action_custody(source, original);
                if matches!(original_actions, Ok(true))
                    || cfg!(all(test, sumeragi_core_mutation = "HC458"))
                {
                    if !cfg!(all(test, sumeragi_core_mutation = "HC919"))
                        && !matches!(
                            self.decoder.retains_npos_evidence_custody(source, original),
                            Ok(true)
                        )
                    {
                        self.returned_refusal = Some(ReturnedDecodedRefusal::SourceMismatch);
                        return Err(PublicationError::RecoveryRequired(
                            "returned proposal lost its original evidence custody".into(),
                        ));
                    }
                    let original_parent = self
                        .decoder
                        .retains_parent_service_custody(source, original);
                    if matches!(original_parent, Ok(true))
                        || cfg!(all(test, sumeragi_core_mutation = "HC460"))
                    {
                        Ok(())
                    } else {
                        self.returned_refusal = Some(ReturnedDecodedRefusal::SourceMismatch);
                        Err(PublicationError::RecoveryRequired(
                            "returned proposal lost its original parent-QC custody".into(),
                        ))
                    }
                } else {
                    self.returned_refusal = Some(ReturnedDecodedRefusal::SourceMismatch);
                    Err(PublicationError::RecoveryRequired(
                        "returned proposal lost its original penalty-action custody".into(),
                    ))
                }
            }
            _ => {
                self.returned_refusal = Some(ReturnedDecodedRefusal::SourceMismatch);
                Err(PublicationError::RecoveryRequired(
                    "returned proposal lost its original decoder source custody".into(),
                ))
            }
        }
    }
}

/// Re-sample the local clock at every handoff of an original completed execution.
#[expect(
    clippy::result_large_err,
    reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
)]
fn check_progress_clock(
    clock: Option<&crate::smartcontracts::isi::sccp::keepalive::ProgressClock>,
    wall: Duration,
    certified: bool,
) -> Result<(), PublicationError> {
    let Some(clock) = clock else {
        return Ok(());
    };
    let wall_ms = u64::try_from(wall.as_millis())
        .map_err(|_| PublicationError::Retryable("local clock is unavailable".into()))?;
    match clock.is_stale(wall_ms, certified) {
        Ok(false) => Ok(()),
        Ok(true) => Err(PublicationError::Retryable("StaleDueWork".into())),
        Err(error) => Err(PublicationError::Retryable(error.to_string())),
    }
}

struct Worker<'s> {
    proposal_sizing: proposal_sizing::ProposalSizing,
    proposal_reads: Option<(payload_owner::ProposalReadRequest, lanes::ProposalReadScope)>,
    payload_build: Option<GlobalPayloadBuild>,
    assembly_parent_service: Option<(
        OriginalPayloadScope,
        super::certified_chain::ParentServicePreparation,
    )>,
    incoming_lane_reads: Option<payload_owner::IncomingLaneReads>,
    signature_decode: Option<SignatureDecodeAttempt>,
    proposal_decode: Option<proposal_publication::ProposalRecovery>,
    context: &'s ExecutorContext,
    state: &'s State,
    applied: (u64, Hash32),
    live: Option<Live<'s>>,
    finishing: Option<Finishing<'s>>,
    /// Verdicts of executions whose overlay is gone, by block hash (bounded per height).
    results: BTreeMap<
        Hash32,
        (
            iroha_sumeragi::availability::AvailabilitySource,
            ExecOutcome,
        ),
    >,
    /// One original nonempty funded output, reusable only while its genuine input lease lives.
    completed_payload: Option<CompletedPayload>,
    queue: Option<Arc<Queue>>,
    /// The process-lifetime partial owner; view changes never replace it.
    beacon: Option<super::epoch_beacon::producer::NativeBeaconProducer>,
    /// Only an exact control-free transaction rejection permits queue isolation.
    quarantine_context: Option<QuarantineContext>,
    /// A consuming publication cannot be retried on this worker, even after an unwind.
    recovery: Option<String>,
    archives: Option<FinalizedArchives>,
    pending_commit: Option<PendingCommit>,
    /// One original completed startup replay; no execution/proof graph is retained.
    completed_replay: Option<replay::CompletedReplay>,
}

impl Drop for Worker<'_> {
    fn drop(&mut self) {
        self.cancel_proposal_reads();
        self.cancel_incoming_lane_reads();
        self.retire_append_result();
    }
}

fn run(context: &ExecutorContext, requests: &mpsc::Receiver<Request>) {
    let state = Arc::clone(&context.state);
    let mut worker = Worker {
        proposal_sizing: Default::default(),
        proposal_reads: None,
        incoming_lane_reads: None,
        payload_build: None,
        assembly_parent_service: None,
        signature_decode: None,
        proposal_decode: None,
        context,
        state: &state,
        applied: context.applied,
        live: None,
        finishing: None,
        results: BTreeMap::new(),
        completed_payload: None,
        queue: context.queue.clone(),
        recovery: None,
        beacon: None,
        archives: None,
        pending_commit: None,
        completed_replay: None,
        quarantine_context: None,
    };
    loop {
        let request = match worker.payload_storage_wait() {
            Some(wait) => match requests.recv_timeout(wait) {
                Ok(request) => request,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            },
            None => match requests.recv() {
                Ok(request) => request,
                Err(_) => break,
            },
        };
        #[cfg(test)]
        match &request {
            Request::Prepare(body, qc, CommitTelemetryOrigin::Forward, _) => {
                super::driver::exec::native_append::preparing(&state, body, qc);
            }
            Request::Commit(body, qc, _) => {
                super::driver::exec::native_append::publishing(&state, body, qc);
            }
            _ => {}
        }
        worker.serve(request);
    }
}

impl<'s> Worker<'s> {
    fn serve(&mut self, request: Request) {
        // Every request observes actual source/Queue withdrawal before retained bytes can lend.
        self.payload_storage_wait();
        match request {
            Request::TakeFinalizedFastpqSource(native, reply) => {
                let _ = reply.send(self.take_finalized_fastpq_source(native));
            }
            #[cfg(test)]
            Request::PreparePublicationForInspection(block, qc, reply) => {
                let state = self.state;
                let original_height = state.committed_height();
                let result = state.with_publication_blocked_for_test(|| self.commit(&block, &qc));
                let prepared = self.live.as_ref().is_some_and(|live| {
                    live.block_hash == qc.block_hash
                        && matches!(&live.phase,
                            PublicationPhase::Prepared { qc: original, state_events: Some(_), .. }
                                if original == &qc)
                });
                let result = if matches!(
                    result,
                    Err(PublicationError::Deferred(
                        PublicationDeferral::PublicationBusy(_)
                    ))
                ) && self.recovery.is_none()
                    && prepared
                    && state.committed_height() == original_height
                {
                    Ok(())
                } else {
                    Err(format!(
                        "original publication did not defer before visibility: {result:?}"
                    ))
                };
                let _ = reply.send(result);
            }
            #[cfg(any(test, feature = "iroha-core-tests"))]
            Request::InspectPending(block_hash, inspect) => {
                let original =
                    self.live
                        .as_mut()
                        .ok_or_else(|| "no original pending execution".to_owned())
                        .and_then(|live| {
                            if live.block_hash != block_hash {
                                return Err(
                                    "pending inspection belongs to a different execution".into()
                                );
                            }
                            let PublicationPhase::Executed { valid, .. } = &mut live.phase else {
                                return Err("certified publication cannot be mutated".into());
                            };
                            let state = live.overlay.as_deref_mut().ok_or_else(|| {
                                "original pending overlay was consumed".to_owned()
                            })?;
                            Ok(PendingExecutionView {
                                block: valid,
                                state,
                                witness: WitnessInspection(
                                    live.witness
                                        .as_mut()
                                        .ok_or("original witness already handed off")?,
                                ),
                            })
                        });
                inspect(original);
            }
            #[cfg(any(test, feature = "iroha-core-tests"))]
            Request::InspectPrepared(block_hash, inspect) => {
                let original = self
                    .live
                    .as_ref()
                    .ok_or_else(|| "no original prepared execution".to_owned())
                    .and_then(|live| {
                        if live.block_hash != block_hash {
                            return Err(
                                "prepared inspection belongs to a different execution".into()
                            );
                        }
                        let PublicationPhase::Prepared {
                            committed,
                            state_events: Some(_),
                            ..
                        } = &live.phase
                        else {
                            return Err("original execution is not prepared for publication".into());
                        };
                        let state = live
                            .overlay
                            .as_deref()
                            .ok_or_else(|| "original prepared overlay was consumed".to_owned())?;
                        Ok(PreparedExecutionView {
                            block: committed,
                            state,
                            witness: live
                                .witness
                                .as_ref()
                                .ok_or("original witness already handed off")?
                                .wire(),
                        })
                    });
                inspect(original);
            }
            Request::Execute(block, block_hash, certified, reply) => {
                let _ = reply.send(self.execute(&block, block_hash, certified));
            }
            Request::Discard(height, keep) => self.discard(height, &keep),
            Request::Prepare(block, qc, origin, reply) => {
                let _ = reply.send(self.prepare_with_origin(&block, &qc, origin));
            }
            Request::Commit(block, qc, reply) => {
                let _ = reply.send(self.commit(&block, &qc));
            }
            Request::Replay(block, qc, reply) => {
                let result = self.replay(&block, &qc);
                // The buffered reply can wake a caller that immediately drops its
                // source and reuses the original pool. Retire our request copies
                // first, including on exact retries and refused replays.
                drop((block, qc));
                let _ = reply.send(result);
            }
            Request::ExecutedResult(block_hash, reply) => {
                let _ = reply.send(self.executed_result(block_hash));
            }
            Request::Build(height, view, max_bytes, exec_budget_ms, reply) => {
                let _ = reply.send(self.build(height, view, max_bytes, exec_budget_ms));
            }
            Request::RecoverProposalAdmission(body, reply) => {
                let _ = reply.send(self.recover_proposal_admission(&body));
            }
            Request::BuildControl(context, reply) => {
                let _ = reply.send(self.build_control_witness(&context));
            }
            Request::DriveControl(context, reply) => {
                let _ = reply.send(self.drive_control(&context));
            }
            Request::ReceiveControl(from, message, reply) => {
                let _ = reply.send(self.receive_application_control(&from, &message));
            }
            Request::AttachBeacon {
                instance,
                local_validator,
                signer,
                reply,
            } => {
                let _ = reply.send(self.attach_beacon(instance, local_validator, signer));
            }
            Request::Reject(height, view, block_hash) => self.reject(height, view, block_hash),
            Request::TimeToNextBlock(reply) => {
                let _ = reply.send(self.time_to_next_block());
            }
            Request::AttachQueue(queue, reply) => {
                // Signing, validation and result encoding may all be suspended before
                // Live captures the fee journal. Never rebind their source on retry.
                if self
                    .queue
                    .as_ref()
                    .is_some_and(|original| !Arc::ptr_eq(original, &queue))
                    && !cfg!(all(test, sumeragi_core_mutation = "HC885"))
                {
                    let _ = reply.send(Err("executor already bound to another Queue"));
                    return;
                }
                self.completed_payload = None;
                self.payload_build = None;
                self.queue = Some(queue);
                let _ = reply.send(Ok(()));
            }
            Request::AttachFinalizedArchives(archives, reply) => {
                let _ = reply.send(self.bind_finalized_archives(archives));
            }
        }
    }

    /// Handoff occurs only after durable publication and all original archive work.
    /// A refusal retains the exact witness in Live; repeated successful transfer is refused.
    fn take_finalized_fastpq_source(
        &mut self,
        native: super::certified_chain::AuthenticatedExecutionBlock,
    ) -> Result<crate::fastpq::finalized_source::FinalizedFastpqSource, String> {
        use crate::fastpq::finalized_source::FinalizedFastpqSource;
        if self.pending_commit.is_some() || self.recovery.is_some() {
            return Err("original execution publication has not completed".into());
        }
        let live = self
            .live
            .as_mut()
            .ok_or("original execution is no longer retained")?;
        if !matches!(live.phase, PublicationPhase::Published { .. })
            || self.applied != (live.height, live.block_hash)
            || native.committed().height() != live.height
            || native.committed().core_hash() != live.block_hash
            || native.committed().result() != live.result
        {
            return Err(
                "FASTPQ handoff requires the exact already-published native execution".into(),
            );
        }
        let original = live
            .witness
            .take()
            .ok_or("original source was already handed off")?;
        match FinalizedFastpqSource::bind(original, native) {
            Ok(source) => Ok(source),
            Err((original, _, error)) => {
                live.witness = Some(original);
                Err(error.to_string())
            }
        }
    }

    /// Bind the configured archives once, at the applied tip and before any execution beyond
    /// it. Startup replay retains only its exact completed tip identity. The binding captures
    /// the exact certified tip State (a no-op when startup
    /// reconciliation already captured it), and every later commit captures its own height, so
    /// no height is skipped or captured twice.
    fn bind_finalized_archives(&mut self, archives: FinalizedArchives) -> Result<(), String> {
        if self.archives.is_some() {
            return Err("finalized archives are already bound".into());
        }
        if let Some(reason) = &self.recovery {
            return Err(format!(
                "finalized archives cannot bind during recovery: {reason}"
            ));
        }
        let (height, block_hash) = self.applied;
        if self.pending_commit.is_some()
            || self.signature_decode.is_some()
            || self.finishing.is_some()
            || self.live.as_ref().is_some_and(|live| {
                (live.height, live.block_hash) != (height, block_hash)
                    || !matches!(live.phase, PublicationPhase::Published { .. })
            })
        {
            return Err(
                "finalized archives must be bound before execution beyond the applied tip".into(),
            );
        }
        let view = self.state.view();
        if u64::try_from(view.height()).ok() != Some(height) {
            return Err(format!(
                "committed State height {} differs from the applied tip {height}",
                view.height()
            ));
        }
        // Startup binding is terminal on failure and has no pending State publication owner.
        // Only this outer startup diagnostic boundary returns a string; live capture retains
        // the original resource source in PendingCommit and the driver response.
        archives.capture(&view).map_err(|error| error.to_string())?;
        drop(view);
        self.archives = Some(archives);
        Ok(())
    }

    /// Answer an `Execute` (O4): the live overlay or a remembered verdict, `None` while the
    /// parent is not applied, otherwise a fresh execution.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn execute(
        &mut self,
        block: &AvailableBody,
        block_hash: Hash32,
        certified: bool,
    ) -> Result<Option<ExecOutcome>, PublicationError> {
        #[cfg(test)]
        let _probe = crate::block::valid::payment_overlap_probe::bind_worker(self.state);
        if self.pending_commit.is_some() {
            return Ok(None);
        }
        if let Some(reason) = &self.recovery {
            return Err(PublicationError::RecoveryRequired(reason.clone()));
        }
        if let Some(live) = &self.live
            && live.block_hash == block_hash
        {
            if live.header != *block.header()
                || live.availability != *block.availability()
                || live.source != *block.source()
            {
                return Ok(Some(invalid(
                    block.header().height,
                    &"execution retry changes its original header",
                )));
            }
            #[cfg(not(all(test, sumeragi_core_mutation = "HC335")))]
            if let Err(refusal) = live.admission.check_freshness(certified) {
                if matches!(refusal, PublicationError::Retryable(_)) {
                    return Err(refusal);
                }
                let failure = self.rollback_stale_live().err().unwrap_or(refusal);
                return Err(failure);
            }
            let live = self.live.as_ref().expect("same admitted original");
            return Ok(Some(ExecOutcome::Valid {
                result: live.result,
                admission: prepare_admission::erased(&live.admission),
            }));
        }
        if let Some((source, outcome)) = self.results.get(&block_hash) {
            return Ok(Some(if source == block.source() {
                outcome.clone()
            } else {
                invalid(
                    block.header().height,
                    &"execution retry changes its original authority",
                )
            }));
        }
        if !self.parent_applied(block) {
            iroha_logger::debug!(
                instance = ?block.header().instance.0,
                height = block.header().height,
                view = block.header().origin_view,
                block_hash = ?block_hash.0,
                parent_hash = ?block.header().parent_hash.0,
                applied_height = self.applied.0,
                applied_hash = ?self.applied.1.0,
                "sumeragi: original native execution awaits its applied parent"
            );
            return Ok(None);
        }
        // Time only fresh speculative work. Cached verdicts return above, while finishing
        // and decode retries can skip expensive stages and would understate the cost.
        let started = (!certified
            && self
                .finishing
                .as_ref()
                .is_none_or(|old| old.block_hash != block_hash)
            && self
                .signature_decode
                .as_ref()
                .is_none_or(|old| old.block_hash != block_hash))
        .then(std::time::Instant::now);
        let executed = self.run_execution(block, block_hash, certified)?;
        if let (Some(started), Some(_), Some(live)) = (started, executed, self.live.as_ref())
            && let PublicationPhase::Executed { valid, .. } = &live.phase
            && valid.as_ref().lane_merge().is_none()
        {
            self.proposal_sizing
                .observe(valid.as_ref().network_entrypoint_count(), started.elapsed());
        }
        let admission = self
            .live
            .as_ref()
            .filter(|live| live.block_hash == block_hash)
            .map(|live| prepare_admission::erased(&live.admission));
        let outcome = match executed {
            Some(result) => ExecOutcome::Valid {
                result,
                admission: admission.ok_or_else(|| {
                    PublicationError::RecoveryRequired(
                        "completed execution lost its original first-Prepare admission".into(),
                    )
                })?,
            },
            None => ExecOutcome::Invalid,
        };
        if !matches!(outcome, ExecOutcome::Valid { .. } | ExecOutcome::Failed(_)) {
            self.remember(block.source().clone(), block_hash, outcome.clone());
        }
        Ok(Some(outcome))
    }

    fn parent_applied(&self, block: &AvailableBody) -> bool {
        block.header().height == self.applied.0.saturating_add(1)
            && block.header().parent_hash == self.applied.1
    }

    fn remember(
        &mut self,
        source: iroha_sumeragi::availability::AvailabilitySource,
        block_hash: Hash32,
        outcome: ExecOutcome,
    ) {
        self.results.insert(block_hash, (source, outcome));
        // The core keeps at most a handful of bodies per height (§8.4); stay bounded.
        while self.results.len() > 16 {
            let Some(oldest) = self
                .results
                .iter()
                .min_by_key(|(_, (source, _))| source.height())
                .map(|(hash, _)| *hash)
            else {
                break;
            };
            self.results.remove(&oldest);
        }
    }

    /// Execute `block` on the applied tip, keeping the overlay as the live one.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn run_execution(
        &mut self,
        block: &AvailableBody,
        block_hash: Hash32,
        certified: bool,
    ) -> Result<Option<Hash32>, PublicationError> {
        let outcome =
            self.run_execution_with_encoder(block, block_hash, certified, encode_result_preimage);
        match &outcome {
            Err(PublicationError::RecoveryRequired(reason)) => self.recovery = Some(reason.clone()),
            Err(PublicationError::RecoveryRefusal(original)) => {
                // This is only the worker's failed latch/diagnostic. The sole original owner
                // continues in `outcome` to the scheduler's terminal recovery custody.
                self.recovery = Some(original.to_string());
            }
            _ => {}
        }
        outcome
    }

    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn run_execution_with_encoder(
        &mut self,
        block: &AvailableBody,
        block_hash: Hash32,
        certified: bool,
        encode: impl FnOnce(
            &iroha_allocation::RetainedPayload<CertifiedResultV1>,
            &iroha_allocation::AllocationBudget,
        ) -> Result<
            iroha_allocation::ChargedBuffer<u8>,
            super::commitment::ResultPreimageError,
        >,
    ) -> Result<Option<Hash32>, PublicationError> {
        let outcome = self.run_execution_with_finisher(block, block_hash, certified, |worker| {
            worker.finish_execution_with_encoder(certified, encode)
        });
        if matches!(outcome, Ok(None)) {
            // Only a completed intrinsic rejection retires this original decode custody.
            self.signature_decode = None;
            self.cancel_incoming_lane_reads();
        }
        outcome
    }

    /// The callback receives the sole completed original, before any proof scratch allocation.
    ///
    /// Superseded owners retire first and return their credits to the pool. The attempt
    /// then runs in one block-start credit scope of the State pool. Each reservation
    /// retains this job's refund owner through reclamation on any thread. A
    /// refusal that waits on that pool keeps them with its job, and the job's next attempt
    /// starts from them, so its own rollback cannot satisfy the refusal's release wait;
    /// only another owner's release can. Other outcomes return them to the pool.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn run_execution_with_finisher(
        &mut self,
        block: &AvailableBody,
        block_hash: Hash32,
        certified: bool,
        finish: impl FnOnce(&mut Self) -> Result<Option<Hash32>, PublicationError>,
    ) -> Result<Option<Hash32>, PublicationError> {
        self.retire_completed_payload(block.header().height);
        if self.publication_pending() {
            return Err(PublicationError::Retryable(
                "the original prepared publication is still retained".into(),
            ));
        }
        if self
            .finishing
            .as_ref()
            .is_none_or(|original| original.block_hash != block_hash)
        {
            self.retire_superseded_execution(block_hash);
        }
        // The two signature controls are one atomic reservation. Install the job
        // before admitting the refund owner, so even the first capacity refusal
        // either changed nothing or has a custodian through the next dispatch.
        if self.finishing.is_none() {
            self.prepare_execution_decode(block, block_hash)?;
        }
        let pool = self.state.ivm_execution_budget();
        let retained = self
            .job_decode(block_hash)
            .and_then(|attempt| attempt.rollback_credits.take());
        let (outcome, credits) = pool
            .try_with_attempt_credits(retained, || {
                self.run_attempt_with_finisher(block, block_hash, certified, finish)
            })
            .map_err(|error| {
                use iroha_allocation::AttemptCreditError;
                let reason = match error {
                    AttemptCreditError::Admission(original) => {
                        crate::execution_attempt::ExecutionDeferred::from(original)
                    }
                    AttemptCreditError::Allocator(original) => {
                        crate::execution_attempt::ExecutionDeferred::from(original)
                    }
                };
                PublicationError::Deferred(reason.into())
            })?;
        if let Err(PublicationError::Deferred(reason)) = &outcome
            && reason
                .release_wait()
                .is_some_and(|wait| pool.is_source_of(wait))
            // SPEC: §13.4 HC983 returns the attempt's credits to the pool before the
            // refusal reaches the scheduler, so its own rollback wakes its retry again.
            && !cfg!(all(test, sumeragi_core_mutation = "HC983"))
            && let Some(attempt) = self.job_decode(block_hash)
        {
            attempt.rollback_credits = Some(credits);
        }
        // Other outcomes return the attempt's credits to the pool here.
        outcome
    }

    /// Retire the previous execution and any other candidate's original owners before
    /// `block_hash` executes. This runs outside the attempt's credit scope, so their
    /// credits return to the pool and wake its waiters.
    fn retire_superseded_execution(&mut self, block_hash: Hash32) {
        // An explicitly superseded candidate releases its original private execution.
        self.finishing = None;
        // The state admits one overlay: drop the previous one first.
        if let Some(previous) = self.live.take() {
            // Its overlay is gone; a later `prepare` executes again.
            self.results.remove(&previous.block_hash);
        }
        if self
            .signature_decode
            .as_ref()
            .is_some_and(|attempt| attempt.block_hash != block_hash)
        {
            // A different authenticated candidate explicitly retires the old original owners.
            self.signature_decode = None;
            self.cancel_incoming_lane_reads();
        }
    }

    /// Original decode custody of the job executing `block_hash`, before or after validation.
    fn job_decode(&mut self, block_hash: Hash32) -> Option<&mut SignatureDecodeAttempt> {
        if let Some(original) = self
            .finishing
            .as_mut()
            .filter(|original| original.block_hash == block_hash)
        {
            return Some(&mut original.signature_decode);
        }
        self.signature_decode
            .as_mut()
            .filter(|attempt| attempt.block_hash == block_hash)
    }

    #[expect(
        clippy::result_large_err,
        reason = "The original signature admission refusal stays inline."
    )]
    fn prepare_execution_decode(
        &mut self,
        block: &AvailableBody,
        block_hash: Hash32,
    ) -> Result<(), PublicationError> {
        let budget = self.state.ivm_execution_budget();
        if self.signature_decode.is_none() {
            // Recovery already paid for this exact graph. Transfer its custody, then
            // recheck ordinary execution authority below; signing admission is retained.
            self.signature_decode = self
                .proposal_decode
                .as_mut()
                .and_then(|original| original.take_execution_decode(block, block_hash));
        }
        if let Some(attempt) = &self.signature_decode {
            if attempt.source != *block {
                return Err(PublicationError::RecoveryRequired(
                    "signature preparation retry changed its original authenticated body".into(),
                ));
            }
        } else {
            let decoder = match iroha_data_model::block::PreparedSignedBlockSignaturesDecode::new(
                &budget,
            ) {
                Ok(decoder) => decoder,
                Err(error) => {
                    return match crate::execution_attempt::prepared_signature_block_attempt_error(
                        error,
                        |reason| reason,
                    ) {
                        crate::execution_attempt::ExecutionAttemptError::Deferred(original) => {
                            Err(PublicationError::Deferred(original.into()))
                        }
                        crate::execution_attempt::ExecutionAttemptError::Rejected(reason) => {
                            Err(PublicationError::RecoveryRequired(reason))
                        }
                    };
                }
            };
            self.signature_decode = Some(SignatureDecodeAttempt {
                block_hash,
                source: block.clone(),
                decoder,
                decoded: None,
                returned_refusal: None,
                amx_legs: None,
                uid_bindings: None,
                rollback_credits: None,
                successor_context:
                    crate::sumeragi::certified_chain::SuccessorContextPreparation::default(),
                policy_decode_controls: None,
                parent_service: super::certified_chain::ParentServicePreparation::default(),
            });
        }
        Ok(())
    }

    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn run_attempt_with_finisher(
        &mut self,
        block: &AvailableBody,
        block_hash: Hash32,
        certified: bool,
        finish: impl FnOnce(&mut Self) -> Result<Option<Hash32>, PublicationError>,
    ) -> Result<Option<Hash32>, PublicationError> {
        // `run_execution_with_finisher` already retired every superseded owner.
        if let Some(original) = &self.finishing
            && original.block_hash == block_hash
        {
            if original.header != *block.header()
                || original.availability != *block.availability()
                || original.source != *block.source()
            {
                return {
                    invalid_attempt(
                        block.header().height,
                        &"result retry changes its original header",
                    );
                    Ok(None)
                };
            }
            return finish(self);
        }
        let height = block.header().height;
        let budget = self.state.ivm_execution_budget();
        let attempt = self
            .signature_decode
            .as_mut()
            .expect("original signature decode source");
        match attempt.original_decoded(&budget) {
            Ok(_) => {}
            Err(payload::PayloadError::DecodeResource(reason))
                if !cfg!(all(test, sumeragi_core_mutation = "HC8")) =>
            {
                // Keep the typed refusal with the unchanged available owner before formatting.
                // Failed remains retryable and never enters the deterministic negative-result cache.
                if cfg!(all(test, sumeragi_core_mutation = "HC45")) {
                    return Err(PublicationError::Retryable(reason.to_string()));
                }
                return Err(PublicationError::Deferred(reason.into()));
            }
            Err(payload::PayloadError::SignatureCustodyInvariant(reason)) => {
                return Err(PublicationError::RecoveryRequired(reason));
            }
            Err(error) => {
                self.signature_decode = None;
                return {
                    invalid_attempt(height, &error);
                    Ok(None)
                };
            }
        }
        // Finish an already captured binding before reacquiring disposable World
        // allocations. This is source preparation only; actual reads still verify
        // their current row, path and occurrence before any UID can escape.
        if let Some(original) = attempt.uid_bindings.as_ref() {
            original
                .prepare_captured(
                    self.state
                        .world
                        .sccp_committee_generations
                        .allocation_budget(),
                )
                .map_err(|original| PublicationError::Deferred(original.into()))?;
        }
        // One original nonblocking cut supplies the parent, scheduled authority and
        // retained parent-service preparation. Busy keeps the original decoded source.
        let original_view = self.state.try_view_once().map_err(|error| {
            preparation::validation_failure(BlockValidationError::StateView(error))
                .expect("every State reader refusal has an explicit classification")
        })?;
        // The original checkpoint and ordinary parents below keep their own reads.
        #[cfg(feature = "taira-cut")]
        let archived_parent_time = super::certified_chain::taira_cut_tip(&original_view)
            .map_err(|error| parent_native_source_error(&error))?
            .map(|archived| archived.header().creation_time());
        let parent_creation_time = if original_view.kura().checkpoint_prefix_height()
            == Some(original_view.height() as u64)
        {
            // Complete-State restoration authenticated this exact header and clock through
            // the portable successor. Its opaque publication tip lends the clock only;
            // omitted parent bodies never become native receipts.
            let native = original_view
                .native_execution_tip()
                .filter(|native| {
                    native.height() == original_view.height() as u64
                        && Some(native.iroha_hash()) == original_view.latest_block_hash()
                        && native.root_scope() == self.context.root_scope
                })
                .ok_or_else(|| {
                    PublicationError::RecoveryRequired(
                        "the original checkpoint parent differs from its published native identity"
                            .into(),
                    )
                })?;
            Duration::from_millis(native.creation_time_ms())
        } else {
            match original_view.latest_block() {
                // The run at the cut: A is archived, and its audited header gives the clock.
                #[cfg(feature = "taira-cut")]
                _ if archived_parent_time.is_some() => {
                    archived_parent_time.expect("checked archived parent time")
                }
                Ok(Some(parent)) => parent.header().creation_time(),
                Ok(None) => {
                    return Err(PublicationError::Retryable(
                        "the applied parent block is not available".into(),
                    ));
                }
                Err(error) => {
                    return Err(parent_history_error(error.map_rejection(
                        iroha_data_model::query::error::QueryExecutionFail::CanonicalHistory,
                    )));
                }
            }
        };
        let Some(scheduled) = ScheduledAuthority::from_view(&original_view, height) else {
            return Err(PublicationError::Retryable(format!(
                "no scheduled configuration for height {height}"
            )));
        };
        let configured = match scheduled.height_config() {
            Ok(config) => config,
            Err(error) => {
                return Err(PublicationError::Retryable(format!(
                    "invalid retained epoch: {error}"
                )));
            }
        };
        if block.source().config() != &configured || block.header().epoch != configured.epoch.id {
            return {
                invalid_attempt(
                    height,
                    &"available custody does not bind the complete scheduled authority",
                );
                Ok(None)
            };
        }
        self.quarantine_context = None;
        // Decode solely inside the original header/payload validation boundary.
        let pulse_context = control::pulse_context(block.header());
        let cadence = Duration::from_millis(scheduled.params.block_time_ms);
        let iroha_block = self
            .signature_decode
            .as_ref()
            .and_then(|attempt| attempt.decoded.as_ref())
            .expect("original completed proposal remains before validation");
        if !proposal_matches_header(&iroha_block.header(), block) {
            return {
                invalid_attempt(
                    height,
                    &"the payload's height or view differs from the header",
                );
                Ok(None)
            };
        }
        // The immutable parent/input floor is a deterministic rule even while the local
        // clock refuses this proposal. Reject it first so an invalid Byzantine timestamp
        // cannot occupy every retry until the view timer expires.
        if height > 1 && !cfg!(all(test, sumeragi_core_mutation = "HC985")) {
            let floor =
                ValidBlock::sumeragi_block_time_floor(iroha_block, parent_creation_time, cadence);
            match floor {
                Ok(minimum) if iroha_block.header().creation_time() >= minimum => {}
                Ok(_) => {
                    invalid_attempt(height, &"block timestamp precedes its parent/input floor");
                    return Ok(None);
                }
                Err(error) => {
                    invalid_attempt(height, &error);
                    return Ok(None);
                }
            }
        }
        // CT1 is a local refusal before effects, not deterministic invalidity. The original
        // decoded source remains available for retry after the clock advances or a genuine
        // PrepareQC authorizes certified execution. Read the committed parent allowance,
        // never a parameter instruction from the candidate being guarded.
        if height > 1
            && !certified
            && !cfg!(all(test, sumeragi_core_mutation = "HC257"))
            && iroha_block
                .header()
                .creation_time()
                .saturating_sub(self.context.time_source.now())
                > original_view
                    .world()
                    .parameters()
                    .sumeragi()
                    .max_clock_drift()
        {
            return Err(PublicationError::Retryable("ClockAhead".into()));
        }
        let progress_clock = if height > 1
            && self.context.root_scope
                == iroha_data_model::block::consensus::SumeragiRootScope::Global
        {
            let time_ms =
                u64::try_from(iroha_block.header().creation_time().as_millis()).map_err(|_| {
                    PublicationError::Retryable("candidate clock is unavailable".into())
                })?;
            // This worker's authenticated scope is the one the block's own governance pass
            // runs under. Reading it again from the committed metadata here would decode
            // that JSON under the attempt's budget before routing does, without an owner
            // for its refusal.
            Some(
                crate::smartcontracts::isi::sccp::keepalive::ProgressClock::capture_on_global_root(
                    original_view.world(),
                    original_view
                        .native_execution_tip()
                        .map(|tip| tip.creation_time_ms()),
                    height,
                    time_ms,
                )
                .map_err(|error| PublicationError::Retryable(error.to_string()))?,
            )
        } else {
            None
        };
        check_progress_clock(
            progress_clock.as_ref(),
            self.context.time_source.now(),
            certified,
        )?;
        let references_lanes = iroha_block
            .lane_merge()
            .is_some_and(|section| !section.merges.is_empty());
        let mut held_inputs = crate::tx::HeldBlockInputs::default();
        if height > 2 {
            // A leader executing at the height its own assembly prepared continues that
            // assembly's parent-service custody: the same complete parent and predecessor
            // reads and authority, rechecked against this cut, instead of reading and decoding
            // both frames again. Otherwise the attempt prepares its own.
            let attempt = self
                .signature_decode
                .as_mut()
                .expect("original signed proposal");
            if attempt.parent_service.is_unprepared()
                && self
                    .assembly_parent_service
                    .as_ref()
                    .is_some_and(|(scope, assembly)| {
                        scope.height == height && assembly.serves(&original_view, height - 1)
                    })
            {
                attempt.parent_service = self
                    .assembly_parent_service
                    .take()
                    .expect("checked assembly preparation")
                    .1;
            }
            let prepared = self
                .signature_decode
                .as_mut()
                .expect("original signed proposal")
                .parent_service
                .prepare(&original_view, height - 1);
            #[cfg(all(test, sumeragi_core_mutation = "HC248"))]
            if prepared.is_err() {
                self.signature_decode
                    .as_mut()
                    .expect("original signed proposal")
                    .parent_service = Default::default();
            }
            prepared.map_err(parent_service_preparation_error)?;
            let pool = self.state.pipeline_parallelism().pool();
            let attempt = self
                .signature_decode
                .as_mut()
                .expect("original signed proposal");
            let proposal = attempt
                .decoded
                .as_ref()
                .expect("original admitted proposal");
            // The block's gate (`specs/account_id_commitment.md` section 9.4, D2) runs
            // immediately before this path's first read of an input's identity, the header's
            // Merkle root that the parent-service preparation compares first. An input it
            // refuses keeps that exact refusal through optional lane expansion and until
            // its own admission position, even if a local cause clears in the meantime.
            let inputs = ValidBlock::gate_inputs_before_validation(
                proposal,
                &original_view,
                pool.as_deref(),
            );
            // The original proposal as received: one that carries merged entrypoints is refused
            // before the parent-service projection could hash its retained prefix. Once the gate
            // covers every input, the pool also starts on the equations whose verdicts
            // validation reads only after all of its earlier checks.
            let evidence = ValidBlock::equations_ahead(proposal, self.state, &original_view);
            let equations = match attempt.parent_service.prepare_original_proposal_qc(
                &original_view,
                proposal,
                inputs.as_ref(),
                pool.as_deref(),
                evidence.as_ref(),
            ) {
                Ok(equations) => equations,
                Err(super::certified_chain::ParentServiceError::Invalid(reason)) => {
                    return {
                        invalid_attempt(height, &reason);
                        Ok(None)
                    };
                }
                Err(error) => return Err(parent_service_preparation_error(error)),
            };
            if let Some(inputs) = inputs {
                held_inputs = inputs.into_refusals().with_equations(equations);
            }
            // Successor authentication reads the same parent frame; it adopts the body decoded
            // here rather than reading and decoding that frame a second time.
            attempt
                .successor_context
                .adopt_parent(&attempt.parent_service);
        }
        let due_work_max_lag_ms = original_view
            .world()
            .parameters()
            .sumeragi()
            .due_work_max_lag_ms();
        let max_clock_drift_ms = original_view
            .world()
            .parameters()
            .sumeragi()
            .max_clock_drift_ms();
        drop(original_view);
        self.retain_incoming_lane_reads(block, block_hash, references_lanes);
        let iroha_block = self
            .signature_decode
            .as_ref()
            .and_then(|attempt| attempt.decoded.as_ref())
            .expect("the same original proposal after parent preparation");
        // Merged lane blocks execute after the block's own transactions (§4.3 of
        // `specs/sumeragi_lanes.md`); the node waits for its lane stores within `E_max`.
        let expansion = match lanes::merge::expand_for_validation(
            self.state,
            iroha_block,
            &*self.context.lane_blocks,
            Duration::from_millis(scheduled.params.exec_budget_ms),
            &mut self
                .incoming_lane_reads
                .as_mut()
                .expect("original incoming request")
                .scope,
            held_inputs,
        ) {
            Ok(expansion) => expansion,
            Err(error @ lanes::merge::MergeError::SourceChanged { .. }) => {
                return Err(PublicationError::Retryable(error.to_string()));
            }
            Err(lanes::merge::MergeError::StateView(error)) => return Err(error.into()),
            Err(
                lanes::merge::MergeError::RoutingDeferred(reason)
                | lanes::merge::MergeError::ResourceDeferred(reason),
            ) => {
                return Err(PublicationError::Deferred(reason.into()));
            }
            Err(lanes::merge::MergeError::Pending(reason)) => {
                return Err(PublicationError::Retryable(reason));
            }
            Err(error @ lanes::merge::MergeError::Invalid(_)) => {
                return {
                    invalid_attempt(height, &error);
                    Ok(None)
                };
            }
            Err(lanes::merge::MergeError::Storage(error)) => {
                let reason = format!("lane storage during execution: {error}");
                if !matches!(
                    error.io_kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) {
                    self.recovery = Some(reason.clone());
                }
                return Err(error.map_rejection(|_| reason).into());
            }
        };
        // Every requested lane frame is authenticated and transferred into expansion.
        // No native read remains necessary for this completed merge attempt.
        self.cancel_incoming_lane_reads();
        let committee = scheduled
            .epoch
            .committee
            .iter()
            .map(|member| member.validator.clone())
            .collect::<Vec<_>>();
        let topology = Topology::new(committee.clone());
        // Admit the original shared binding bank before moving the decoded source.
        // Every actual transaction/finalizer borrows it through the World block.
        let attempt = self
            .signature_decode
            .as_mut()
            .expect("original native binding attempt");
        if attempt.uid_bindings.is_none() {
            attempt.uid_bindings = Some(
                crate::state::asset_uid::binding_custody::retry::BindingPreparations::try_new(
                    self.state
                        .world
                        .sccp_committee_generations
                        .allocation_budget(),
                )
                .map_err(|original| PublicationError::Deferred(original.into()))?,
            );
        }
        // Admit the actual shared policy counters once before disposable World state.
        if attempt.policy_decode_controls.is_none() {
            attempt.policy_decode_controls = Some(
                crate::execution_attempt::PolicyDecodeControls::try_new(
                    self.state
                        .world
                        .sccp_committee_generations
                        .allocation_budget(),
                )
                .map_err(|original| PublicationError::Deferred(original.into()))?,
            );
        }
        // All current authority/source gates ran on the borrowed original. The expansion
        // borrows only State; transfer that same graph to the real validator once.
        let iroha_block = self
            .signature_decode
            .as_mut()
            .and_then(|attempt| attempt.decoded.take())
            .expect("original completed proposal transfers to validation");
        let genesis_account = &self.context.genesis_account;
        let consensus_mode = self.context.consensus_mode;
        let root_scope = self.context.root_scope;
        let state = self.state;
        let attempt = self
            .signature_decode
            .as_mut()
            .expect("original validation attempt");
        // Expansion legitimately appends/moves lane inputs. This first owner
        // retains only unexpanded originals; other calls use the same funded kernel.
        // TODO: compose retained leg identity with actual lane input ownership.
        let amx_legs = if iroha_block.lane_merge().is_none() {
            let original_source = &attempt.source;
            let bank = attempt.amx_legs.get_or_insert_with(|| {
                super::amx::NativeAmxLegPreparations::new(&iroha_block, original_source, &budget)
            });
            let original_matches =
                bank.matches_original(&iroha_block, original_source, block, &budget);
            #[cfg(all(test, sumeragi_core_mutation = "HC167"))]
            let original_matches = original_matches
                && bank.matches_original_publication(state.state_view_generation());
            if !original_matches {
                attempt.decoded = Some(iroha_block);
                return Err(PublicationError::RecoveryRequired(
                    "completed AMX preparation changed its original block, source or pool".into(),
                ));
            }
            Some(bank)
        } else {
            if attempt.amx_legs.is_some() {
                attempt.decoded = Some(iroha_block);
                return Err(PublicationError::RecoveryRequired(
                    "completed AMX attempt acquired a substituted lane expansion".into(),
                ));
            }
            None
        };
        let validated = catch_unwind(AssertUnwindSafe(|| {
            ValidBlock::validate_sumeragi_block(
                iroha_block,
                &topology,
                genesis_account,
                cadence,
                consensus_mode,
                root_scope,
                expansion,
                block.header(),
                block.payload().as_slice(),
                state,
                amx_legs,
                attempt
                    .uid_bindings
                    .as_ref()
                    .expect("original native binding bank"),
                (height > 2).then_some(&attempt.parent_service),
                &mut attempt.successor_context,
                attempt
                    .policy_decode_controls
                    .as_ref()
                    .expect("original policy controls"),
            )
        }));
        let validated = validation_result(validated)?;
        let mut events = Vec::new();
        let (valid, overlay) = match validated.unpack_native(|event| events.push(event.into())) {
            Ok(executed) => executed,
            Err((returned, error)) => {
                // Native validation attaches a rejection only after checking the original
                // header/payload source. Local refusals and unbound sources attach none.
                // Rejection is an observation, not a committed transaction outcome.
                for event in events {
                    let _ = self.context.events.send(event);
                }
                if block.header().control_witness.is_empty()
                    && control::transaction_rejection(&error)
                {
                    self.quarantine_context = Some(QuarantineContext {
                        height,
                        view: block.header().origin_view,
                        block_hash,
                        _pulse_context: pulse_context,
                    });
                }
                let outcome = classify(height, *error);
                if outcome.is_err() {
                    // SPEC: §13.4 HC976 drops only the binding preparation owner on
                    // a real local refusal, recreating self-refunded decoder retries.
                    #[cfg(all(test, sumeragi_core_mutation = "HC976"))]
                    {
                        self.signature_decode
                            .as_mut()
                            .expect("original validation attempt")
                            .uid_bindings = None;
                    }
                    // Keep the actual original graph for a local validation refusal.
                    // Completed intrinsic rejection explicitly retires it as before.
                    self.signature_decode
                        .as_mut()
                        .expect("original validation attempt")
                        .retain_validation_return(*returned, &budget)?;
                }
                return outcome;
            }
        };
        if self
            .retain_validated_execution(
                block,
                block_hash,
                (valid, overlay, committee, events),
                due_work_max_lag_ms,
                max_clock_drift_ms,
                progress_clock,
            )?
            .is_none()
        {
            return Ok(None);
        }
        finish(self)
    }

    /// Transfer one actual validator result into its completed owner. Witness extraction
    /// checks the retained source; absence cannot promise a retry after these owners drop.
    /// Some denotes the retained completed owner; None preserves intrinsic rejection.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn retain_validated_execution(
        &mut self,
        block: &AvailableBody,
        block_hash: Hash32,
        validated: (ValidBlock, Box<StateBlock<'s>>, Vec<PeerId>, Vec<EventBox>),
        due_work_max_lag_ms: u64,
        max_clock_drift_ms: u64,
        progress_clock: Option<crate::smartcontracts::isi::sccp::keepalive::ProgressClock>,
    ) -> Result<Option<()>, PublicationError> {
        let (valid, mut overlay, committee, events) = validated;
        let height = block.header().height;
        if let Err(error) = overlay.take_sumeragi_lanes() {
            return classify_lane_step(height, error).map(|_| None);
        }
        let inputs = match overlay.take_sumeragi_execution_inputs() {
            Ok(inputs) => inputs,
            Err(error) => {
                let error = BlockValidationError::from(error);
                return classify(height, error).map(|_| None);
            }
        };
        let applied_config = match inputs.get().schedule.applied_config() {
            Ok(config) => config,
            Err(error) => {
                return {
                    invalid_attempt(height, &error);
                    Ok(None)
                };
            }
        };
        let Some(witness) = overlay.take_exec_witness() else {
            if cfg!(all(test, sumeragi_core_mutation = "HC134")) {
                return Err(PublicationError::Retryable(
                    "the execution witness was not captured".into(),
                ));
            }
            // Guard failure or prior extraction has no resumable captured owner. Latch
            // recovery before this handoff consumes the sole valid block and overlay.
            let reason = self
                .recovery
                .get_or_insert_with(|| {
                    "the original execution witness is absent or no longer source-valid".into()
                })
                .clone();
            return Err(PublicationError::RecoveryRequired(reason));
        };
        // Retain original decoder custody until publication or a CT5 rollback. A local
        // freshness refusal must return the actual graph without decoding another copy.
        let signature_decode = self
            .signature_decode
            .take()
            .expect("original validation custody");
        self.finishing = Some(Finishing {
            progress_clock,
            block_hash,
            height,
            header: block.header().clone(),
            availability: block.availability().clone(),
            source: block.source().clone(),
            valid,
            signature_decode,
            due_work_max_lag_ms,
            max_clock_drift_ms,
            encoded_preimage: None,
            admission: None,
            overlay,
            witness,
            phase: FinishingPhase::ContextProof {
                inputs,
                refusal: None,
            },
            applied_config,
            committee,
            events,
            encoding_refusal: None,
            native_contexts: None,
            archive_refusal: None,
        });
        Ok(Some(()))
    }

    /// Construct the mandatory context proof from the same original witness and input owner.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn prepare_original_result(&mut self) -> Result<(), PublicationError> {
        use crate::state::world_projection::world_state_accumulator::world_state_cut::{
            CutError, OriginalSealError,
        };
        let original = self
            .finishing
            .as_ref()
            .expect("original completed execution");
        match &original.phase {
            FinishingPhase::Ready(_) => return Ok(()),
            FinishingPhase::Consuming => {
                let reason = "original result transition requires recovery".to_owned();
                self.recovery = Some(reason.clone());
                return Err(PublicationError::RecoveryRequired(reason));
            }
            FinishingPhase::ContextProof { .. } => {}
        }
        let budget = self.state.ivm_execution_budget();
        let proof = match NativeLaneStateProof::from_witness(&original.witness, &budget) {
            Ok(proof) => proof,
            Err(error) => {
                let failure = original_lane_proof_deferral(&error).map_or_else(
                    || {
                        PublicationError::RecoveryRequired(format!(
                            "original context proof requires recovery: {error}"
                        ))
                    },
                    |original| PublicationError::Deferred(original.into()),
                );
                if !error.is_local_refusal() {
                    self.recovery = Some(failure.to_string());
                }
                let FinishingPhase::ContextProof { refusal, .. } =
                    &mut self.finishing.as_mut().unwrap().phase
                else {
                    unreachable!("original proof phase")
                };
                *refusal = Some(error);
                return Err(failure);
            }
        };
        // Bind the complete World transition, emitted events (§4.1, Appendix E,
        // E51) and pre-tail journal to the same original overlay. A local refusal
        // leaves that completed overlay and the one-shot inputs live. The output
        // seal is checked on the same borrow, while workers hash the events. Its
        // verdict is read below, after every error of the original seal.
        let original = self
            .finishing
            .as_mut()
            .expect("original completed execution");
        let valid = &original.valid;
        let (transition, verified) = match original
            .overlay
            .seal_original_execution(|overlay| overlay.verified_valid_execution_output(valid))
        {
            Ok(sealed) => sealed,
            Err(
                OriginalSealError::Commitment(CutError::Deferred(reason))
                | OriginalSealError::Journal(CutError::Deferred(reason)),
            ) => {
                return Err(PublicationError::Deferred(reason.into()));
            }
            Err(error) => {
                let reason = match error {
                    OriginalSealError::Commitment(error) => {
                        format!("original State commitment requires recovery: {error}")
                    }
                    OriginalSealError::Journal(error) => {
                        format!("original World cut requires recovery: {error}")
                    }
                };
                self.recovery = Some(reason.clone());
                return Err(PublicationError::RecoveryRequired(reason));
            }
        };
        let verified = verified.map_err(|error| {
            let reason = format!("original sealed finality header requires recovery: {error}");
            self.recovery = Some(reason.clone());
            PublicationError::RecoveryRequired(reason)
        })?;
        let FinishingPhase::ContextProof { inputs, .. } =
            std::mem::replace(&mut original.phase, FinishingPhase::Consuming)
        else {
            unreachable!("original proof inputs")
        };
        let commitment = execution_result(
            &mut original.witness,
            verified,
            &transition,
            inputs,
            proof,
            self.context.root_scope.into(),
        )
        .map_err(|error| {
            let reason = format!("original result requires recovery: {error}");
            self.recovery = Some(reason.clone());
            PublicationError::RecoveryRequired(reason)
        })?;
        original.phase = FinishingPhase::Ready(commitment);
        Ok(())
    }

    /// Capture complete original values before any State publication. Retry reuses the same
    /// overlay and retained R; once admitted, the exact charged projection is never encoded twice.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn prepare_original_context_archive(&mut self) -> Result<(), PublicationError> {
        let original = self
            .finishing
            .as_mut()
            .expect("original completed execution");
        let capture = (|| {
            if original.native_contexts.is_none() {
                original.native_contexts = Some(self.context.native_context_archive.prepare(
                    &original.overlay,
                    original.valid.as_ref(),
                    original.phase.ready().expect("original prepared result"),
                    &original.witness,
                )?);
            }
            self.context.native_context_archive.prepare_amx_intents(
                original
                    .native_contexts
                    .as_mut()
                    .expect("original context capture"),
                &original.overlay,
                original.valid.as_ref(),
                original.phase.ready().expect("original prepared result"),
                &original.witness,
            )?;
            self.context.native_context_archive.prepare_fastpq_source(
                original
                    .native_contexts
                    .as_mut()
                    .expect("original context capture"),
                original.valid.as_ref(),
                original.phase.ready().expect("original prepared result"),
                &original.witness,
                self.state.pipeline_parallelism().pool().as_deref(),
            )
        })();
        match capture {
            Ok(()) => {
                original.archive_refusal = None;
                Ok(())
            }
            Err(error) => {
                if self
                    .context
                    .native_context_archive
                    .retains_isolated_fastpq_source()
                {
                    // The existing producer owns the exact original failure. Its
                    // typed policy distinguishes a retained projection retry from
                    // a fresh optional capture and terminal invariant failures.
                    return Err(PublicationError::Deferred(
                        super::driver::traits::PublicationDeferral::IsolatedSourceTransport(error),
                    ));
                }
                let failure = match &error {
                    NativeContextArchiveError::Allocation(error) => {
                        PublicationError::Deferred(preparation::buffer_refusal(error).into())
                    }
                    NativeContextArchiveError::Proof(error) => original_lane_proof_deferral(error)
                        .map_or_else(
                            || {
                                PublicationError::RecoveryRequired(format!(
                                    "original native context archive requires recovery: {error}"
                                ))
                            },
                            |original| PublicationError::Deferred(original.into()),
                        ),
                    _ => PublicationError::RecoveryRequired(format!(
                        "original native context archive requires recovery: {error}"
                    )),
                };
                if !error.is_local_refusal() {
                    self.recovery = Some(failure.to_string());
                }
                original.archive_refusal = Some(error);
                Err(failure)
            }
        }
    }

    /// Retry only proof or encoding of the original completed execution.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn finish_execution_with_encoder(
        &mut self,
        certified: bool,
        encode: impl FnOnce(
            &iroha_allocation::RetainedPayload<CertifiedResultV1>,
            &iroha_allocation::AllocationBudget,
        ) -> Result<
            iroha_allocation::ChargedBuffer<u8>,
            super::commitment::ResultPreimageError,
        >,
    ) -> Result<Option<Hash32>, PublicationError> {
        self.prepare_original_result()?;
        self.prepare_original_context_archive()?;
        let budget = self.state.ivm_execution_budget();
        if self.finishing.as_ref().unwrap().encoded_preimage.is_none() {
            let original = self.finishing.as_ref().unwrap();
            match encode(
                original.phase.ready().expect("original prepared result"),
                &budget,
            ) {
                Ok(preimage) => self.finishing.as_mut().unwrap().encoded_preimage = Some(preimage),
                Err(error) => {
                    let failure = if error.is_local_refusal() {
                        preparation::encoding_failure(&error)
                    } else {
                        let reason = format!(
                            "original result encoding invariant failed; recovery required: {error}"
                        );
                        self.recovery = Some(reason.clone());
                        PublicationError::RecoveryRequired(reason)
                    };
                    self.finishing.as_mut().unwrap().encoding_refusal = Some(error);
                    return Err(failure);
                }
            }
        }
        let original = self.finishing.as_ref().unwrap();
        let result = result_of_preimage(original.encoded_preimage.as_ref().unwrap().as_slice())
            .ok_or_else(|| {
                PublicationError::RecoveryRequired("original encoded result is malformed".into())
            })?;
        // SC1 faults ordinary voting after the original genesis has been installed.
        #[cfg(all(test, sumeragi_core_mutation = "HC308"))]
        let result = if original.height > 1 {
            use iroha_data_model::sumeragi_finality::certified_result::{X_LEN, body_digest};
            use sha2::{Digest as _, Sha256};
            let mut omitted = Sha256::new();
            omitted.update(super::commitment::RESULT_TAG);
            omitted.update(body_digest(
                &original.encoded_preimage.as_ref().unwrap().as_slice()[X_LEN..],
            ));
            Hash32(omitted.finalize().into())
        } else {
            result
        };
        if original.admission.is_none() {
            let admission = prepare_admission::NativePrepareAdmission::capture(
                original,
                result,
                &self.context.time_source,
                self.context.root_scope,
            )?;
            self.finishing.as_mut().unwrap().admission = Some(admission);
        }
        // This final check follows every proof/encoding/allocation wait. It never changes R.
        #[cfg(all(test, sumeragi_core_mutation = "HC334"))]
        let _ = certified;
        #[cfg(not(all(test, sumeragi_core_mutation = "HC334")))]
        if let Err(refusal) = self
            .finishing
            .as_ref()
            .unwrap()
            .admission
            .as_ref()
            .unwrap()
            .check_freshness(certified)
        {
            if !matches!(refusal, PublicationError::Retryable(_)) {
                self.rollback_stale_finishing()?;
            }
            return Err(refusal);
        }
        let original = self.finishing.take().unwrap();
        let FinishingPhase::Ready(commitment) = original.phase else {
            unreachable!("encoded original result")
        };
        self.live = Some(Live {
            publication_queue: self.queue.clone(),
            signature_decode: original.signature_decode,
            admission: original
                .admission
                .expect("original first-Prepare admission"),
            telemetry_origin: None,
            native_contexts: Some(
                original
                    .native_contexts
                    .expect("original preapply context projection"),
            ),
            block_hash: original.block_hash,
            height: original.height,
            header: original.header,
            availability: original.availability,
            source: original.source,
            phase: PublicationPhase::Executed {
                valid: original.valid,
                preimage: original.encoded_preimage.expect("original encoded result"),
            },
            overlay: Some(original.overlay),
            witness: Some(original.witness),
            result,
            _commitment: commitment,
            applied_config: original.applied_config,
            committee: original.committee,
            events: original.events,
        });
        Ok(Some(result))
    }

    /// Discard all provisional effects while restoring the same original signed graph.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn rollback_stale_finishing(&mut self) -> Result<(), PublicationError> {
        let original = self.finishing.take().expect("stale completed original");
        let mut decoder = original.signature_decode;
        let returned = decoder
            .retain_validation_return(original.valid.into(), &self.state.ivm_execution_budget());
        self.signature_decode = Some(decoder);
        // The original overlay, events, context projections and witness drop here. No fee,
        // escrow transition or receipt becomes committed and no Invalid cache is populated.
        returned
    }

    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn rollback_stale_live(&mut self) -> Result<(), PublicationError> {
        if !self
            .live
            .as_ref()
            .is_some_and(|live| matches!(live.phase, PublicationPhase::Executed { .. }))
        {
            return Err(PublicationError::RecoveryRequired(
                "cannot roll back a publication already carrying a certificate".into(),
            ));
        }
        let original = self.live.take().expect("stale live original");
        let PublicationPhase::Executed { valid, .. } = original.phase else {
            unreachable!()
        };
        let mut decoder = original.signature_decode;
        let returned =
            decoder.retain_validation_return(valid.into(), &self.state.ivm_execution_budget());
        self.signature_decode = Some(decoder);
        returned
    }

    /// Admit the keys of the committee scheduled for `height` into the driver's cryptography.
    fn admit_scheduled(&self, height: u64) {
        let Some(crypto) = &self.context.crypto else {
            return;
        };
        let Some(config) = self.scheduled(height) else {
            return;
        };
        for member in &config.epoch.committee {
            if let Err(error) =
                crypto.admit(member.validator.public_key(), &member.proof_of_possession)
            {
                iroha_logger::warn!(peer = %member.validator, ?error, "sumeragi: committee key not admitted");
            }
        }
    }

    /// Reconstruct authority from the independently authenticated committed source even
    /// during startup replay, using the exact authenticated BLS quorum.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn verify_prepared_certificate(
        &self,
        block: &AvailableBody,
        qc: &Qc,
    ) -> Result<(), PublicationError> {
        let view = self.state.try_view_once().map_err(|error| {
            if cfg!(all(test, sumeragi_core_mutation = "HC72"))
                && matches!(&error, crate::state::StateViewError::Busy(_))
            {
                PublicationError::Retryable(error.to_string())
            } else {
                PublicationError::from(error)
            }
        })?;
        // Only signed genesis selects the root instance. Its result-only R is not
        // needed here; reading an executed receipt would walk the entire history
        // on every new certificate. The sole durable reader still authenticates
        // this State cut's exact genesis hash, network, payload and signatures.
        #[cfg(all(test, sumeragi_core_mutation = "HC139"))]
        let instance = {
            let genesis = crate::sumeragi::certified_chain::committed_block(&view, 1)
                .map_err(|error| error.map_rejection(|error| error.to_string()))?;
            crate::sumeragi::node::root_instance(genesis.block(), &view.chain_id().to_string())?
        };
        #[cfg(not(all(test, sumeragi_core_mutation = "HC139")))]
        let instance = crate::sumeragi::certified_chain::authenticated_instance(&view)
            .map_err(|error| error.map_rejection(|error| error.to_string()))?;
        let scheduled = view
            .world()
            .consensus_schedule()
            .ready(block.header().height)
            .map_err(|error| error.to_string())?;
        let config = scheduled
            .height_config()
            .map_err(|error| error.to_string())?;
        if block.source().instance() != instance || block.source().config() != &config {
            return Err(
                "available body does not bind the independently authenticated authority".into(),
            );
        }
        let crypto = self
            .context
            .crypto
            .as_ref()
            .ok_or("native committee crypto is not attached")?;
        // New scheduled keys must be admitted from their exact authenticated PoPs.
        for member in &scheduled.epoch.committee {
            crypto
                .admit(member.validator.public_key(), &member.proof_of_possession)
                .map_err(|error| error.to_string())?;
        }
        iroha_sumeragi::crypto::Verifier::new(
            &**crypto,
            &instance,
            &config.epoch.id,
            &config.committee,
        )
        .verify_qc(qc)
        .map_err(|error| {
            PublicationError::Retryable(format!("native quorum verification failed: {error:?}"))
        })
    }

    fn scheduled(&self, height: u64) -> Option<ScheduledAuthority> {
        ScheduledAuthority::from_view(&self.state.view(), height)
    }

    fn discard(&mut self, height: u64, keep: &[Hash32]) {
        if self
            .proposal_reads
            .as_ref()
            .is_some_and(|(request, _)| request.height == height)
        {
            self.cancel_proposal_reads();
        }
        self.retire_completed_payload(height);
        if self.proposal_decode.as_ref().is_some_and(|original| {
            original.source.header().height == height && !keep.contains(&original.block_hash)
        }) {
            self.proposal_decode = None;
        }
        if self.recovery.is_some() || self.publication_pending() {
            return;
        }
        if self.signature_decode.as_ref().is_some_and(|original| {
            original.source.header().height == height && !keep.contains(&original.block_hash)
        }) {
            self.signature_decode = None;
        }
        if !cfg!(all(test, sumeragi_core_mutation = "HC435"))
            && self.incoming_lane_reads.as_ref().is_some_and(|original| {
                original.height == height && !keep.contains(&original.block_hash)
            })
        {
            self.cancel_incoming_lane_reads();
        }
        if self
            .live
            .as_ref()
            .is_some_and(|live| live.height == height && !keep.contains(&live.block_hash))
        {
            self.live = None;
        }
        if self.finishing.as_ref().is_some_and(|original| {
            original.height == height && !keep.contains(&original.block_hash)
        }) {
            self.finishing = None;
        }
        self.results
            .retain(|hash, (source, _)| source.height() != height || keep.contains(hash));
    }

    fn publication_pending(&self) -> bool {
        self.pending_commit.is_some()
            || self.live.as_ref().is_some_and(|live| {
                matches!(
                    live.phase,
                    PublicationPhase::EncodingCertificate { .. }
                        | PublicationPhase::Certifying { .. }
                        | PublicationPhase::Prepared { .. }
                        | PublicationPhase::Consuming
                )
            })
    }

    /// Clone the canonical result of the retained execution of `block_hash`. Read only: no
    /// phase, overlay or witness changes, so preparation and discard proceed as before.
    fn executed_result(&self, block_hash: Hash32) -> Result<CertifiedResultV1, String> {
        let live = self
            .live
            .as_ref()
            .filter(|live| live.block_hash == block_hash)
            .ok_or_else(|| "no retained execution of this block".to_owned())?;
        let Live {
            _commitment: commitment,
            ..
        } = live;
        Ok(commitment.get().clone())
    }

    /// Pin the original execution and exactly one certified frame for durable append.
    #[cfg(test)]
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn prepare(
        &mut self,
        block: &AvailableBody,
        qc: &Qc,
    ) -> Result<Option<Hash32>, PublicationError> {
        self.prepare_with_origin(block, qc, CommitTelemetryOrigin::Forward)
    }

    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn prepare_with_origin(
        &mut self,
        block: &AvailableBody,
        qc: &Qc,
        origin: CommitTelemetryOrigin,
    ) -> Result<Option<Hash32>, PublicationError> {
        self.prepare_with_encoder(block, qc, origin, |part, budget| {
            super::commitment::encode_certificate_part(
                part,
                budget,
                super::commitment::MAX_RESULT_PREIMAGE_BYTES,
            )
        })
    }

    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn prepare_with_encoder(
        &mut self,
        block: &AvailableBody,
        qc: &Qc,
        origin: CommitTelemetryOrigin,
        encode: impl FnMut(
            super::commitment::CertificatePart<'_>,
            &iroha_allocation::AllocationBudget,
        ) -> Result<
            iroha_allocation::ChargedBuffer<u8>,
            super::commitment::ResultPreimageError,
        >,
    ) -> Result<Option<Hash32>, PublicationError> {
        self.prepare_with_operations(block, qc, origin, encode, |worker, block, hash| {
            worker.run_execution(block, hash, true)
        })
    }

    /// The original cold operation runs only after normal certificate authentication.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn prepare_with_operations(
        &mut self,
        block: &AvailableBody,
        qc: &Qc,
        origin: CommitTelemetryOrigin,
        mut encode: impl FnMut(
            super::commitment::CertificatePart<'_>,
            &iroha_allocation::AllocationBudget,
        ) -> Result<
            iroha_allocation::ChargedBuffer<u8>,
            super::commitment::ResultPreimageError,
        >,
        execute: impl FnOnce(
            &mut Self,
            &AvailableBody,
            Hash32,
        ) -> Result<Option<Hash32>, PublicationError>,
    ) -> Result<Option<Hash32>, PublicationError> {
        if let Some(reason) = &self.recovery {
            return Err(PublicationError::RecoveryRequired(reason.clone()));
        }

        let attempt = catch_unwind(AssertUnwindSafe(|| {
            self.prepare_inner(block, qc, origin, &mut encode, execute)
        }));
        // Keep the optional sealed result only for the append of exactly this
        // prepared height. Every refusal and unwind gives its scratch back.
        if !matches!(&attempt, Ok(Ok(Some(hash))) if *hash == qc.result) {
            self.retire_append_result();
        }
        if let Ok(result) = attempt {
            result.map_err(|error| match error {
                // Cold execution already latched recovery for this owner. The latch is
                // diagnostic state and must not replace the sole original refusal.
                original @ PublicationError::RecoveryRefusal(_) => original,
                other => self.recovery.as_ref().map_or(other, |reason| {
                    PublicationError::RecoveryRequired(reason.clone())
                }),
            })
        } else {
            let reason = "publication preparation panicked; recovery required".to_owned();
            self.recovery = Some(reason.clone());
            Err(PublicationError::RecoveryRequired(reason))
        }
    }

    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn prepare_inner(
        &mut self,
        block: &AvailableBody,
        qc: &Qc,
        origin: CommitTelemetryOrigin,
        encode: &mut impl FnMut(
            super::commitment::CertificatePart<'_>,
            &iroha_allocation::AllocationBudget,
        ) -> Result<
            iroha_allocation::ChargedBuffer<u8>,
            super::commitment::ResultPreimageError,
        >,
        execute: impl FnOnce(
            &mut Self,
            &AvailableBody,
            Hash32,
        ) -> Result<Option<Hash32>, PublicationError>,
    ) -> Result<Option<Hash32>, PublicationError> {
        if let Some(pending) = &self.pending_commit {
            return if pending.matches(self.live.as_ref(), block, qc)
                && pending.telemetry_origin == origin
            {
                Ok(Some(qc.result))
            } else {
                Err(PublicationError::Retryable(
                    "another committed decision is awaiting archive capture".into(),
                ))
            };
        }
        let block_hash = qc.block_hash;
        if qc.kind != iroha_sumeragi::message::VoteKind::Commit
            || qc.height != block.header().height
            || qc.instance != block.header().instance
            || qc.epoch != block.header().epoch
            || super::commitment::chain_hash(&iroha_sumeragi::preimage::block_hash_preimage(
                block.header(),
            )) != block_hash
        {
            return Err(PublicationError::Retryable(
                "commit certificate does not bind the exact requested block".into(),
            ));
        }
        // A published execution already owns this exact checked certificate; its old
        // schedule slot may have retired. Every new certificate is checked independently.
        let authenticated = self.live.as_ref().is_some_and(|live| {
            live.block_hash == block_hash
                && live.header == *block.header()
                && live.availability == *block.availability()
                && live.source == *block.source()
                && matches!(&live.phase,
                    PublicationPhase::Prepared { qc: original, .. }
                    | PublicationPhase::Published { qc: original, .. } if original == qc)
        });
        if !authenticated {
            match self.verify_prepared_certificate(block, qc) {
                Ok(()) => {}
                Err(PublicationError::Deferred(reason)) => {
                    return Err(PublicationError::Deferred(reason));
                }
                Err(error) => return Err(error),
            }
        }
        let reusable = self
            .live
            .as_ref()
            .is_some_and(|live| live.block_hash == block_hash);
        if !reusable {
            if self.publication_pending() {
                return Err(PublicationError::Retryable(
                    "cannot replace the original prepared publication".into(),
                ));
            }
            if !self.parent_applied(block) {
                return Err(PublicationError::Retryable(
                    "the committed block's parent is not applied".into(),
                ));
            }
            self.results.remove(&block_hash);
            let outcome = execute(self, block, block_hash);
            #[cfg(all(test, sumeragi_core_mutation = "HC65"))]
            let outcome = outcome.map_err(|error| PublicationError::Retryable(error.to_string()));
            if outcome?.is_none() {
                return Ok(None);
            }
        }
        let live = self
            .live
            .as_mut()
            .ok_or_else(|| PublicationError::Retryable("no executed overlay to prepare".into()))?;
        if live.header != *block.header()
            || live.availability != *block.availability()
            || live.source != *block.source()
        {
            return Err(PublicationError::Retryable(
                "prepared header differs from original execution".into(),
            ));
        }
        if live
            .telemetry_origin
            .is_some_and(|original| original != origin)
        {
            return Err(PublicationError::Retryable(
                "prepared execution telemetry origin cannot be replaced".into(),
            ));
        }
        match &live.phase {
            PublicationPhase::Prepared {
                staged,
                prepared_wire,
                qc: original,
                ..
            }
            | PublicationPhase::Published {
                staged,
                prepared_wire,
                qc: original,
            } => {
                if original != qc {
                    return Err(PublicationError::Retryable(
                        "prepared certificate cannot be replaced".into(),
                    ));
                }
                self.context
                    .staging
                    .stage_prepared(staged.clone(), prepared_wire);
                return Ok(Some(live.result));
            }
            PublicationPhase::Consuming => {
                return Err(PublicationError::Retryable(
                    "publication requires recovery".into(),
                ));
            }
            PublicationPhase::EncodingCertificate { qc: original, .. }
            | PublicationPhase::Certifying { qc: original, .. }
                if original != qc =>
            {
                return Err(PublicationError::Retryable(
                    "original certificate parts cannot be replaced".into(),
                ));
            }
            PublicationPhase::EncodingCertificate { .. }
            | PublicationPhase::Certifying { .. }
            | PublicationPhase::Executed { .. } => {}
        }
        // A disagreement reports the original result, never a fresh execution of the same source.
        if live.result != qc.result {
            return Ok(Some(live.result));
        }
        let budget = self.state.ivm_execution_budget();
        if matches!(live.phase, PublicationPhase::Executed { .. }) {
            let overlay = live.overlay.as_ref().ok_or_else(|| {
                PublicationError::Retryable("original pending overlay was consumed".into())
            })?;
            let witness = live.witness.as_ref().ok_or_else(|| {
                PublicationError::RecoveryRequired(
                    "original witness disappeared before publication".into(),
                )
            })?;
            let (valid, preimage) = WitnessedBlock::verify(&mut live.phase, overlay, witness)
                .map_err(PublicationError::Retryable)?;
            live.phase = PublicationPhase::EncodingCertificate {
                valid,
                preimage,
                header_wire: None,
                qc_wire: None,
                availability_wire: None,
                qc: qc.clone(),
                refusal: None,
            };
        }
        live.telemetry_origin = Some(origin);
        if let PublicationPhase::EncodingCertificate {
            header_wire,
            qc_wire,
            availability_wire,
            refusal,
            ..
        } = &mut live.phase
        {
            for (slot, part) in [
                (
                    header_wire,
                    super::commitment::CertificatePart::Header(block.header()),
                ),
                (qc_wire, super::commitment::CertificatePart::Qc(qc)),
                (
                    availability_wire,
                    super::commitment::CertificatePart::Availability(&live.availability),
                ),
            ] {
                if slot.is_some() {
                    continue;
                }
                match encode(part, &budget) {
                    Ok(bytes) => {
                        *slot = Some(bytes);
                        *refusal = None;
                    }
                    Err(error) => {
                        let message = error.to_string();
                        if !error.is_local_refusal() {
                            self.recovery =
                                Some(format!("original certificate encoding failed: {message}"));
                        }
                        let failure = preparation::encoding_failure(&error);
                        *refusal = Some(error);
                        return Err(failure);
                    }
                }
            }
            let PublicationPhase::EncodingCertificate {
                valid,
                preimage,
                header_wire,
                qc_wire,
                availability_wire,
                qc,
                ..
            } = std::mem::replace(&mut live.phase, PublicationPhase::Consuming)
            else {
                unreachable!("original encoded parts")
            };
            live.phase = PublicationPhase::Certifying {
                valid,
                hashes: None,
                parts: Some(iroha_data_model::block::ChargedCertificateParts {
                    consensus_header: header_wire.expect("retained original header"),
                    commit_qc: qc_wire.expect("retained original QC"),
                    result_preimage: preimage,
                    availability: availability_wire.expect("retained original availability frame"),
                }),
                qc,
                refusal: None,
            };
        }
        let PublicationPhase::Certifying {
            valid,
            hashes,
            parts,
            refusal,
            ..
        } = &mut live.phase
        else {
            unreachable!("original charged certificate parts")
        };
        // Acquire the actual fee-release journal before consuming the witness or certificate.
        // Later shell/control refusals keep this same backing, including its original charge.
        if hashes.is_none() {
            *hashes = Some(valid.publication_hashes(&budget).map_err(|error| {
                PublicationError::Deferred(preparation::buffer_refusal(&error).into())
            })?);
        }
        // Reserve the physical block control before either original graph or certificate
        // owner is consumed. A refusal leaves the complete Certifying phase retryable.
        let shell = iroha_data_model::block::SharedSignedBlock::reserve(&budget)
            .map_err(|error| preparation::block_failure(&error))?;
        let certificate = match CommitCertificate::from_charged_owner(
            parts.take().expect("same retained buffers"),
            &budget,
        ) {
            Ok(certificate) => certificate,
            Err((original, error)) => {
                let message = error.to_string();
                if !error.is_local_refusal() {
                    self.recovery = Some(format!("original certificate source changed: {message}"));
                }
                let failure = preparation::certificate_failure(&error);
                *parts = Some(original);
                *refusal = Some(error);
                return Err(failure);
            }
        };
        let PublicationPhase::Certifying {
            valid,
            hashes: Some(hashes),
            qc,
            ..
        } = std::mem::replace(&mut live.phase, PublicationPhase::Consuming)
        else {
            unreachable!("original certificate phase")
        };
        // Move the original graph once. Staging is an inline immutable handle; every reader
        // retains this same physically funded control and independently checked certificate.
        // TODO: finish admission of the graph's nested execution/decode allocations.
        let (committed, prepared_wire) = valid.certify(certificate, shell, &mut live.events);
        let staged = StagedBlock {
            block_hash,
            executed: committed.shared().clone(),
        };
        live.phase = PublicationPhase::Prepared {
            hashes,
            committed,
            staged: staged.clone(),
            prepared_wire: prepared_wire.clone(),
            qc,
            state_events: None,
        };
        // The next height reads this block as its parent, once to assemble and
        // once to execute. Let a worker run both strict decoders on its
        // canonical frame in the meantime. This changes no publication state,
        // and a refusal leaves those readers on their original decoders.
        if origin == CommitTelemetryOrigin::Forward {
            self.state.kura().parent_frames.publish(&staged.executed);
        }
        self.context.staging.stage_prepared(staged, &prepared_wire);
        Ok(Some(live.result))
    }

    /// Publish the same prepared owner after its exact frame is durable.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn commit(
        &mut self,
        block: &AvailableBody,
        qc: &Qc,
    ) -> Result<AppliedConfig, PublicationError> {
        self.commit_with(block, qc, StateBlock::try_publish_with_queue_fees)
    }

    // One original State boundary. Tests inject failures on either side of actual visibility
    // without replacing validation, authorization, metadata preparation or its original owner.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn commit_with(
        &mut self,
        block: &AvailableBody,
        qc: &Qc,
        publish: impl FnOnce(
            &mut StateBlock<'s>,
            Option<(&Queue, &[iroha_crypto::HashOf<TransactionEntrypoint>])>,
        ) -> crate::state::StatePublicationOutcome,
    ) -> Result<AppliedConfig, PublicationError> {
        if let Some(reason) = &self.recovery {
            return Err(PublicationError::RecoveryRequired(reason.clone()));
        }

        match catch_unwind(AssertUnwindSafe(|| self.commit_inner(block, qc, publish))) {
            Ok(Err(error)) if self.recovery.is_some() => {
                let reason = match error {
                    PublicationError::RecoveryRequired(reason) => reason,
                    other => format!("publication requires recovery: {other}"),
                };
                self.recovery = Some(reason.clone());
                Err(PublicationError::RecoveryRequired(reason))
            }
            Ok(result) => result,
            Err(_) => {
                let reason = "publication panicked; recovery required".to_owned();
                self.recovery = Some(reason.clone());
                Err(PublicationError::RecoveryRequired(reason))
            }
        }
    }

    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn commit_inner(
        &mut self,
        block: &AvailableBody,
        qc: &Qc,
        publish: impl FnOnce(
            &mut StateBlock<'s>,
            Option<(&Queue, &[iroha_crypto::HashOf<TransactionEntrypoint>])>,
        ) -> crate::state::StatePublicationOutcome,
    ) -> Result<AppliedConfig, PublicationError> {
        if let Some(pending) = &self.pending_commit {
            if !pending.matches(self.live.as_ref(), block, qc) {
                return Err("another committed decision is awaiting archive capture".into());
            }
            return self.finish_commit();
        }
        let live = self
            .live
            .as_mut()
            .ok_or("commit without its prepared overlay")?;
        if live.block_hash != qc.block_hash
            || live.result != qc.result
            || live.header != *block.header()
            || live.availability != *block.availability()
            || live.source != *block.source()
        {
            return Err("commit differs from its original prepared execution".into());
        }
        match &live.phase {
            PublicationPhase::Published { qc: original, .. } if original == qc => {
                return Ok(live.applied_config.clone());
            }
            PublicationPhase::Prepared { qc: original, .. } if original == qc => {}
            _ => return Err("commit without its exact prepared certificate".into()),
        }
        let PublicationPhase::Prepared {
            hashes,
            committed,
            staged,
            state_events,
            ..
        } = &mut live.phase
        else {
            unreachable!("checked prepared phase")
        };
        if !cfg!(all(test, sumeragi_core_mutation = "HC62"))
            && (!iroha_data_model::block::SharedSignedBlock::ptr_eq(
                committed.shared(),
                &staged.executed,
            ) || !staged
                .executed
                .belongs_to(&self.state.ivm_execution_budget()))
        {
            self.recovery = Some("prepared block lost original shared execution custody".into());
            return Err("prepared block lost original shared execution custody".into());
        }
        let certificate = staged
            .executed
            .commit_certificate()
            .ok_or("prepared frame lost its certificate")?;
        if !certificate.admitted_to(&self.state.ivm_execution_budget()) {
            self.recovery = Some("prepared certificate lost its original pool custody".into());
            return Err("prepared certificate lost its original pool custody".into());
        }
        let overlay = live
            .overlay
            .as_mut()
            .ok_or("prepared publication lost its original overlay")?;
        // A startup execution may predate Queue attachment. Capture its first attached
        // owner before metadata finalization and retain it until archive completion.
        if (state_events.is_none() && live.publication_queue.is_none())
            || cfg!(all(test, sumeragi_core_mutation = "HC871"))
        {
            live.publication_queue.clone_from(&self.queue);
        }
        if state_events.is_none() {
            // A normal authorization refusal retains the same original and can retry
            // after append. Metadata finalization itself is one-shot and may unwind.
            let native_execution = NativeExecutionAuthorization {
                telemetry_origin: live
                    .telemetry_origin
                    .expect("original prepared telemetry origin"),
                state: std::ptr::from_ref(self.state) as usize,
                tip: crate::state::native_execution_tip::NativeExecutionTipRecord {
                    root_scope: self.context.root_scope,
                    height: live.header.height,
                    creation_time_ms: u64::try_from(
                        committed.as_ref().header().creation_time().as_millis(),
                    )
                    .expect("block creation time fits u64"),
                    iroha_hash: committed.as_ref().hash(),
                    core_hash: live.block_hash.0,
                    result: live.result.0,
                },
                parent: Some((live.header.parent_hash, live.header.parent_result)),
            };
            overlay.authorize_captured_output_publication(
                committed,
                live.witness.as_ref().ok_or_else(|| {
                    PublicationError::RecoveryRequired(
                        "original witness disappeared before publication".into(),
                    )
                })?,
                certificate,
                native_execution,
                self.context.staging.appended_identity(staged),
            )?;
            self.recovery =
                Some("finalizing original metadata; recovery required on failure".into());
            *state_events = Some(
                overlay
                    .apply_without_execution_with_sumeragi_commit(
                        committed,
                        certificate,
                        std::mem::take(&mut live.committee),
                    )
                    .map_err(|error| error.to_string())?,
            );
        }
        self.recovery = Some("publishing original State; recovery required on failure".into());
        let fees = live
            .publication_queue
            .as_deref()
            .map(|queue| (queue, hashes.as_slice()));
        match publish(overlay, fees) {
            crate::state::StatePublicationOutcome::Published => {}
            crate::state::StatePublicationOutcome::Deferred(reason) => {
                let error = publication::original_refusal(reason);
                if !error.is_recovery_required() {
                    self.recovery = None;
                }
                return Err(error);
            }
            crate::state::StatePublicationOutcome::RecoveryRequired(reason) => {
                return Err(publication::original_recovery(reason));
            }
        }
        let state_events = state_events
            .take()
            .expect("original finalized State events");
        // Retire only after the complete original State and its retained post-effects
        // have published. State's Drop releases siblings before refunds and notices.
        drop(live.overlay.take().expect("original published overlay"));
        let PublicationPhase::Prepared {
            hashes,
            committed,
            staged,
            prepared_wire,
            qc,
            ..
        } = std::mem::replace(&mut live.phase, PublicationPhase::Consuming)
        else {
            unreachable!("original prepared owner")
        };
        self.pending_commit = Some(PendingCommit {
            event_block: committed.shared().clone(),
            telemetry_origin: live
                .telemetry_origin
                .expect("original prepared telemetry origin"),
            native_contexts: live
                .native_contexts
                .take()
                .expect("original preapply context projection"),
            state_hash: committed.as_ref().hash(),
            queue: live.publication_queue.take(),
            hashes,
            events: std::mem::take(&mut live.events),
            state_events,
        });
        live.phase = PublicationPhase::Published {
            staged,
            prepared_wire,
            qc,
        };
        self.recovery = None;
        self.finish_commit()
    }

    /// Retry durable archive capture without publishing State or notifications twice.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn finish_commit(&mut self) -> Result<AppliedConfig, PublicationError> {
        let pending = self
            .pending_commit
            .as_ref()
            .ok_or_else(|| "no committed decision is awaiting completion".to_owned())?;
        let live = self
            .live
            .as_ref()
            .expect("published execution pinned by pending commit");
        let height = live.height;
        let block_hash = live.block_hash;
        let mut retirement = None;
        let capture = (|| -> Result<(), PublicationError> {
            let view = self.state.view();
            let current = u64::try_from(view.height()).map_err(|_| "State height exceeds u64")?;
            if current != height || view.latest_block_hash() != Some(pending.state_hash) {
                return Err("State changed while committed archive capture was pending".into());
            }
            // The context precedes the proof transport that refers to it; one flush then makes
            // both durable before this height completes.
            iroha_fs::durable_commit(
                || -> Result<(), PublicationError> {
                    self.context
                        .native_context_archive
                        .publish(&pending.native_contexts)
                        .map_err(|error| {
                            // The complete original projection was already admitted before State
                            // publication. This path borrows those bytes and performs only namespace
                            // and immutable I/O checks; it has no allocation release source to invent.
                            if self
                                .context
                                .native_context_archive
                                .retains_isolated_fastpq_source()
                            {
                                PublicationError::Deferred(
                                    super::driver::traits::PublicationDeferral::IsolatedSourceTransport(
                                        error,
                                    ),
                                )
                            } else {
                                PublicationError::from(format!(
                                    "original native context archive publication failed: {error}"
                                ))
                            }
                        })?;
                    // Startup replay re-derives already certified history: its optional proof transport
                    // was captured, or refused, by forward execution. Only an isolated FASTPQ replay
                    // exists to produce that transport.
                    let transport = pending.telemetry_origin
                        != CommitTelemetryOrigin::HistoricalReplay
                        || self
                            .context
                            .native_context_archive
                            .retains_isolated_fastpq_source();
                    if transport
                        && let Err(error) = self
                            .context
                            .native_context_archive
                            .publish_fastpq_source(self.state.kura(), &pending.native_contexts)
                    {
                        if self
                            .context
                            .native_context_archive
                            .retains_isolated_fastpq_source()
                        {
                            // PendingCommit retains the exact original charged tape. Only
                            // this isolated destination may defer its local completion.
                            return Err(PublicationError::Deferred(
                                super::driver::traits::PublicationDeferral::IsolatedSourceTransport(
                                    error,
                                ),
                            ));
                        }
                        // Optional proof transport cannot strand mandatory native publication.
                        // Missing transport remains unresolved at this exact certified source;
                        // no outbox cursor or proof acknowledgement is emitted here.
                        iroha_logger::warn!(%error, height, "FASTPQ source transport remains unresolved");
                    }
                    Ok(())
                },
                |error| {
                    PublicationError::from(format!(
                        "committed native context flush failed: {error}"
                    ))
                },
            )?;
            if let Some(archives) = &self.archives {
                archives.capture(&view)?;
            }
            // Carry only the K5 deadline across the State view boundary.
            if let Some(queue) = self
                .pending_commit
                .as_ref()
                .and_then(|pending| pending.queue.as_ref())
            {
                retirement = queue.keepalive_retirement(&view, self.context.root_scope);
            }
            Ok(())
        })();
        capture?;
        let next = live.applied_config.clone();
        let pending = self
            .pending_commit
            .take()
            .ok_or_else(|| "committed completion disappeared".to_owned())?;
        self.completed_replay = None;
        self.applied = (height, block_hash);
        self.cancel_proposal_reads();
        self.proposal_decode = None;
        self.assembly_parent_service = None;
        self.context
            .applied_watch
            .publish(height, pending.state_hash);
        self.results
            .retain(|_, (source, _)| source.height() > height);
        if let Some(queue) = &pending.queue {
            queue.remove_committed_hashes_with_state(
                pending.hashes.as_slice().iter().copied(),
                self.state,
            );
            if let Some(tip) = retirement {
                queue.retire_obsolete_keepalives(tip);
            }
        }
        self.admit_scheduled(height.saturating_add(1));
        self.admit_scheduled(height.saturating_add(2));
        self.state.publish_c10_event_block(pending.event_block);
        for event in pending.events.into_iter().chain(pending.state_events) {
            let _ = self.context.events.send(event);
        }
        Ok(next)
    }

    /// Wall time left before the block after the applied one may be created, from the same
    /// parent time and cadence as the builder's floor (§4.5). It only aims the next build.
    fn time_to_next_block(&self) -> Option<Duration> {
        let view = self.state.try_view_once().ok()?;
        let tip = view
            .native_execution_tip()
            .filter(|tip| tip.height() == self.applied.0)?;
        let scheduled = ScheduledAuthority::from_view(&view, tip.height().checked_add(1)?)?;
        let floor = tip
            .creation_time_ms()
            .checked_add(scheduled.params.block_time_ms)?;
        Some(Duration::from_millis(floor).saturating_sub(self.context.time_source.now()))
    }

    /// Build a payload for `(height, view)` over the applied tip (§6.10).
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn build(
        &mut self,
        height: u64,
        view: u64,
        max_bytes: u32,
        exec_budget_ms: u32,
    ) -> Result<Option<iroha_sumeragi::proposal_admission::BuiltPayload>, PublicationError> {
        // The inner body acquires and retires its original State view and Queue
        // guards before same-pool refund callbacks can reenter either owner.
        let mut timing = ProposalTiming::start();
        let budget = self.state.ivm_execution_budget();
        let result = budget.with_deferred_refund_notifications(|_| {
            let payload = self.build_with_original_refund_scope(
                height,
                view,
                max_bytes,
                exec_budget_ms,
                &mut timing,
            )?;
            // An empty response completes this offer. The next work notification can
            // request a new one at exactly the same parent and view. Keep the storage
            // interest, and never reset demand on a refusal or an encoded retry.
            if payload.is_none()
                && !cfg!(all(test, sumeragi_core_mutation = "HC1040"))
                && let Some((_, reads)) = &mut self.proposal_reads
            {
                reads.direct_inputs = None;
            }
            payload
                .map(|payload| self.admit_built_payload(payload, height, view))
                .transpose()
        });
        timing.finish(height, view, &result);
        result
    }

    /// Borrow current source ownership inside the original operation pool's refund scope.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn build_with_original_refund_scope(
        &mut self,
        height: u64,
        view: u64,
        max_bytes: u32,
        exec_budget_ms: u32,
        timing: &mut ProposalTiming,
    ) -> Result<Option<PayloadBytes>, PublicationError> {
        if let Some(reason) = &self.recovery {
            self.assembly_parent_service = None;
            self.completed_payload = None;
            return Err(PublicationError::RecoveryRequired(reason.clone()));
        }
        if self.pending_commit.is_some()
            || self.publication_pending()
            || height != self.applied.0.saturating_add(1)
        {
            self.assembly_parent_service = None;
            self.completed_payload = None;
            iroha_logger::debug!(
                height,
                view,
                applied_height = self.applied.0,
                pending_commit = self.pending_commit.is_some(),
                publication_pending = self.publication_pending(),
                "sumeragi: payload selection awaits its original applied parent"
            );
            return Ok(None);
        }
        if self
            .assembly_parent_service
            .as_ref()
            .is_some_and(|(scope, _)| {
                !scope.matches_request(height, view, max_bytes, exec_budget_ms)
            })
        {
            self.assembly_parent_service = None;
        }
        if self.payload_build.as_ref().is_some_and(|build| {
            !build
                .scope
                .matches_request(height, view, max_bytes, exec_budget_ms)
        }) {
            self.payload_build = None;
        }
        // Proven input withdrawal retires storage even if an unrelated source probe
        // subsequently refuses. This expiry-only check creates no lending authority.
        self.partial_payload_expiry_wait();

        self.retain_proposal_read_request(payload_owner::ProposalReadRequest {
            height,
            view,
            max_bytes,
            exec_budget_ms,
            applied: self.applied,
        });
        let original_generation = self.state.state_view_generation();
        let current_view = self.state.try_view_once().map_err(|error| {
            let classified =
                preparation::validation_failure(BlockValidationError::StateView(error))
                    .expect("every State reader refusal has an explicit classification");
            if matches!(classified, PublicationError::RecoveryRequired(_)) {
                self.completed_payload = None;
                self.assembly_parent_service = None;
            }
            classified
        })?;
        // Freeze local direct demand for this exact request. A retry cannot
        // resize a retained merge prefix after a queue admission or withdrawal.
        let reads = &mut self
            .proposal_reads
            .as_mut()
            .expect("original build request")
            .1;
        if let Some(queue) = &self.queue {
            reads
                .reserve_direct_inputs(queue, &current_view, height, self.context.time_source.now())
                .map_err(|error| preparation::producer_deferral(error.into()))?;
        }
        // The first certified frame keeps its full charge (§4.2).
        timing.enter(ProposalStage::Merge);
        let selected =
            lanes::merge::propose(&current_view, &*self.context.lane_blocks, height, reads);
        timing.end_merge(selected.is_ok());
        let merges = match selected {
            Ok(merges) => merges,
            Err(error) => {
                let error = match error {
                    crate::execution_attempt::ExecutionAttemptError::Deferred(original) => {
                        return Err(preparation::producer_deferral(original.into()));
                    }
                    other => other,
                };
                let reason = format!("lane storage during payload selection: {error}");
                if matches!(
                    error.io_kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) {
                    return Err(PublicationError::Retryable(reason));
                }
                self.recovery = Some(reason.clone());
                return Err(PublicationError::RecoveryRequired(reason));
            }
        };
        let parent_scope = OriginalPayloadScope::capture(
            &current_view,
            original_generation,
            height,
            view,
            max_bytes,
            exec_budget_ms,
        );
        if self
            .assembly_parent_service
            .as_ref()
            .is_some_and(|(scope, _)| *scope != parent_scope)
        {
            self.assembly_parent_service = None;
        }
        // Original lane policy/refusal custody is resolved before the canonical read.
        // Every successful build and lend then authenticates the complete physical parent.
        let retained_parent = self
            .assembly_parent_service
            .as_ref()
            .map(|(_, preparation)| preparation.assembly_parent(&current_view))
            .transpose()
            .map_err(parent_service_preparation_error)?
            .flatten();
        // The run at the cut: A is archived, so its audited header and certificate stand for it.
        #[cfg(feature = "taira-cut")]
        let retained_parent = match retained_parent {
            None => super::certified_chain::ParentServicePreparation::archived_parent_carrier(
                &current_view,
            )
            .map_err(parent_service_preparation_error)?,
            retained => retained,
        };
        let parent = if retained_parent.is_some() {
            Ok(retained_parent)
        } else {
            std::num::NonZeroUsize::new(current_view.height()).map_or_else(
                || Ok(None),
                |height| {
                    current_view
                        .canonical_history()
                        .for_parent_service()
                        .executed_block(height, |_, _| Ok(()))
                        .map(Some)
                },
            )
        }
        .map_err(|error| {
            if matches!(
                &error,
                crate::execution_attempt::ExecutionAttemptError::Rejected(_)
            ) {
                self.completed_payload = None;
            }
            parent_history_error(error)
        })?;
        let Some(parent) = parent else {
            self.completed_payload = None;
            iroha_logger::debug!(
                height,
                view,
                "sumeragi: payload selection has no published parent"
            );
            return Ok(None);
        };
        let schedule = current_view.world().consensus_schedule();
        if schedule.ready(height).is_err() {
            self.completed_payload = None;
            iroha_logger::debug!(
                height,
                view,
                "sumeragi: payload selection has no authenticated scheduled authority"
            );
            return Ok(None);
        }
        let scheduled = ScheduledAuthority {
            schedule: schedule.clone(),
            height,
        };
        if self.queue.is_none() {
            self.assembly_parent_service = None;
            self.completed_payload = None;
            return Ok(None);
        }
        let scope = OriginalPayloadScope::capture(
            &current_view,
            original_generation,
            height,
            view,
            max_bytes,
            exec_budget_ms,
        );
        if self.retained_payload_build_is_current(scope, &parent, &current_view, &merges)? {
            timing.enter(ProposalStage::Encoding);
            return self.finish_payload_build(None);
        }
        if merges.merges.is_empty() {
            if let Some(original) =
                self.reusable_completed_payload(scope, &parent, &current_view)?
            {
                timing.enter(ProposalStage::Encoding);
                return Ok(Some(original));
            }
        } else {
            // Newly available mandatory lane work withdraws Queue-only reuse authority.
            self.completed_payload = None;
        }
        timing.enter(ProposalStage::Selection);
        let queue = self.queue.as_ref().expect("original queue checked above");
        let max_bytes = usize::try_from(max_bytes).unwrap_or(usize::MAX);
        let selection: Option<crate::queue::PendingPayloadSelection> =
            queue.begin_pending_payload_selection(self.state, original_generation);
        // One reading governs FIFO filtering, final SCCP recheck and payload assembly.
        // Retries of a retained original never replace its already authenticated time.
        let proposed_time = self.context.time_source.now();
        let pending_before = queue.active_len();
        // Publication and an unapplied parent already exclude a fresh build
        // above. Avoid probing for growth in a replacement view or while a
        // competing execution still holds resources on this worker.
        let replacing = view != 0
            || self.finishing.is_some()
            || self.signature_decode.is_some()
            || self.incoming_lane_reads.is_some()
            || self.live.as_ref().is_some_and(|live| live.height == height);
        let input_limit = self.proposal_sizing.packing_limit(
            exec_budget_ms,
            pending_before,
            replacing,
            merges.transactions,
        );
        let fresh = match payload::select_with_input_limit(
            &current_view,
            queue,
            max_bytes.saturating_sub(PAYLOAD_OVERHEAD),
            input_limit,
            &merges,
            proposed_time,
        ) {
            Ok(selected) => selected,
            Err(payload::PayloadError::RoutingDeferred(reason)) => {
                return Err(preparation::producer_deferral(reason.into()));
            }
            Err(error) => {
                let publication = preparation::payload_failure(error)
                    .unwrap_or_else(|error| PublicationError::Retryable(error.to_string()));
                return Err(publication);
            }
        };
        let mut selected = fresh.transactions;
        let initially_selected = selected.len();
        iroha_logger::debug!(
            height,
            view,
            transactions = selected.len(),
            lane_merges = merges.merges.len(),
            pending = pending_before,
            input_limit,
            exec_budget_ms,
            "sumeragi: payload selection completed"
        );
        // Only real work may activate the pulse signer. A pulse cannot create a block.
        if selected.is_empty() && merges.merges.is_empty() {
            self.assembly_parent_service = None;
            #[cfg(test)]
            queue.record_empty_native_payload();
            return Ok(None);
        }
        timing.enter(ProposalStage::Assembly);
        if height > 2 {
            let (_, preparation) = self.assembly_parent_service.get_or_insert_with(|| {
                (
                    parent_scope,
                    super::certified_chain::ParentServicePreparation::default(),
                )
            });
            preparation
                .retain_assembly_parent(parent.clone())
                .map_err(parent_service_preparation_error)?;
            let prepared = preparation.prepare(&current_view, height - 1);
            #[cfg(all(test, sumeragi_core_mutation = "HC248"))]
            if prepared.is_err() {
                self.assembly_parent_service = None;
            }
            prepared.map_err(parent_service_preparation_error)?;
            self.assembly_parent_service
                .as_mut()
                .expect("prepared original assembly")
                .1
                .prepare_producer_copy(
                    &current_view,
                    &parent,
                    self.state.pipeline_parallelism().pool(),
                )
                .map_err(parent_service_preparation_error)?;
        }
        let assembly = Assembly {
            parent: &parent,
            view,
            cadence: Duration::from_millis(scheduled.params.block_time_ms),
            proposed_time: if cfg!(all(test, sumeragi_core_mutation = "HC328")) {
                Duration::ZERO
            } else {
                proposed_time
            },
        };
        let mut include_da = true;
        while !selected.is_empty() || !merges.merges.is_empty() {
            if let Err(error) = payload::recheck_progress_for_proposal(
                &current_view,
                assembly,
                &mut selected,
                &merges,
                self.context.time_source.now(),
            ) {
                let publication = preparation::payload_failure(error)
                    .unwrap_or_else(|error| PublicationError::Retryable(error.to_string()));
                return Err(publication);
            }
            if selected.is_empty() && merges.merges.is_empty() {
                // A queued claim can become genuine or duplicate as the tip advances.
                // Its removal never authorizes an empty proposal or a pulse signature.
                return Ok(None);
            }
            // Every selected Queue input retains its original admission receipt,
            // including mixed sources. Lane-bearing completion retains this same
            // source and rechecks its actual ranges and original lease on every lend.
            let pending_inputs = match selection {
                Some(selection) => queue
                    .capture_pending_payload_lease(
                        self.state,
                        selection,
                        &current_view,
                        &selected,
                        &self.state.ivm_execution_budget(),
                    )
                    .map_err(payload_owner::lease_admission_error)?
                    .map(|lease| {
                        ProposalInputs::retain(queue, lease, &self.state.ivm_execution_budget())
                    })
                    .transpose()?,
                None => None,
            };
            if !selected.is_empty() && pending_inputs.is_none() {
                // A mandatory lane range cannot authorize withdrawn direct inputs.
                return Err(PublicationError::Retryable(
                    "original Queue selection changed before payload assembly".into(),
                ));
            }
            let block = match payload::assemble_with_parent_service(
                self.state,
                assembly,
                &selected,
                &merges,
                self.assembly_parent_service
                    .as_ref()
                    .map(|(_, prepared)| prepared),
                include_da,
            ) {
                Ok(block) => block,
                Err(error) => {
                    let error = match preparation::payload_failure(error) {
                        Ok(original) => return Err(original),
                        Err(error) => error,
                    };
                    iroha_logger::warn!(height, %error, "sumeragi: payload assembly failed");
                    return Err(PublicationError::Retryable(format!(
                        "payload assembly: {error}"
                    )));
                }
            };
            use super::driver::payload_build::ProposalCount;
            match ProposalCount::measure(&block, self.state.pipeline_parallelism().pool()) {
                Ok(count) if count.length <= max_bytes => {
                    let length = count.length;
                    // This records a local build attempt. Only subsequent custody and
                    // certificate events identify an actual signed or applied proposal.
                    iroha_logger::debug!(
                        target: "iroha_core::sumeragi::driver::audit",
                        height, view, exec_budget_ms, input_limit, pending_before,
                        slots = fresh.slots,
                        candidates = fresh.candidates,
                        inspected = fresh.inspected,
                        byte_skips = fresh.byte_skips,
                        selected_bytes = fresh.bytes,
                        initially_selected,
                        included = selected.len(),
                        merged = merges.transactions,
                        wire_bytes = length,
                        max_bytes,
                        "sumeragi fresh proposal packed"
                    );
                    let source = GlobalPayloadSource {
                        block,
                        pending_inputs,
                    };
                    self.payload_build = Some(GlobalPayloadBuild {
                        scope,
                        job: super::driver::payload_build::PayloadBuild::new(
                            source,
                            self.state.ivm_execution_budget(),
                            max_bytes,
                        ),
                        preparation_refusal: None,
                        proposal_admission: None,
                    });
                    // Only this synchronous call owns the count of the exact
                    // selection above. Preparation funds the empty signature
                    // collection without changing its wire representation.
                    timing.enter(ProposalStage::Encoding);
                    return self.finish_payload_build(Some(count));
                }
                Ok(_) if block.da_commitments().is_some() => {
                    // Retry the entire ordinary selection before reducing its paid work.
                    include_da = false;
                }
                Ok(_) if !selected.is_empty() => {
                    selected.pop();
                }
                Ok(_) => {
                    return Err(PublicationError::Retryable(
                        "mandatory lane merges exceed payload limit".into(),
                    ));
                }
                Err(error) => {
                    return Err(PublicationError::RecoveryRequired(format!(
                        "canonical payload length: {error}"
                    )));
                }
            }
        }
        Ok(None)
    }

    /// Encode and hash the assembled proposal, then lend it once the clock reaches its time.
    /// Before that the refusal keeps the finished output under its exact scope, so the lend at
    /// its time repeats only the scope, parent and Queue checks and this clock check.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn finish_payload_build(
        &mut self,
        fresh_count: Option<super::driver::payload_build::ProposalCount>,
    ) -> Result<Option<PayloadBytes>, PublicationError> {
        // The original assembled header carries parent cadence and lane floors. Nothing is
        // lent, admitted or signed before this time; only local work precedes it.
        let creation_time = self
            .payload_build
            .as_ref()
            .ok_or_else(|| PublicationError::RecoveryRequired("payload source disappeared".into()))?
            .job
            .source()
            .block
            .header()
            .creation_time();
        let GlobalPayloadBuild {
            scope,
            mut job,
            preparation_refusal,
            proposal_admission,
        } = self.payload_build.take().ok_or_else(|| {
            PublicationError::RecoveryRequired("payload source disappeared".into())
        })?;
        let preparation: Result<(), GlobalPayloadPreparationError> = {
            #[cfg(not(all(test, sumeragi_core_mutation = "HC128")))]
            {
                job.prepare_source()
            }
            #[cfg(all(test, sumeragi_core_mutation = "HC128"))]
            {
                Ok(())
            }
        };
        if let Err(error) = preparation {
            use super::driver::payload_build::SourcePreparationError;
            use iroha_allocation::ChargedBufferError;
            use iroha_data_model::block::BlockSignatureCustodyError;
            // The original typed owner remains in the job. The driver receives the
            // same refusal/ReleaseWait, not an error string standing in for custody.
            let publication = match &error {
                SourcePreparationError::Source(
                    BlockSignatureCustodyError::ControlAdmission(original)
                    | BlockSignatureCustodyError::Buffer(ChargedBufferError::Admission(original)),
                ) => PublicationError::Deferred(PublicationDeferral::Execution(
                    original.clone().into(),
                )),
                SourcePreparationError::Source(BlockSignatureCustodyError::ControlAllocation(
                    original,
                )) => PublicationError::Deferred(PublicationDeferral::SharedControl(*original)),
                _ => PublicationError::RecoveryRequired(format!(
                    "original local payload signature preparation: {error:?}"
                )),
            };
            self.payload_build = Some(GlobalPayloadBuild {
                scope,
                job,
                preparation_refusal: Some(error),
                proposal_admission,
            });
            return Err(publication);
        }
        // Only a new actual preparation probe may retire its previous refusal owner.
        drop(preparation_refusal);
        if job.source().block.lane_merge().is_some() {
            let result = job.finish_retained_proposal(fresh_count, |source| &source.block);
            #[cfg(not(all(test, sumeragi_core_mutation = "HC199")))]
            {
                // The actual source, mixed Queue lease, signature custody and
                // immutable output retire together. Fresh source checks precede
                // each retry; a Core build deadline does not recreate this work.
                self.payload_build = Some(GlobalPayloadBuild {
                    scope,
                    job,
                    preparation_refusal: None,
                    proposal_admission,
                });
            }
            #[cfg(all(test, sumeragi_core_mutation = "HC199"))]
            {
                // Restore only the completed-stage loss; refused original work
                // remains retained exactly as in the unmutated implementation.
                if result.is_err() {
                    self.payload_build = Some(GlobalPayloadBuild {
                        scope,
                        job,
                        preparation_refusal: None,
                        proposal_admission,
                    });
                }
            }
            return match result {
                Ok(payload) => {
                    payload_owner::check_proposer_clock(
                        creation_time,
                        self.context.time_source.now(),
                    )?;
                    iroha_logger::debug!(
                        height = scope.height,
                        view = scope.view,
                        bytes = payload.as_slice().len(),
                        "sumeragi: original funded lane payload build completed"
                    );
                    Ok(Some(payload))
                }
                Err(error) => {
                    let reason = format!("canonical payload admission: {error:?}");
                    Err(if error.is_local_refusal() {
                        PublicationError::Retryable(reason)
                    } else {
                        PublicationError::RecoveryRequired(reason)
                    })
                }
            };
        }
        match job.finish_proposal(fresh_count, |source| &source.block) {
            Ok((source, payload)) => {
                iroha_logger::debug!(
                    height = scope.height,
                    view = scope.view,
                    bytes = payload.as_slice().len(),
                    "sumeragi: original funded payload build completed"
                );
                // Every lend of this backing carries the digest, so Core does not hash it
                // again on the consensus loop.
                let _ = payload.native_payload_hash();
                self.retain_completed_payload(
                    scope,
                    source.pending_inputs,
                    &payload,
                    creation_time,
                );
                // Too early: the driver's timed retry lends the output retained above.
                payload_owner::check_proposer_clock(creation_time, self.context.time_source.now())?;
                Ok(Some(payload))
            }
            Err((job, error)) => {
                let retry = error.is_local_refusal();
                self.payload_build = Some(GlobalPayloadBuild {
                    scope,
                    job,
                    preparation_refusal: None,
                    proposal_admission,
                });
                let reason = format!("canonical payload admission: {error:?}");
                Err(if retry {
                    PublicationError::Retryable(reason)
                } else {
                    PublicationError::RecoveryRequired(reason)
                })
            }
        }
    }

    /// Retain queue ownership after a rejected proposal until the offending original
    /// transaction can be proved without forging a replacement native source header.
    fn reject(&mut self, height: u64, view: u64, block_hash: Hash32) {
        if self
            .proposal_reads
            .as_ref()
            .is_some_and(|(request, _)| request.height == height && request.view == view)
        {
            self.cancel_proposal_reads();
        }
        if self
            .assembly_parent_service
            .as_ref()
            .is_some_and(|(scope, _)| scope.height == height && scope.view == view)
        {
            self.assembly_parent_service = None;
        }
        if self
            .completed_payload
            .as_ref()
            .is_some_and(|original| original.scope.height == height && original.scope.view == view)
        {
            self.completed_payload = None;
        }
        if self.payload_build.as_ref().is_some_and(|original| {
            original.scope.height == height
                && original.scope.view == view
                && original.job.is_completed()
        }) {
            self.payload_build = None;
        }
        if self.recovery.is_some() || self.publication_pending() {
            return;
        }
        if self.signature_decode.as_ref().is_some_and(|attempt| {
            attempt.block_hash == block_hash
                && attempt.source.header().height == height
                && attempt.source.header().origin_view == view
        }) {
            // Explicit rejection retires only this original partial decode and its source.
            self.signature_decode = None;
        }
        if self.incoming_lane_reads.as_ref().is_some_and(|original| {
            original.block_hash == block_hash && original.height == height && original.view == view
        }) {
            self.cancel_incoming_lane_reads();
        }
        if self.quarantine_context.is_some_and(|checked| {
            (checked.height, checked.view, checked.block_hash) == (height, view, block_hash)
        }) {
            self.quarantine_context = None;
        }
        // TODO: an admission-isolation primitive must identify the exact offending transaction
        // under the retained original source before removal can be authorized. Subset execution
        // with a newly synthesized header is not the original consensus source.
    }
}

/// The iroha header of a decoded payload must match the certified core header.
fn proposal_matches_header(header: &IrohaHeader, block: &AvailableBody) -> bool {
    header.height().get() == block.header().height
        && header.view_change_index() == block.header().origin_view
}

/// A deterministically invalid block at `height`, logged with its reason.
fn invalid(height: u64, reason: &dyn std::fmt::Display) -> ExecOutcome {
    iroha_logger::warn!(height, %reason, "sumeragi: block is invalid");
    ExecOutcome::Invalid
}

/// A consuming validation unwind lost its original graph and cannot request a retry.
#[expect(
    clippy::result_large_err,
    reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
)]
fn validation_result<T>(outcome: std::thread::Result<T>) -> Result<T, PublicationError> {
    outcome.map_err(|_| {
        let reason = "block validation panicked".into();
        if cfg!(all(test, sumeragi_core_mutation = "HC129")) {
            PublicationError::Retryable(reason)
        } else {
            PublicationError::RecoveryRequired(reason)
        }
    })
}

/// Log a completed invalid attempt without manufacturing a local refusal.
fn invalid_attempt(height: u64, reason: &dyn std::fmt::Display) {
    invalid(height, reason);
}

/// Custody allocator refusal is local; a semantic lane transition defect is deterministic.
#[expect(
    clippy::result_large_err,
    reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
)]
fn classify_lane_step(
    height: u64,
    error: lanes::step::LaneStepError,
) -> Result<Option<Hash32>, PublicationError> {
    match error {
        lanes::step::LaneStepError::Deferred(original)
            if original.reason() == ivm::error::ExecutionDeferral::LocalInvariantViolation =>
        {
            Err(PublicationError::RecoveryRefusal(original))
        }
        lanes::step::LaneStepError::Deferred(original) => {
            Err(PublicationError::Deferred(original.into()))
        }
        _ => {
            invalid_attempt(height, &error);
            Ok(None)
        }
    }
}

/// A direct local refusal remains typed; completed semantic rejection is invalid.
#[expect(
    clippy::result_large_err,
    reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
)]
fn classify(height: u64, error: BlockValidationError) -> Result<Option<Hash32>, PublicationError> {
    match preparation::validation_failure(error) {
        Ok(original) => Err(original),
        Err(completed) => {
            invalid_attempt(height, &completed);
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Empty input cannot obtain available custody; a genuinely available zero-transaction
    /// carrier is invalid before any execution overlay or state publication is created.
    #[test]
    fn empty_and_encoded_zero_transaction_payloads_are_invalid_without_state_work() {
        use iroha_sumeragi::{
            availability::PayloadBytes, message::ByteAdmissionError, preimage::payload_hash,
        };

        publication_tests::with_worker(|chain, worker, _blocks, _events| {
            let original = publication_tests::proposal(chain, worker);
            let state_height = worker.state.view().height();
            let before = worker.state.ivm_execution_budget().reserved_bytes();
            let budget = worker.state.ivm_execution_budget();
            let empty = iroha_allocation::ChargedBuffer::new(0, &budget).unwrap();
            let (empty_owner, error) = PayloadBytes::from_charged(empty, &budget)
                .expect_err("empty payload never obtains available custody");
            assert!(matches!(error, ByteAdmissionError::Length { length: 0 }));
            assert_eq!(worker.state.view().height(), state_height);
            assert!(worker.live.is_none());
            assert!(worker.finishing.is_none());
            drop(empty_owner);
            assert_eq!(worker.state.ivm_execution_budget().reserved_bytes(), before);

            let proposal = payload::decode(original.payload().as_slice()).unwrap();
            let zero_transaction_wire =
                iroha_data_model::block::builder::BlockBuilder::new(proposal.header())
                    .build(iroha_data_model::block::BlockSignatures::default())
                    .encode_wire()
                    .unwrap();
            let mut header = original.header().clone();
            header.payload_hash = payload_hash(
                &**worker.context.crypto.as_ref().unwrap(),
                &zero_transaction_wire,
            );
            header.payload_len = u32::try_from(zero_transaction_wire.len()).unwrap();
            let block = chain.author_payload(header, zero_transaction_wire);
            let hash = block.hash(&**worker.context.crypto.as_ref().unwrap());
            assert!(matches!(
                worker.execute(&block, hash, false),
                Ok(Some(ExecOutcome::Invalid))
            ));
            assert_eq!(
                worker.state.view().height(),
                state_height,
                "no synthesized block or overlay committed"
            );
            assert!(worker.live.is_none());
            assert!(worker.finishing.is_none());
            assert!(worker.context.staging.get(&hash).is_none());
        });
    }

    #[test]
    fn lane_custody_allocation_refusal_is_local_and_semantic_errors_remain_invalid() {
        use lanes::step::LaneStepError;
        assert!(matches!(
            classify_lane_step(
                2,
                LaneStepError::Deferred(
                    ivm::error::ExecutionDeferral::AllocationUnavailable.into()
                ),
            ),
            Err(PublicationError::Deferred(_))
        ));
        for error in [
            LaneStepError::Custody(lanes::step::CustodyViolation::StakeBinding),
            LaneStepError::NotAdvanced,
            LaneStepError::MissingLane(iroha_model_base::topology::LaneId::new(1)),
        ] {
            assert!(matches!(classify_lane_step(2, error), Ok(None)));
        }
    }

    #[test]
    fn completed_validation_returns_the_same_original_funded_owner() {
        let budget = iroha_allocation::AllocationBudget::new(4096);
        let mut original = iroha_allocation::ChargedBuffer::<u8>::new(127, &budget).unwrap();
        original.append(&[0x5a; 127]).unwrap();
        let pointer = original.as_slice().as_ptr();
        let retained = budget.reserved_bytes();
        assert!(retained > 0);
        let returned = validation_result(Ok(original)).unwrap();
        assert_eq!(returned.as_slice().as_ptr(), pointer);
        assert_eq!(returned.as_slice(), &[0x5a; 127]);
        assert!(returned.belongs_to(&budget));
        assert_eq!(budget.reserved_bytes(), retained);
        drop(returned);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn consuming_validation_unwind_requires_recovery_after_original_owner_is_lost() {
        let budget = iroha_allocation::AllocationBudget::new(4096);
        let original = iroha_allocation::ChargedBuffer::<u8>::new(127, &budget).unwrap();
        assert!(budget.reserved_bytes() > 0);
        let caught: std::thread::Result<()> = catch_unwind(AssertUnwindSafe(move || {
            drop(original);
            panic!("controlled consuming validation unwind");
        }));
        assert_eq!(
            budget.reserved_bytes(),
            0,
            "the consumed graph is already lost"
        );
        let error = validation_result(caught).unwrap_err();
        assert!(matches!(error, PublicationError::RecoveryRequired(reason)
            if reason == "block validation panicked"));
    }

    /// Local conditions preserve typed errors; completed block defects are invalid.
    #[test]
    fn classification_table() {
        let budget = iroha_allocation::AllocationBudget::new(1);
        let occupied = budget.try_reserve_bytes(1).unwrap();
        let original = budget.try_reserve_bytes(1).unwrap_err();
        let failure = BlockValidationError::ExecutionDeferred(original.clone().into());
        let Err(PublicationError::Deferred(source)) = classify(2, failure) else {
            panic!("direct block validation keeps the original pool refusal");
        };
        assert_eq!(source.allocation_refusal(), Some(&original));
        let failure = lanes::step::LaneStepError::Deferred(original.clone().into());
        let Err(PublicationError::Deferred(source)) = classify_lane_step(2, failure) else {
            panic!("direct lane completion keeps the original pool refusal");
        };
        assert_eq!(source.allocation_refusal(), Some(&original));
        drop(occupied);
        let local = [
            BlockValidationError::LaneStorage(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "original lane read waits for capacity",
            )),
            BlockValidationError::StateStorageAdmission(
                mv::storage::AdmittedStorageError::Changed.into(),
            ),
            BlockValidationError::EvidencePreparation(
                crate::state::EvidencePreparationError::Allocator {
                    requested_bytes: 64,
                },
            ),
            BlockValidationError::ExecutionDeferred(
                ivm::error::ExecutionDeferral::ActiveMemoryCapacity.into(),
            ),
            BlockValidationError::DaIndexHydration("cold".into()),
            BlockValidationError::LocalStorageRecoveryRequired {
                reason: "disk".into(),
            },
        ];
        for error in local {
            let diagnostic = format!("{error:?}");
            assert!(classify(2, error).is_err(), "{diagnostic} is local");
        }
        let invalid = [
            BlockValidationError::InvalidGenesis(crate::block::InvalidGenesisError::InvalidHeader),
            BlockValidationError::ExecutionContextInvalid("bad".into()),
            BlockValidationError::HasCommittedTransactions,
        ];
        for error in invalid {
            let diagnostic = format!("{error:?}");
            assert!(
                matches!(classify(2, error), Ok(None)),
                "{diagnostic} is a property of the block"
            );
        }
    }
}

#[cfg(test)]
#[path = "executor_validation_refusal_tests.rs"]
mod validation_refusal_tests;

#[cfg(test)]
#[path = "executor_decoded_custody_tests.rs"]
mod decoded_custody_tests;

#[cfg(test)]
mod archive_tests;
#[cfg(test)]
#[path = "executor_publication_tests.rs"]
mod publication_tests;

#[cfg(test)]
#[path = "executor_suffix_performance_tests.rs"]
mod suffix_performance_tests;

#[cfg(test)]
pub(crate) mod clock_tests;

#[cfg(test)]
mod native_execution_authorization_tests {
    use super::*;

    #[test]
    fn original_execution_authorization_is_bound_to_its_actual_state() {
        use crate::{kura::Kura, query::store::LiveQueryStore, state::World};
        let original = State::new_for_testing(
            World::new(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let foreign = State::new_for_testing(
            World::new(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let token = NativeExecutionAuthorization {
            telemetry_origin: CommitTelemetryOrigin::Forward,
            state: std::ptr::from_ref(&original) as usize,
            tip: crate::state::native_execution_tip::NativeExecutionTipRecord {
                root_scope: iroha_data_model::block::consensus::SumeragiRootScope::Global,
                height: 1,
                creation_time_ms: 0,
                iroha_hash: iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(
                    b"origin identity test",
                )),
                core_hash: [1; 32],
                result: [2; 32],
            },
            parent: None,
        };
        assert!(token.for_state(&original).is_ok());
        assert!(token.for_state(&foreign).is_err());
    }
}

#[cfg(test)]
#[path = "executor_payload_refusal_tests.rs"]
mod payload_refusal_tests;

#[cfg(test)]
#[path = "executor_local_signature_preparation_tests.rs"]
mod local_signature_preparation_tests;

#[cfg(test)]
#[path = "executor_uid_binding_retry_tests.rs"]
mod uid_binding_retry_tests;

#[cfg(test)]
#[path = "executor_payment_run_tests.rs"]
mod payment_run_tests;

#[cfg(test)]
#[path = "executor_amx_retry_tests.rs"]
mod amx_retry_tests;

#[cfg(test)]
mod shutdown_tests;

#[cfg(test)]
#[path = "executor_amx_intent_tests.rs"]
mod amx_intent_tests;

/// Preserve the exact original allocation observation before any diagnostic formatting.
fn parent_service_preparation_error(
    error: super::certified_chain::ParentServiceError,
) -> PublicationError {
    match error {
        super::certified_chain::ParentServiceError::Deferred(original) => {
            preparation::producer_deferral(original.into())
        }
        super::certified_chain::ParentServiceError::NativeSource(original) => {
            parent_native_source_error(&original)
        }
        error => PublicationError::RecoveryRequired(error.to_string()),
    }
}

/// Exercise the actual parent-service refusal boundary from sibling ownership tests.
#[cfg(test)]
pub(super) fn classify_parent_service_deferral_for_test(
    original: crate::execution_attempt::ExecutionDeferred,
) -> PublicationError {
    parent_service_preparation_error(super::certified_chain::ParentServiceError::Deferred(
        original,
    ))
}

/// Preserve the native loader's exact unavailable/corrupt distinction.
fn parent_native_source_error(
    original: &super::certified_chain::ChainReadError,
) -> PublicationError {
    use super::certified_chain::ChainReadError;
    match original {
        ChainReadError::NotCommitted { .. } | ChainReadError::NotInView { .. } => {
            PublicationError::Retryable(original.to_string())
        }
        _ => PublicationError::RecoveryRequired(original.to_string()),
    }
}

/// Parent bodies may arrive later; contradictory original history requires recovery.
fn parent_history_error(
    error: crate::execution_attempt::ExecutionAttemptError<
        iroha_data_model::query::error::QueryExecutionFail,
    >,
) -> PublicationError {
    use crate::execution_attempt::ExecutionAttemptError;
    use iroha_data_model::query::error::QueryExecutionFail;
    match error {
        ExecutionAttemptError::Deferred(original) => {
            preparation::producer_deferral(original.into())
        }
        ExecutionAttemptError::Rejected(error) => {
            if matches!(&error, QueryExecutionFail::CanonicalHistory(original) if original.is_unavailable())
            {
                PublicationError::Retryable(error.to_string())
            } else {
                PublicationError::RecoveryRequired(error.to_string())
            }
        }
    }
}

#[cfg(test)]
#[path = "executor_parent_service_custody_tests.rs"]
mod parent_service_custody_tests;

#[cfg(test)]
#[path = "executor/proposal_read_tests.rs"]
mod proposal_read_tests;
