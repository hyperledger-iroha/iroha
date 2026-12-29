//! The executor of a lane instance (`specs/sumeragi_lanes.md` §3): lane execute-before-vote is
//! admission ([`super::admit`]); commit makes a block's chain facts the applied lane state; the
//! payload builder anchors a batch at the global chain's applied tip.

use crate::execution_attempt::ExecutionAttemptError as Attempt;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io,
    sync::Arc,
    time::Duration,
};

use iroha_crypto::HashOf;
use iroha_data_model::{
    block::BlockHeader, sumeragi_lanes::SumeragiLaneRecord, transaction::TransactionEntrypoint,
};
use iroha_sumeragi::{
    api::ExecOutcome,
    availability::{AvailableBody, PayloadBytes},
    message::Qc,
    prepare_admission::{ExecutionAdmission, PrepareAdmission, PrepareSigningRequest},
    proposal_admission::{BuiltPayload, ProposalAdmission},
    types::{AppliedConfig, ConfigSlot, EpochId, Hash32, HeightConfig},
};

#[cfg(test)]
use super::{Admission, admit};
use super::{
    AdmissionAttemptError, AnchorView, LANE_DEDUP_WINDOW, LaneBatch, LaneChainView,
    TransactionCheck, admit_decoded,
    original::{LaneCutTip, LaneFrameFormat, OriginalBatch},
};
use crate::sumeragi::driver::{
    SharedCrypto,
    acquisition::{StoredAcquisition, StoredProgress},
    payload_build::PayloadBuild,
    traits::{BlockStore, Executor, PublicationDeferral, PublicationError},
};
use iroha_allocation::{AllocationBudget, ChargedShared};

/// The global chain as a lane executor sees it: anchors, and a way to wait for one.
pub trait AnchorSource: AnchorView + Send + Sync {
    /// Check the applied hash and the original incarnation's lifetime together.
    /// An unapplied anchor has no verdict yet.
    ///
    /// # Errors
    /// Preserve publication refusals or a retired worker's lost authority for local retry.
    fn admits_applied_anchor(
        &self,
        record: &SumeragiLaneRecord,
        height: u64,
        expected: HashOf<BlockHeader>,
    ) -> Result<Option<bool>, PublicationError>;
    /// Block until the node has applied global height `height` or `timeout` passes; whether it
    /// has.
    fn wait_for(&self, height: u64, timeout: Duration) -> bool;
    /// The applied global anchor, if this incarnation has room for a fresh frame.
    ///
    /// # Errors
    /// Preserve the original publication refusal while reading the merge frontier.
    fn proposal_tip(
        &self,
        record: &SumeragiLaneRecord,
        lane_height: u64,
    ) -> Result<Option<(u64, HashOf<BlockHeader>)>, PublicationError>;
}

/// Local reasons why a lane must retry selection instead of reporting an empty queue.
#[derive(Debug, thiserror::Error)]
pub enum LaneSelectionError {
    /// An original State/routing resource remains unavailable, with its release source.
    #[error(transparent)]
    Deferred(#[from] crate::execution_attempt::ExecutionDeferred),
    /// Pending signed inputs become eligible after the injected proposer clock advances.
    #[error("ClockAhead")]
    ClockAhead,
    /// Selection lost its original Queue or State cut and must be retried.
    #[error("lane Queue admission changed during selection")]
    Changed,
    /// Original State publication or read refusal; never an empty selection.
    #[error(transparent)]
    Publication(#[from] PublicationError),
}

/// Original lane selection retained through the first proposal signature.
pub trait LaneLease: Send + Sync + 'static {
    /// Recheck the exact source without waiting on a Queue writer or a publication.
    fn admits_first_proposal(&self) -> bool;
}

#[cfg(test)]
impl LaneLease for () {
    fn admits_first_proposal(&self) -> bool {
        true
    }
}

/// Transactions the lane's payload builder may propose.
pub trait LaneTransactions: Send + Sync {
    /// Move-only original admission retained beside the selected payload.
    type Lease: LaneLease;

    /// Observe only the completed actual EMPTY selection in native unit controls.
    #[cfg(test)]
    fn empty_payload_answer(&self) {}

    /// Queued transactions routed to the lane at global height `height`, oldest first, at most
    /// `max_bytes` of encoded transactions, skipping `skip`. Future-only work returns
    /// [`LaneSelectionError::ClockAhead`] so the driver retries without unrelated traffic.
    ///
    /// # Errors
    ///
    /// Returns a selection error when candidate routing or source access cannot
    /// complete, including future-only work that requires the clock to advance.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn candidates(
        &self,
        height: u64,
        max_bytes: usize,
        skip: &BTreeSet<HashOf<TransactionEntrypoint>>,
        budget: &AllocationBudget,
    ) -> Result<(Vec<TransactionEntrypoint>, Self::Lease), LaneSelectionError>;

    /// Retain only the prefix selected by canonical payload sizing.
    fn retain_prefix(&self, lease: &mut Self::Lease, count: usize);

    /// Recheck the original admission before encoding and every completed output lend.
    /// A false result withdraws this selected source; a local refusal retains it for retry.
    ///
    /// # Errors
    /// Returns the original publication refusal when source access or admission cannot
    /// complete; the caller retains the same selected source for a later retry.
    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn lease_is_current(
        &self,
        lease: &Self::Lease,
        budget: &AllocationBudget,
    ) -> Result<bool, PublicationError>;
}

/// The chain facts after a lane block: its anchor and the anchored transactions of the last
/// [`LANE_DEDUP_WINDOW`] blocks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ChainState {
    anchor: u64,
    window: VecDeque<(u64, Vec<HashOf<TransactionEntrypoint>>)>,
}

impl ChainState {
    fn view(&self) -> LaneChainView {
        let mut recent = BTreeMap::new();
        for (anchor, hashes) in &self.window {
            for hash in hashes {
                // Anchors never regress along the chain: later blocks overwrite.
                recent.insert(*hash, *anchor);
            }
        }
        LaneChainView {
            previous_anchor: self.anchor,
            recent,
        }
    }

    fn after(&self, anchor: u64, txs: Vec<HashOf<TransactionEntrypoint>>) -> Self {
        let mut window = self.window.clone();
        window.push_back((anchor, txs));
        while window.len() > LANE_DEDUP_WINDOW {
            window.pop_front();
        }
        Self { anchor, window }
    }
}

#[derive(Clone, Debug)]
struct Executed {
    height: u64,
    parent: Hash32,
    result: Hash32,
    admission: ChargedShared<LanePrepareAdmission>,
    state: ChainState,
}

// A routing lane admits a batch; it does not execute Global AMX due-work effects.
// Only successful native lane admission constructs these immutable source facts.
// The concrete owner itself remains charged to that original lane's execution pool.
#[derive(Debug)]
struct LanePrepareAdmission {
    // Retain the original applied anchor in the same charged allocation as the verdict.
    anchor_hash: HashOf<BlockHeader>,
    instance: Hash32,
    epoch: EpochId,
    height: u64,
    block_hash: Hash32,
    result: Hash32,
    block_time_ms: u64,
    max_clock_drift_ms: u64,
    time_source: iroha_primitives::time::TimeSource,
}

impl PrepareAdmission for LanePrepareAdmission {
    fn result(&self) -> Hash32 {
        self.result
    }
    fn check(
        &self,
        request: &PrepareSigningRequest,
    ) -> Result<(), iroha_sumeragi::crypto::SigningError> {
        if !cfg!(all(test, sumeragi_core_mutation = "HC333"))
            && (request.instance() != self.instance
                || request.epoch() != self.epoch
                || request.height() != self.height
                || request.block_hash() != self.block_hash
                || request.result() != self.result)
        {
            return Err(iroha_sumeragi::crypto::SigningError::InvalidInput);
        }
        if !request.certified() && !cfg!(all(test, sumeragi_core_mutation = "HC383")) {
            let observed_ms = u64::try_from(self.time_source.now().as_millis())
                .map_err(|_| iroha_sumeragi::crypto::SigningError::InvalidInput)?;
            if self.block_time_ms.saturating_sub(observed_ms) > self.max_clock_drift_ms {
                return Err(iroha_sumeragi::crypto::SigningError::ClockAhead {
                    block_time_ms: self.block_time_ms,
                    observed_ms,
                    max_clock_drift_ms: self.max_clock_drift_ms,
                });
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct Applied {
    height: u64,
    block_hash: Hash32,
    result: Hash32,
    state: ChainState,
}

/// The executor of one lane instance.
pub struct LaneExecutor<A, C, T: LaneTransactions> {
    record: SumeragiLaneRecord,
    instance: Hash32,
    config: HeightConfig,
    crypto: SharedCrypto,
    anchors: Arc<A>,
    checks: C,
    transactions: Option<Arc<T>>,
    anchor_wait: Duration,
    applied: Applied,
    cache: BTreeMap<Hash32, Executed>,
    budget: AllocationBudget,
    time_source: iroha_primitives::time::TimeSource,
    admission: Option<LaneAdmission>,
    proposal_recovery: Option<LaneProposalRecovery>,
    payload_build: Option<LanePayloadBuild<T::Lease>>,
}

/// Keep the exact authenticated source and its one canonical decoded graph across local waits.
struct LaneAdmission {
    block_hash: Hash32,
    body: AvailableBody,
    batch: LaneBatch,
    admitted: Option<super::AdmittedLane>,
}

/// Same available body and decoded batch survive admission refusal and recovery retries.
struct LaneProposalRecovery {
    body: AvailableBody,
    batch: LaneBatch,
    admission: Option<ProposalAdmission>,
}

/// The builder retains the selected rows on a failed reservation. After sizing,
/// the signer and builder share that one table until both owners finish.
enum LaneLeaseStorage<L> {
    Selected(L),
    Shared(ChargedShared<L>),
}

impl<L> std::ops::Deref for LaneLeaseStorage<L> {
    type Target = L;

    fn deref(&self) -> &L {
        match self {
            Self::Selected(lease) => lease,
            Self::Shared(lease) => lease,
        }
    }
}

/// The selected source, original admission and funded encoding remain one local owner.
/// The lease grants no monetary validity: Global merge still checks expiry and duplicates.
struct LanePayloadBuild<L> {
    height: u64,
    view: u64,
    max_bytes: u32,
    job: PayloadBuild<LaneBatch>,
    lease: LaneLeaseStorage<L>,
    /// Retained charged admission belongs to this exact original batch.
    proposal_admission: Option<ProposalAdmission>,
}

fn measure_batch(batch: &LaneBatch) -> Result<usize, norito::Error> {
    #[cfg(test)]
    tests::BATCH_MEASUREMENTS.with(|count| count.set(count.get() + 1));
    norito::codec::encode_adaptive_into(batch, &mut io::sink())
}

/// Retained lane startup. A local refusal returns this exact prefix/read/restoration owner.
/// Only verified available bodies supply the recovered deduplication facts.
pub struct LaneRecovery<A, C, T: LaneTransactions> {
    executor: LaneExecutor<A, C, T>,
    store: Arc<dyn BlockStore>,
    crypto: SharedCrypto,
    tip: u64,
    next: u64,
    cut: Option<LaneCutTip>,
    pending: Option<RecoveryRead>,
    refusal: Option<crate::execution_attempt::ExecutionDeferred>,
}

enum RecoveryRead {
    Acquiring(Qc, StoredAcquisition),
    Decoding(Qc, AvailableBody),
}

impl<A, C, T: LaneTransactions> core::fmt::Debug for LaneExecutor<A, C, T> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("LaneExecutor")
            .field("lane", &self.record.lane)
            .field("applied", &self.applied.height)
            .field("cached", &self.cache.len())
            .finish_non_exhaustive()
    }
}

impl<A: AnchorSource, C: TransactionCheck + Send, T: LaneTransactions> LaneExecutor<A, C, T> {
    /// The executor of `record`'s instance over the lane blocks `store` holds: the applied state
    /// is rebuilt from the stored tip and its last [`LANE_DEDUP_WINDOW`] blocks.
    ///
    /// Blocks up to the cut tip that `store` declares are read in their original payload
    /// encoding. A store without a cut tip must hold only current payloads, so a forgotten
    /// boundary refuses.
    ///
    /// No proof covers this choice of the encoding: the `Sumeragi.DriverPipeline` model does not
    /// know original lane blocks.
    ///
    /// # Errors
    /// A stored block that is missing or whose payload is not a lane batch.
    pub fn begin_recover(
        configured_instance: (SumeragiLaneRecord, HeightConfig, Hash32),
        services: (Arc<A>, C, Option<Arc<T>>),
        genesis_hash: Hash32,
        store: Arc<dyn BlockStore>,
        crypto: SharedCrypto,
        budget: AllocationBudget,
        time_source: iroha_primitives::time::TimeSource,
    ) -> LaneRecovery<A, C, T> {
        let (record, config, instance) = configured_instance;
        let (anchors, checks, transactions) = services;
        let tip = store.height();
        let next = tip
            .saturating_sub(LANE_DEDUP_WINDOW as u64)
            .saturating_add(1)
            .max(1);
        let cut = store.lane_cut_tip();
        let genesis_result = super::lane_genesis_result(&record);
        LaneRecovery {
            executor: Self {
                anchor_wait: Duration::from_millis(config.params.e_max),
                record,
                config,
                crypto: Arc::clone(&crypto),
                instance,
                anchors,
                checks,
                transactions,
                applied: Applied {
                    height: tip,
                    block_hash: genesis_hash,
                    result: genesis_result,
                    state: ChainState::default(),
                },
                cache: BTreeMap::new(),
                budget,
                time_source,
                admission: None,
                proposal_recovery: None,
                payload_build: None,
            },
            store,
            crypto,
            tip,
            next,
            cut,
            pending: None,
            refusal: None,
        }
    }

    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn finish_payload(
        &mut self,
        fresh_len: Option<usize>,
    ) -> Result<(PayloadBytes, Duration), PublicationError> {
        self.finish_payload_with_encoder(fresh_len, |batch, mut writer| {
            norito::codec::encode_adaptive_into(batch, &mut writer).map(|_| ())
        })
    }

    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn finish_built_payload(
        &mut self,
        fresh_len: Option<usize>,
    ) -> Result<BuiltPayload, PublicationError> {
        let (payload, time) = self.finish_payload(fresh_len)?;
        let original = self
            .payload_build
            .as_ref()
            .expect("original completed lane source");
        if let Some(admission) = original.proposal_admission.as_ref() {
            return Ok(BuiltPayload {
                payload,
                admission: admission.clone(),
            });
        }
        // Reserve the entire shared control before moving any selected rows. Both
        // allocation refusal and a later receipt refusal leave this exact build live.
        if matches!(original.lease, LaneLeaseStorage::Selected(_)) {
            let mut reservation = self
                .budget
                .try_reserve(ChargedShared::<T::Lease>::allocation_layout())
                .map_err(|error| {
                    PublicationError::Deferred(
                        crate::execution_attempt::ExecutionDeferred::from(error).into(),
                    )
                })?;
            let shell =
                ChargedShared::<T::Lease>::reserve_from(&mut reservation).map_err(|error| {
                    PublicationError::Deferred(PublicationDeferral::SharedControl(error))
                })?;
            let mut build = self
                .payload_build
                .take()
                .expect("original selected lane lease");
            let LaneLeaseStorage::Selected(lease) = build.lease else {
                unreachable!("exclusive lane payload builder")
            };
            build.lease = LaneLeaseStorage::Shared(shell.initialize(lease));
            self.payload_build = Some(build);
        }
        let original = self.payload_build.as_ref().expect("original lane build");
        let LaneLeaseStorage::Shared(lease) = &original.lease else {
            unreachable!("original lane lease shared before signing")
        };
        let admission = crate::sumeragi::proposal_admission::capture(
            crate::sumeragi::proposal_admission::ProposalSource {
                instance: self.instance,
                epoch: self.config.epoch.id,
                height: original.height,
                view: original.view,
                parent_hash: self.applied.block_hash,
                parent_result: self.applied.result,
                block_hash: None,
            },
            &payload,
            time,
            &self.time_source,
            &self.budget,
            Some(crate::sumeragi::proposal_admission::SigningInputs::Lane(
                lease.clone().project::<dyn LaneLease>(|lease| lease),
            )),
        )?;
        self.payload_build
            .as_mut()
            .expect("original completed lane source")
            .proposal_admission = Some(admission.clone());
        Ok(BuiltPayload { payload, admission })
    }

    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn check_proposal_anchor(&self, batch: &LaneBatch) -> Result<(), PublicationError> {
        match self.anchors.applied_hash(batch.anchor_height) {
            Some(hash) if hash == batch.anchor_hash => Ok(()),
            None => Err(PublicationError::Retryable(
                "proposal anchor unavailable".into(),
            )),
            Some(_) => Err(PublicationError::RecoveryRequired(
                "proposal anchor changed".into(),
            )),
        }
    }

    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn proposal_batch_time(&self, batch: &LaneBatch) -> Result<Duration, PublicationError> {
        self.check_proposal_anchor(batch)?;
        let time = self
            .anchors
            .creation_time_ms(batch.anchor_height)
            .map_err(|error| match error {
                Attempt::Deferred(original) => PublicationError::Deferred(original.into()),
                Attempt::Rejected(error) => PublicationError::RecoveryRequired(error.to_string()),
            })?
            .ok_or_else(|| PublicationError::Retryable("proposal anchor unavailable".into()))?;
        Ok(batch.effective_time(time))
    }

    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn recover_original_proposal_admission(
        &mut self,
        body: &AvailableBody,
    ) -> Result<ProposalAdmission, PublicationError> {
        let header = body.header();
        if !body.admitted_to(&self.budget)
            || body.source().instance() != self.instance
            || body.source().config() != &self.config
            || !header.control_witness.is_empty()
        {
            return Err(PublicationError::RecoveryRequired(
                "lane proposal changed original authority".into(),
            ));
        }
        if header.parent_hash != self.applied.block_hash
            || header.parent_result != self.applied.result
            || self.applied.height.checked_add(1) != Some(header.height)
        {
            return Err(PublicationError::Retryable(
                "lane proposal awaits its original parent".into(),
            ));
        }
        if !self
            .proposal_recovery
            .as_ref()
            .is_some_and(|original| original.body == *body)
        {
            self.proposal_recovery = None;
            let batch =
                LaneBatch::from_payload(body.payload().as_slice()).map_err(
                    |error| match error {
                        AdmissionAttemptError::Deferred(original) => PublicationError::Deferred(
                            crate::execution_attempt::ExecutionDeferred::from(original).into(),
                        ),
                        AdmissionAttemptError::ResourceDeferred(original) => {
                            PublicationError::Deferred(original.into())
                        }
                        AdmissionAttemptError::Rejected(error) => {
                            PublicationError::RecoveryRequired(error.to_string())
                        }
                    },
                )?;
            self.proposal_recovery = Some(LaneProposalRecovery {
                body: body.clone(),
                batch,
                admission: None,
            });
        }
        let original = self
            .proposal_recovery
            .as_ref()
            .expect("original lane recovery retained");
        if let Some(admission) = original.admission.as_ref() {
            return Ok(admission.clone());
        }
        let time = self.proposal_batch_time(&original.batch)?;
        let admission = crate::sumeragi::proposal_admission::capture(
            crate::sumeragi::proposal_admission::ProposalSource {
                instance: self.instance,
                epoch: header.epoch,
                height: header.height,
                view: header.origin_view,
                parent_hash: header.parent_hash,
                parent_result: header.parent_result,
                block_hash: Some(body.hash(&*self.crypto)),
            },
            body.payload(),
            time,
            &self.time_source,
            &self.budget,
            None,
        )?;
        self.proposal_recovery
            .as_mut()
            .expect("original lane recovery retained")
            .admission = Some(admission.clone());
        Ok(admission)
    }

    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn retained_payload_is_current(&self) -> Result<bool, PublicationError> {
        if cfg!(all(test, sumeragi_core_mutation = "HC327")) {
            return Ok(true);
        }
        match (&self.payload_build, &self.transactions) {
            (Some(build), Some(transactions)) => {
                transactions.lease_is_current(&build.lease, &self.budget)
            }
            _ => Ok(false),
        }
    }

    #[expect(
        clippy::result_large_err,
        reason = "Resource refusals retain their original typed cause and custody without allocating an error box."
    )]
    fn finish_payload_with_encoder(
        &mut self,
        fresh_len: Option<usize>,
        encode: impl FnOnce(&LaneBatch, &mut dyn io::Write) -> Result<(), norito::Error>,
    ) -> Result<(PayloadBytes, Duration), PublicationError> {
        if !self.retained_payload_is_current()? {
            self.payload_build = None;
            return Err(PublicationError::Retryable(
                "lane Queue admission retired".into(),
            ));
        }
        let batch = self
            .payload_build
            .as_ref()
            .expect("retained lane payload source")
            .job
            .source();
        let effective_time = self.proposal_batch_time(batch)?;
        if !cfg!(all(test, sumeragi_core_mutation = "HC269"))
            && effective_time > self.time_source.now()
        {
            return Err(PublicationError::Retryable("ClockAhead".into()));
        }
        let build = self
            .payload_build
            .as_mut()
            .expect("retained lane payload source");
        let encoded = build.job.finish_retained(
            |batch| {
                // Only the original call has the exact bare Norito count of this
                // immutable prefix. Preserve every traversal under codec budgets.
                if let Some(len) = fresh_len
                    && norito::core::unmetered_encode_root()
                    && len as u64 <= norito::core::max_archive_len()
                {
                    return Ok(len);
                }
                measure_batch(batch)
            },
            encode,
        );
        // Queue removal, expiry or publication can occur during encoding too. Recheck
        // the same original lease before returning any shared output bytes.
        if encoded.is_ok() && !self.retained_payload_is_current()? {
            self.payload_build = None;
            return Err(PublicationError::Retryable(
                "lane Queue admission retired".into(),
            ));
        }
        match encoded {
            Ok(_)
                if !cfg!(all(test, sumeragi_core_mutation = "HC269"))
                    && effective_time > self.time_source.now() =>
            {
                // Encoding may run across a local clock adjustment. Keep the completed
                // original output and withhold publication until its clock boundary returns.
                Err(PublicationError::Retryable("ClockAhead".into()))
            }
            Ok(payload) => {
                // The authenticated anchor's time is immutable (§3.2). Rejoin
                // its hash after encoding before creating signing custody, and
                // read canonical history afresh on each retry or recovery. A
                // metered caller still pays for both full history traversals.
                let build = self.payload_build.as_ref().expect("retained lane payload");
                if build.proposal_admission.is_none() {
                    if !norito::core::unmetered_encode_root() {
                        let time = self.proposal_batch_time(build.job.source())?;
                        return Ok((payload, time));
                    }
                    self.check_proposal_anchor(build.job.source())?;
                }
                Ok((payload, effective_time))
            }
            Err(error) if error.is_local_refusal() => Err(PublicationError::Retryable(format!(
                "lane payload admission: {error:?}"
            ))),
            Err(error) => Err(PublicationError::RecoveryRequired(format!(
                "lane payload encoding: {error:?}"
            ))),
        }
    }

    // A cache hit skips decoding and execution. It cannot authorize another verdict
    // after the driver loses this incarnation, even before its next shutdown poll.
    fn check_cached_anchor(&self, executed: &Executed) -> Result<(), PublicationError> {
        // SPEC: §13.4 HC1037 — the cached result retains its original anchor and charge.
        if !cfg!(all(test, sumeragi_core_mutation = "HC1037"))
            && self.anchors.admits_applied_anchor(
                &self.record,
                executed.state.anchor,
                executed.admission.anchor_hash,
            )? != Some(true)
        {
            return Err("the original cached lane anchor is unavailable".into());
        }
        Ok(())
    }

    fn parent_state(&self, block: &AvailableBody) -> Option<ChainState> {
        let parent = block.header().parent_hash;
        if parent == self.applied.block_hash && block.header().height == self.applied.height + 1 {
            return Some(self.applied.state.clone());
        }
        self.cache
            .get(&parent)
            .filter(|executed| executed.height + 1 == block.header().height)
            .map(|executed| executed.state.clone())
    }

    fn run(
        &mut self,
        block: &AvailableBody,
        block_hash: &Hash32,
        parent: &ChainState,
        certified: bool,
    ) -> Result<ExecOutcome, PublicationError> {
        if !block.admitted_to(&self.budget)
            || block.source().instance() != self.instance
            || block.source().config() != &self.config
            || !block.header().control_witness.is_empty()
        {
            return Ok(ExecOutcome::Invalid);
        }
        if !self
            .admission
            .as_ref()
            .is_some_and(|original| original.block_hash == *block_hash && original.body == *block)
        {
            self.admission = None;
            let batch = match LaneBatch::from_payload(block.payload().as_slice()) {
                Ok(batch) => batch,
                Err(error) => return admission_failure(error),
            };
            self.admission = Some(LaneAdmission {
                block_hash: *block_hash,
                body: block.clone(),
                batch,
                admitted: None,
            });
        }
        let original = self.admission.as_mut().expect("original lane admission");
        // The worker pins its committee at startup, but Global may subsequently close
        // that incarnation. Rejoin both facts after waiting, including on clock retries.
        let check_anchor = || {
            self.anchors.admits_applied_anchor(
                &self.record,
                original.batch.anchor_height,
                original.batch.anchor_hash,
            )
        };
        let mut anchor = check_anchor()?;
        if anchor.is_none()
            && self
                .anchors
                .wait_for(original.batch.anchor_height, self.anchor_wait)
        {
            anchor = check_anchor()?;
        }
        match anchor {
            Some(true) => {}
            Some(false) => {
                self.admission = None;
                return Ok(ExecOutcome::Invalid);
            }
            None => return Err("the lane block's anchor is not applied yet".into()),
        }
        if original.admitted.is_none() {
            match admit_decoded(
                &self.record,
                &*self.anchors,
                &parent.view(),
                &self.checks,
                &self.config,
                &original.batch,
                original.body.payload().as_slice().len(),
            ) {
                Ok(Some(admitted)) => original.admitted = Some(admitted),
                Ok(None) => return Err("the lane block's anchor is not applied yet".into()),
                Err(AdmissionAttemptError::Rejected(error)) => {
                    iroha_logger::debug!(lane = %self.record.lane, %error, "lane block is not admissible");
                    self.admission = None;
                    return Ok(ExecOutcome::Invalid);
                }
                Err(error) => return admission_failure(error),
            }
        }
        if !certified
            && !cfg!(all(test, sumeragi_core_mutation = "HC268"))
            && original
                .admitted
                .as_ref()
                .expect("original admitted lane")
                .effective_time
                .saturating_sub(self.time_source.now())
                > self.record.params.max_clock_drift()
        {
            return Err("ClockAhead".into());
        }
        // Reserve before consuming the retained decoded admission. A local shortage
        // leaves the same original available body and admitted batch ready to retry.
        let mut reservation = self
            .budget
            .try_reserve_bytes(ChargedShared::<LanePrepareAdmission>::allocation_layout().size())
            .map_err(|error| {
                let reason = crate::execution_attempt::ExecutionDeferred::from(error);
                PublicationError::Deferred(reason.into())
            })?;
        let shell = ChargedShared::<LanePrepareAdmission>::reserve_from(&mut reservation).map_err(
            |error| {
                let reason: crate::execution_attempt::ExecutionDeferred = match error {
                    iroha_allocation::PrepaidSharedError::Allocator { .. } => {
                        ivm::ExecutionDeferral::AllocationUnavailable.into()
                    }
                    iroha_allocation::PrepaidSharedError::Reservation(_) => {
                        ivm::ExecutionDeferral::ActiveMemoryCapacity.into()
                    }
                };
                PublicationError::Deferred(reason.into())
            },
        )?;
        let original = self
            .admission
            .take()
            .expect("original completed lane admission");
        let admitted = original.admitted.expect("original admitted lane");
        let block_time_ms = u64::try_from(admitted.effective_time.as_millis())
            .expect("authenticated lane time is bounded to u64 milliseconds");
        let result = admitted.result;
        let r = result.hash();
        let owner = shell.initialize(LanePrepareAdmission {
            anchor_hash: original.batch.anchor_hash,
            instance: self.instance,
            epoch: self.config.epoch.id,
            height: block.header().height,
            block_hash: *block_hash,
            result: r,
            block_time_ms,
            max_clock_drift_ms: self.record.params.max_clock_drift_ms(),
            time_source: self.time_source.clone(),
        });
        let admission = ExecutionAdmission::from_owner(
            owner.clone().project::<dyn PrepareAdmission>(|value| value),
        );
        let state = parent.after(result.anchor_height, result.tx_hashes);
        self.cache.insert(
            *block_hash,
            Executed {
                height: block.header().height,
                parent: block.header().parent_hash,
                result: r,
                admission: owner,
                state,
            },
        );
        Ok(ExecOutcome::Valid {
            result: r,
            admission,
        })
    }
}

/// Preserve the original refusal in both speculative and certified execution.
fn admission_failure(error: AdmissionAttemptError) -> Result<ExecOutcome, PublicationError> {
    match error {
        AdmissionAttemptError::Rejected(_) => Ok(ExecOutcome::Invalid),
        AdmissionAttemptError::ResourceDeferred(reason) => {
            Err(PublicationError::Deferred(reason.into()))
        }
        AdmissionAttemptError::Deferred(original) => Err(PublicationError::Deferred(
            crate::execution_attempt::ExecutionDeferred::from(original).into(),
        )),
    }
}

impl<A: AnchorSource, C: TransactionCheck + Send, T: LaneTransactions> LaneRecovery<A, C, T> {
    /// Borrow the exact original local refusal while this startup retains its recovery.
    /// This observation neither moves its source nor grants publication authority.
    pub(super) fn original_startup_refusal(
        &self,
    ) -> Option<&crate::execution_attempt::ExecutionDeferred> {
        self.refusal.as_ref()
    }

    /// Continue the same startup owner, preserving every completed prefix and partial read.
    ///
    /// # Errors
    /// Returns this exact job on temporary refusal or corrupt historical data. Only `WouldBlock`
    /// is retryable; the caller reports other errors instead of starting from an empty state.
    #[allow(
        clippy::result_large_err,
        reason = "retain exact lane recovery ownership"
    )]
    pub fn complete(mut self) -> Result<LaneExecutor<A, C, T>, (Self, io::Error)> {
        match self.advance() {
            Ok(()) => Ok(self.executor),
            Err(error) => {
                let error = crate::sumeragi::storage_attempt::retained_io(error, &mut self.refusal);
                Err((self, error))
            }
        }
    }
    fn advance(&mut self) -> Result<(), Attempt<io::Error>> {
        while self.next <= self.tip {
            if self.pending.is_none() {
                let entry = self.store.entry(self.next)?.ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "committed lane entry missing")
                })?;
                let source = self
                    .store
                    .availability_source(self.next, entry.commit_qc.block_hash)?
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::WouldBlock,
                            "lane recovery authority unresolved",
                        )
                    })?;
                if source.config() != &self.executor.config {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "lane recovery authority differs from activated incarnation",
                    )
                    .into());
                }
                let job = StoredAcquisition::begin(&*self.store, source).map_err(recovery_error)?;
                self.pending = Some(RecoveryRead::Acquiring(entry.commit_qc, job));
            }
            if let Some(RecoveryRead::Acquiring(_, job)) = self.pending.as_mut() {
                let progress = job
                    .poll(&self.executor.budget, &*self.crypto)
                    .map_err(recovery_error)?;
                match progress {
                    StoredProgress::Pending(error) => {
                        return Err(crate::sumeragi::storage_attempt::byte(error));
                    }
                    StoredProgress::Absent => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "committed lane body missing",
                        )
                        .into());
                    }
                    StoredProgress::Available(body) => {
                        let Some(RecoveryRead::Acquiring(qc, _)) = self.pending.take() else {
                            unreachable!("retained original lane restoration");
                        };
                        self.pending = Some(RecoveryRead::Decoding(qc, body));
                    }
                }
            }
            let Some(RecoveryRead::Decoding(qc, body)) = self.pending.as_ref() else {
                unreachable!("original authenticated body remains owned through decode");
            };
            let payload = body.payload().as_slice();
            let (anchor, hashes) = match LaneFrameFormat::at(self.cut, self.next) {
                LaneFrameFormat::Original => {
                    let batch = OriginalBatch::read(payload, &self.executor.config, qc.result)?;
                    (batch.anchor_height, batch.tx_hashes)
                }
                LaneFrameFormat::Current => match LaneBatch::from_payload(payload) {
                    Ok(batch) => (
                        batch.anchor_height,
                        batch
                            .transactions
                            .iter()
                            .map(TransactionEntrypoint::hash)
                            .collect(),
                    ),
                    Err(AdmissionAttemptError::Deferred(original)) => {
                        if cfg!(all(test, sumeragi_core_mutation = "HC432")) {
                            return Err(io::Error::from(io::ErrorKind::WouldBlock).into());
                        }
                        return Err(Attempt::Deferred(original.into()));
                    }
                    Err(AdmissionAttemptError::ResourceDeferred(reason)) => {
                        return Err(Attempt::Deferred(reason));
                    }
                    Err(AdmissionAttemptError::Rejected(error)) => {
                        return Err(io::Error::new(io::ErrorKind::InvalidData, error).into());
                    }
                },
            };
            self.executor.applied.state = self.executor.applied.state.after(anchor, hashes);
            self.executor.applied.block_hash = qc.block_hash;
            self.executor.applied.result = qc.result;
            self.pending = None;
            self.next = self.next.checked_add(1).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "lane height overflow")
            })?;
        }
        Ok(())
    }
}
fn recovery_error(error: crate::sumeragi::driver::acquisition::StoredError) -> Attempt<io::Error> {
    use crate::sumeragi::driver::acquisition::StoredError;
    match error {
        StoredError::Read(error) => error.into_attempt(),
        StoredError::Restoration(error) => crate::sumeragi::storage_attempt::restoration(error),
        error => io::Error::new(
            io::ErrorKind::InvalidData,
            format!("lane recovery: {error:?}"),
        )
        .into(),
    }
}

impl<A: AnchorSource, C: TransactionCheck + Send, T: LaneTransactions> Executor
    for LaneExecutor<A, C, T>
{
    fn build_control_witness(
        &mut self,
        _: &iroha_sumeragi::api::ControlWitnessContext,
    ) -> Result<iroha_sumeragi::types::ControlWitness, PublicationError> {
        // Lane validity requires EMPTY; no global control producer exists in this instance.
        Ok(iroha_sumeragi::types::ControlWitness::empty())
    }

    fn drive_control(
        &mut self,
        _: &iroha_sumeragi::api::ApplicationControlContext,
    ) -> Result<Option<iroha_sumeragi::message::ApplicationControl>, PublicationError> {
        Ok(None)
    }

    fn receive_application_control(
        &mut self,
        _: &iroha_sumeragi::types::PublicKey,
        _: &iroha_sumeragi::message::ApplicationControl,
    ) -> Result<(), PublicationError> {
        // Discard unsolicited sideframes. They cannot create state or authorize lane work.
        Ok(())
    }

    fn execute(
        &mut self,
        block: &AvailableBody,
        block_hash: &Hash32,
        certified: bool,
    ) -> Result<Option<ExecOutcome>, PublicationError> {
        if !block.admitted_to(&self.budget)
            || block.source().instance() != self.instance
            || block.source().config() != &self.config
        {
            return Ok(Some(ExecOutcome::Invalid));
        }
        if let Some(executed) = self.cache.get(block_hash) {
            self.check_cached_anchor(executed)?;
            return Ok(Some(ExecOutcome::Valid {
                result: executed.result,
                admission: ExecutionAdmission::from_owner(
                    executed
                        .admission
                        .clone()
                        .project::<dyn PrepareAdmission>(|owner| owner),
                ),
            }));
        }
        let Some(parent) = self.parent_state(block) else {
            return Ok(None);
        };
        self.run(block, block_hash, &parent, certified).map(Some)
    }

    fn discard(&mut self, height: u64, keep: &[Hash32]) {
        if self.proposal_recovery.as_ref().is_some_and(|original| {
            original.body.header().height == height
                && !keep.contains(&original.body.hash(&*self.crypto))
        }) {
            self.proposal_recovery = None;
        }
        if self.admission.as_ref().is_some_and(|original| {
            original.body.header().height == height && !keep.contains(&original.block_hash)
        }) {
            self.admission = None;
        }
        self.cache
            .retain(|hash, executed| executed.height != height || keep.contains(hash));
    }

    fn prepare(
        &mut self,
        block: &AvailableBody,
        commit_qc: &Qc,
    ) -> Result<Option<Hash32>, PublicationError> {
        if !block.admitted_to(&self.budget)
            || block.source().instance() != self.instance
            || block.source().config() != &self.config
        {
            return Err(PublicationError::RecoveryRequired(
                "lane publication changed its original custody authority".into(),
            ));
        }
        let hash = commit_qc.block_hash;
        if let Some(executed) = self.cache.get(&hash)
            && executed.parent == self.applied.block_hash
        {
            self.check_cached_anchor(executed)?;
            return Ok((executed.result == commit_qc.result).then_some(executed.result));
        }
        let Some(parent) = self.parent_state(block) else {
            return Err(PublicationError::Retryable(
                "the committed lane block's parent is not applied".into(),
            ));
        };
        match self.run(block, &hash, &parent, true)? {
            ExecOutcome::Valid { result, .. } => Ok((result == commit_qc.result).then_some(result)),
            ExecOutcome::Invalid | ExecOutcome::Cancelled => Ok(None),
            ExecOutcome::Failed(reason) => Err(PublicationError::Retryable(reason)),
        }
    }

    fn commit(
        &mut self,
        block: &AvailableBody,
        commit_qc: &Qc,
    ) -> Result<AppliedConfig, PublicationError> {
        if !block.admitted_to(&self.budget)
            || block.source().instance() != self.instance
            || block.source().config() != &self.config
        {
            return Err(PublicationError::RecoveryRequired(
                "lane apply changed its original custody authority".into(),
            ));
        }
        let executed = self.cache.remove(&commit_qc.block_hash).ok_or_else(|| {
            PublicationError::Retryable("the committed lane block is not prepared".into())
        })?;
        self.applied = Applied {
            height: block.header().height,
            block_hash: commit_qc.block_hash,
            result: commit_qc.result,
            state: executed.state,
        };
        self.proposal_recovery = None;
        let height = self.applied.height;
        // A worker may never lead again. Release its completed builder now, even
        // when another view won. In-flight signers retain their own charged share.
        if !cfg!(all(test, sumeragi_core_mutation = "HC878"))
            && self
                .payload_build
                .as_ref()
                .is_some_and(|build| build.height <= height)
        {
            self.payload_build = None;
        }
        self.cache.retain(|_, executed| executed.height > height);
        Ok(AppliedConfig::Continuation {
            after_next: ConfigSlot::Ready(self.config.clone()),
        })
    }

    fn build(
        &mut self,
        height: u64,
        view: u64,
        max_bytes: u32,
        _exec_budget_ms: u32,
    ) -> Result<Option<BuiltPayload>, PublicationError> {
        if self
            .payload_build
            .as_ref()
            .is_some_and(|p| p.height == height && p.view == view && p.max_bytes == max_bytes)
            && self.retained_payload_is_current()?
        {
            return self.finish_built_payload(None).map(Some);
        }
        self.payload_build = None;
        let Some(transactions) = self.transactions.as_ref() else {
            return Ok(None);
        };
        // Only fresh work waits for Global. Retained builds above and certified
        // replay never need a second place in the merge rotation.
        let Some((anchor_height, anchor_hash)) = self.anchors.proposal_tip(&self.record, height)?
        else {
            return Ok(None);
        };
        // SPEC: §13.4 HC1108 — the proposer waits for the first block it may anchor at. An
        // empty answer would not be asked again: work that is already queued sends no signal.
        if anchor_height < self.anchors.first_anchor()
            && !cfg!(all(test, sumeragi_core_mutation = "HC1108"))
        {
            return Err(PublicationError::Retryable(
                "lane proposals wait for the first global block in the current encoding".into(),
            ));
        }
        if !self.record.admits_anchor(anchor_height) || anchor_height < self.applied.state.anchor {
            return Ok(None);
        }
        // Skip what the lane still carries: recent blocks the global chain may merge fresh, and
        // executed, uncommitted blocks.
        let chain_view = self.applied.state.view();
        let mut skip = chain_view
            .recent
            .keys()
            .filter(|hash| chain_view.repeats(hash, anchor_height, self.record.anchor_freshness))
            .copied()
            .collect::<BTreeSet<_>>();
        for executed in self.cache.values() {
            if let Some((_, hashes)) = executed.state.window.back() {
                skip.extend(hashes.iter().copied());
            }
        }
        // Leave room for the batch framing; the data model owns the reserve so queue
        // admission and SDK preflight use the same value.
        let budget = usize::try_from(max_bytes)
            .unwrap_or(usize::MAX)
            .saturating_sub(
                iroha_data_model::parameter::system::LANE_BATCH_FRAMING_RESERVE_BYTES as usize,
            );
        // The batch merges after the anchor: route as of the next global height.
        let (selected, mut lease) = match transactions.candidates(
            anchor_height.saturating_add(1),
            budget,
            &skip,
            &self.budget,
        ) {
            Ok(selected) => selected,
            Err(LaneSelectionError::Deferred(reason)) => {
                return Err(PublicationError::Deferred(reason.into()));
            }
            Err(LaneSelectionError::ClockAhead) => {
                if cfg!(all(test, sumeragi_core_mutation = "HC264")) {
                    return Ok(None);
                }
                return Err(PublicationError::Retryable("ClockAhead".into()));
            }
            Err(LaneSelectionError::Changed) => {
                return Err(PublicationError::Retryable(
                    "lane Queue admission changed".into(),
                ));
            }
            Err(LaneSelectionError::Publication(error)) => {
                return Err(error);
            }
        };
        if selected.is_empty() {
            #[cfg(test)]
            transactions.empty_payload_answer();
            return Ok(None);
        }
        // Canonical framing is part of the payload limit. Trim the selected source before
        // creating its retained encoding job; allocator refusal never changes selection.
        let mut batch = LaneBatch {
            anchor_height,
            anchor_hash,
            transactions: selected,
        };
        let length = loop {
            let length = measure_batch(&batch).map_err(|error| {
                PublicationError::RecoveryRequired(format!("lane payload length: {error}"))
            })?;
            if length <= max_bytes as usize {
                break length;
            }
            batch.transactions.pop();
            if batch.transactions.is_empty() {
                return Ok(None);
            }
        };
        transactions.retain_prefix(&mut lease, batch.transactions.len());
        self.payload_build = Some(LanePayloadBuild {
            height,
            view,
            max_bytes,
            job: PayloadBuild::new(batch, self.budget.clone(), max_bytes as usize),
            lease: LaneLeaseStorage::Selected(lease),
            proposal_admission: None,
        });
        self.finish_built_payload(Some(length)).map(Some)
    }

    fn recover_proposal_admission(
        &mut self,
        body: &AvailableBody,
    ) -> Result<ProposalAdmission, PublicationError> {
        self.recover_original_proposal_admission(body)
    }

    fn reject(&mut self, height: u64, view: u64, block_hash: &Hash32) {
        iroha_logger::debug!(
            lane = %self.record.lane,
            height,
            view,
            block = %hex::encode(block_hash.0),
            "a lane block was not admissible"
        );
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use iroha_crypto::{Algorithm, Hash, KeyPair};
    use iroha_data_model::{
        NetworkId,
        account::AccountId,
        isi::{InstructionBox, Log},
        parameter::system::SumeragiParameters,
        sumeragi_lanes::{SumeragiLaneFrontier, SumeragiLaneMember},
        transaction::{FeePaymentIntent, SignedTransaction, TransactionBuilder},
    };
    use iroha_model_base::{
        peer::PeerId,
        topology::{DataSpaceId, LaneId},
    };
    use iroha_sumeragi::{
        availability::{AvailabilitySource, PayloadAuthoring},
        message::{BlockHeader as CoreHeader, VoteKind},
        preimage::payload_hash,
        types::{AggregateSignature, Bitmap, SIGNATURE_LEN},
    };
    use parking_lot::Mutex;

    use super::*;
    use crate::sumeragi::{
        body_read::{BodyReadError, BodyReadJob, BodyReader},
        crypto::{BlsCrypto, KeyPairSigner},
        lanes::lane_height_config,
    };

    fn anchor_hash(height: u64) -> HashOf<BlockHeader> {
        HashOf::from_untyped_unchecked(Hash::prehashed([u8::try_from(height).unwrap(); 32]))
    }

    thread_local! {
        pub(super) static BATCH_MEASUREMENTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        static ANCHOR_TIME_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// The global chain: applied up to `applied`.
    pub(super) struct Global {
        pub(super) applied: AtomicU64,
    }

    impl AnchorView for Global {
        fn applied_hash(&self, height: u64) -> Option<HashOf<BlockHeader>> {
            (height <= self.applied.load(Ordering::SeqCst)).then(|| anchor_hash(height))
        }
        fn creation_time_ms(&self, height: u64) -> Result<Option<u64>, Attempt<io::Error>> {
            ANCHOR_TIME_READS.set(ANCHOR_TIME_READS.get() + 1);
            Ok((height <= self.applied.load(Ordering::SeqCst)).then_some(height * 1000))
        }
    }

    impl AnchorSource for Global {
        fn admits_applied_anchor(
            &self,
            record: &SumeragiLaneRecord,
            height: u64,
            expected: HashOf<BlockHeader>,
        ) -> Result<Option<bool>, PublicationError> {
            Ok(self
                .applied_hash(height)
                .map(|hash| hash == expected && record.admits_anchor(height)))
        }

        fn wait_for(&self, height: u64, _timeout: Duration) -> bool {
            height <= self.applied.load(Ordering::SeqCst)
        }
        fn proposal_tip(
            &self,
            _: &SumeragiLaneRecord,
            _: u64,
        ) -> Result<Option<(u64, HashOf<BlockHeader>)>, PublicationError> {
            let height = self.applied.load(Ordering::SeqCst);
            Ok(Some((height, anchor_hash(height))))
        }
    }

    pub(super) struct Accept;
    impl TransactionCheck for Accept {
        fn check(
            &self,
            _tx: &TransactionEntrypoint,
            _time: u64,
        ) -> Result<(), crate::execution_attempt::ExecutionAttemptError<String>> {
            Ok(())
        }
    }

    struct Queue(Mutex<Vec<SignedTransaction>>);
    impl LaneTransactions for Queue {
        type Lease = ();

        fn candidates(
            &self,
            _height: u64,
            _max_bytes: usize,
            skip: &BTreeSet<HashOf<TransactionEntrypoint>>,
            _: &iroha_allocation::AllocationBudget,
        ) -> Result<
            (Vec<TransactionEntrypoint>, Self::Lease),
            crate::sumeragi::lanes::executor::LaneSelectionError,
        > {
            Ok((
                self.0
                    .lock()
                    .iter()
                    .filter(|tx| !skip.contains(&tx.hash_as_entrypoint()))
                    .cloned()
                    .map(TransactionEntrypoint::External)
                    .collect(),
                (),
            ))
        }

        fn retain_prefix(&self, (): &mut Self::Lease, _: usize) {}
        fn lease_is_current(
            &self,
            (): &Self::Lease,
            _: &iroha_allocation::AllocationBudget,
        ) -> Result<bool, crate::sumeragi::driver::traits::PublicationError> {
            Ok(true)
        }
    }

    struct NoStore;
    impl BodyReader for NoStore {
        fn begin_read(&self, _: AvailabilitySource) -> Result<Box<dyn BodyReadJob>, BodyReadError> {
            panic!("the empty committed store must never be read during height-zero recovery");
        }
    }
    impl BlockStore for NoStore {
        fn retired_publication(
            self: std::sync::Arc<Self>,
        ) -> Option<std::sync::Arc<dyn crate::sumeragi::driver::traits::RetiredPublication>>
        {
            None
        }
        fn committed_body(
            &self,
            _: u64,
        ) -> Result<Option<(AvailableBody, Qc)>, Attempt<io::Error>> {
            Ok(None)
        }
        fn height(&self) -> u64 {
            0
        }
        fn lane_cut_tip(&self) -> Option<crate::sumeragi::lanes::original::LaneCutTip> {
            None
        }
        fn entry(
            &self,
            _height: u64,
        ) -> Result<Option<iroha_sumeragi::message::SyncEntry>, Attempt<io::Error>> {
            Ok(None)
        }
        fn availability_source(
            &self,
            _: u64,
            _: Hash32,
        ) -> Result<Option<AvailabilitySource>, Attempt<io::Error>> {
            Ok(None)
        }
        fn append(&self, _block: &AvailableBody, _qc: &Qc) -> Result<(), Attempt<io::Error>> {
            Ok(())
        }
    }

    fn member(seed: u8) -> SumeragiLaneMember {
        let pair = KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal);
        SumeragiLaneMember {
            peer: PeerId::new(pair.public_key().clone()),
            pop: iroha_crypto::bls_normal_pop_prove(pair.private_key()).expect("pop"),
        }
    }

    fn record() -> SumeragiLaneRecord {
        SumeragiLaneRecord {
            da_layout: iroha_sumeragi::availability::recommended_data_availability_layout(),
            lane: LaneId::new(16),
            dataspace: DataSpaceId::new(0),
            incarnation: [4; 32],
            params: SumeragiParameters::default(),
            committee: vec![member(1)],
            created_at: 1,
            active_from: 3,
            closing: None,
            anchor_freshness: 16,
            merged: SumeragiLaneFrontier::default(),
            merged_at: 3,
            rescued: 0,
        }
    }

    fn tx(seed: u8) -> SignedTransaction {
        tx_at(seed, 1_000)
    }

    fn tx_at(seed: u8, created_ms: u64) -> SignedTransaction {
        let pair = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
        let mut builder = TransactionBuilder::new(
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"lane"))),
            AccountId::new(pair.public_key().clone()),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([InstructionBox::from(Log::new(
            iroha_data_model::Level::INFO,
            format!("{seed}"),
        ))]);
        builder.set_creation_time(Duration::from_millis(created_ms));
        builder.sign(pair.private_key())
    }

    fn funded(lane: &LaneExecutor<Global, Accept, Queue>, bytes: Vec<u8>) -> PayloadBytes {
        let mut payload = PayloadBytes::from_untrusted(bytes).expect("nonempty fixture work");
        payload.admit(&lane.budget).expect("original fixture pool");
        payload
    }

    fn authored<T: LaneTransactions>(
        lane: &LaneExecutor<Global, Accept, T>,
        header: CoreHeader,
        payload: PayloadBytes,
    ) -> AvailableBody {
        let pair = KeyPair::from_seed(vec![1; 32], Algorithm::BlsNormal);
        let signer = KeyPairSigner::new(&pair).expect("actual lane signer");
        PayloadAuthoring::new(header, payload)
            .complete(
                lane.instance,
                &lane.config,
                &lane.budget,
                &BlsCrypto::new(),
                &signer,
            )
            .unwrap_or_else(|_| panic!("actual original signed lane availability"))
            .body
    }

    pub(super) fn block<T: LaneTransactions>(
        lane: &LaneExecutor<Global, Accept, T>,
        height: u64,
        parent: Hash32,
        payload: PayloadBytes,
    ) -> AvailableBody {
        let header = CoreHeader {
            instance: lane.instance,
            epoch: lane.config.epoch.id,
            height,
            origin_view: 0,
            parent_hash: parent,
            parent_result: if parent == lane.applied.block_hash {
                lane.applied.result
            } else {
                lane.cache
                    .get(&parent)
                    .map_or(Hash32::ZERO, |original| original.result)
            },
            payload_hash: payload_hash(&BlsCrypto::new(), payload.as_slice()),
            availability_digest: Hash32::ZERO,
            payload_len: u32::try_from(payload.as_slice().len()).unwrap(),
            proposer: 0,
            skipped_leaders: Vec::new(),
            control_witness: iroha_sumeragi::types::ControlWitness::default(),
        };
        authored(lane, header, payload)
    }

    fn qc(block: &AvailableBody, result: Hash32) -> Qc {
        Qc {
            kind: VoteKind::Commit,
            instance: block.header().instance,
            epoch: block.header().epoch,
            height: block.header().height,
            view: 0,
            block_hash: block.header().hash(&BlsCrypto::new()),
            result,
            signers: Bitmap::from_indices(1, [0]).unwrap(),
            agg_sig: AggregateSignature([0; SIGNATURE_LEN]),
        }
    }

    fn executor(
        global: &Arc<Global>,
        queue: Option<Arc<Queue>>,
    ) -> LaneExecutor<Global, Accept, Queue> {
        executor_with(global, queue)
    }

    fn executor_with<T: LaneTransactions>(
        global: &Arc<Global>,
        queue: Option<Arc<T>>,
    ) -> LaneExecutor<Global, Accept, T> {
        executor_with_clock(
            global,
            queue,
            iroha_primitives::time::TimeSource::new_system(),
        )
    }

    pub(super) fn executor_with_clock<T: LaneTransactions>(
        global: &Arc<Global>,
        queue: Option<Arc<T>>,
        time_source: iroha_primitives::time::TimeSource,
    ) -> LaneExecutor<Global, Accept, T> {
        let record = record();
        let config = lane_height_config(&record).expect("config");
        LaneExecutor::begin_recover(
            (record, config, Hash32([1; 32])),
            (Arc::clone(global), Accept, queue),
            Hash32::ZERO,
            Arc::new(NoStore),
            Arc::new(BlsCrypto::new()),
            AllocationBudget::new(1 << 20),
            time_source,
        )
        .complete()
        .unwrap_or_else(|_| panic!("empty lane store recovery"))
    }

    #[test]
    fn lane_effective_timestamp_saturates_native_milliseconds() {
        for (created, expected) in [(0, 1), (1, 2), (u64::MAX, u64::MAX)] {
            let batch = LaneBatch {
                anchor_height: 5,
                anchor_hash: anchor_hash(5),
                transactions: vec![TransactionEntrypoint::External(tx_at(25, created))],
            };
            assert_eq!(batch.effective_time(0), Duration::from_millis(expected));
            assert_eq!(
                batch.effective_time(u64::MAX),
                Duration::from_millis(u64::MAX)
            );
        }
    }

    #[test]
    fn lane_authoring_measures_once_and_rechecks_history_on_each_lend() {
        let global = Arc::new(Global {
            applied: AtomicU64::new(5),
        });
        let input = tx(24);
        let expected = LaneBatch {
            anchor_height: 5,
            anchor_hash: anchor_hash(5),
            transactions: vec![TransactionEntrypoint::External(input.clone())],
        }
        .to_payload();
        let queue = Arc::new(Queue(Mutex::new(vec![input])));
        let mut lane = executor(&global, Some(queue));
        BATCH_MEASUREMENTS.set(0);
        ANCHOR_TIME_READS.set(0);
        let built = lane.build(1, 0, 1 << 20, 100).unwrap().unwrap();
        assert_eq!(built.payload.as_slice(), expected.as_slice());
        assert_eq!(
            (BATCH_MEASUREMENTS.take(), ANCHOR_TIME_READS.take()),
            (1, 1),
            "one packing count and one authenticated clock read"
        );
        let held = lane.budget.reserved_bytes();
        let retry = lane.build(1, 0, 1 << 20, 100).unwrap().unwrap();
        assert_eq!(BATCH_MEASUREMENTS.take(), 0, "completed bytes stay funded");
        assert_eq!(
            ANCHOR_TIME_READS.take(),
            1,
            "retry authenticates the anchor"
        );
        assert_eq!(retry.admission, built.admission);
        assert!(std::ptr::eq(
            retry.payload.as_slice(),
            built.payload.as_slice()
        ));
        assert_eq!(lane.budget.reserved_bytes(), held);

        // The metered path still pays for both traversals before publication.
        let metered =
            norito::with_decode_limits_scope(norito::canonical_decode_limits(1 << 20), || {
                lane.build(1, 1, 1 << 20, 100).unwrap().unwrap()
            });
        assert_eq!(metered.payload.as_slice(), expected.as_slice());
        assert_eq!(BATCH_MEASUREMENTS.take(), 2);
        assert_eq!(ANCHOR_TIME_READS.take(), 2);
        drop((built, retry, metered));
        lane.payload_build = None;
        assert_eq!(lane.budget.reserved_bytes(), 0);
    }

    #[test]
    fn lane_authoring_rechecks_the_original_anchor_after_encoding_and_refusal() {
        let global = Arc::new(Global {
            applied: AtomicU64::new(5),
        });
        let queue = Arc::new(Queue(Mutex::new(vec![tx(24)])));
        let mut lane = executor(&global, Some(queue));
        lane.budget.set_limit_bytes(0);
        BATCH_MEASUREMENTS.set(0);
        ANCHOR_TIME_READS.set(0);
        assert!(matches!(
            lane.build(1, 0, 1 << 20, 100),
            Err(PublicationError::Retryable(_))
        ));
        assert_eq!(BATCH_MEASUREMENTS.take(), 1);
        assert_eq!(ANCHOR_TIME_READS.take(), 1);
        lane.budget.set_limit_bytes(1 << 20);
        let refused = lane.finish_payload_with_encoder(None, |batch, mut writer| {
            norito::codec::encode_adaptive_into(batch, &mut writer)?;
            global.applied.store(4, Ordering::SeqCst);
            Ok(())
        });
        assert!(matches!(refused, Err(PublicationError::Retryable(_))));
        assert_eq!(
            BATCH_MEASUREMENTS.take(),
            1,
            "no length hint across a refusal"
        );
        assert_eq!(ANCHOR_TIME_READS.take(), 1);
        let retained = lane.payload_build.as_ref().unwrap();
        assert!(retained.job.is_completed());
        assert!(retained.proposal_admission.is_none());
        global.applied.store(5, Ordering::SeqCst);
        let built = lane.build(1, 0, 1 << 20, 100).unwrap().unwrap();
        assert_eq!(ANCHOR_TIME_READS.take(), 1);
        assert_eq!(BATCH_MEASUREMENTS.take(), 0);
        assert!(
            lane.payload_build
                .as_ref()
                .unwrap()
                .job
                .owns_output(&built.payload)
        );
    }

    #[test]
    fn lane_builder_effective_clock_retains_original_payload_across_clock_rewind() {
        for created_ms in [1_000, 6_500] {
            let global = Arc::new(Global {
                applied: AtomicU64::new(5),
            });
            let transaction = tx_at(24, created_ms);
            let effective = Duration::from_millis(5_000.max(created_ms + 1));
            let (clock, time) = iroha_primitives::time::TimeSource::new_mock(
                effective
                    .checked_sub(Duration::from_millis(1))
                    .expect("fixture time has the original one-millisecond predecessor"),
            );
            let queue = Arc::new(Queue(Mutex::new(vec![transaction.clone()])));
            let mut lane = executor_with_clock(&global, Some(queue.clone()), time);
            assert!(
                matches!(lane.build(1, 0, 1 << 20, 1_000),
                Err(PublicationError::Retryable(reason)) if reason == "ClockAhead"),
                "lane builder must retain its original effective timestamp before publication"
            );
            let source = lane
                .payload_build
                .as_ref()
                .unwrap()
                .job
                .source()
                .transactions
                .as_ptr();
            assert!(lane.cache.is_empty());
            assert_eq!(queue.0.lock().len(), 1);
            clock.set(effective);
            assert!(
                matches!(lane.finish_payload_with_encoder(None, |batch, mut writer| {
                norito::codec::encode_adaptive_into(batch, &mut writer)?;
                clock.rewind(Duration::from_millis(1));
                Ok(())
            }), Err(PublicationError::Retryable(reason)) if reason == "ClockAhead"),
                "lane encoding must recheck its clock before lending completed bytes"
            );
            assert!(lane.payload_build.as_ref().unwrap().job.is_completed());
            clock.set(effective);
            let payload = lane.build(1, 0, 1 << 20, 1_000).unwrap().unwrap().payload;
            assert_eq!(
                LaneBatch::from_payload(payload.as_slice())
                    .unwrap()
                    .transactions,
                vec![TransactionEntrypoint::External(transaction)]
            );
            let original = payload.as_slice().as_ptr();
            clock.rewind(Duration::from_millis(1));
            assert!(
                matches!(lane.build(1, 0, 1 << 20, 1_000), Err(PublicationError::Retryable(reason)) if reason == "ClockAhead")
            );
            assert_eq!(
                lane.payload_build
                    .as_ref()
                    .unwrap()
                    .job
                    .source()
                    .transactions
                    .as_ptr(),
                source
            );
            assert!(lane.payload_build.as_ref().unwrap().job.is_completed());
            clock.set(effective);
            assert_eq!(
                lane.build(1, 0, 1 << 20, 1_000)
                    .unwrap()
                    .unwrap()
                    .payload
                    .as_slice()
                    .as_ptr(),
                original
            );
            assert_eq!(queue.0.lock().len(), 1);
        }
    }

    #[test]
    fn lane_first_proposal_retains_timestamp_admission_through_authoring_and_recovery() {
        use iroha_sumeragi::{crypto::SigningError, testing::proposal_signing_request};

        let global = Arc::new(Global {
            applied: AtomicU64::new(5),
        });
        let (clock, time) =
            iroha_primitives::time::TimeSource::new_mock(Duration::from_millis(5_000));
        let queue = Arc::new(Queue(Mutex::new(vec![tx_at(24, 1_000)])));
        let mut lane = executor_with_clock(&global, Some(queue), time);
        let built = lane.build(1, 0, 1 << 20, 1_000).unwrap().unwrap();
        let retry = lane.build(1, 0, 1 << 20, 1_000).unwrap().unwrap();
        assert_eq!(
            retry.admission, built.admission,
            "original paid proposal admission must survive cached build retries"
        );
        let body = block(&lane, 1, lane.applied.block_hash, built.payload);
        let hash = body.hash(&BlsCrypto::new());
        let request = proposal_signing_request(&body, hash, 0, Hash32::ZERO, false);
        clock.rewind(Duration::from_millis(1));
        assert!(
            matches!(
                built.admission.check(&request),
                Err(SigningError::ClockAhead {
                    max_clock_drift_ms: 0,
                    ..
                })
            ),
            "lane first proposal must retain its original timestamp through authoring"
        );
        let restored = lane.recover_proposal_admission(&body).unwrap();
        assert_eq!(
            restored,
            lane.recover_proposal_admission(&body).unwrap(),
            "lane recovery must retain the original paid admission owner"
        );
        assert!(matches!(
            restored.check(&request),
            Err(SigningError::ClockAhead { .. })
        ));
        let certified = proposal_signing_request(&body, hash, 0, Hash32::ZERO, true);
        assert_eq!(restored.check(&certified), Ok(()));
        let different = proposal_signing_request(&body, Hash32([91; 32]), 0, Hash32::ZERO, true);
        assert_eq!(restored.check(&different), Err(SigningError::InvalidInput));
        clock.advance(Duration::from_millis(1));
        assert_eq!(built.admission.check(&request), Ok(()));
        assert_eq!(restored.check(&request), Ok(()));
        lane.discard(1, &[]);
        assert!(lane.proposal_recovery.is_none());
    }

    #[test]
    fn future_only_lane_work_retries_without_an_empty_answer_or_new_traffic() {
        struct FutureQueue {
            time: iroha_primitives::time::TimeSource,
            due: Duration,
            transaction: SignedTransaction,
            empty: AtomicU64,
        }
        impl LaneTransactions for FutureQueue {
            type Lease = ();

            fn empty_payload_answer(&self) {
                self.empty.fetch_add(1, Ordering::SeqCst);
            }
            fn candidates(
                &self,
                _: u64,
                _: usize,
                _: &BTreeSet<HashOf<TransactionEntrypoint>>,
                _: &iroha_allocation::AllocationBudget,
            ) -> Result<(Vec<TransactionEntrypoint>, Self::Lease), LaneSelectionError> {
                if self.time.now() < self.due {
                    Err(LaneSelectionError::ClockAhead)
                } else {
                    Ok((
                        vec![TransactionEntrypoint::External(self.transaction.clone())],
                        (),
                    ))
                }
            }

            fn retain_prefix(&self, (): &mut Self::Lease, _: usize) {}
            fn lease_is_current(
                &self,
                (): &Self::Lease,
                _: &iroha_allocation::AllocationBudget,
            ) -> Result<bool, crate::sumeragi::driver::traits::PublicationError> {
                Ok(true)
            }
        }
        let global = Arc::new(Global {
            applied: AtomicU64::new(5),
        });
        let (clock, time) = iroha_primitives::time::TimeSource::new_mock(Duration::ZERO);
        let source = Arc::new(FutureQueue {
            time,
            due: Duration::from_millis(1),
            transaction: tx(23),
            empty: AtomicU64::new(0),
        });
        let original = source.transaction.hash_as_entrypoint();
        let mut lane = executor_with(&global, Some(source.clone()));
        assert!(
            matches!(
                lane.build(1, 0, 1 << 20, 1_000),
                Err(PublicationError::Retryable(reason)) if reason == "ClockAhead"
            ),
            "future-only lane work must retry instead of reporting an empty payload"
        );
        assert_eq!(source.empty.load(Ordering::SeqCst), 0);
        clock.advance(Duration::from_millis(1));
        let payload = lane
            .build(1, 0, 1 << 20, 1_000)
            .unwrap()
            .expect("same queued work wakes on retry")
            .payload;
        let batch = LaneBatch::from_payload(payload.as_slice()).unwrap();
        assert_eq!(batch.transactions.len(), 1);
        assert_eq!(batch.transactions[0].hash(), original);
        assert_eq!(source.empty.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn lanes_discard_global_control_and_refuse_control_bearing_admission() {
        use iroha_sumeragi::{
            api::{ApplicationControlContext, ControlWitnessContext},
            message::ApplicationControl,
            types::{ControlWitness, PublicKey},
        };
        let global = Arc::new(Global {
            applied: AtomicU64::new(5),
        });
        let queue = Arc::new(Queue(Mutex::new(vec![tx(1)])));
        let mut lane = executor(&global, Some(queue));
        let context = ApplicationControlContext {
            instance: Hash32([1; 32]),
            epoch: lane.config.epoch.id,
            height: 1,
            parent_hash: lane.applied.block_hash,
            parent_result: Hash32([0; 32]),
        };
        let witness = ControlWitnessContext {
            height: context.height,
            view: 0,
            epoch: context.epoch,
            parent_hash: context.parent_hash,
            parent_result: context.parent_result,
        };
        assert_eq!(
            lane.build_control_witness(&witness).unwrap(),
            ControlWitness::empty()
        );
        assert!(lane.drive_control(&context).unwrap().is_none());
        let control = ControlWitness::try_from_slice(b"unsolicited global control").unwrap();
        let sender = PublicKey::new(
            record().committee[0]
                .peer
                .public_key()
                .to_bytes()
                .1
                .to_vec(),
        )
        .unwrap();
        assert!(
            lane.receive_application_control(
                &sender,
                &ApplicationControl {
                    context,
                    bytes: control
                }
            )
            .is_ok()
        );
        assert!(lane.cache.is_empty());
        assert_eq!(lane.applied.height, 0);
        let payload = lane.build(1, 0, 1 << 20, 100).unwrap().unwrap().payload;
        let valid = block(&lane, 1, lane.applied.block_hash, payload);
        let mut header = valid.header().clone();
        header.control_witness = control;
        let foreign = authored(&lane, header, valid.payload().clone());
        let foreign_hash = foreign.hash(&BlsCrypto::new());
        assert_eq!(
            lane.execute(&foreign, &foreign_hash, false).unwrap(),
            Some(ExecOutcome::Invalid)
        );
        assert_eq!(
            lane.prepare(&foreign, &qc(&foreign, Hash32([0; 32])))
                .unwrap(),
            None
        );
        assert!(lane.cache.is_empty());
        assert!(matches!(
            lane.execute(&valid, &valid.hash(&BlsCrypto::new()), false),
            Ok(Some(ExecOutcome::Valid { .. }))
        ));
    }

    #[test]
    fn builds_executes_commits_and_deduplicates() {
        let global = Arc::new(Global {
            applied: AtomicU64::new(5),
        });
        let first = tx(1);
        let queue = Arc::new(Queue(Mutex::new(vec![first.clone()])));
        let mut lane = executor(&global, Some(Arc::clone(&queue)));
        let payload = lane.build(1, 0, 1 << 20, 100).unwrap();
        let BuiltPayload { payload, admission } = payload.expect("selected transaction work");

        let batch = LaneBatch::from_payload(payload.as_slice()).expect("batch");
        assert_eq!(batch.anchor_height, 5);
        assert_eq!(
            batch.transactions,
            vec![TransactionEntrypoint::External(first.clone())]
        );
        let b1 = block(&lane, 1, Hash32::ZERO, payload);
        let h1 = b1.hash(&BlsCrypto::new());
        assert!(matches!(
            lane.commit(&b1, &qc(&b1, Hash32::ZERO)),
            Err(PublicationError::Retryable(_))
        ));
        assert_eq!(
            lane.payload_build
                .as_ref()
                .unwrap()
                .proposal_admission
                .as_ref(),
            Some(&admission)
        );
        let Ok(Some(ExecOutcome::Valid { result: r1, .. })) = lane.execute(&b1, &h1, false) else {
            panic!("valid");
        };
        assert_eq!(lane.prepare(&b1, &qc(&b1, r1)).unwrap(), Some(r1));
        lane.commit(&b1, &qc(&b1, r1)).expect("commit");
        assert!(
            lane.payload_build.is_none(),
            "lane commit must release the completed builder before the next proposal"
        );
        let with_signer = lane.budget.reserved_bytes();
        drop(admission);
        assert!(lane.budget.reserved_bytes() < with_signer);
        // The committed transaction is not proposed again, and a block repeating it is invalid.
        assert!(lane.build(2, 0, 1 << 20, 100).unwrap().is_none());
        let repeat = LaneBatch {
            anchor_height: 5,
            anchor_hash: anchor_hash(5),
            transactions: vec![TransactionEntrypoint::External(first)],
        }
        .to_payload();
        let b2 = block(&lane, 2, h1, funded(&lane, repeat));
        assert_eq!(
            lane.execute(&b2, &b2.hash(&BlsCrypto::new()), false)
                .unwrap(),
            Some(ExecOutcome::Invalid)
        );
        // A block whose parent is neither applied nor executed is parked.
        let orphan = block(&lane, 3, Hash32([9; 32]), b1.payload().clone());
        assert!(matches!(
            lane.execute(&orphan, &Hash32([8; 32]), false),
            Ok(None)
        ));
    }

    /// The complete carrier frame the queue-backed lane source measures.
    fn framed_len(transaction: &SignedTransaction) -> usize {
        crate::tx::AcceptedTransaction::new_unchecked(std::borrow::Cow::Borrowed(transaction))
            .entrypoint_bytes()
            .len()
    }

    /// A transaction source that applies the byte budget the builder passes, as the
    /// queue-backed source does, and records each budget it was given.
    struct Budgeted {
        transactions: Vec<SignedTransaction>,
        budgets: Mutex<Vec<usize>>,
    }
    impl LaneTransactions for Budgeted {
        type Lease = ();

        fn candidates(
            &self,
            _height: u64,
            max_bytes: usize,
            skip: &BTreeSet<HashOf<TransactionEntrypoint>>,
            _: &iroha_allocation::AllocationBudget,
        ) -> Result<
            (Vec<TransactionEntrypoint>, Self::Lease),
            crate::sumeragi::lanes::executor::LaneSelectionError,
        > {
            self.budgets.lock().push(max_bytes);
            let mut bytes = 0usize;
            let mut selected = Vec::new();
            for transaction in &self.transactions {
                let next = bytes.saturating_add(framed_len(transaction));
                if skip.contains(&transaction.hash_as_entrypoint()) || next > max_bytes {
                    continue;
                }
                bytes = next;
                selected.push(TransactionEntrypoint::External(transaction.clone()));
            }
            Ok((selected, ()))
        }

        fn retain_prefix(&self, (): &mut Self::Lease, _: usize) {}
        fn lease_is_current(
            &self,
            (): &Self::Lease,
            _: &iroha_allocation::AllocationBudget,
        ) -> Result<bool, crate::sumeragi::driver::traits::PublicationError> {
            Ok(true)
        }
    }

    /// The lane builder selects within the lane payload limit less the batch framing reserve
    /// the data model owns, which is the budget queue admission grants a lane-routed
    /// transaction. A transaction of exactly that length is built into a batch that fits the
    /// payload limit; with one byte less payload it is not selected and nothing is proposed.
    #[test]
    fn build_carries_a_transaction_of_the_payload_limit_less_the_framing_reserve() {
        let reserve =
            iroha_data_model::parameter::system::LANE_BATCH_FRAMING_RESERVE_BYTES as usize;
        let global = Arc::new(Global {
            applied: AtomicU64::new(5),
        });
        let transaction = tx(7);
        let length = framed_len(&transaction);
        let source = Arc::new(Budgeted {
            transactions: vec![transaction.clone()],
            budgets: Mutex::new(Vec::new()),
        });
        let mut lane = executor_with(&global, Some(Arc::clone(&source)));
        let exact = u32::try_from(length + reserve).unwrap();
        // One byte over the lane budget: the builder's budget is one byte short.
        let payload = lane.build(1, 0, exact - 1, 100).unwrap();
        assert!(payload.is_none(), "nothing fits: no empty batch");
        // Exactly the lane budget.
        let payload = lane.build(1, 0, exact, 100).unwrap();
        let payload = payload
            .expect("the lane budget carries the transaction")
            .payload;

        assert!(
            payload.as_slice().len() <= exact as usize,
            "the batch framing fits the reserve: {} of {exact} bytes",
            payload.as_slice().len()
        );
        let batch = LaneBatch::from_payload(payload.as_slice()).expect("batch");
        assert_eq!(
            batch.transactions,
            vec![TransactionEntrypoint::External(transaction)]
        );
        assert_eq!(*source.budgets.lock(), vec![length - 1, length]);
        // The same budget is what the data model grants the lane route at admission (the
        // global payload here leaves no room, so the lane budget alone decides).
        assert_eq!(
            iroha_data_model::parameter::system::max_includable_transaction_bytes(
                iroha_data_model::parameter::Parameters::default()
                    .transaction()
                    .max_tx_bytes(),
                std::num::NonZeroU32::new(1).unwrap(),
                iroha_data_model::parameter::system::TransactionInclusionRoute::NativeLane {
                    max_block_bytes: std::num::NonZeroU32::new(exact).unwrap(),
                },
            ),
            u64::try_from(length).unwrap()
        );
    }

    /// A transaction source that ignores the byte budget, so the builder's own comparison of
    /// the encoded batch with the payload limit decides what is proposed.
    struct Unbudgeted(Vec<SignedTransaction>);
    impl LaneTransactions for Unbudgeted {
        type Lease = ();

        fn candidates(
            &self,
            _height: u64,
            _max_bytes: usize,
            skip: &BTreeSet<HashOf<TransactionEntrypoint>>,
            _: &iroha_allocation::AllocationBudget,
        ) -> Result<
            (Vec<TransactionEntrypoint>, Self::Lease),
            crate::sumeragi::lanes::executor::LaneSelectionError,
        > {
            Ok((
                self.0
                    .iter()
                    .filter(|transaction| !skip.contains(&transaction.hash_as_entrypoint()))
                    .cloned()
                    .map(TransactionEntrypoint::External)
                    .collect(),
                (),
            ))
        }

        fn retain_prefix(&self, (): &mut Self::Lease, _: usize) {}
        fn lease_is_current(
            &self,
            (): &Self::Lease,
            _: &iroha_allocation::AllocationBudget,
        ) -> Result<bool, crate::sumeragi::driver::traits::PublicationError> {
            Ok(true)
        }
    }

    /// The encoded batch, framing included, is compared with the lane payload limit itself.
    /// A batch of exactly the limit is proposed whole; with one byte less the builder drops
    /// the last transaction instead of proposing an oversized payload; below the batch of one
    /// transaction it proposes nothing.
    #[test]
    fn build_trims_the_batch_to_the_lane_payload_limit() {
        let global = Arc::new(Global {
            applied: AtomicU64::new(5),
        });
        let (first, second) = (tx(11), tx(12));
        let source = Arc::new(Unbudgeted(vec![first.clone(), second.clone()]));
        let mut lane = executor_with(&global, Some(Arc::clone(&source)));
        let encoded = |transactions: Vec<SignedTransaction>| {
            let batch = LaneBatch {
                anchor_height: 5,
                anchor_hash: anchor_hash(5),
                transactions: transactions
                    .into_iter()
                    .map(TransactionEntrypoint::External)
                    .collect(),
            };
            norito::codec::encode_adaptive_into(&batch, &mut io::sink()).expect("batch length")
        };
        let both = encoded(vec![first.clone(), second.clone()]);
        let one = encoded(vec![first.clone()]);
        assert!(one < both);
        let carried = |payload: &PayloadBytes| {
            LaneBatch::from_payload(payload.as_slice())
                .expect("batch")
                .transactions
        };
        // Exactly the limit: both transactions, and the payload is the limit to the byte.
        let payload = lane.build(1, 0, u32::try_from(both).unwrap(), 100).unwrap();
        let payload = payload
            .expect("a batch of exactly the limit is proposed")
            .payload;

        assert_eq!(payload.as_slice().len(), both);
        assert_eq!(
            carried(&payload),
            vec![
                TransactionEntrypoint::External(first.clone()),
                TransactionEntrypoint::External(second)
            ]
        );
        // One byte less: the last transaction is dropped, never an oversized payload.
        let payload = lane
            .build(1, 0, u32::try_from(both - 1).unwrap(), 100)
            .unwrap();
        let payload = payload.expect("the first transaction still fits").payload;
        assert_eq!(payload.as_slice().len(), one);
        assert_eq!(
            carried(&payload),
            vec![TransactionEntrypoint::External(first)]
        );
        // The batch of one transaction is itself exact at its own length and refused below it.
        let payload = lane.build(1, 0, u32::try_from(one).unwrap(), 100).unwrap();
        assert_eq!(
            payload.expect("exactly one batch").payload.as_slice().len(),
            one
        );
        let payload = lane
            .build(1, 0, u32::try_from(one - 1).unwrap(), 100)
            .unwrap();
        assert!(payload.is_none(), "nothing fits: no empty batch");
    }

    #[test]
    fn payload_refusal_retains_selected_work_and_anchor_for_retry() {
        let global = Arc::new(Global {
            applied: AtomicU64::new(5),
        });
        let first = tx(1);
        let queue = Arc::new(Queue(Mutex::new(vec![first.clone()])));
        let mut lane = executor(&global, Some(Arc::clone(&queue)));
        lane.budget.set_limit_bytes(lane.budget.reserved_bytes());
        assert!(matches!(
            lane.build(1, 0, 1 << 20, 100),
            Err(PublicationError::Retryable(_))
        ));
        // New ambient work must not replace the source already selected by this job.
        *queue.0.lock() = vec![tx(2)];
        global.applied.store(6, Ordering::SeqCst);
        lane.budget.set_limit_bytes(1 << 20);
        let payload = lane.build(1, 0, 1 << 20, 100).unwrap();
        let payload = payload
            .expect("refusal must not manufacture an empty proposal")
            .payload;

        assert!(payload.admitted_to(&lane.budget));
        let batch = LaneBatch::from_payload(payload.as_slice()).expect("retained batch");
        assert_eq!(batch.anchor_height, 5);
        assert_eq!(batch.anchor_hash, anchor_hash(5));
        assert_eq!(
            batch.transactions,
            vec![TransactionEntrypoint::External(first)]
        );
        let body = block(&lane, 1, Hash32::ZERO, payload);
        assert!(matches!(
            lane.execute(&body, &body.hash(&BlsCrypto::new()), false),
            Ok(Some(ExecOutcome::Valid { .. }))
        ));
    }

    #[test]
    fn an_anchor_the_node_has_not_applied_is_never_a_verdict() {
        let global = Arc::new(Global {
            applied: AtomicU64::new(4),
        });
        let mut lane = executor(&global, None);
        let ahead = LaneBatch {
            anchor_height: 6,
            anchor_hash: anchor_hash(6),
            transactions: vec![TransactionEntrypoint::External(tx(2))],
        }
        .to_payload();
        let b1 = block(&lane, 1, Hash32::ZERO, funded(&lane, ahead));
        let h1 = b1.hash(&BlsCrypto::new());
        assert!(matches!(
            lane.execute(&b1, &h1, false),
            Err(PublicationError::Retryable(_))
        ));
        global.applied.store(6, Ordering::SeqCst);
        assert!(matches!(
            lane.execute(&b1, &h1, false),
            Ok(Some(ExecOutcome::Valid { .. }))
        ));
        // A lane without a transaction source builds nothing.
        assert!(lane.build(1, 0, 1 << 20, 100).unwrap().is_none());
    }
}

#[cfg(test)]
#[path = "executor/native_decode_tests.rs"]
mod native_decode_tests;

#[cfg(test)]
#[path = "executor/original_tests.rs"]
mod original_tests;

#[cfg(test)]
#[path = "executor/queue_lease_tests.rs"]
mod queue_lease_tests;
