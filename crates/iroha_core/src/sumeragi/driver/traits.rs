//! Backend traits of the Sumeragi driver (`specs/sumeragi.md` §12.2, §13.5): the transport,
//! the safety-record store with its store id and installation log, the body store, the block
//! store, the clock, the application's executor and an observer of reports.
//!
//! The node implements them over P2P, files, Kura and State; the tests and the §13.5
//! conformance runs use in-memory fakes. Every method either returns at once or blocks only the
//! driver thread that owns the call (persistence, execution, serving), never the event loop.

use crate::execution_attempt::ExecutionAttemptError as Attempt;
use std::{io, sync::Arc, time::Instant};

use iroha_sumeragi::{
    api::{ExecOutcome, HaltReason, LocalFault},
    availability::{AvailabilitySource, AvailableBody},
    message::{Evidence, Qc, SyncEntry, TrafficClass},
    safety::RecordState,
    types::{AppliedConfig, Hash32, Millis, PublicKey},
};

use super::{FrameLimitExceeded, Worker};
use crate::sumeragi::durable_artifact::BodyReader;

/// An encoded wire message for the transport: the exact `WireMessage::encode()` bytes (encoded
/// once and shared by every recipient), the instance they belong to and their O8 class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// Instance id of the message (routing).
    pub instance: Hash32,
    /// Traffic class (§12.3 O8).
    pub class: TrafficClass,
    /// The canonical frame.
    pub bytes: Arc<[u8]>,
}

/// Admission of one exact frame occurrence to its recipient's transport queue.
#[must_use = "retain backpressured delivery or explicitly cancel a protocol-retried message"]
pub enum SendOutcome {
    /// The transport owns the frame; this is not a remote-delivery acknowledgement.
    Admitted,
    /// The exact frame and its queue position remain owned by this retry handle.
    Backpressured(Box<dyn PendingSend>),
    /// The transport has closed; retrying cannot succeed.
    Closed,
    /// The transport permanently rejected this frame or recipient.
    Rejected,
}

/// An original transport occurrence retained through temporary admission pressure.
pub trait PendingSend: Send {
    /// Retry without blocking or replacing the original message or admission ticket.
    fn retry(self: Box<Self>) -> SendOutcome;
}

/// The authenticated transport (§12.2): posts a frame to one peer in its traffic class.
pub trait Net: Send + Sync {
    /// Attempt admission without blocking. Streaming callers retain a backpressured
    /// occurrence until admission succeeds; cancelling its owner releases its queue position.
    fn send(&self, to: &PublicKey, frame: &Frame) -> SendOutcome;
}

/// One entry of the installation log (§7.4 record provenance), written with a fresh store id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LogEntry {
    /// A key installed on the node: generated here and never exported, or imported.
    Key {
        /// The key.
        key: PublicKey,
        /// Generated on this node.
        generated: bool,
        /// Store id drawn for this entry.
        store_id: u128,
    },
    /// Instance `instance` was started with `key` on this node.
    Instance {
        /// Instance id.
        instance: Hash32,
        /// The key.
        key: PublicKey,
        /// Store id drawn for this entry.
        store_id: u128,
    },
}

impl LogEntry {
    /// The store id this entry was written with.
    pub fn store_id(&self) -> u128 {
        match self {
            Self::Key { store_id, .. } | Self::Instance { store_id, .. } => *store_id,
        }
    }

    /// The key of this entry.
    pub fn key(&self) -> &PublicKey {
        match self {
            Self::Key { key, .. } | Self::Instance { key, .. } => key,
        }
    }
}

/// Durable safety records, one per `(instance, key)`, the store-id file next to them, and the
/// installation log kept elsewhere (§7.4). Record files are never backed up or restored.
pub trait RecordStore: Send + Sync {
    /// The durable record for `(instance, key)`. A visible replacement whose
    /// directory sync was interrupted must first be made durable, or fail the read.
    ///
    /// # Errors
    /// A read failure (the driver does not start).
    fn load(&self, instance: &Hash32, key: &PublicKey) -> io::Result<RecordState>;
    /// Atomically and durably replace the record of `(instance, key)`: a complete temp file
    /// takes the record's name, by an exchange of the two names where the platform can, and the
    /// directory is synced. Every body write that completed before is durable before the new
    /// record can be, on whatever device the bodies are.
    ///
    /// # Errors
    /// A write failure; nothing was replaced (the driver retries, never skips).
    fn write(&self, instance: &Hash32, key: &PublicKey, bytes: &[u8]) -> io::Result<()>;
    /// The store id next to the record files (`None`: no id file).
    ///
    /// # Errors
    /// A read failure.
    fn store_id(&self) -> io::Result<Option<u128>>;
    /// Durably replace the store-id file.
    ///
    /// # Errors
    /// A write failure.
    fn set_store_id(&self, id: u128) -> io::Result<()>;
    /// The installation log, oldest entry first.
    ///
    /// # Errors
    /// A read failure.
    fn log(&self) -> io::Result<Vec<LogEntry>>;
    /// Durably append an entry to the installation log.
    ///
    /// # Errors
    /// A write failure.
    fn append_log(&self, entry: &LogEntry) -> io::Result<()>;
    /// Exclusive installation over this store. Instances that share one record store (the
    /// global instance and every lane) run their store-id check, installation events and
    /// store-id writes one at a time (§7.4); `None` for a store with a single instance.
    fn installation(&self) -> Option<parking_lot::MutexGuard<'_, ()>> {
        None
    }
}

/// Durable store of block bodies the core accepted and that are not applied yet (§7.4 body
/// durability), keyed by `(height, block_hash)`.
pub trait BodyStore: BodyReader {
    /// Store `block` (hash `block_hash`). The body precedes every later write of the node: it is
    /// durable no later than the next safety record that [`RecordStore::write`] completes. By
    /// itself its completion permits no effect (`specs/sumeragi.md` §12.3 O2).
    ///
    /// # Errors
    /// A write failure (the driver retries, never skips).
    fn put(&self, block_hash: &Hash32, block: &AvailableBody) -> io::Result<()>;
    /// Drop every body at or below `height` (applied heights live in the block store). Ordered
    /// like [`put`](Self::put): a crash before the next safety record may undo it.
    ///
    /// # Errors
    /// A write failure (retried like a store).
    fn prune_through(&self, height: u64) -> io::Result<()>;
    /// The lock-superseded release (§7.4 body durability): drop the stored bodies `hashes` of the
    /// unapplied `height`; a body that is not stored is ignored. A store without a limit may keep
    /// them: its ledger counts nothing. Ordered like [`put`](Self::put).
    ///
    /// # Errors
    /// A write failure (retried like a store).
    fn release(&self, _height: u64, _hashes: &[Hash32]) -> io::Result<()> {
        Ok(())
    }
    /// Whether this store has received local authority to retire this applied height.
    /// An in-flight read that loses its path may then retry its exact source in the
    /// committed store. This is not proof that any replacement body is available.
    fn retirement_authorized(&self, _height: u64) -> bool {
        false
    }
    /// The store's capacity and the records it holds, for the kernel's admission ledger
    /// (§7.4); a store without a limit holds nothing that needs counting.
    ///
    /// # Errors
    /// A failure to list the stored records.
    fn custody(&self) -> io::Result<super::custody::BodyCustody> {
        Ok(super::custody::BodyCustody::unbounded())
    }
}

/// The exact store capability for an in-memory publication already admitted by its driver.
/// It cannot accept a replacement body, certificate, authority or disk-discovered write.
pub trait RetiredPublication: Send + Sync {
    /// The immutable consensus instance whose write this store retains.
    fn instance(&self) -> Hash32;
    /// Whether this store uses the exact original allocation pool.
    fn belongs_to(&self, budget: &iroha_allocation::AllocationBudget) -> bool;
    /// Continue the retained publication, after every original driver worker was joined.
    ///
    /// # Errors
    /// Preserves original resource refusal, lock contention, namespace or I/O failure.
    /// Failure retains the same unfinished store owner and never advertises completion.
    fn resume(&self, owner: &super::OriginalPublicationOwner) -> Result<(), Attempt<io::Error>>;
    /// Bind exactly once on the already-admitted original joining thread, before appends.
    ///
    /// # Errors
    /// A foreign instance/pool, repeated binding or non-original joining thread.
    fn bind_owner(&self, owner: super::OriginalPublicationOwner) -> io::Result<()>;
}

/// The committed chain (Kura in the node): one block and its `CommitQC` per height above
/// genesis, written durably and in height order.
pub trait BlockStore: BodyReader {
    /// Transfer an existing reference to this exact store as its retirement capability.
    /// Stores without a retained lane publication explicitly return `None`.
    fn retired_publication(self: Arc<Self>) -> Option<Arc<dyn RetiredPublication>>;
    /// Highest stored height (the genesis height when nothing is stored above it).
    fn height(&self) -> u64;
    /// Lowest height whose complete body and certificate this store can hold.
    ///
    /// The chain has earlier blocks when the node started from a portable checkpoint or from an
    /// archived predecessor. Reading them here is an error, because the local history is known to
    /// lack them. A peer cannot know that, so its request is answered like one for any other
    /// block that this node does not hold.
    fn first_servable_height(&self) -> u64 {
        1
    }
    /// Take the fully authenticated body and certificate at this committed height.
    /// The implementation retains the original read/restoration owners on refusal.
    /// The returned body's independent source identifies the canonical block; callers
    /// must distinguish an obsolete requested hash from corrupt stored bytes.
    ///
    /// # Errors
    /// I/O, corruption, missing authority and resource refusal are never absence.
    fn committed_body(
        &self,
        height: u64,
    ) -> Result<Option<(AvailableBody, Qc)>, Attempt<io::Error>>;
    /// The committed block and `CommitQC` of `height`, if stored.
    ///
    /// # Errors
    /// I/O, corruption and resource refusal remain errors, never missing entries.
    fn entry(&self, height: u64) -> Result<Option<SyncEntry>, Attempt<io::Error>>;
    /// Stored bytes that [`Self::entry`] must decode before it can answer for `height`.
    /// Serving limits its work by this cost, which never changes an answer. A store that
    /// answers without decoding a stored block returns zero.
    fn entry_decode_bytes(&self, _height: u64) -> u64 {
        0
    }
    /// Whether [`Self::committed_body`] finds the block at `height` decoded in memory.
    /// Serving charges a peer for a decode that the peer then abandons. This is only a
    /// cost and never changes an answer. A store that decodes no block returns `true`.
    fn body_is_in_memory(&self, _height: u64) -> bool {
        true
    }
    /// Optional independently authenticated ascending startup header window.
    /// Portable checkpoints can retain these headers without a block body or `SyncEntry`.
    /// `None` keeps the ordinary complete-entry walk; `Some` must cover every requested height.
    ///
    /// # Errors
    /// Original proof, source or resource refusal; never fabricate available payload custody.
    fn startup_headers(
        &self,
        _first: u64,
        _last: u64,
    ) -> Result<Option<Vec<iroha_sumeragi::message::BlockHeader>>, Attempt<io::Error>> {
        Ok(None)
    }
    /// The last merged block of a lane store in the original Taira encoding, from its
    /// authenticated schedule. At the change of the encoding a lane store has to end at its merge
    /// cursor, so this is also its last original block. Without one, every payload is current.
    ///
    /// Every store that is not a lane store answers `None`. The global store of an adopted seat
    /// holds original blocks too: that archive has its own boundary.
    fn lane_cut_tip(&self) -> Option<crate::sumeragi::lanes::original::LaneCutTip>;
    /// Resolve the exact authenticated historical schedule independently of stored bytes.
    ///
    /// # Errors
    /// A corrupt or unavailable authority owner cannot authorize serving.
    fn availability_source(
        &self,
        height: u64,
        block_hash: Hash32,
    ) -> Result<Option<AvailabilitySource>, Attempt<io::Error>>;
    /// Durably append the next height.
    ///
    /// # Errors
    /// A write failure; nothing was appended (the driver retries, never skips).
    fn append(&self, block: &AvailableBody, commit_qc: &Qc) -> Result<(), Attempt<io::Error>>;
}

/// A monotonic local clock in milliseconds (§1.5: no synchronised time is assumed).
pub trait Clock: Send + Sync {
    /// Local time now.
    fn now(&self) -> Millis;
}

/// The process clock: milliseconds since construction.
#[derive(Clone, Copy, Debug)]
pub struct SystemClock {
    origin: Instant,
}

impl SystemClock {
    /// A clock that reads 0 now.
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now(&self) -> Millis {
        Millis::try_from(self.origin.elapsed().as_millis()).unwrap_or(Millis::MAX)
    }
}

/// Original local resource owner retained with an unfinished publication.
#[derive(Debug, thiserror::Error)]
pub enum PublicationDeferral {
    /// A completed provisional time-sensitive execution is too old for first Prepare.
    #[error(
        "stale due work: block {block_time_ms}ms, wall {observed_ms}ms, allowance {max_lag_ms}ms"
    )]
    StaleDueWork {
        /// Exact original authenticated block timestamp.
        block_time_ms: u64,
        /// Fresh injected wall-clock observation.
        observed_ms: u64,
        /// Original committed parent allowance.
        max_lag_ms: u64,
    },
    /// The exact prepaid shared-control construction failed without a release-bearing owner.
    #[error(transparent)]
    SharedControl(iroha_allocation::PrepaidSharedError),
    /// Exact optional transport failure retained by isolated canonical replay.
    /// This variant is never emitted by live mandatory native publication.
    #[error(transparent)]
    IsolatedSourceTransport(crate::query::native_context_archive::NativeContextArchiveError),
    /// Exact original State reader or its enclosing publishing writer must release.
    #[error("original State view reader is busy")]
    StateViewBusy(iroha_allocation::release::ReleaseWait),
    /// Exact allocation or decoder refusal from the original execution pool.
    #[error(transparent)]
    Execution(#[from] crate::execution_attempt::ExecutionDeferred),
    /// Exact original frozen State source, canonical encoding or local policy refusal.
    #[error(transparent)]
    StateCapture(crate::state::StateCaptureDeferral),
    /// Exact checkpoint writer observation; the original image remains pending locally.
    #[error(transparent)]
    Checkpoint(crate::snapshot::CheckpointDeferral),
    /// The exact local checkpoint reader cause, including its original resource owner.
    #[error(transparent)]
    CheckpointRead(crate::snapshot::TryReadError),
    /// Exact World storage or execution-root decoder refusal before validation effects.
    #[error(transparent)]
    StateStorage(crate::state::StateStorageAdmissionError),
    /// Exact original evidence preparation demand or decoder scope.
    #[error(transparent)]
    EvidencePreparation(crate::state::EvidencePreparationError),
    /// Exact original hash-history acquisition or changed-predecessor observation.
    #[error(transparent)]
    BlockHashAdmission(crate::state::BlockHashAdmissionError),
    /// Exact original membership acquisition, capacity or changed-predecessor observation.
    #[error(transparent)]
    MembershipAdmission(crate::state::MembershipAdmissionError),
    /// Original block hash publication writer must release.
    #[error("original block hash publication is busy")]
    BlockHashesBusy(iroha_allocation::release::ReleaseWait),
    /// Original World, runtime or history publication participant must release.
    #[error("original State publication participant is busy")]
    PublicationBusy(iroha_allocation::release::ReleaseWait),
    /// Original membership attachment writer must release.
    #[error("original membership publication is busy")]
    MembershipBusy(iroha_allocation::release::ReleaseWait),
    /// Original provider archive index reader or writer must release.
    #[error("original provider archive index is busy")]
    ProviderArchiveBusy(iroha_allocation::release::ReleaseWait),
    /// Original reputation archive index reader or writer must release.
    #[error("original reputation archive index is busy")]
    ReputationArchiveBusy(iroha_allocation::release::ReleaseWait),
}
impl PublicationDeferral {
    /// Borrow the exact capture owner without granting work or a second retry owner.
    pub fn state_capture(&self) -> Option<&crate::state::StateCaptureDeferral> {
        match self {
            Self::StateCapture(original) => Some(original),
            _ => None,
        }
    }
    /// Borrow the original execution refusal; lock contention has no VM allocation category.
    pub fn execution(&self) -> Option<&crate::execution_attempt::ExecutionDeferred> {
        match self {
            Self::Execution(original) => Some(original),
            _ => None,
        }
    }
    /// Borrow actual original allocation demand, never invented for a busy physical owner.
    pub fn allocation_refusal(&self) -> Option<&iroha_allocation::AllocationRefusal> {
        match self {
            Self::Execution(original) => original.allocation_refusal(),
            Self::StateCapture(original) => original.allocation_refusal(),
            Self::StateStorage(
                crate::state::StateStorageAdmissionError::World(
                    mv::storage::AdmittedStorageError::Allocation(original),
                )
                | crate::state::StateStorageAdmissionError::SccpForgery(
                    crate::state::sccp_forgery_custody::ForgeryStorageError::Storage(
                        mv::storage::AdmittedStorageError::Allocation(original),
                    ),
                )
                | crate::state::StateStorageAdmissionError::NativeAmx(
                    crate::sumeragi::amx::NativeAmxAdmissionError::Admission(original),
                )
                | crate::state::StateStorageAdmissionError::SccpEvidence(
                    crate::state::EvidencePreparationError::Admission(original),
                ),
            )
            | Self::EvidencePreparation(crate::state::EvidencePreparationError::Admission(
                original,
            ))
            | Self::BlockHashAdmission(crate::state::BlockHashAdmissionError::Capacity(original))
            | Self::MembershipAdmission(crate::state::MembershipAdmissionError::Capacity(
                original,
            )) => Some(original),
            _ => None,
        }
    }
    /// Original pre-probe release observation which can permit this exact attempt to retry.
    pub fn release_wait(&self) -> Option<&iroha_allocation::release::ReleaseWait> {
        match self {
            Self::SharedControl(_)
            | Self::StaleDueWork { .. }
            | Self::Checkpoint(_)
            | Self::CheckpointRead(_)
            | Self::IsolatedSourceTransport(_) => None,
            Self::Execution(original) => match original.allocation_refusal() {
                Some(iroha_allocation::AllocationRefusal::Capacity { release, .. }) => {
                    Some(release)
                }
                _ => None,
            },
            Self::StateCapture(original) => original.release_wait(),
            Self::StateStorage(original) => original.release_wait(),
            Self::EvidencePreparation(original) => original.release_wait(),
            Self::BlockHashAdmission(original) => original.release_wait(),
            Self::MembershipAdmission(original) => original.release_wait(),
            Self::StateViewBusy(wait)
            | Self::BlockHashesBusy(wait)
            | Self::PublicationBusy(wait)
            | Self::MembershipBusy(wait)
            | Self::ProviderArchiveBusy(wait)
            | Self::ReputationArchiveBusy(wait) => Some(wait),
        }
    }
}

/// A local publication failure, distinguished by whether the original owner may retry.
#[derive(Debug, thiserror::Error)]
pub enum PublicationError {
    /// No consuming publication began; the same original owner remains available.
    #[error("retryable publication refusal: {0}")]
    Retryable(String),
    /// Retain the original local resource refusal with the unchanged queued execution.
    #[error("deferred original publication: {0}")]
    Deferred(PublicationDeferral),
    /// Publication consumed its owner, may be visible, or lost its worker; recovery is required.
    #[error("publication recovery required: {0}")]
    RecoveryRequired(String),
    /// An original execution custody or trusted initializer failure requires recovery.
    /// This retains the exact local cause and never registers a retry wakeup.
    #[error("publication recovery required from original execution: {0}")]
    RecoveryRefusal(crate::execution_attempt::ExecutionDeferred),
}

impl PublicationError {
    /// Whether this result requires a terminal local halt, with or without an original cause.
    pub fn is_recovery_required(&self) -> bool {
        matches!(self, Self::RecoveryRequired(_) | Self::RecoveryRefusal(_))
    }
}

impl From<crate::state::StateViewError> for PublicationError {
    fn from(error: crate::state::StateViewError) -> Self {
        match error {
            crate::state::StateViewError::Busy(wait) => {
                Self::Deferred(PublicationDeferral::StateViewBusy(wait))
            }
            crate::state::StateViewError::Runtime(
                crate::state::LaneLifecycleError::NposPolicy(
                    crate::execution_attempt::ExecutionAttemptError::Deferred(reason),
                ),
            ) if reason.reason() == ivm::error::ExecutionDeferral::LocalInvariantViolation => {
                Self::RecoveryRefusal(reason)
            }
            crate::state::StateViewError::Runtime(
                crate::state::LaneLifecycleError::NposPolicy(
                    crate::execution_attempt::ExecutionAttemptError::Deferred(reason),
                ),
            ) => Self::Deferred(reason.into()),
            error => Self::RecoveryRequired(error.to_string()),
        }
    }
}

impl From<String> for PublicationError {
    fn from(reason: String) -> Self {
        Self::Retryable(reason)
    }
}
impl From<&str> for PublicationError {
    fn from(reason: &str) -> Self {
        Self::Retryable(reason.to_owned())
    }
}
impl From<crate::execution_attempt::ExecutionAttemptError<String>> for PublicationError {
    fn from(error: crate::execution_attempt::ExecutionAttemptError<String>) -> Self {
        match error {
            crate::execution_attempt::ExecutionAttemptError::Rejected(reason) => {
                Self::Retryable(reason)
            }
            crate::execution_attempt::ExecutionAttemptError::Deferred(original) => {
                if original.reason() == ivm::error::ExecutionDeferral::LocalInvariantViolation {
                    Self::RecoveryRefusal(original)
                } else {
                    Self::Deferred(original.into())
                }
            }
        }
    }
}

/// The application: speculative execution with a post-state cache keyed by block hash, apply,
/// the payload builder and its quarantine (§12.2, O3, O4). The driver calls it from one thread,
/// one call at a time, and schedules the calls (parking, most recent first, apply in order).
///
/// Apply sequencing: after a successful [`prepare`](Self::prepare) of a block, the driver's next
/// executor call is [`commit`](Self::commit) of the same block (only the block-store append
/// happens in between, retried as long as it fails), so the prepared post-state may be a single
/// live overlay. A retryable refusal preserves that owner and retries after `prepare`; the
/// durable append is retained. Recovery-required errors stop the instance without reexecution.
pub trait Executor: Send {
    /// Execute `block` (hash `block_hash`) on its parent's post-state: the applied state or a
    /// cached post-state. `None` if that post-state is not held (not an error: the driver parks
    /// the request until the parent is applied or executed, O4). A `Valid` post-state is kept
    /// until the block is applied or discarded. `certified` is the core's authenticated
    /// PrepareQC/lock indication, forwarded unchanged; only local clock guards may use it.
    ///
    /// # Errors
    /// An unfinished local attempt transfers its exact owner to the driver's retained job.
    /// It emits no completed execution event; consuming custody failure requires recovery.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn execute(
        &mut self,
        block: &AvailableBody,
        block_hash: &Hash32,
        certified: bool,
    ) -> Result<Option<ExecOutcome>, PublicationError>;
    /// Drop the post-states of the blocks at `height` other than `keep`.
    fn discard(&mut self, height: u64, keep: &[Hash32]);
    /// The post-state of the next committed block (its parent is the applied state): the
    /// original execution of that exact block, or a new execution only if no original is held
    /// and publication has not begun (a missing cache entry is never a divergence, O3).
    /// Returns the original local commitment, even on mismatch, or `None` for `Invalid`.
    ///
    /// # Errors
    /// A retryable refusal retains the original owner. A consuming failure or unwind requires
    /// recovery; the driver halts instead of preparing or executing again.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn prepare(
        &mut self,
        block: &AvailableBody,
        commit_qc: &Qc,
    ) -> Result<Option<Hash32>, PublicationError>;
    /// Make the prepared post-state of `block` the applied state (after the block store holds
    /// it) and return its exact atomic epoch/configuration output. An ordinary block supplies
    /// lag-2 parameters or a pending boundary; the applied boundary supplies both its immediate
    /// successor and the following height. The driver transports this output unchanged.
    /// Called only right after
    /// a successful `prepare` of `block` (see the trait documentation).
    ///
    /// # Errors
    /// A retryable refusal retains the original owner. A consuming failure requires recovery;
    /// the driver halts and never reports a successful apply for it.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn commit(
        &mut self,
        block: &AvailableBody,
        commit_qc: &Qc,
    ) -> Result<AppliedConfig, PublicationError>;
    /// Build exact canonical application control independently of transactions, including EMPTY.
    /// A retryable refusal keeps the producer/source; it never substitutes an empty witness.
    ///
    /// # Errors
    /// Local refusal/awaiting shares is retryable; a lost owner requires recovery.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn build_control_witness(
        &mut self,
        context: &iroha_sumeragi::api::ControlWitnessContext,
    ) -> Result<iroha_sumeragi::types::ControlWitness, PublicationError>;
    /// Drive the single process-lived partial producer from this exact applied parent. Called
    /// on every current member and bounded periodic retry, regardless of proposal leadership.
    ///
    /// # Errors
    /// Revalidate the complete source against State; never trust caller-supplied parent result.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn drive_control(
        &mut self,
        context: &iroha_sumeragi::api::ApplicationControlContext,
    ) -> Result<Option<iroha_sumeragi::message::ApplicationControl>, PublicationError>;
    /// Verify and reduce one bounded authenticated peer partial against the same applied State.
    ///
    /// # Errors
    /// The application verifies sender/index, exact source/session and the partial signature.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn receive_application_control(
        &mut self,
        from: &PublicKey,
        message: &iroha_sumeragi::message::ApplicationControl,
    ) -> Result<(), PublicationError>;
    /// Build a payload of at most `max_bytes` for `(height, view)` by peeking at the queue
    /// (never removing transactions), admitted to the original instance pool.
    /// `None` means genuinely absent work.
    ///
    /// # Errors
    /// A local refusal retains the exact source and completed encoding for retry.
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
    ) -> Result<Option<iroha_sumeragi::proposal_admission::BuiltPayload>, PublicationError>;
    /// Recover application signing custody from this exact original available body.
    /// The owner must bind the original admitted bytes and authenticated parent source.
    ///
    /// # Errors
    /// A local refusal retains the body for retry; lost custody requires recovery.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn recover_proposal_admission(
        &mut self,
        body: &AvailableBody,
    ) -> Result<iroha_sumeragi::proposal_admission::ProposalAdmission, PublicationError>;
    /// The payload of `block_hash` executed `Invalid`: quarantine the transactions that make a
    /// block invalid on their own.
    fn reject(&mut self, height: u64, view: u64, block_hash: &Hash32);
    /// Time left on the wall clock before the block after the applied one may be created: its
    /// parent's signed time plus the cadence (§4.5). A scheduling hint only (§9.1): `None`
    /// without such a floor or without a State view, and the builder checks the clock itself.
    fn time_to_next_block(&mut self) -> Option<std::time::Duration> {
        None
    }
}

/// Receives the core's reports — evidence of signed misbehaviour, local faults and a halt —
/// and the driver's own (telemetry and the evidence log in the node).
pub trait Observer: Send + Sync {
    /// Evidence the core reports (after its O2 barrier).
    fn evidence(&self, _evidence: &Evidence) {}
    /// A local fault.
    fn fault(&self, _fault: &LocalFault) {}
    /// The instance halted.
    fn halt(&self, _reason: &HaltReason) {}
    /// A thread of the instance stopped, or a worker could not be reached: the instance
    /// stopped with it (a restart recovers).
    fn stopped(&self, _worker: Worker) {}
    /// The event loop completed an explicit orderly shutdown without worker failure.
    fn finished(&self) {}
    /// A committed configuration outgrows the transport's frame limit (O10).
    fn frame_limit(&self, _exceeded: &FrameLimitExceeded) {}
}

/// An observer that ignores every report.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoObserver;

impl Observer for NoObserver {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_entry_accessors() {
        let key = PublicKey::new(vec![1; 32]).unwrap();
        let a = LogEntry::Key {
            key: key.clone(),
            generated: true,
            store_id: 7,
        };
        let b = LogEntry::Instance {
            instance: Hash32([2; 32]),
            key: key.clone(),
            store_id: 9,
        };
        assert_eq!((a.store_id(), b.store_id()), (7, 9));
        assert_eq!((a.key(), b.key()), (&key, &key));
    }

    #[test]
    fn system_clock_is_monotonic() {
        let clock = SystemClock::default();
        let a = clock.now();
        std::thread::sleep(std::time::Duration::from_millis(2));
        assert!(clock.now() > a);
    }

    #[test]
    fn no_observer_ignores_reports() {
        let observer = NoObserver;
        observer.fault(&LocalFault::RecordMissing);
        observer.halt(&HaltReason::DriverAnomaly);
        observer.stopped(Worker::Exec);
        observer.frame_limit(&FrameLimitExceeded {
            height: 1,
            needed: 2,
            limit: 1,
        });
    }
}
