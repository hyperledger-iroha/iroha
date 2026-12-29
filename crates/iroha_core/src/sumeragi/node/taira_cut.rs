//! One-time start at A, the last archived block of the original Taira network.
//!
//! Compiled only with the feature `taira-cut`, which no node package enables. A separate program
//! (working choice 17) makes A+1 and A+2 with it, on a private copy of a store that ends at A.
//! The ordinary [`super::prepare`] keeps refusing such a store: it needs a commissioned
//! boundary, and a restored State above A.
//!
//! The executor, the vote rules, the records and the driver are the ordinary ones. Only the
//! input differs: the tip is the audited decision of A, and the lane authorities come from the
//! State at A. There is no lane runner, so no lane votes and no lane block is proposed.
//!
//! TODO: delete this module with the feature after the adoption.

use super::*;
use crate::{
    execution_attempt::{ExecutionAttemptError as Attempt, canonical_decode_attempt_error},
    kura::Kura,
    query::native_context_archive::NativeContextArchive,
    state::{NativeExecutionTip, WorldStateVerificationError},
    sumeragi::{
        availability_schedule::AvailabilitySchedule,
        block_store::certificate_read::CertificateReadError,
        certified_chain::{CertifiedChain, artifacts::metadata, taira_cut_tip},
        driver::{DriverError, StartupHistoryError, traits::RecordStore as _},
        lanes::{global::AppliedWatch, original::cut::stores_at_cut},
        runtime_availability::NativeGlobalAvailability,
    },
};
use iroha_data_model::{
    block::{SharedSignedBlock, consensus::SumeragiRootScope},
    sumeragi_finality::taira_history::TairaSourceAnchorV1,
    sumeragi_lanes::{SumeragiLaneRecord, SumeragiLaneState},
};
use iroha_sumeragi::{
    api::{CommittedTip, Init},
    crypto::Verifier,
    message::Qc,
    safety::RecordState,
};
use std::io;

mod chosen;
use chosen::ChosenBlocks;
mod duties;
mod trial;
pub use trial::TairaCutTrial;

#[cfg(test)]
mod rehearsal_tests;
#[cfg(test)]
mod tests;

/// What [`prepare_at_taira_cut`] needs. Nothing here signs or sends.
pub struct TairaCutInputs {
    /// The complete State at A, over a store from [`Kura::adopt_temporary_at_cut`].
    ///
    /// Take it only from `state::taira_successor::source::open`. That compares the content with
    /// the signed choices. [`prepare_at_taira_cut`] compares only the position: a State with
    /// another balance and the right tips would pass it.
    pub state: Arc<State>,
    /// Pipeline and state events.
    pub events: EventsSender,
    /// Folder with the lane block stores of this seat.
    pub lanes: PathBuf,
}

/// The executor positioned at A, before any key is opened.
pub struct PreparedTairaCut {
    state: Arc<State>,
    crypto: Arc<BlsCrypto>,
    identity: StartupIdentity,
    genesis_account: AccountId,
    archived: Arc<TairaSourceAnchorV1>,
    availability: Arc<NativeGlobalAvailability>,
    blocks: Arc<KuraBlockStore>,
    contexts: Arc<NativeContextArchive>,
    executor: StateExecutor,
    /// See [`Self::recording_time`].
    recording: Duration,
}

/// The driver of the cut. Its type admits no other executor than the guarded one.
type CutDriver<N> = Driver<
    N,
    FileRecordStore,
    FileBodyStore,
    KuraBlockStore,
    SystemClock,
    ChosenBlocks<StateExecutor>,
>;

/// The running consensus instance of the cut.
pub struct RunningTairaCut {
    /// The ordinary driver.
    pub driver: RunningDriver,
    /// The instance id (`I`), unchanged since the original genesis.
    pub instance: Hash32,
    /// Routes inbound frames to the driver.
    pub ingress: Arc<SumeragiIngress>,
    state: Arc<State>,
    // The start reservation. It keeps every other consensus owner away from this queue and
    // wakes nobody, so the caller uses `transactions_available`.
    _queue: Box<dyn Send>,
}

fn refused(reason: impl Into<String>) -> NodeError {
    NodeError::Input(reason.into())
}

fn is_tip(tip: Option<NativeExecutionTip>, decision: &TairaSourceAnchorV1) -> bool {
    tip.is_some_and(|tip| {
        tip.height() == decision.height()
            && tip.root_scope() == SumeragiRootScope::Global
            && tip.iroha_hash() == decision.block_hash()
            && tip.core_hash().0 == decision.core_hash()
            && tip.result().0 == decision.result()
            && u128::from(tip.creation_time_ms()) == decision.header().creation_time().as_millis()
    })
}

/// The audited decision of A, after State and store both proved to stand exactly there.
fn require_cut(state: &State, kura: &Kura) -> Result<Arc<TairaSourceAnchorV1>, NodeError> {
    let [predecessor, archived] = kura
        .taira_cut_decisions()
        .ok_or_else(|| refused("the store was not opened at the Taira cut"))?;
    let height = archived.height();
    let view = state.view();
    if u64::try_from(view.height()).ok() != Some(height)
        || u64::try_from(kura.blocks_count()).ok() != Some(height)
    {
        return Err(refused(format!(
            "the Taira cut starts exactly at height {height}, but the State is at {} and the \
             store ends at {}",
            view.height(),
            kura.blocks_count()
        )));
    }
    // The first call compares the native tip of the State with the audited decision.
    let at_cut = taira_cut_tip(&view)
        .map_err(|error| refused(format!("the State differs from the archive at A: {error}")))?
        .is_some();
    drop(view);
    let undo = (*state.native_execution_tip.predecessor_view().get()).flatten();
    if !at_cut || !is_tip(undo, predecessor) {
        return Err(refused(
            "the State does not hold the audited decisions of A and of the block before A",
        ));
    }
    Ok(Arc::clone(archived))
}

/// Every lane store that a proposal of A+1 or A+2 asks must end at the merge cursor of the
/// State, so that neither block merges a lane block.
fn require_lanes_at_cursors(
    lanes: &SumeragiLaneState,
    archived: u64,
    tip: impl Fn(&SumeragiLaneRecord) -> Result<Option<u64>, Attempt<io::Error>>,
) -> Result<(), NodeError> {
    for height in [archived.saturating_add(1), archived.saturating_add(2)] {
        let active = crate::sumeragi::lanes::active::active_lanes(
            lanes,
            height,
            crate::sumeragi::lanes::active::START_WAIT,
            &tip,
        )
        .map_err(NodeError::Input)?;
        if let Some(lane) = active.iter().find(|lane| lane.tip != lane.merged) {
            return Err(refused(format!(
                "lane {} ends at {} in its store, but the State at A merged it up to {}",
                lane.lane, lane.tip, lane.merged
            )));
        }
    }
    Ok(())
}

/// Position the ordinary executor at A. This opens no key, signs nothing and sends nothing.
///
/// Call it before anything that reads a key or a signing record. An A after which this run
/// cannot make both blocks is refused here, while a return to the old release is still possible.
///
/// # Errors
/// A store that was not opened at the cut, a State or a store that does not stand exactly at A,
/// an A after which A+1 or A+2 needs a beacon pulse or touches the end of an epoch, a State with
/// a registry of validation fee policies, a State in which a time or pipeline trigger can still
/// run, a State that differs from the audited decisions of A and A-1 or from the signed genesis,
/// a lane store that cannot be read or does not end at its merge cursor, and every refusal of
/// the ordinary start.
pub fn prepare_at_taira_cut(inputs: TairaCutInputs) -> Result<PreparedTairaCut, NodeError> {
    let TairaCutInputs {
        state,
        events,
        lanes: lane_root,
    } = inputs;
    let kura = state.kura_handle();
    let archived = require_cut(&state, &kura)?;
    {
        let view = state.view();
        let (height, time) = (archived.height(), archived.header().creation_time());
        duties::require_none(view.world(), height)
            .and_then(|()| duties::require_no_fee_registry(view.world(), height))
            .and_then(|()| duties::require_no_trigger(&view, height, time))
            .map_err(NodeError::Input)?;
    }
    let origin = kura
        .taira_origin()
        .ok_or_else(|| refused("the Taira store has no adopted foundation"))?;
    let inputs = PrepareInputs {
        state: Arc::clone(&state),
        events,
        genesis: None,
        genesis_account: AccountId::new(origin.authority().clone()),
        consensus_mode: ConsensusMode::Npos,
    };
    let identity = restored_taira_identity(&inputs, archived.height(), origin)?;
    let PrepareInputs {
        events,
        genesis_account,
        consensus_mode,
        ..
    } = inputs;

    let budget = state.ivm_execution_budget();
    let lanes = state.view().world().sumeragi_lanes().clone();
    let lane_stores = Arc::new(
        stores_at_cut(
            lane_root,
            *state.network_id_ref(),
            state.chain_id_ref().to_string(),
            budget.clone(),
            &lanes,
        )
        .map_err(NodeError::Input)?,
    );
    require_lanes_at_cursors(&lanes, archived.height(), |record| {
        lane_stores.tip(record.lane, &record.incarnation)
    })?;

    let crypto = Arc::new(BlsCrypto::with_availability_pool(
        state.pipeline_parallelism().pool(),
    ));
    let shared: SharedCrypto = crypto.clone();
    let availability = Arc::new(
        NativeGlobalAvailability::new(Arc::clone(&state), identity.instance, Arc::clone(&crypto))
            .map_err(|error| match error {
            Attempt::Deferred(reason) => NodeError::Deferred(reason),
            Attempt::Rejected(error) => NodeError::Input(error.to_string()),
        })?,
    );
    let staging = Staging::new();
    let blocks = Arc::new(KuraBlockStore::new(
        Arc::clone(&kura),
        shared,
        GENESIS_HEIGHT,
        identity.root_scope,
        staging.clone(),
        budget.clone(),
        availability.clone(),
    ));
    let contexts = Arc::new(
        NativeContextArchive::open(&kura, budget, kura.native_context_archive_max_bytes())
            .map_err(|original| NodeError::Input(original.to_string()))?,
    );
    let executor = StateExecutor::spawn(ExecutorContext {
        time_source: iroha_primitives::time::TimeSource::new_system(),
        state: Arc::clone(&state),
        native_context_archive: Arc::clone(&contexts),
        queue: None,
        staging,
        events,
        genesis_account: genesis_account.clone(),
        consensus_mode,
        root_scope: identity.root_scope,
        applied: (archived.height(), Hash32(archived.core_hash())),
        crypto: Some(Arc::clone(&crypto)),
        applied_watch: Arc::new(AppliedWatch::new(
            archived.height(),
            Some(archived.block_hash()),
        )),
        lane_blocks: lane_stores,
    })
    .map_err(NodeError::ExecutorStart)?;
    admit_window(&state, &crypto, archived.height()).map_err(NodeError::Input)?;
    Ok(PreparedTairaCut {
        state,
        crypto,
        identity,
        genesis_account,
        archived,
        availability,
        blocks,
        contexts,
        executor,
        recording: Duration::ZERO,
    })
}

/// Tell the operator what to change after a refusal of a block that is stored already.
///
/// A deferral keeps its type. It is a local condition, mostly memory, and blames no file.
fn stored_block_refused(height: u64, error: NodeError) -> NodeError {
    match error {
        NodeError::Deferred(_) => error,
        error => refused(format!(
            "{error}. Start this step again; it makes a new private copy. If the same refusal \
             comes back, {height}.norito of this seat is bad: replace it with the file of the \
             same name from another seat"
        )),
    }
}

/// Verify the commit certificate of a block that is not stored yet.
///
/// The block store makes the same check when it reads the block back. Here it comes first, so
/// that a wrong certificate leaves the store as it was.
fn require_certified(
    schedule: &dyn AvailabilitySchedule,
    crypto: &BlsCrypto,
    block: &SignedBlock,
) -> Result<(), Attempt<io::Error>> {
    let invalid = |reason: &str| io::Error::new(io::ErrorKind::InvalidData, reason);
    let decode = |error: CertificateReadError| match error {
        CertificateReadError::Canonical(original) => {
            canonical_decode_attempt_error(original, |error| invalid(&error.to_string()))
        }
        error => Attempt::Rejected(invalid(&error.to_string())),
    };
    let certificate = block
        .commit_certificate()
        .ok_or_else(|| invalid("the block has no commit certificate"))?;
    let header = metadata::decoded_header(certificate.consensus_header()).map_err(decode)?;
    let commit_qc = metadata::decoded_qc(certificate.commit_qc()).map_err(decode)?;
    let (instance, height) = (schedule.instance(), block.header().height().get());
    if header.instance != instance || header.height != height {
        return Err(invalid("the certificate is for another instance or height").into());
    }
    let config = schedule
        .height_config(height)?
        .ok_or_else(|| invalid("the State schedules no committee for this height"))?;
    if !Verifier::new(crypto, &instance, &config.epoch.id, &config.committee)
        .verify_commit_qc(&commit_qc, Some(&header))
    {
        return Err(invalid("the commit certificate does not verify").into());
    }
    Ok(())
}

/// Compare the State after A+1 with a cold rebuild of all its rows.
///
/// The ordinary audit of a replay needs two current blocks. A+1 has an archived parent, so this
/// takes the certified roots of A+1 itself: its parent root is the published source root.
///
/// It runs only in a replay, not after an A+1 that this process voted for. The step that
/// finishes the cut replays A+1, so it always runs before anything reaches a seat's own store.
fn verify_first_state(
    state: &State,
    previous: Option<NativeExecutionTip>,
) -> Result<(), WorldStateVerificationError> {
    use WorldStateVerificationError as Error;
    let missing = || Error::Capture("the Taira cut has no native execution tip".into());
    let previous = previous.ok_or_else(missing)?;
    let view = state.view();
    let tip = view.native_execution_tip().ok_or_else(missing)?;
    let height = usize::try_from(tip.height())
        .ok()
        .and_then(std::num::NonZeroUsize::new)
        .ok_or_else(missing)?;
    let first = CertifiedChain::new(&view)
        .map_err(audit_error)?
        .certified_from_execution(height, |_, _| Ok(()))
        .map_err(audit_error)?
        .into_committed();
    drop(view);
    let execution = &first.commitment().execution;
    state
        .verify_taira_candidate_roots(
            previous,
            tip,
            first.block().header(),
            execution.parent_world_state_root,
            execution.world_state_root,
        )
        .map(drop)
}

fn audit_error<E: std::fmt::Display>(error: Attempt<E>) -> WorldStateVerificationError {
    match error {
        Attempt::Rejected(reason) => WorldStateVerificationError::Capture(reason.to_string()),
        Attempt::Deferred(reason) => WorldStateVerificationError::KeyedDeferred(reason),
    }
}

impl PreparedTairaCut {
    /// The instance id (`I`): peers bind it in the handshake.
    #[must_use]
    pub fn instance(&self) -> Hash32 {
        self.identity.instance
    }

    /// The consensus configuration fingerprint of the signed genesis.
    #[must_use]
    pub fn config_fingerprint(&self) -> Hash {
        self.identity.config_fingerprint
    }

    /// The State that the executor owns.
    #[must_use]
    pub fn state(&self) -> &Arc<State> {
        &self.state
    }

    /// The serialized executor. It executes only an available body, which needs the signature
    /// of a committee member. [`Self::trial`] needs none.
    pub fn executor(&mut self) -> &mut StateExecutor {
        &mut self.executor
    }

    // Height of the State, which must be the end of the store and one of A, A+1 and A+2.
    fn applied(&self) -> Result<u64, NodeError> {
        let applied = u64::try_from(self.state.view().height()).unwrap_or(u64::MAX);
        let stored = u64::try_from(self.state.kura().blocks_count()).unwrap_or(u64::MAX);
        let last = self.archived.height().saturating_add(2);
        if applied != stored || applied < self.archived.height() || applied > last {
            return Err(refused(format!(
                "the Taira cut allows heights {} to {last}, but the State is at {applied} and \
                 the store ends at {stored}",
                self.archived.height()
            )));
        }
        Ok(applied)
    }

    /// Store one certified block, execute it again and require its certified result.
    ///
    /// Use it for A+1 in the step that finishes the cut, and for a seat that starts again after
    /// A+1 or A+2 was final. The heights come in order. The certificate is verified under the
    /// schedule that the parent certified, before anything is stored or executed.
    ///
    /// A block whose content differs from its certified header or result is found only after it
    /// is stored. The private copy then holds one block more than the State, and every later
    /// call refuses it. The seat's own store and its keys are not involved. A new copy alone does
    /// not help, because the caller would bring the same block again: its file must come from
    /// another seat.
    ///
    /// # Errors
    /// A height that does not follow the State or lies above A+2, an invalid certificate, a
    /// result that differs from the certified one, a storage refusal, or a State that differs
    /// from its certified root.
    pub fn replay_certified(&mut self, block: SharedSignedBlock) -> Result<(), NodeError> {
        let applied = self.applied()?;
        let height = block.header().height().get();
        if applied.checked_add(1) != Some(height) || height > self.archived.height() + 2 {
            return Err(refused(format!(
                "the Taira cut cannot replay height {height} on a State at height {applied}"
            )));
        }
        let failure = |reason| NodeError::Replay { height, reason };
        require_certified(&*self.availability, &self.crypto, &block)
            .map_err(|error| failure(ReplayError::Read(error)))?;
        let previous = self.state.view().native_execution_tip();
        self.state
            .kura()
            .store_block(block)
            .map_err(|error| failure(ReplayError::Read(io::Error::other(error).into())))?;
        self.replay_stored(applied, height, previous)
            .map_err(|error| stored_block_refused(height, error))
    }

    // Execute the block that `replay_certified` has just stored above `applied`.
    fn replay_stored(
        &mut self,
        applied: u64,
        height: u64,
        previous: Option<NativeExecutionTip>,
    ) -> Result<(), NodeError> {
        let failure = |reason| NodeError::Replay { height, reason };
        let (body, commit_qc) = self
            .blocks
            .committed_body(height)
            .map_err(|error| failure(ReplayError::Read(error)))?
            .ok_or_else(|| failure(ReplayError::MissingBody))?;
        self.executor
            .replay(&body, &commit_qc)
            .map_err(|error| failure(ReplayError::Execution(error)))?;
        let audited = if applied == self.archived.height() {
            verify_first_state(&self.state, previous)
        } else {
            self.state.verify_replayed_state_commitment().map(drop)
        };
        audited.map_err(|reason| state_root_error(height, reason))
    }

    // The core's startup input. At A the block store cannot read its own tip, which is an
    // archived body, so header and certificate come from the audited decision. Above A this is
    // the ordinary assembly.
    fn init(
        &self,
        demotion_window: u64,
        records: Vec<(PublicKey, RecordState, bool)>,
        configs: Vec<(u64, iroha_sumeragi::types::ConfigSlot)>,
    ) -> Result<Init, NodeError> {
        let genesis = self.identity.tip;
        let tip_height = self.applied()?;
        if tip_height != self.archived.height() {
            return assemble_init(
                &*self.blocks,
                self.identity.instance,
                GENESIS_HEIGHT,
                (genesis.block_hash, genesis.result),
                demotion_window,
                records,
                configs,
                startup_nonce(),
            )
            .map_err(NodeError::from);
        }
        let first = tip_height
            .saturating_sub(demotion_window.saturating_add(1))
            .max(GENESIS_HEIGHT + 1);
        let failure = |source| StartupHistoryError::Read {
            height: first,
            source,
        };
        let invalid = |reason: String| {
            NodeError::History(Attempt::Rejected(failure(io::Error::new(
                io::ErrorKind::InvalidData,
                reason,
            ))))
        };
        let recent_headers = BlockStore::startup_headers(&*self.blocks, first, tip_height)
            .map_err(|error| NodeError::History(error.map_rejection(failure)))?
            .ok_or_else(|| invalid("the archive holds no header window that ends at A".into()))?;
        let header = self.archived.core_header().clone();
        if recent_headers.last() != Some(&header)
            || u64::try_from(recent_headers.len()).ok() != Some(tip_height - first + 1)
        {
            return Err(invalid(
                "the archived header window does not end at A".into(),
            ));
        }
        // The archive walk verified these exact bytes under the committee that finalized A.
        let commit_qc: Qc =
            norito::decode_canonical(self.archived.archive_certificate().commit_qc())
                .map_err(|error| invalid(error.to_string()))?;
        Ok(Init {
            instance: self.identity.instance,
            records,
            genesis_height: GENESIS_HEIGHT,
            demotion_window,
            nonce: startup_nonce(),
            tip: CommittedTip {
                height: tip_height,
                block_hash: Hash32(self.archived.core_hash()),
                result: Hash32(self.archived.result()),
                header: Some(header),
                commit_qc: Some(commit_qc),
            },
            configs,
            recent_headers,
        })
    }

    /// Install the seat's own safety records and start the ordinary driver, without lanes.
    ///
    /// `inputs.queue` must hold only what the run hands in. The records are the live records of
    /// this seat from the old release, for the same instance.
    ///
    /// `chosen` holds the SHA-256 of the V1 wire of the only transaction of A+1 and of A+2. This
    /// seat signs no first Prepare for another block at these heights, and none above A+2. Hand
    /// in the second transaction only after A+1 is applied: a block with both is refused.
    ///
    /// `earlier` holds the same pair for every earlier link, if the present choices replace
    /// others, and is empty for the first choices. If a block with an earlier transaction of its
    /// height has a certificate, this seat finishes it. So give every link: the seat stops at a
    /// certified block of a link that is missing here. It never proposes an earlier transaction
    /// anew, and it does not vote for one without a certificate. If A+1 becomes final with an
    /// earlier one, the unused first transaction leaves the queue before this seat proposes A+2.
    ///
    /// The driver does not stop at A+2: it enters A+3 and stores timeouts there until the caller
    /// calls [`RunningTairaCut::shutdown`]. The safety record then ends above A+2, and the seat
    /// must go on with exactly that record. A State that stands at A+2 is accepted, so that a
    /// restarted seat can still serve that block to the others.
    ///
    /// # Errors
    /// An observer role, a fresh-key assertion, a key without a safety record of this instance,
    /// a State outside A to A+2, and every refusal of the ordinary start.
    pub fn start<N: Net + 'static>(
        self,
        inputs: StartInputs<N>,
        chosen: [[u8; 32]; 2],
        earlier: Vec<[[u8; 32]; 2]>,
    ) -> Result<RunningTairaCut, NodeError> {
        let StartInputs {
            net,
            queue,
            key_pair,
            beacon_signer,
            config,
            observer,
            driver,
        } = inputs;
        // Every cut seat installs a live signing key. Refuse an observer before
        // reserving the queue or touching the seat's records.
        if config.role != NodeRole::Validator {
            return Err(refused("an observer cannot sign for a Taira cut seat"));
        }
        // This key signed for this chain before. Only its own records may restart it.
        if config.assert_fresh_key {
            return Err(refused(
                "the Taira cut refuses a fresh-key assertion: bring the live records of this seat",
            ));
        }
        self.applied()?;
        let state = Arc::clone(&self.state);
        let budget = state.ivm_execution_budget();
        let reservation = queue
            .reserve_sumeragi_start(&budget)
            .map_err(|error| NodeError::Input(error.into()))?;
        let node_gate = state.view().kura().native_consensus_gate();
        let _startup = node_gate
            .enter()
            .ok_or(NodeError::Driver(DriverError::StorageClosed))?;
        self.executor
            .attach_queue(Arc::clone(&queue))
            .map_err(|error| NodeError::Input(error.into()))?;
        let key =
            core_key(key_pair.public_key()).map_err(|error| NodeError::Key(error.to_string()))?;
        let mut keys = vec![(key.clone(), false)];
        for retired in &config.retired_keys {
            keys.push((
                core_key(retired).map_err(|error| NodeError::Key(error.to_string()))?,
                true,
            ));
        }
        let records = Arc::new(
            FileRecordStore::open(&config.records_dir, &config.installation_log)
                .map_err(|error| NodeError::Input(error.to_string()))?,
        );
        guard_signing_key(&node_gate, &records, &key, &driver)?;
        // Read the record before the installation writes anything. The installation gives a key
        // that this machine generated a fresh record, and no later check could tell that record
        // from the live one.
        let missing = || {
            refused("this seat has no safety record for the Taira instance: bring its live records")
        };
        let own = records
            .load(&self.identity.instance, &key)
            .map_err(|error| NodeError::Input(error.to_string()))?;
        if own == RecordState::Absent {
            return Err(missing());
        }
        let found = install(
            &*records,
            &*self.crypto,
            &self.identity.instance,
            self.identity.genesis_epoch,
            &keys,
            GENESIS_HEIGHT,
            None,
        )
        .map_err(|error| NodeError::Input(error.to_string()))?;
        if found
            .iter()
            .any(|(_, record, retired)| !*retired && *record == RecordState::Absent)
        {
            return Err(missing());
        }
        let (configs, demotion_window) = {
            let view = state.view();
            let configs = view
                .world()
                .consensus_schedule()
                .init_configs(GENESIS_HEIGHT)
                .map_err(|error| NodeError::Input(error.to_string()))?;
            (
                configs,
                view.world().parameters().sumeragi().demotion_window.get(),
            )
        };
        let committee = configs
            .iter()
            .find_map(|(_, slot)| match slot {
                iroha_sumeragi::types::ConfigSlot::Ready(config) => Some(config.committee.n()),
                iroha_sumeragi::types::ConfigSlot::PendingBoundary { .. } => None,
            })
            .ok_or_else(|| refused("the Taira cut has no authenticated ready committee"))?;
        let init = self.init(demotion_window, found, configs)?;
        let Self {
            crypto,
            identity,
            archived,
            blocks,
            executor,
            ..
        } = self;
        let shared: SharedCrypto = crypto;
        let bodies = Arc::new(
            FileBodyStore::open(
                &config.bodies_dir,
                &identity.instance,
                Arc::clone(&shared),
                BodyLimits::default(),
                budget.clone(),
            )
            .map_err(|error| NodeError::Input(error.to_string()))?,
        );
        let signer =
            KeyPairSigner::new(&key_pair).map_err(|error| NodeError::Key(error.to_string()))?;
        executor
            .attach_beacon(identity.instance, Some(key), beacon_signer)
            .map(drop)
            .map_err(NodeError::from)?;
        let ingress = Arc::new(SumeragiIngress::new(FrameCaps::TRANSPORT));
        // No snapshot writer runs here, so nothing waits for the readiness gate.
        let (recovery, _) = crate::snapshot::startup_recovery_channel();
        let owner: CutDriver<N> = Driver::new(
            net,
            records,
            bodies,
            blocks,
            Arc::new(SystemClock::new()),
            ChosenBlocks::new(executor, queue, archived.height(), chosen, earlier),
            Arc::new(NativeEvidenceObserver {
                state: Arc::clone(&state),
                downstream: observer,
                recovery: Arc::new(parking_lot::Mutex::new(recovery)),
            }),
        );
        #[cfg(feature = "telemetry")]
        let owner = owner.with_metrics(InstanceMetrics::for_node(
            &state.telemetry,
            MetricsInstance::Global,
        ));
        let running = owner
            .spawn(
                driver,
                DriverStart {
                    node_gate: state.view().kura().native_consensus_gate(),
                    allocation_budget: budget,
                    local: local_params(committee, &config.local),
                    init,
                    signers: vec![Arc::new(signer)],
                    crypto: shared,
                },
            )
            .map_err(NodeError::from)?;
        ingress.register(identity.instance, Arc::new(running.handle()));
        Ok(RunningTairaCut {
            driver: running,
            instance: identity.instance,
            ingress,
            state,
            _queue: Box::new(reservation),
        })
    }
}

impl RunningTairaCut {
    /// The State that the driver advances.
    #[must_use]
    pub fn state(&self) -> &Arc<State> {
        &self.state
    }

    /// Tell the driver that the queue holds a new transaction.
    ///
    /// Call it after every push. The ordinary wake of a queue needs a lane runner, and the cut
    /// has none.
    pub fn transactions_available(&self) {
        self.driver.handle().transactions_available();
    }

    /// Stop the instance and wait for its threads. The records on disk stay.
    pub fn shutdown(self) {
        self.ingress.unregister(&self.instance);
        self.driver.shutdown();
    }
}
