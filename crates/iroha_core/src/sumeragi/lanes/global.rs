//! The global chain as lane instances use it (`specs/sumeragi_lanes.md` §3–§5): its applied tip
//! ([`AppliedWatch`], published by the global executor), anchors read from committed State and
//! Kura ([`GlobalAnchors`]), the intrinsic transaction checks of lane admission
//! ([`StatelessChecks`]) and a lane's share of the transaction queue ([`QueueLaneTransactions`]).

use std::{
    collections::BTreeSet,
    num::NonZeroUsize,
    sync::Arc,
    time::{Duration, Instant},
};

use iroha_crypto::HashOf;
use iroha_data_model::{
    NetworkId,
    block::BlockHeader,
    sumeragi_lanes::{SumeragiLaneRecord, SumeragiLaneState},
    transaction::TransactionEntrypoint,
};
use iroha_model_base::topology::LaneId;
use parking_lot::{Condvar, Mutex};

use super::{
    AnchorView, TransactionCheck,
    executor::{AnchorSource, LaneSelectionError, LaneTransactions},
    routing::RoutingSnapshot,
};
use crate::{
    queue::Queue,
    state::{BlockHashRead, State, StateReadOnly, WorldReadOnly},
};

/// The global chain's applied tip, published by its executor after each applied block and read
/// (or awaited) by lane instances.
#[derive(Debug)]
pub struct AppliedWatch {
    tip: Mutex<(u64, Option<HashOf<BlockHeader>>)>,
    changed: Condvar,
    #[cfg(test)]
    runner_waiters: std::sync::atomic::AtomicUsize,
}

impl AppliedWatch {
    /// A watch at `height` with block hash `hash`.
    #[must_use]
    pub fn new(height: u64, hash: Option<HashOf<BlockHeader>>) -> Self {
        Self {
            tip: Mutex::new((height, hash)),
            changed: Condvar::new(),
            #[cfg(test)]
            runner_waiters: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// Publish a newly applied tip (never lowers the height).
    pub fn publish(&self, height: u64, hash: HashOf<BlockHeader>) {
        let mut tip = self.tip.lock();
        if height >= tip.0 {
            *tip = (height, Some(hash));
            self.changed.notify_all();
        }
    }

    /// Wake the existing runner after its atomic queue/stop predicate changes.
    /// Taking only this short tip lock closes the predicate-to-wait lost-wake edge.
    pub(super) fn wake_runner(&self) {
        let _tip = self.tip.lock();
        self.changed.notify_all();
    }

    /// The runner waits for height, queue admission or stop under one original Condvar.
    pub(super) fn wait_for_runner(
        &self,
        height: u64,
        timeout: Duration,
        pending: &std::sync::atomic::AtomicBool,
        stopped: &std::sync::atomic::AtomicBool,
    ) {
        use std::sync::atomic::Ordering;
        let deadline = Instant::now() + timeout;
        let mut tip = self.tip.lock();
        while tip.0 < height && !pending.load(Ordering::Acquire) && !stopped.load(Ordering::Acquire)
        {
            #[cfg(test)]
            self.runner_waiters.fetch_add(1, Ordering::Release);
            let timed_out = self.changed.wait_until(&mut tip, deadline).timed_out();
            #[cfg(test)]
            self.runner_waiters.fetch_sub(1, Ordering::Release);
            if timed_out {
                break;
            }
        }
    }

    /// The applied tip height.
    #[must_use]
    pub fn height(&self) -> u64 {
        self.tip.lock().0
    }

    /// Block until the applied height reaches `height` or `timeout` passes; whether it did.
    #[must_use]
    pub fn wait_for(&self, height: u64, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut tip = self.tip.lock();
        while tip.0 < height {
            if self.changed.wait_until(&mut tip, deadline).timed_out() {
                return tip.0 >= height;
            }
        }
        true
    }
}

/// Anchors from the global chain's committed State and Kura.
pub struct GlobalAnchors {
    state: Arc<State>,
    watch: Arc<AppliedWatch>,
}

impl GlobalAnchors {
    /// Anchors of `state`, whose applied tip `watch` publishes.
    #[must_use]
    pub fn new(state: Arc<State>, watch: Arc<AppliedWatch>) -> Self {
        Self { state, watch }
    }
}

impl AnchorView for GlobalAnchors {
    fn applied_hash(&self, height: u64) -> Option<HashOf<BlockHeader>> {
        let index = usize::try_from(height).ok()?.checked_sub(1)?;
        // A hash-only check needs the published journal, not the routing projection.
        // If a writer intervenes, preserve the original blocking read. Contention
        // cannot become evidence that the applied anchor is missing.
        if let Ok(hashes) = self.state.try_published_block_hashes() {
            return hashes.hash_at(index).copied();
        }
        let view = self.state.view();
        view.block_hashes().hash_at(index).copied()
    }

    fn first_anchor(&self) -> u64 {
        let kura = self.state.kura();
        if !kura.has_taira_archive() {
            return 0;
        }
        // An archive whose commissioned boundary is not installed admits no anchor at all.
        kura.taira_encoding_boundary().map_or(u64::MAX, |boundary| {
            boundary.last_archived.saturating_add(1)
        })
    }

    fn creation_time_ms(
        &self,
        height: u64,
    ) -> Result<Option<u64>, crate::execution_attempt::ExecutionAttemptError<std::io::Error>> {
        let Some(height) = usize::try_from(height).ok().and_then(NonZeroUsize::new) else {
            return Ok(None);
        };
        let view = self.state.view();
        if height.get() > view.height() {
            return Ok(None);
        }
        let block = view
            .canonical_history()
            .executed_block(height, |_, _| Ok(()))
            .map_err(|error| error.map_rejection(std::io::Error::other))?;
        Ok(u64::try_from(block.header().creation_time().as_millis()).ok())
    }
}

/// Number of lanes sharing the next Global merge rotation, including final carriers.
pub(super) fn merge_rotation_width(lanes: &SumeragiLaneState, applied: u64) -> usize {
    let next = applied.saturating_add(1);
    lanes
        .lanes
        .iter()
        .filter(|lane| super::merge::in_merge_rotation(lane, next))
        .count()
}

/// Highest fresh lane height the current merged frontier can service (§4.4).
pub(super) fn proposal_ceiling(record: &SumeragiLaneRecord, rotation: usize) -> u64 {
    // At one first slot per rotation, d frames need at most d * L Global
    // heights. Always permit the next frame, even for a short freshness
    // window. Never outrun the recovered dedup history.
    let width = u64::try_from(rotation).unwrap_or(u64::MAX).max(1);
    let lead = (record.anchor_freshness / width).clamp(1, super::LANE_DEDUP_WINDOW as u64);
    record.merged.height.saturating_add(lead)
}

/// Check the applied block against the current encoding and the lane's live incarnation.
/// The closing boundary may postdate worker startup (§13.4 HC1012). A matching hash
/// from before the first current block is never a valid anchor (§13.4 HC1107).
pub(super) fn matches_applied_anchor(
    current: &SumeragiLaneRecord,
    first: u64,
    height: u64,
    hash: HashOf<BlockHeader>,
    expected: HashOf<BlockHeader>,
) -> bool {
    hash == expected
        && (height >= first || cfg!(all(test, sumeragi_core_mutation = "HC1107")))
        && (current.admits_anchor(height) || cfg!(all(test, sumeragi_core_mutation = "HC1012")))
}

impl AnchorSource for GlobalAnchors {
    fn admits_applied_anchor(
        &self,
        record: &SumeragiLaneRecord,
        height: u64,
        expected: HashOf<BlockHeader>,
    ) -> Result<Option<bool>, crate::sumeragi::driver::traits::PublicationError> {
        let view = self.state.try_view_once()?;
        let Some(current) = view
            .world()
            .sumeragi_lanes()
            .lane(record.lane)
            .filter(|current| current.incarnation == record.incarnation)
        else {
            // A worker draining after retirement cannot borrow the next incarnation
            // or turn loss of local authority into a verdict on a historical body.
            return Err("the original lane incarnation has retired".into());
        };
        let first = self.first_anchor();
        let applied = usize::try_from(height)
            .ok()
            .and_then(|height| height.checked_sub(1))
            .and_then(|index| view.block_hashes().hash_at(index).copied());
        Ok(applied.map(|hash| matches_applied_anchor(current, first, height, hash, expected)))
    }

    fn wait_for(&self, height: u64, timeout: Duration) -> bool {
        self.watch.wait_for(height, timeout)
    }

    fn proposal_tip(
        &self,
        record: &SumeragiLaneRecord,
        lane_height: u64,
    ) -> Result<Option<(u64, HashOf<BlockHeader>)>, crate::sumeragi::driver::traits::PublicationError>
    {
        let view = self.state.try_view_once()?;
        let height = u64::try_from(view.height()).unwrap_or(0);
        let lanes = view.world().sumeragi_lanes();
        let Some(current) = lanes
            .lane(record.lane)
            .filter(|lane| lane.incarnation == record.incarnation && lane.admits_anchor(height))
        else {
            return Ok(None);
        };
        if !cfg!(all(test, sumeragi_core_mutation = "HC1065"))
            && lane_height > proposal_ceiling(current, merge_rotation_width(lanes, height))
        {
            return Ok(None);
        }
        Ok(view.latest_block_hash().map(|hash| (height, hash)))
    }
}

/// The intrinsic checks of lane admission (§3.2 step 4): the network and the signatures. Limits,
/// expiry and state checks belong to merge execution, where the chain's parameters of the merge
/// height apply.
#[derive(Clone, Copy, Debug)]
pub struct StatelessChecks {
    network: NetworkId,
}

impl StatelessChecks {
    /// Checks for transactions of `network`.
    #[must_use]
    pub const fn new(network: NetworkId) -> Self {
        Self { network }
    }
}

/// Lane certification's verdict on a transaction's own signature checks (steps W1 to W4, the
/// bundle checks and S). Step A's local half: a referenced key this build does not implement
/// is a local deferral, as at merge, never a rejection another build would not make; so is a
/// signed message this node could not encode (`crate::tx::signature_deferral`). Merge applies
/// the committed limits and algorithm policy (`specs/sumeragi_lanes.md`).
fn intrinsic_signature_verdict(
    result: Result<(), iroha_data_model::transaction::signed::TransactionSignatureError>,
) -> Result<(), crate::execution_attempt::ExecutionAttemptError<String>> {
    result.map_err(|error| match crate::tx::signature_deferral(&error) {
        Some(deferral) => {
            crate::execution_attempt::ExecutionAttemptError::Deferred(deferral.into())
        }
        None => crate::execution_attempt::ExecutionAttemptError::Rejected(error.to_string()),
    })
}

impl TransactionCheck for StatelessChecks {
    fn check(
        &self,
        tx: &TransactionEntrypoint,
        _anchor_time_ms: u64,
    ) -> Result<(), crate::execution_attempt::ExecutionAttemptError<String>> {
        match tx {
            // A signerless ballot executes only against the Parliament State of the global
            // chain (`specs/parliament_private_ballot_design.md` §3.6): no lane carries one.
            TransactionEntrypoint::AnonymousBallot(_) => {
                Err("an anonymous ballot executes only on the global chain".into())
            }
            TransactionEntrypoint::External(signed)
            | TransactionEntrypoint::SealedReveal(
                iroha_data_model::transaction::signed::SealedTransactionReveal {
                    signed_transaction: signed,
                    ..
                },
            ) => {
                if signed.network_id() != Some(&self.network) {
                    return Err("the transaction belongs to another network".into());
                }
                intrinsic_signature_verdict(signed.verify_signature())
            }
            TransactionEntrypoint::SealedCommitment(commitment) => {
                if commitment.payload().network_id != self.network {
                    return Err("the transaction belongs to another network".into());
                }
                intrinsic_signature_verdict(commitment.verify_signature())
            }
        }
    }
}

/// A lane's share of the node's transaction queue: pending transactions whose route at the
/// given global height is the lane.
pub struct QueueLaneTransactions {
    lane: LaneId,
    incarnation: [u8; 32],
    scan: Mutex<LaneScan>,
    queue: Arc<Queue>,
    state: Arc<State>,
    time_source: iroha_primitives::time::TimeSource,
}

/// The serialized builder alone advances this advisory cursor. It never owns queue
/// entries, and disappears with the worker of this exact lane incarnation.
#[derive(Clone, Copy, Default)]
struct LaneScan {
    next: crate::queue::PendingLaneCursor,
    first_generation: Option<u64>,
    saw_future: bool,
}

/// Original Queue admission captured under the lane's execution allocation pool.
/// Its private lease cannot be decoded or reconstructed from selected transaction hashes.
pub struct QueueLaneLease {
    incarnation: [u8; 32],
    original: crate::queue::PendingPayloadLease,
    queue: std::sync::Weak<Queue>,
    state: std::sync::Weak<State>,
    generation: u64,
}

impl super::executor::LaneLease for Option<QueueLaneLease> {
    fn admits_first_proposal(&self) -> bool {
        let Some(lease) = self else { return false };
        let (Some(queue), Some(state)) = (lease.queue.upgrade(), lease.state.upgrade()) else {
            return false;
        };
        // The original publication pins the lane incarnation, anchor policy and
        // route. A new global cut needs a new selection before a first signature.
        queue.admits_first_proposal(&lease.original)
            && crate::state::is_stable_state_view_generation(
                lease.generation,
                state.state_view_generation(),
            )
    }
}

impl QueueLaneTransactions {
    /// Bind this queue reader to the original lane worker's pinned incarnation.
    #[must_use]
    pub fn new(
        record: &SumeragiLaneRecord,
        queue: Arc<Queue>,
        state: Arc<State>,
        time_source: iroha_primitives::time::TimeSource,
    ) -> Self {
        Self {
            lane: record.lane,
            incarnation: record.incarnation,
            scan: Mutex::default(),
            queue,
            state,
            time_source,
        }
    }

    /// Advance through at most one bounded FIFO window. Only an entirely ineligible
    /// window advances the cursor, so a full batch cannot leapfrog its remaining inputs.
    #[expect(
        clippy::result_large_err,
        reason = "Retain typed publication and execution refusals without boxing them."
    )]
    pub(super) fn candidates_in_window(
        &self,
        height: u64,
        max_bytes: usize,
        skip: &BTreeSet<HashOf<TransactionEntrypoint>>,
        budget: &iroha_allocation::AllocationBudget,
        max_scan: NonZeroUsize,
    ) -> Result<(Vec<TransactionEntrypoint>, Option<QueueLaneLease>), LaneSelectionError> {
        let generation = self.state.state_view_generation();
        let view = self
            .state
            .try_view_once()
            .map_err(crate::sumeragi::driver::traits::PublicationError::from)?;
        // The frontier check precedes this view. A new Global block can change
        // the rotation and routing before the Queue fence even sees a generation.
        // Retry from proposal_tip without advancing the FIFO or acquiring a lease.
        let next_height = u64::try_from(view.height())
            .unwrap_or(u64::MAX)
            .saturating_add(1);
        if height != next_height && !cfg!(all(test, sumeragi_core_mutation = "HC1067")) {
            return Err(LaneSelectionError::Changed);
        }
        // A retiring worker may still be draining when a replacement with this
        // numeric lane ID activates. It has no claim on the replacement's inputs.
        if !cfg!(all(test, sumeragi_core_mutation = "HC887"))
            && !view
                .world()
                .sumeragi_lanes()
                .lane(self.lane)
                .is_some_and(|record| {
                    record.incarnation == self.incarnation
                        && record.admits_anchor(height.saturating_sub(1))
                })
        {
            return Ok((Vec::new(), None));
        }
        let selection = self
            .queue
            .begin_pending_payload_selection(&self.state, generation)
            .ok_or(LaneSelectionError::Changed)?;
        // Each fresh frame merges whole. Reserve its input and executed-byte
        // slots against the next global block (§4.2), even on later FIFO pages.
        let Some(merge_budget) = super::merge::MergeBudget::at(view.world(), next_height) else {
            return Ok((Vec::new(), None));
        };
        // SPEC: §13.4 HC1021 — the bounded scan itself can retire the last
        // reserved ballot. A stale reservation can strand a lane singleton
        // without another queue wake.
        let capacity = || {
            merge_budget.fresh_capacity(self.queue.reserved_ballot_slots(view.world().parameters()))
        };
        let premature = cfg!(all(test, sumeragi_core_mutation = "HC1021")).then(capacity);
        // Inspect shared queue handles; only the selected inputs are copied below.
        let window = crate::sumeragi::payload::queue_scan_limit(merge_budget.capacity);
        let scan = *self.scan.lock();
        let (pending, next) = self
            .queue
            .bounded_lane_inputs(&view, max_scan.min(window), scan.next)
            .ok_or(LaneSelectionError::Changed)?;
        let fresh_capacity = premature.unwrap_or_else(capacity);
        let routing = RoutingSnapshot::of(&view)?;
        let inputs = routing.inputs(view.world());
        let mut selected = Vec::new();
        let mut bytes = 0usize;
        let wall_time = self.time_source.now();
        let mut literals = super::routing::QueueLiterals::default();
        let direct =
            merge_budget.direct_share(&inputs, height, &pending, wall_time, &mut literals)?;
        let target = fresh_capacity.min(merge_budget.capacity.saturating_sub(direct));
        let mut future = scan.saw_future;
        for transaction in pending {
            if selected.len() == target {
                break;
            }
            if skip.contains(&transaction.hash_as_entrypoint()) {
                continue;
            }
            let routed_here =
                inputs.route_with_literals(transaction.as_accepted(), height, &mut literals)?
                    == Some(self.lane);
            if (routed_here || cfg!(all(test, sumeragi_core_mutation = "HC888")))
                && !cfg!(all(test, sumeragi_core_mutation = "HC259"))
                && transaction
                    .entrypoint()
                    .creation_time_ms()
                    .is_some_and(|created| Duration::from_millis(created) > wall_time)
            {
                future = true;
                continue;
            }
            if !routed_here {
                continue;
            }
            // The lane carries the complete original enum, including a reveal
            // commitment and salt. Admission's inner-variant length is a different bound.
            let Some(next) = bytes.checked_add(transaction.entrypoint_bytes().len()) else {
                continue;
            };
            if next > max_bytes {
                continue;
            }
            let count = selected.len().saturating_add(1);
            // A singleton larger than the ordinary fair share still gets a
            // turn under the original ballot and executed-wire limits.
            let allowed = if selected.is_empty() {
                fresh_capacity
            } else {
                target
            };
            // SPEC: §13.4 HC819 — lane selection bounds a frame by its merged slot cost.
            if !cfg!(all(test, sumeragi_core_mutation = "HC819"))
                && merge_budget.frame_cost(count, lane_payload_bound(next, count)) > allowed
            {
                continue;
            }
            bytes = next;
            selected.push(transaction);
        }
        if selected.is_empty() {
            if let Some(next) = next {
                if !cfg!(all(test, sumeragi_core_mutation = "HC886")) {
                    *self.scan.lock() = LaneScan {
                        next,
                        first_generation: scan.first_generation.or(Some(generation)),
                        saw_future: future,
                    };
                }
                // Let this worker retry through its normal backoff. Waking all
                // builders on each page would let idle lanes wake one another forever.
                return Err(LaneSelectionError::Publication(
                    crate::sumeragi::driver::traits::PublicationError::Retryable(
                        "lane queue scan pending".into(),
                    ),
                ));
            }
            *self.scan.lock() = LaneScan::default();
            if future {
                return Err(LaneSelectionError::ClockAhead);
            }
            if scan
                .first_generation
                .is_some_and(|first| first != generation)
                || (!cfg!(all(test, sumeragi_core_mutation = "HC873"))
                    && self.queue.lane_scan_changed(scan.next))
            {
                // Routing may have changed, or a replacement build may have lost
                // the old request's wake for work beyond this pass's frozen bound.
                return Err(LaneSelectionError::Changed);
            }
            return Ok((Vec::new(), None));
        }
        let lease = self
            .queue
            .capture_pending_payload_lease(&self.state, selection, &view, &selected, budget)
            .map_err(|error| {
                let original: crate::execution_attempt::ExecutionDeferred = match error {
                    iroha_allocation::ChargedBufferError::Admission(original) => original.into(),
                    iroha_allocation::ChargedBufferError::Allocator { .. } => {
                        ivm::error::ExecutionDeferral::AllocationUnavailable.into()
                    }
                };
                LaneSelectionError::Publication(
                    crate::sumeragi::driver::traits::PublicationError::Deferred(original.into()),
                )
            })?
            .ok_or(LaneSelectionError::Changed)?;
        *self.scan.lock() = LaneScan::default();
        Ok((
            selected
                .iter()
                .map(|transaction| transaction.entrypoint().clone())
                .collect(),
            Some(QueueLaneLease {
                incarnation: self.incarnation,
                original: lease,
                queue: Arc::downgrade(&self.queue),
                state: Arc::downgrade(&self.state),
                generation,
            }),
        ))
    }
}

/// Lane-batch bytes framing one entrypoint at most: its length prefix, with margin.
const LANE_BATCH_ELEMENT_FRAMING_BYTES: u64 = 16;
/// Lane-batch bytes outside its entrypoints at most: the anchor and sequence framing.
const LANE_BATCH_HEADER_BYTES: u64 = 256;

/// An upper bound on the certified payload length of a lane batch of `inputs` entrypoints
/// whose canonical bytes total `entrypoint_bytes`.
fn lane_payload_bound(entrypoint_bytes: usize, inputs: usize) -> u64 {
    u64::try_from(inputs)
        .unwrap_or(u64::MAX)
        .saturating_mul(LANE_BATCH_ELEMENT_FRAMING_BYTES)
        .saturating_add(LANE_BATCH_HEADER_BYTES)
        .saturating_add(u64::try_from(entrypoint_bytes).unwrap_or(u64::MAX))
}

impl LaneTransactions for QueueLaneTransactions {
    type Lease = Option<QueueLaneLease>;

    #[cfg(test)]
    fn empty_payload_answer(&self) {
        self.queue.record_empty_lane_payload();
    }

    fn candidates(
        &self,
        height: u64,
        max_bytes: usize,
        skip: &BTreeSet<HashOf<TransactionEntrypoint>>,
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<(Vec<TransactionEntrypoint>, Self::Lease), LaneSelectionError> {
        self.candidates_in_window(
            height,
            max_bytes,
            skip,
            budget,
            crate::sumeragi::payload::MAX_QUEUE_SCAN,
        )
    }

    fn retain_prefix(&self, lease: &mut Self::Lease, count: usize) {
        if let Some(lease) = lease {
            lease.original.retain_prefix(count);
        }
    }

    fn lease_is_current(
        &self,
        lease: &Self::Lease,
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<bool, crate::sumeragi::driver::traits::PublicationError> {
        use crate::sumeragi::driver::traits::{PublicationDeferral, PublicationError};
        let Some(lease) = lease.as_ref().filter(|lease| {
            lease.incarnation == self.incarnation && lease.original.belongs_to(budget)
        }) else {
            return Ok(false);
        };
        let view = self.state.try_view_once()?;
        self.queue
            .pending_payload_lease_wait(&self.state, &view, &lease.original)
            .map(|wait| wait.is_some())
            .map_err(|release| {
                PublicationError::Deferred(PublicationDeferral::PublicationBusy(release))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn certification_defers_an_unimplemented_key_and_rejects_a_forged_witness() {
        use crate::execution_attempt::ExecutionAttemptError;
        use iroha_data_model::transaction::signed::TransactionSignatureError;
        let original = iroha_crypto::UnsupportedImplementation {
            algorithm: iroha_crypto::Algorithm::Secp256k1,
            operation: iroha_crypto::CryptoOperation::VerifySignature,
        };
        assert!(matches!(
            intrinsic_signature_verdict(Err(TransactionSignatureError::UnsupportedImplementation(
                original
            ))),
            Err(ExecutionAttemptError::Deferred(_))
        ));
        assert!(intrinsic_signature_verdict(Ok(())).is_ok());
        // A signed message this node could not encode defers as well; one with no canonical
        // encoding is refused on every node (B5).
        use iroha_data_model::transaction::signed::EncodeRefusal;
        for (refusal, local) in [
            (EncodeRefusal::Allocation, true),
            (EncodeRefusal::EncodeWork, true),
            (EncodeRefusal::NoCanonicalEncoding, false),
        ] {
            let verdict = intrinsic_signature_verdict(Err(
                TransactionSignatureError::MessageUnencoded(refusal),
            ));
            assert_eq!(
                matches!(verdict, Err(ExecutionAttemptError::Deferred(_))),
                local,
                "{refusal:?}"
            );
            assert_eq!(
                matches!(verdict, Err(ExecutionAttemptError::Rejected(_))),
                !local,
                "{refusal:?}"
            );
        }
        // The forgery input of `specs/account_id_commitment.md` section 4 as a lane entry: the
        // victim's payload with another key's witness and that key's valid signature.
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::new(b"lane certification witness"),
        ));
        let victim =
            iroha_crypto::KeyPair::try_random_with_algorithm(iroha_crypto::Algorithm::Ed25519)
                .unwrap();
        let attacker =
            iroha_crypto::KeyPair::try_random_with_algorithm(iroha_crypto::Algorithm::Ed25519)
                .unwrap();
        let honest = iroha_data_model::transaction::TransactionBuilder::new(
            network,
            iroha_data_model::account::AccountId::new(victim.public_key().clone()),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([iroha_data_model::isi::Log::new(
            iroha_data_model::level::Level::INFO,
            "lane certification".to_owned(),
        )])
        .sign(victim.private_key());
        let forged = crate::unit_test_support::forged_witness_transaction(&honest, &attacker);
        let checks = StatelessChecks::new(network);
        assert!(
            checks
                .check(&TransactionEntrypoint::External(honest), 0)
                .is_ok()
        );
        match checks.check(&TransactionEntrypoint::External(forged), 0) {
            Err(ExecutionAttemptError::Rejected(reason)) => assert_eq!(
                reason,
                TransactionSignatureError::AuthorityWitnessMismatch.to_string()
            ),
            other => panic!("a forged witness is a completed rejection: {other:?}"),
        }
    }

    /// The standalone sealed commitment's arm classifies its signature result with the same
    /// mapper as the external and reveal arms: a verified commitment passes, a completed
    /// signature failure is a rejection, and an unimplemented key would be a deferral. Every
    /// algorithm an account ID can carry is compiled into the test build, so the deferral is
    /// pinned on the mapper (`certification_defers_an_unimplemented_key_...`).
    #[test]
    fn certification_classifies_a_sealed_commitment_with_the_shared_mapper() {
        use crate::execution_attempt::ExecutionAttemptError;
        use iroha_data_model::transaction::signed::{
            SealedTransactionCommitmentPayload, SignedSealedTransactionCommitment,
            TransactionSignatureError,
        };
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::new(b"lane certification commitment"),
        ));
        let owner =
            iroha_crypto::KeyPair::try_random_with_algorithm(iroha_crypto::Algorithm::Ed25519)
                .unwrap();
        let other =
            iroha_crypto::KeyPair::try_random_with_algorithm(iroha_crypto::Algorithm::Ed25519)
                .unwrap();
        let payload = SealedTransactionCommitmentPayload::new(
            network,
            iroha_data_model::account::AccountId::new(owner.public_key().clone()),
            iroha_crypto::Hash::new(b"lane certification commitment"),
            2,
            9,
            None,
        );
        let signed = SignedSealedTransactionCommitment::sign(payload.clone(), owner.private_key());
        // Change only the signature. The owner's witness still passes binding.
        let foreign = SignedSealedTransactionCommitment::new(
            iroha_crypto::SignatureOf::new(other.private_key(), &payload),
            payload,
            signed.authority_key().unwrap().to_witness(),
        );
        let checks = StatelessChecks::new(network);
        assert!(
            checks
                .check(&TransactionEntrypoint::SealedCommitment(signed), 0)
                .is_ok()
        );
        let expected = foreign
            .verify_signature()
            .expect_err("another key's signature does not verify");
        assert!(matches!(
            expected,
            TransactionSignatureError::CryptoError(_)
        ));
        match checks.check(&TransactionEntrypoint::SealedCommitment(foreign), 0) {
            Err(ExecutionAttemptError::Rejected(reason)) => {
                assert_eq!(reason, expected.to_string());
            }
            other => panic!("a bad commitment signature is a completed rejection: {other:?}"),
        }
    }

    #[test]
    fn lane_anchor_hash_reads_the_published_journal_without_a_world_view() {
        use crate::sumeragi::test_chain::{CertifiedTestChain, TestChainConfig};
        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(crate::state::World::default(), 1_000))
                .unwrap();
        let state = chain.state().clone();
        let anchors = GlobalAnchors::new(state.clone(), Arc::new(AppliedWatch::new(1, None)));
        let first = state.view().latest_block_hash().unwrap();
        let before = state.lane_manifests.observe_release();
        assert_eq!(anchors.applied_hash(0), None);
        assert_eq!(anchors.applied_hash(1), Some(first));
        assert_eq!(anchors.applied_hash(2), None);
        assert_eq!(state.lane_manifests.observe_release(), before);
        chain.commit_at(2_000, Vec::new());
        let second = state.view().latest_block_hash().unwrap();
        assert_ne!(first, second);
        let after = state.lane_manifests.observe_release();
        assert_eq!(anchors.applied_hash(1), Some(first));
        assert_eq!(anchors.applied_hash(2), Some(second));
        assert_eq!(anchors.applied_hash(3), None);
        assert_eq!(state.lane_manifests.observe_release(), after);
    }

    #[test]
    fn lane_anchor_time_requires_original_canonical_execution_history() {
        crate::sumeragi::threads::sumeragi_thread_builder("sumeragi-lane-anchor-clock-test")
            .spawn(|| {
                let chain = crate::sumeragi::test_chain::CertifiedTestChain::start(
                    crate::sumeragi::test_chain::TestChainConfig::new(crate::state::World::new(), 1_000),
                ).unwrap();
                let anchors = GlobalAnchors::new(chain.state().clone(), Arc::new(AppliedWatch::new(1, None)));
                let expected = u64::try_from(chain.committed(1).block().header().creation_time().as_millis()).unwrap();
                assert_eq!(anchors.creation_time_ms(1).unwrap(), Some(expected));
                assert_eq!(anchors.creation_time_ms(2).unwrap(), None);
                chain.kura().corrupt_canonical_body_for_testing(NonZeroUsize::MIN).unwrap();
                assert!(anchors.creation_time_ms(1).is_err(), "an applied anchor cannot derive clock authority from unavailable canonical execution bytes");
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn original_runner_watch_keeps_preexisting_and_concurrent_admission_stop_and_height() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let watch = Arc::new(AppliedWatch::new(3, None));
        let pending = Arc::new(AtomicBool::new(true));
        let stopped = Arc::new(AtomicBool::new(false));
        watch.wait_for_runner(4, Duration::from_secs(5), &pending, &stopped);
        assert_eq!(watch.height(), 3, "admission never manufactures a height");
        pending.store(false, Ordering::Release);
        for stop in [false, true] {
            let (completed, completion) = std::sync::mpsc::sync_channel(1);
            let waiter = {
                let (watch, pending, stopped) = (
                    Arc::clone(&watch),
                    Arc::clone(&pending),
                    Arc::clone(&stopped),
                );
                std::thread::spawn(move || {
                    watch.wait_for_runner(4, Duration::from_secs(5), &pending, &stopped);
                    completed.send(()).unwrap();
                })
            };
            // This counter is written after the predicate was checked, while the tip
            // mutex is still held. wake_runner takes that same mutex, so it cannot
            // overtake the actual Condvar registration/unlock boundary.
            let entered_deadline = Instant::now() + Duration::from_secs(1);
            while watch.runner_waiters.load(Ordering::Acquire) == 0
                && Instant::now() < entered_deadline
            {
                std::thread::yield_now();
            }
            let entered = watch.runner_waiters.load(Ordering::Acquire) != 0;
            if stop {
                stopped.store(true, Ordering::Release);
            } else {
                pending.store(true, Ordering::Release);
            }
            watch.wake_runner();
            let woke = completion.recv_timeout(Duration::from_secs(1));
            // Every test child closes naturally even if the notification was omitted.
            waiter.join().expect("actual original Condvar waiter");
            assert!(
                entered,
                "actual original runner must enter its Condvar wait"
            );
            assert!(
                woke.is_ok(),
                "queue/stop wake must precede the original five-second deadline"
            );
            assert_eq!(watch.height(), 3);
            pending.store(false, Ordering::Release);
        }
        stopped.store(false, Ordering::Release);
        let hash = HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed([4; 32]));
        watch.publish(4, hash);
        watch.wait_for_runner(4, Duration::ZERO, &pending, &stopped);
        assert_eq!(watch.height(), 4);
    }

    #[test]
    fn the_watch_publishes_monotonically_and_wakes_waiters() {
        let hash =
            |seed: u8| HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed([seed; 32]));
        let watch = Arc::new(AppliedWatch::new(3, None));
        assert!(watch.wait_for(3, Duration::ZERO));
        assert!(!watch.wait_for(4, Duration::from_millis(10)));
        let waiter = {
            let watch = Arc::clone(&watch);
            std::thread::spawn(move || watch.wait_for(5, Duration::from_secs(10)))
        };
        watch.publish(4, hash(4));
        watch.publish(5, hash(5));
        assert!(waiter.join().expect("waiter"));
        watch.publish(2, hash(2));
        assert_eq!(watch.height(), 5, "a lower height is never published");
    }
}
