//! Availability authority from the original native State and authenticated historical carriers.
//!
//! Stored lane/body artifacts never select their own epoch, committee, layout or instance.
//! Historical lane incarnations are recovered from the original context archive and complete
//! certified prefix, including after retirement removes them from the current World projection.

#[cfg(test)]
use super::certified_chain::CertifiedChain;
use crate::execution_attempt::ExecutionAttemptError as Attempt;
use parking_lot::Mutex;
use std::{io, sync::Arc};

use iroha_data_model::{
    NetworkId,
    sumeragi_finality::{ScheduledConfig, ScheduledSlot},
};
use iroha_model_base::topology::LaneId;
use iroha_sumeragi::{availability::SourceConfig, types::Hash32};

use super::{
    availability_schedule::AvailabilitySchedule,
    certified_chain::authenticated_instance,
    crypto::BlsCrypto,
    lanes::{
        incarnation_instance,
        original::LaneCutTip,
        registry::{LaneStoreAuthorities, LaneStoreAuthority},
    },
};
use crate::{
    query::native_receipts::lane_payload::{LaneAuthority, LanePayloadError},
    state::{
        AuthenticatedExecutionIdentity, NativeExecutionTip, State, StateReadOnly,
        StateViewReleases, WorldReadOnly,
    },
};

pub mod history;
mod parent_ladder;
mod selection;
mod taira;
use history::{HistoryScan, LanePrefix};
use parent_ladder::ParentLadder;

fn invalid(error: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}
fn pending(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::WouldBlock, reason)
}

// Physical contention stays in the original typed I/O source. The append driver retains
// its exact release owner; runtime allocation/decoder refusal keeps its existing carrier.
fn state_view_error(error: crate::state::StateViewError) -> Attempt<io::Error> {
    match error {
        crate::state::StateViewError::Runtime(crate::state::LaneLifecycleError::NposPolicy(
            Attempt::Deferred(reason),
        )) => Attempt::Deferred(reason),
        error => {
            let kind = if matches!(error, crate::state::StateViewError::Busy(_)) {
                io::ErrorKind::WouldBlock
            } else {
                io::ErrorKind::InvalidData
            };
            io::Error::new(kind, error).into()
        }
    }
}

/// Resolve global authority under one immutable configured instance and original State owner.
pub struct NativeGlobalAvailability {
    state: Arc<State>,
    instance: Hash32,
    crypto: Arc<BlsCrypto>,
    // Node-local descending progress only, bound to the complete original published tip.
    // No State view, frame, schedule or certificate verdict survives a call here.
    parent_cursor: Mutex<Option<(NativeExecutionTip, AuthenticatedExecutionIdentity)>>,
    // Resumption points for long walks. A later tip must prove that it descends from the owner.
    parent_ladder: Mutex<Option<ParentLadder>>,
}
impl NativeGlobalAvailability {
    /// Bind the supplied instance to State's authenticated signed genesis and configured chain.
    /// Genesis must already be applied; its hash is the exact network identifier.
    ///
    /// # Errors
    /// Genesis cannot be authenticated, or the supplied instance does not name that genesis.
    pub fn new(
        state: Arc<State>,
        instance: Hash32,
        crypto: Arc<BlsCrypto>,
    ) -> Result<Self, Attempt<io::Error>> {
        let expected = {
            let view = state.try_view_once().map_err(state_view_error)?;
            authenticated_instance(&view).map_err(|error| {
                if cfg!(all(test, sumeragi_core_mutation = "HC47")) {
                    invalid(error).into()
                } else {
                    error.map_rejection(invalid)
                }
            })?
        };
        if expected != instance {
            return Err(invalid("global availability instance differs from State").into());
        }
        Ok(Self {
            state,
            instance,
            crypto,
            parent_cursor: Mutex::new(None),
            parent_ladder: Mutex::new(None),
        })
    }

    fn resolve(&self, height: u64) -> Result<Option<ScheduledConfig>, Attempt<io::Error>> {
        if height <= 1 {
            return Ok(None);
        }
        let view = self.state.try_view_once().map_err(state_view_error)?;
        if view.kura().native_consensus_gate().is_closed() {
            return Err(
                io::Error::other("native storage gate is closed; restart is required").into(),
            );
        }
        let tip = view
            .native_execution_tip()
            .ok_or_else(|| pending("original native execution is not published"))?;
        if tip.height() != view.height() as u64
            || Some(tip.iroha_hash()) != view.latest_block_hash()
        {
            return Err(
                invalid("native execution tip differs from captured State publication").into(),
            );
        }
        if view.kura().has_taira_archive() {
            let archived = view
                .kura()
                .taira_archived_parent()
                .ok_or_else(|| invalid("Taira has no audited availability predecessor"))?;
            if height <= archived.height() {
                return Err(
                    invalid("archived Taira decisions have no current body authority").into(),
                );
            }
            if height.checked_sub(1) == Some(archived.height()) {
                if authenticated_instance(&view).map_err(|e| e.map_rejection(invalid))?
                    != self.instance
                {
                    return Err(invalid("archived Taira availability instance differs").into());
                }
                return taira::first_schedule(archived, height).map(Some);
            }
        }
        if view.kura().checkpoint_prefix_height() == height.checked_sub(1) {
            let sealed = super::certified_chain::portable_checkpoint_for_state(&view)
                .map_err(|error| error.map_rejection(invalid))?
                .ok_or_else(|| invalid("installed portable checkpoint disappeared"))?;
            if sealed.successor_header().instance != self.instance {
                return Err(invalid("portable global instance differs").into());
            }
            // Only the independently certified parent selects H+1 authority. The body
            // store still acquires and verifies the original complete H+1 carrier.
            return match &sealed
                .checkpoint()
                .certified_result()
                .commitment()
                .schedule
                .next
            {
                ScheduledSlot::Ready(config) if config.height == height => Ok(Some(config.clone())),
                _ => Err(invalid("portable parent has no exact next-height authority").into()),
            };
        }
        if height > tip.height() {
            return match view.world().consensus_schedule().get(height) {
                Some(ScheduledSlot::Ready(config)) => Ok(Some(config.clone())),
                Some(ScheduledSlot::PendingBoundary { .. }) | None => Ok(None),
            };
        }
        // The same original native tip authenticates every continuation. Its opaque cursor
        // only shortens node-local source work; the common native reader still rereads the
        // selected identity's original journal/frame/core/R/scope and every lower parent.
        // Copy fixed values before source I/O so callbacks never run beneath this mutex.
        let parent_height = height - 1;
        let parent = self
            .parent_receipt(&view, tip, parent_height)
            .map_err(|error| {
                if cfg!(all(test, sumeragi_core_mutation = "HC47")) {
                    invalid(error).into()
                } else {
                    error.map_rejection(invalid)
                }
            })?;
        if parent
            .header()
            .is_some_and(|header| header.instance != self.instance)
        {
            return Err(invalid("historical global instance differs").into());
        }
        // The requested body is never the source of its own parameters or authority.
        match &parent.commitment().schedule.next {
            ScheduledSlot::Ready(config) if config.height == height => {
                let config = config.clone();
                *self.parent_cursor.lock() =
                    Some((tip, AuthenticatedExecutionIdentity::of(&parent)));
                Ok(Some(config))
            }
            _ => Err(invalid("certified parent has no exact next-height authority").into()),
        }
    }
}
impl AvailabilitySchedule for NativeGlobalAvailability {
    fn instance(&self) -> Hash32 {
        self.instance
    }
    fn lane_cut_tip(&self) -> Option<crate::sumeragi::lanes::original::LaneCutTip> {
        None
    }
    fn checkpoint_headers(
        &self,
        first: u64,
        last: u64,
    ) -> Result<Option<Vec<iroha_sumeragi::message::BlockHeader>>, Attempt<io::Error>> {
        if self.state.kura().has_taira_archive() {
            let view = self.state.try_view_once().map_err(state_view_error)?;
            if view.kura().native_consensus_gate().is_closed()
                || authenticated_instance(&view).map_err(|error| error.map_rejection(invalid))?
                    != self.instance
            {
                return Err(
                    invalid("Taira startup is closed or belongs to another instance").into(),
                );
            }
            let archived = view
                .kura()
                .taira_archived_parent()
                .ok_or_else(|| invalid("Taira has no audited startup predecessor"))?;
            let budget = view.execution_budget();
            let hashes = view.block_hashes();
            return budget.with_deferred_refund_notifications(|_| {
                taira::startup_window(archived, self.instance, first, last, |height| {
                    let slot = usize::try_from(height - 1).map_err(invalid)?;
                    let proof = view
                        .kura()
                        .staged_taira_proof(height, &budget)
                        .map_err(|error| error.map_rejection(invalid))?;
                    if hashes.get(slot) != Some(&proof.block_header.hash()) {
                        return Err(
                            invalid("Taira startup slot differs from published State").into()
                        );
                    }
                    Ok(proof)
                })
                .map(Some)
            });
        }
        let Some(floor) = self.state.kura().checkpoint_prefix_height() else {
            return Ok(None);
        };
        if first <= 1 || last < first || last > floor {
            return Err(invalid("portable startup window is outside its certified prefix").into());
        }
        let view = self.state.try_view_once().map_err(state_view_error)?;
        let tip = view
            .native_execution_tip()
            .ok_or_else(|| invalid("portable startup history has no original native State tip"))?;
        if tip.height() != view.height() as u64
            || Some(tip.iroha_hash()) != view.latest_block_hash()
            || tip.height() < floor
        {
            return Err(
                invalid("portable startup history differs from its published State cut").into(),
            );
        }
        let count = usize::try_from(last - first + 1).map_err(invalid)?;
        let layout = std::alloc::Layout::array::<iroha_sumeragi::message::BlockHeader>(count)
            .map_err(invalid)?;
        norito::core::classify_decode_attempt(|| {
            norito::core::reserve_decode_allocation(layout.size())
        })
        .map_err(|error| {
            crate::execution_attempt::canonical_decode_attempt_error(error, invalid)
        })?;
        let mut headers = Vec::new();
        headers.try_reserve_exact(count).map_err(|original| {
            Attempt::Deferred(
                iroha_allocation::AllocatorRefusal::from_vec_reserve(original, layout).into(),
            )
        })?;
        let hashes = view.block_hashes();
        let proof_error =
            |message: &str| crate::sumeragi::checkpoint_prefix::Error::Invalid(message.into());
        let sealed = view
            .kura()
            .walk_checkpoint_prefix_lookup(
                view.chain_id(),
                *view.network_id(),
                hashes.len(),
                &|index| hashes.get(index).copied(),
                &mut |block| {
                    let height = block.header().height().get();
                    if height >= first && height <= last {
                        let header = block.core_header().ok_or_else(|| {
                            proof_error("portable non-genesis parent lost its core header")
                        })?;
                        if header.height != height || header.instance != self.instance {
                            return Err(proof_error(
                                "portable startup header differs from its original instance or height",
                            )
                            .into());
                        }
                        let copied = norito::core::classify_decode_attempt(|| {
                            let bytes = norito::encode_canonical(header)?;
                            norito::decode_canonical(&bytes)
                        })
                        .map_err(|error| {
                            crate::execution_attempt::canonical_decode_attempt_error(error, |error| {
                                proof_error(&error.to_string())
                            })
                        })?;
                        headers.push(copied);
                    }
                    Ok(())
                },
            )
            .map_err(|error| error.map_rejection(invalid))?
            .ok_or_else(|| invalid("portable startup proof disappeared"))?;
        let parent = sealed.checkpoint();
        if tip.root_scope() != parent.root_scope()
            || (tip.height() == floor
                && (tip.iroha_hash() != parent.header().hash()
                    || tip.core_hash() != parent.core_hash()
                    || tip.result() != parent.result()))
            || headers.len() != count
        {
            return Err(invalid(
                "portable startup headers differ from the original native authority",
            )
            .into());
        }
        Ok(Some(headers))
    }
    fn height_config(&self, height: u64) -> Result<Option<SourceConfig>, Attempt<io::Error>> {
        let Some(scheduled) = self.resolve(height)? else {
            return Ok(None);
        };
        let config = scheduled.height_config().map_err(invalid)?;
        self.crypto
            .admit_committee(scheduled.epoch.committee.iter().map(|member| {
                (
                    member.validator.public_key(),
                    member.proof_of_possession.as_slice(),
                )
            }))
            .map_err(|(index, error)| {
                invalid(format!("historical global member {index}: {error}"))
            })?;
        Ok(Some(config.into()))
    }
}

/// Identity of a scan that no lane has asked for. No carrier can create it, so this scan gives no
/// authority. It verifies the carriers and selects the lanes that it meets.
const FOLLOWER: (LaneId, [u8; 32]) = (LaneId::SINGLE, [0; 32]);
/// Carriers that the applied chain may be ahead of the verified prefix before it is followed.
const FOLLOW_LAG: u64 = 16;
/// Carriers that one turn verifies at most. The calling thread has other work as well.
const FOLLOW_TURN: u64 = 32;

/// Lane authority pinned to the native State's network, chain and actual BLS admission owner.
pub struct NativeLaneStoreAuthorities {
    state: Arc<State>,
    crypto: Arc<BlsCrypto>,
    scan: Mutex<Option<HistoryScan>>,
    // What the last completed scan verified, for the next lane and the next block. Only the
    // holder of the scan guard takes this guard, and never across a read.
    prefix: Mutex<Option<LanePrefix>>,
}
impl NativeLaneStoreAuthorities {
    /// Use State's original archive pool and the same BLS owner as the lane stores.
    #[must_use]
    pub fn new(state: Arc<State>, crypto: Arc<BlsCrypto>) -> Self {
        Self {
            state,
            crypto,
            scan: Mutex::new(None),
            prefix: Mutex::new(None),
        }
    }

    #[cfg(test)]
    fn historical_record(
        &self,
        lane: LaneId,
        incarnation: [u8; 32],
    ) -> Result<Option<LaneAuthority>, Attempt<io::Error>> {
        self.historical_lane(lane, incarnation)
            .map(|found| found.map(|(authority, _)| authority))
    }

    fn historical_lane(
        &self,
        lane: LaneId,
        incarnation: [u8; 32],
    ) -> Result<Option<(LaneAuthority, Option<LaneCutTip>)>, Attempt<io::Error>> {
        let budget = self.state.ivm_execution_budget();
        let read = || {
            // Physical reader notifications are independent of allocation refunds. Keep
            // their exact State sources outside the scan frame and inside its original pool.
            let mut releases = StateViewReleases::new(&self.state);
            self.historical_record_with_scan(lane, incarnation, &mut releases)
        };
        if cfg!(all(test, sumeragi_core_mutation = "HC351")) {
            read()
        } else {
            budget.with_deferred_refund_notifications(|_| read())
        }
    }

    // The original pool and physical reader scopes enclose every scan guard, including
    // progress/refusal, cancellation, terminal rejection, stale-cut cleanup and transfer.
    // Retire this frame before waking a caller that can reenter the full history reader;
    // its large original scan temporaries must not remain on the callback's stack.
    #[inline(never)]
    fn historical_record_with_scan(
        &self,
        lane: LaneId,
        incarnation: [u8; 32],
        releases: &mut StateViewReleases<'_>,
    ) -> Result<Option<(LaneAuthority, Option<LaneCutTip>)>, Attempt<io::Error>> {
        let mut pending_scan = self
            .scan
            .try_lock()
            .ok_or_else(|| pending("native authority scan is busy"))?;
        if pending_scan
            .as_ref()
            .is_some_and(|scan| !scan.matches(lane, &incarnation))
        {
            // A cancelled/evicted caller must not strand the original refused read forever.
            // Progress its exact owner first; no new request can replace it on refusal.
            if let Err(error) = pending_scan
                .as_mut()
                .expect("original pending scan")
                .complete()
            {
                if error.io_kind() != io::ErrorKind::WouldBlock {
                    *pending_scan = None;
                }
                return Err(error);
            }
            // This completed result belongs to the cancelled request. Explicitly abandon it,
            // returning its source/config charges before admitting the newly requested owner.
            // The verified prefix belongs to no request and stays.
            self.abandon_completed(pending_scan.take());
        }
        if pending_scan.is_none() {
            *pending_scan = self.open_resumed(releases, lane, incarnation)?;
        }
        let Some(scan) = pending_scan.as_mut() else {
            return Ok(None);
        };
        if let Err(error) = scan.complete() {
            if error.io_kind() != io::ErrorKind::WouldBlock {
                // A terminally rejected prefix grants no authority. Do not leave its poisoned
                // verifier occupying the sole retry slot for unrelated incarnation requests.
                *pending_scan = None;
            }
            return Err(error);
        }
        if !crate::state::is_stable_state_view_generation(
            scan.generation(),
            self.state.state_view_generation(),
        ) {
            // This completed prefix belongs to a different publication cut. A new lookup
            // starts against the new original cut; no authority has escaped this attempt. It
            // continues after the verified carriers, so new blocks cannot hold it back forever.
            self.abandon_completed(pending_scan.take());
            return Err(pending("native State publication changed during authority lookup").into());
        }
        let scan = pending_scan.take().expect("completed original scan");
        let lane_cut_tip = scan.lane_cut_tip();
        let (authority, verified) = scan.finish_lookup();
        self.retain_prefix(verified);
        Ok(authority.map(|authority| (authority, lane_cut_tip)))
    }

    // Open a scan at the present State and continue the retained prefix in it. The caller holds
    // the scan guard.
    fn open_resumed(
        &self,
        releases: &mut StateViewReleases<'_>,
        lane: LaneId,
        incarnation: [u8; 32],
    ) -> Result<Option<HistoryScan>, Attempt<io::Error>> {
        let mut opened = HistoryScan::open_retaining(releases, lane, incarnation)?;
        if let Some(scan) = opened.as_mut() {
            let mut prefix = self.prefix.lock();
            *prefix = prefix.take().and_then(|verified| scan.resume(verified));
        }
        Ok(opened)
    }

    // Verify at most `turn` carriers once the chain is `lag` carriers ahead of the prefix.
    fn follow_within(&self, lag: u64, turn: u64) -> Result<(), Attempt<io::Error>> {
        self.state
            .ivm_execution_budget()
            .with_deferred_refund_notifications(|_| {
                // As in a lookup, the State reader notices retire after the scan guard.
                let mut releases = StateViewReleases::new(&self.state);
                self.follow_with_scan(lag, turn, &mut releases)
            })
    }

    #[inline(never)]
    fn follow_with_scan(
        &self,
        lag: u64,
        turn: u64,
        releases: &mut StateViewReleases<'_>,
    ) -> Result<(), Attempt<io::Error>> {
        let (lane, incarnation) = FOLLOWER;
        let Some(mut pending_scan) = self.scan.try_lock() else {
            return Ok(());
        };
        if pending_scan.is_none() {
            // Without a prefix no lane has asked yet, and the first lookup makes the walk.
            let committed = u64::try_from(self.state.kura().blocks_count()).unwrap_or(u64::MAX);
            let behind = self
                .prefix
                .lock()
                .as_ref()
                .is_some_and(|prefix| committed.saturating_sub(prefix.height()) >= lag);
            if !behind {
                return Ok(());
            }
            *pending_scan = self.open_resumed(releases, lane, incarnation)?;
        }
        // A refused lookup keeps its slot. Its caller retries it.
        let Some(scan) = pending_scan
            .as_mut()
            .filter(|scan| scan.matches(lane, &incarnation))
        else {
            return Ok(());
        };
        match scan.advance(turn) {
            Ok(false) => Ok(()),
            Ok(true) => {
                self.abandon_completed(pending_scan.take());
                Ok(())
            }
            Err(error) => {
                if error.io_kind() != io::ErrorKind::WouldBlock {
                    *pending_scan = None;
                }
                Err(error)
            }
        }
    }

    // Drop the lane result of a completed scan and keep the prefix it has verified. The caller
    // still holds the scan guard.
    fn abandon_completed(&self, scan: Option<HistoryScan>) {
        self.retain_prefix(scan.and_then(|scan| scan.finish_lookup().1));
    }

    // A scan for one unfit lane gives no prefix, and then the retained one is still the best.
    fn retain_prefix(&self, verified: Option<LanePrefix>) {
        if let Some(verified) = verified {
            *self.prefix.lock() = Some(verified);
        }
    }
}

struct PinnedLaneAvailability {
    instance: Hash32,
    authority: LaneAuthority,
    lane_cut_tip: Option<LaneCutTip>,
}
impl AvailabilitySchedule for PinnedLaneAvailability {
    fn instance(&self) -> Hash32 {
        self.instance
    }
    fn height_config(&self, height: u64) -> Result<Option<SourceConfig>, Attempt<io::Error>> {
        if !self.authority.config().epoch.contains(height) {
            return Ok(None);
        }
        #[cfg(not(all(test, sumeragi_core_mutation = "HC1049")))]
        let config = self.authority.shared_config();
        #[cfg(all(test, sumeragi_core_mutation = "HC1049"))]
        let config = (*self.authority.shared_config()).clone();
        Ok(Some(config.into()))
    }
    fn lane_cut_tip(&self) -> Option<LaneCutTip> {
        self.lane_cut_tip
    }
}
impl LaneStoreAuthorities for NativeLaneStoreAuthorities {
    fn authority(
        &self,
        lane: LaneId,
        incarnation: &[u8; 32],
        instance: Hash32,
    ) -> Result<Option<LaneStoreAuthority>, Attempt<io::Error>> {
        let network: NetworkId = *self.state.network_id_ref();
        let expected = incarnation_instance(
            &*self.crypto,
            &network,
            self.state.chain_id_ref().as_ref(),
            lane,
            incarnation,
        );
        if expected != instance {
            return Err(invalid(
                "requested lane instance differs from native network and incarnation",
            )
            .into());
        }
        let Some((authority, lane_cut_tip)) = self.historical_lane(lane, *incarnation)? else {
            return Ok(None);
        };
        if authority.lane() != lane {
            return Err(invalid("selected original authority names another lane").into());
        }
        admit_lane_authority(&self.crypto, &authority, &self.state.ivm_execution_budget())?;
        Ok(Some(LaneStoreAuthority {
            schedule: Arc::new(PinnedLaneAvailability {
                instance,
                authority,
                lane_cut_tip,
            }),
        }))
    }

    fn follow(&self) {
        if let Err(error) = self.follow_within(FOLLOW_LAG, FOLLOW_TURN)
            && error.io_kind() != io::ErrorKind::WouldBlock
        {
            iroha_logger::warn!(%error, "sumeragi: the committed prefix of the lane stores was refused; the next lane lookup verifies it from genesis");
        }
    }
}

// The fixed native geometry bounds this credential view. Original PoPs stay in the creation
// frame, and each parsed member key keeps its exact charge from the caller's original pool
// until admission ends. A pool refusal admits no member. TODO(S8): fund the admitted-key cache;
// this owner does not account for its allocations.
pub(crate) fn admit_lane_authority(
    crypto: &BlsCrypto,
    authority: &LaneAuthority,
    budget: &iroha_allocation::AllocationBudget,
) -> Result<(), Attempt<io::Error>> {
    #[cfg(all(test, sumeragi_core_mutation = "HC1048"))]
    let substituted = iroha_allocation::AllocationBudget::new(budget.limit_bytes());
    #[cfg(all(test, sumeragi_core_mutation = "HC1048"))]
    let budget = &substituted;
    let mut members: [Option<(iroha_crypto::ChargedPublicKey, &[u8])>;
        iroha_model_base::topology::MAX_VALIDATORS_PER_HEIGHT] = std::array::from_fn(|_| None);
    let mut count = 0;
    authority
        .visit_members(|algorithm, key, proof| {
            let slot = members.get_mut(count).ok_or(LanePayloadError::Source)?;
            let key =
                iroha_crypto::PreparedPublicKeyDecode::try_from_material(algorithm, key, budget)
                    .map_err(|error| match error {
                        iroha_crypto::PublicKeyDecodeAdmissionError::Allocation(error) => {
                            LanePayloadError::Materialization(
                                iroha_allocation::PrepaidBufferError::Allocation(error),
                            )
                        }
                        iroha_crypto::PublicKeyDecodeAdmissionError::Codec(_) => {
                            LanePayloadError::Source
                        }
                    })?;
            *slot = Some((key, proof));
            count += 1;
            Ok(())
        })
        .map_err(history::payload_error)?;
    crypto
        .admit_committee(
            members[..count]
                .iter()
                .flatten()
                .map(|(key, proof)| (key.get(), *proof)),
        )
        .map_err(|(index, error)| invalid(format!("historical lane member {index}: {error}")))?;
    Ok(())
}

#[cfg(test)]
#[path = "runtime_availability/tests.rs"]
pub(in crate::sumeragi) mod tests;

#[cfg(test)]
mod refund_tests;

#[cfg(test)]
impl NativeLaneStoreAuthorities {
    /// Give the verified prefix back. Tests that compare the charges of a lookup alone call this
    /// first: the prefix keeps the last verified carrier and its header in the original pool.
    pub(in crate::sumeragi) fn release_prefix_for_test(&self) {
        drop(self.prefix.lock().take());
    }
    /// Probe the actual scan mutex without waiting in a synchronous reader callback.
    pub(in crate::sumeragi) fn scan_unlocked_for_reader_test(&self) -> bool {
        self.scan.try_lock().is_some()
    }
    /// Probe original State physical owners after the history reader retires.
    pub(in crate::sumeragi) fn assert_original_state_readers_available_for_test(&self) {
        self.state
            .assert_view_physical_fences_released_for_reader_test();
    }
}
