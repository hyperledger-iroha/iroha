//! The lane step of a global block (`specs/sumeragi_lanes.md` §2, §4.3 step 4, §6): after the
//! block's transactions execute, advance the merged frontiers, record the load sample, retire
//! lanes, reconcile fixed lanes with the policy, close stalled lanes and apply at most one
//! autoscale transition.
//!
//! The lane set is World state, so the step runs inside the execution output seal's finalizer
//! next to the schedule step: the Sumeragi executor passes the block's [`LaneStepInput`] with the
//! validation profile and takes the outcome after validation. Every rule reads committed data
//! only.

use iroha_crypto::Algorithm;
use iroha_data_model::{
    NetworkId,
    consensus::ConsensusKeyRole,
    nexus::MAX_ACTIVE_EXECUTION_LANES,
    parameter::system::SumeragiParameters,
    sumeragi_lanes::{
        SumeragiLaneFrontier, SumeragiLaneMember, SumeragiLanePolicy, SumeragiLaneRecord,
        SumeragiLaneSample, SumeragiLaneState,
    },
};
use iroha_model_base::{
    peer::PeerId,
    topology::{DataSpaceId, LaneId},
};
use thiserror::Error;

pub use super::custody::CustodyViolation;
use super::{lane_genesis_hash, lane_genesis_result, lane_policy, merge::LaneStepInput};
use crate::{
    state::{StateBlock, StateReadOnly, WorldReadOnly, live_consensus_key_pop_for_peer_with_role},
    sumeragi::{
        commitment::chain_hash,
        schedule::{ChainParamsRecord, canonical_committee, scheduled_committee},
    },
};

/// Domain tag of a lane incarnation.
pub const LANE_INCARNATION_TAG: &[u8] = b"iroha/sumeragi/lane/incarnation/v1";
/// Domain tag of an elastic committee rank.
pub const LANE_COMMITTEE_RANK_TAG: &[u8] = b"iroha/sumeragi/lane/committee-rank/v1";

/// The lane step of the block a [`StateBlock`] executes.
#[derive(Debug, Default)]
pub enum LaneStep {
    /// Not a Sumeragi block: the lane set is left alone.
    #[default]
    Off,
    /// Run after execution with this input.
    Requested(LaneStepInput),
    /// The outcome.
    Done,
    /// The original failed outcome moved to its caller; this overlay remains unsealable.
    FailedOwnerMoved,
}

/// Why a lane step failed; local custody remains typed and semantic failures are invalid.
#[derive(Debug, Error)]
pub enum LaneStepError {
    /// Original policy or custody work did not finish; a local owner invariant requires recovery.
    #[error("lane step deferred: {0}")]
    Deferred(#[from] crate::execution_attempt::ExecutionDeferred),
    /// A merge names a lane the state no longer has.
    #[error("merged lane {0} has no record")]
    MissingLane(LaneId),
    /// Original pinned stake custody or its global lifetime is invalid.
    #[error("lane custody: {0}")]
    Custody(CustodyViolation),
    /// The step never ran.
    #[error("the lane step did not run")]
    NotAdvanced,
}

impl From<crate::execution_attempt::ExecutionAttemptError<CustodyViolation>> for LaneStepError {
    fn from(error: crate::execution_attempt::ExecutionAttemptError<CustodyViolation>) -> Self {
        match error {
            crate::execution_attempt::ExecutionAttemptError::Rejected(reason) => {
                Self::Custody(reason)
            }
            crate::execution_attempt::ExecutionAttemptError::Deferred(original) => {
                Self::Deferred(original)
            }
        }
    }
}

impl StateBlock<'_> {
    /// Request the lane step of the block this overlay executes next.
    pub(crate) fn request_sumeragi_lanes(&mut self, input: LaneStepInput) {
        if !matches!(self.sumeragi_lanes_step, LaneStep::FailedOwnerMoved) {
            self.sumeragi_lanes_step = LaneStep::Requested(input);
        }
    }

    /// Run a requested lane step before the output seal completes.
    ///
    /// # Errors
    /// Retains and returns the real lane outcome; an unfinished transition cannot be sealed.
    pub(crate) fn advance_requested_sumeragi_lanes(&mut self) -> Result<(), LaneStepError> {
        let outcome = match std::mem::take(&mut self.sumeragi_lanes_step) {
            LaneStep::Requested(input) => advance(self, &input),
            LaneStep::Done => Ok(()),
            LaneStep::Off => return Ok(()),
            LaneStep::FailedOwnerMoved => {
                self.sumeragi_lanes_step = LaneStep::FailedOwnerMoved;
                return Err(crate::execution_attempt::ExecutionDeferred::from(
                    ivm::error::ExecutionDeferral::LocalInvariantViolation,
                )
                .into());
            }
        };
        match outcome {
            Ok(()) => {
                self.sumeragi_lanes_step = LaneStep::Done;
                Ok(())
            }
            Err(original) => {
                self.sumeragi_lanes_step = LaneStep::FailedOwnerMoved;
                Err(original)
            }
        }
    }
}

/// Run the lane step of the block `block` executes (height `h`).
///
/// # Errors
/// A merge or original custody binding is inconsistent, or local custody allocation refused.
pub fn advance(block: &mut StateBlock<'_>, input: &LaneStepInput) -> Result<(), LaneStepError> {
    let height = block._curr_block.height().get();
    let time_ms = u64::try_from(block._curr_block.creation_time().as_millis()).unwrap_or(u64::MAX);
    let policy = lane_policy(&block.world)?;
    let network = *block.network_id();
    let budget = block.pipeline_ivm_prepared_cache.execution_budget();
    let mut state = super::custody::admit_state(block.world.sumeragi_lanes.get(), budget)
        .map_err(super::custody::state_admission_attempt_error)
        .map_err(LaneStepError::from)?;
    apply_merges(&mut state, input, height)?;
    record_sample(&mut state, policy.as_ref(), input, height, time_ms, budget)?;
    super::custody::retire(&mut state, &block.world, height, || {
        crate::private_settlement::protocol::private_settlement_registered_incarnations_v1(
            &*block.world.private_settlement_staged_locks,
            &*block.world.private_settlement_lock_counts,
        )
    })
    .map_err(LaneStepError::from)?;
    let pool = |incarnation: &[u8; 32], size: u32| {
        elastic_committee(&block.world, height, incarnation, size)
    };
    let creation_capacity =
        super::custody::creation_capacity(&state, &block.world).map_err(LaneStepError::from)?;
    let lane_ceiling = policy
        .as_ref()
        .and_then(|policy| policy.autoscale.as_ref())
        .map_or(u64::MAX, |autoscale| {
            autoscale_lane_ceiling(
                super::merge::block_capacity(&block.world),
                block.world.parameters().sumeragi().block_cadence_ms().get(),
                autoscale.per_lane_target_tps,
            )
        });
    reconcile(
        &mut state,
        input,
        policy.as_ref(),
        &network,
        height,
        (creation_capacity, lane_ceiling),
        pool,
    );
    super::custody::pin_created(
        &mut state,
        &block.world,
        &block.nexus,
        (&network, block.chain_id().as_str()),
        policy.as_ref(),
        height,
        budget,
    )
    .map_err(LaneStepError::from)?;
    *block.world.sumeragi_lanes.get_mut() = state;
    Ok(())
}

/// Advance the frontiers of merged lanes and count unserved load (§4.3 step 4, §6.4).
fn apply_merges(
    state: &mut SumeragiLaneState,
    input: &LaneStepInput,
    height: u64,
) -> Result<(), LaneStepError> {
    for merge in &input.merges {
        let record = state
            .lane_mut(merge.lane)
            .ok_or(LaneStepError::MissingLane(merge.lane))?;
        record.merged = SumeragiLaneFrontier {
            height: merge.to,
            block_hash: merge.tip_hash,
            result: merge.tip_result,
        };
        record.merged_at = height;
        record.rescued = 0;
    }
    for (lane, count) in &input.rescued {
        if let Some(record) = state.lane_mut(*lane) {
            record.rescued = record.rescued.saturating_add(*count);
        }
    }
    Ok(())
}

/// Append this block's load sample, keeping the autoscale window (§6.1).
fn record_sample(
    state: &mut SumeragiLaneState,
    policy: Option<&SumeragiLanePolicy>,
    input: &LaneStepInput,
    height: u64,
    time_ms: u64,
    budget: &iroha_allocation::AllocationBudget,
) -> Result<(), LaneStepError> {
    let Some(autoscale) = policy.and_then(|policy| policy.autoscale.as_ref()) else {
        state.samples = iroha_data_model::sumeragi_lanes::SumeragiLaneSamples::default();
        return Ok(());
    };
    // The carrier routed against its parent. Its own publication may activate a lane,
    // close one or replace the policy, none of which changes the work it just executed.
    // SPEC: §13.4 HC1005 — count the lanes admitted at the parent anchor (§5.1, §6.1).
    let anchor = if cfg!(all(test, sumeragi_core_mutation = "HC1005")) {
        height
    } else {
        height.saturating_sub(1)
    };
    let active_elastic = |record: &&SumeragiLaneRecord| {
        input.was_elastic(record.lane) && record.admits_anchor(anchor)
    };
    let elastic_count = state.lanes.iter().filter(active_elastic).count();
    let transactions = input
        .executed
        .iter()
        .filter(|(lane, _)| {
            lane.as_u32() == 0
                || state
                    .lanes
                    .iter()
                    .filter(active_elastic)
                    .any(|record| record.lane == **lane)
        })
        .map(|(_, count)| *count)
        .fold(0u64, u64::saturating_add);
    let sample = SumeragiLaneSample {
        height,
        time_ms,
        transactions,
        lanes: u32::try_from(elastic_count.saturating_add(1)).unwrap_or(u32::MAX),
    };
    let keep = usize::try_from(autoscale.window)
        .unwrap_or(usize::MAX)
        .saturating_add(1);
    let samples = super::custody::retain_samples(&state.samples, Some((sample, keep)), budget)
        .map_err(|error| {
            LaneStepError::Deferred(super::custody::samples_admission_deferred(error))
        })?;
    state.samples = samples;
    Ok(())
}

impl LaneStepInput {
    fn was_elastic(&self, lane: LaneId) -> bool {
        self.parent_elastic
            .as_ref()
            .is_some_and(|range| range.contains(&lane))
    }
}

/// Close lanes the policy no longer lists or that stalled, create missing fixed lanes, and
/// apply at most one autoscale transition. `capacity` gives the free custody slots and
/// the [`autoscale_lane_ceiling`]. Both kinds of creation also consume a lane record.
fn reconcile(
    state: &mut SumeragiLaneState,
    input: &LaneStepInput,
    policy: Option<&SumeragiLanePolicy>,
    network: &NetworkId,
    height: u64,
    capacity: (usize, u64),
    mut pool: impl FnMut(&[u8; 32], u32) -> Option<Vec<SumeragiLaneMember>>,
) {
    let (free_custody, lane_ceiling) = capacity;
    // SPEC: §13.4 HC1038 — authenticated recovery counts every retained record.
    // Only retirement frees a slot, even on a chain without monetary custody.
    let mut creation_capacity = if cfg!(all(test, sumeragi_core_mutation = "HC1038")) {
        free_custody
    } else {
        free_custody.min(MAX_ACTIVE_EXECUTION_LANES.saturating_sub(state.lanes.len()))
    };
    let close_at = height.saturating_add(1);
    let Some(policy) = policy else {
        for record in &mut state.lanes {
            record.closing.get_or_insert(close_at);
        }
        return;
    };
    for record in &mut state.lanes {
        if record.closing.is_some() {
            continue;
        }
        let elastic = policy.is_elastic(record.lane);
        let fixed = policy.fixed_lane(record.lane);
        let listed = elastic || fixed.is_some();
        let same_owner = if elastic {
            policy
                .autoscale
                .as_ref()
                .is_some_and(|autoscale| autoscale.dataspace == record.dataspace)
        } else {
            fixed.is_some_and(|fixed| {
                fixed.dataspace == record.dataspace && fixed.committee == record.committee
            })
        };
        // The successor first routes against anchor h. It cannot assign this ID to
        // another role or owner while the original incarnation is still draining.
        // Even equal committees pin different staking obligations across roles.
        // SPEC: §13.4 HC1004 — a role or owner change closes at h, not h + 1 (§2.2).
        let reclassified = input.was_elastic(record.lane) != elastic
            && !cfg!(all(test, sumeragi_core_mutation = "HC1004"));
        if listed && (reclassified || !same_owner) {
            record.closing = Some(height);
            continue;
        }
        let stalled =
            record.rescued > 0 && height >= record.merged_at.saturating_add(policy.stall_window);
        if !listed || stalled {
            record.closing = Some(close_at);
        }
    }
    for fixed in &policy.fixed {
        if creation_capacity > 0 && state.lane(fixed.lane).is_none() {
            let record = create(
                state,
                policy,
                network,
                fixed.lane,
                fixed.dataspace,
                fixed.committee.clone(),
                height,
            );
            state.upsert(record);
            creation_capacity -= 1;
        }
    }
    let Some(transition) = autoscale_decision(state, policy, height, lane_ceiling) else {
        return;
    };
    match transition {
        Transition::Open(lane) => {
            if creation_capacity == 0 {
                return;
            }
            let autoscale = policy
                .autoscale
                .as_ref()
                .expect("a decision needs autoscale");
            let incarnation = incarnation(
                network,
                lane,
                autoscale.dataspace,
                height,
                state.incarnations,
            );
            let Some(committee) = pool(&incarnation, autoscale.committee_size) else {
                return;
            };
            let record = create(
                state,
                policy,
                network,
                lane,
                autoscale.dataspace,
                committee,
                height,
            );
            state.upsert(record);
            state.last_transition = height;
        }
        Transition::Close(lane) => {
            if let Some(record) = state.lane_mut(lane) {
                record.closing = Some(close_at);
            }
            state.last_transition = height;
        }
    }
}

/// A new incarnation of `lane`, active two global heights later (§2.2).
fn create(
    state: &mut SumeragiLaneState,
    policy: &SumeragiLanePolicy,
    network: &NetworkId,
    lane: LaneId,
    dataspace: DataSpaceId,
    committee: Vec<SumeragiLaneMember>,
    height: u64,
) -> SumeragiLaneRecord {
    let incarnation = incarnation(network, lane, dataspace, height, state.incarnations);
    state.incarnations = state.incarnations.saturating_add(1);
    let active_from = height.saturating_add(2);
    let mut record = SumeragiLaneRecord {
        da_layout: policy.da_layout,
        lane,
        dataspace,
        incarnation,
        params: policy.lane_params.clone(),
        committee,
        created_at: height,
        active_from,
        closing: None,
        anchor_freshness: policy.anchor_freshness,
        merged: SumeragiLaneFrontier::default(),
        merged_at: active_from,
        rescued: 0,
    };
    record.merged = SumeragiLaneFrontier {
        height: 0,
        block_hash: lane_genesis_hash(network, &record).0,
        result: lane_genesis_result(&record).0,
    };
    record
}

/// Incarnation `ι = H(TAG ‖ network ‖ be32(lane) ‖ be64(dataspace) ‖ be64(height) ‖
/// be64(counter))` (§1).
#[must_use]
pub fn incarnation(
    network: &NetworkId,
    lane: LaneId,
    dataspace: DataSpaceId,
    height: u64,
    counter: u64,
) -> [u8; 32] {
    let mut bytes = LANE_INCARNATION_TAG.to_vec();
    bytes.extend_from_slice(network.as_bytes());
    bytes.extend_from_slice(&lane.as_u32().to_be_bytes());
    bytes.extend_from_slice(&dataspace.as_u64().to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&counter.to_be_bytes());
    chain_hash(&bytes).0
}

/// An autoscale transition (§6.2–§6.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transition {
    /// Open this elastic lane.
    Open(LaneId),
    /// Close this elastic lane.
    Close(LaneId),
}

/// The most default-route lanes (lane `0` and the open elastic lanes) whose combined
/// `per_lane_target_tps` fits the global chain's execution ceiling of `capacity` input slots per
/// `cadence_ms` (§0, §6.2): `⌊capacity × 1000 / (cadence_ms × per_lane_target_tps)⌋`.
#[must_use]
pub fn autoscale_lane_ceiling(capacity: usize, cadence_ms: u64, per_lane_target_tps: u32) -> u64 {
    let per_lane = u128::from(cadence_ms) * u128::from(per_lane_target_tps);
    if per_lane == 0 {
        return u64::MAX;
    }
    let capacity = u128::try_from(capacity).unwrap_or(u128::MAX);
    u64::try_from(capacity.saturating_mul(1000) / per_lane).unwrap_or(u64::MAX)
}

/// The autoscale transition at `height`, if any: outside the cooldown, open the lowest free
/// elastic lane at or above the scale-out utilization while the default-route lanes stay
/// within `lane_ceiling` ([`autoscale_lane_ceiling`]), close the highest open elastic lane
/// below the scale-in utilization.
#[must_use]
pub fn autoscale_decision(
    state: &SumeragiLaneState,
    policy: &SumeragiLanePolicy,
    height: u64,
    lane_ceiling: u64,
) -> Option<Transition> {
    let autoscale = policy.autoscale.as_ref()?;
    if state.last_transition != 0
        && height < state.last_transition.saturating_add(autoscale.cooldown)
    {
        return None;
    }
    let utilization = utilization_permille(
        &state.samples,
        autoscale.window,
        autoscale.per_lane_target_tps,
    )?;
    if utilization >= u64::from(autoscale.scale_out_permille) {
        // Lane 0, the open elastic lanes and the one to open: more lanes than the global
        // execution ceiling holds add instance, certification and merge cost, no throughput.
        let open = state
            .lanes
            .iter()
            .filter(|record| policy.is_elastic(record.lane) && record.closing.is_none())
            .count();
        let lanes = u64::try_from(open).unwrap_or(u64::MAX).saturating_add(2);
        // SPEC: §13.4 HC827 — scale-out stops at the global execution ceiling.
        if lanes > lane_ceiling && !cfg!(all(test, sumeragi_core_mutation = "HC827")) {
            return None;
        }
        return (autoscale.min_lane.as_u32()..autoscale.max_lane_exclusive.as_u32())
            .map(LaneId::new)
            .find(|lane| state.lane(*lane).is_none())
            .map(Transition::Open);
    }
    if utilization < u64::from(autoscale.scale_in_permille) {
        return state
            .lanes
            .iter()
            .rev()
            .find(|record| {
                policy.is_elastic(record.lane)
                    && record.closing.is_none()
                    && record.active_from <= height
            })
            .map(|record| Transition::Close(record.lane));
    }
    None
}

/// Utilization of the default-route lanes over the last `window` sample intervals, per mille:
/// executed transactions over `Σ interval × lanes × per_lane_target_tps`. `None` until the
/// window is full or when it offered no capacity.
#[must_use]
pub fn utilization_permille(samples: &[SumeragiLaneSample], window: u32, tps: u32) -> Option<u64> {
    let window = usize::try_from(window).ok()?;
    let first = samples.len().checked_sub(window.checked_add(1)?)?;
    let mut transactions = 0u128;
    // Capacity in thousandths of a transaction: interval (ms) × lanes × tx/s.
    let mut capacity = 0u128;
    for pair in samples[first..].windows(2) {
        let interval = pair[1].time_ms.saturating_sub(pair[0].time_ms);
        transactions = transactions.saturating_add(u128::from(pair[1].transactions));
        capacity = capacity
            .saturating_add(u128::from(interval) * u128::from(pair[1].lanes) * u128::from(tps));
    }
    if capacity == 0 {
        return None;
    }
    Some(u64::try_from(transactions.saturating_mul(1_000_000) / capacity).unwrap_or(u64::MAX))
}

/// An elastic lane committee (§6.2): `size` global validators live at `height` with their
/// proofs of possession, ranked by `H(TAG ‖ incarnation ‖ key)`, in canonical order; `None` if
/// fewer are available.
fn elastic_committee(
    world: &impl WorldReadOnly,
    height: u64,
    incarnation: &[u8; 32],
    size: u32,
) -> Option<Vec<SumeragiLaneMember>> {
    let size = usize::try_from(size).ok()?;
    let mut ranked = scheduled_committee(world, height)
        .ok()?
        .into_iter()
        .filter_map(|peer| {
            let pop = live_consensus_key_pop_for_peer_with_role(
                world,
                &peer,
                height,
                ConsensusKeyRole::Validator,
            )?;
            Some((rank(incarnation, &peer), peer, pop))
        })
        .collect::<Vec<_>>();
    if ranked.len() < size {
        return None;
    }
    ranked.sort_by_key(|a| a.0);
    ranked.truncate(size);
    let order = canonical_committee(ranked.iter().map(|(_, peer, _)| peer.clone())).ok()?;
    Some(
        order
            .into_iter()
            .filter_map(|peer| {
                let pop = ranked
                    .iter()
                    .find(|(_, candidate, _)| *candidate == peer)
                    .map(|(_, _, pop)| pop.clone())?;
                Some(SumeragiLaneMember { peer, pop })
            })
            .collect(),
    )
}

fn rank(incarnation: &[u8; 32], peer: &PeerId) -> [u8; 32] {
    let mut bytes = LANE_COMMITTEE_RANK_TAG.to_vec();
    bytes.extend_from_slice(incarnation);
    let (_, key) = peer.public_key().to_bytes();
    bytes.extend_from_slice(key);
    chain_hash(&bytes).0
}

/// Check the policy's pinned lane parameters and every fixed member's proof of possession.
///
/// # Errors
/// The lane parameters are invalid, a fixed committee does not use one supported
/// consensus suite, or a member's proof of possession fails to verify.
pub fn validate_policy(policy: &SumeragiLanePolicy) -> Result<(), String> {
    policy.validate().map_err(|error| error.to_string())?;
    validate_lane_params(&policy.lane_params)?;
    for fixed in &policy.fixed {
        let mut suite = None;
        for member in &fixed.committee {
            let key = member.peer.public_key();
            if suite
                .replace(key.algorithm())
                .is_some_and(|seen| seen != key.algorithm())
            {
                return Err(format!(
                    "lane {} mixes consensus key algorithms",
                    fixed.lane
                ));
            }
            if !matches!(key.algorithm(), Algorithm::BlsNormal | Algorithm::MlDsa) {
                return Err(format!(
                    "lane {} member {} has an unsupported consensus key",
                    fixed.lane, member.peer
                ));
            }
            iroha_crypto::consensus_pop_verify(key, &member.pop).map_err(|error| {
                format!(
                    "lane {} member {}: proof of possession: {error}",
                    fixed.lane, member.peer
                )
            })?;
        }
    }
    Ok(())
}

fn validate_lane_params(params: &SumeragiParameters) -> Result<(), String> {
    // Application clock policy is absent from ChainParamsRecord but remains committed
    // and pinned for the entire lane incarnation alongside those consensus parameters.
    params
        .validate_clock_policy()
        .map_err(|error| format!("lane parameters: {error}"))?;
    ChainParamsRecord::from_parameters(params)
        .validate()
        .map_err(|error| format!("lane parameters: {error}"))
}

#[cfg(test)]
mod tests {
    use iroha_crypto::{Hash, HashOf, KeyPair};
    use iroha_data_model::sumeragi_lanes::{
        SumeragiFixedLane, SumeragiLaneAutoscale, SumeragiLaneMerge,
    };

    use super::super::custody::retire;
    use super::*;
    use crate::state::World;

    fn network() -> NetworkId {
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([5; 32])))
    }

    fn member(seed: u8) -> SumeragiLaneMember {
        let pair = KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal);
        SumeragiLaneMember {
            peer: PeerId::new(pair.public_key().clone()),
            pop: iroha_crypto::bls_normal_pop_prove(pair.private_key()).expect("pop"),
        }
    }

    fn policy() -> SumeragiLanePolicy {
        SumeragiLanePolicy {
            da_layout: iroha_sumeragi::availability::recommended_data_availability_layout(),
            anchor_freshness: 4,
            max_merge_blocks: 8,
            stall_window: 10,
            lane_params: SumeragiParameters::default(),
            fixed: vec![SumeragiFixedLane {
                lane: LaneId::new(2),
                dataspace: DataSpaceId::new(0),
                committee: pool(&[0; 32], 4).unwrap(),
            }],
            routes: Vec::new(),
            autoscale: Some(SumeragiLaneAutoscale {
                min_lane: LaneId::new(16),
                max_lane_exclusive: LaneId::new(18),
                dataspace: DataSpaceId::new(0),
                committee_size: 4,
                per_lane_target_tps: 10,
                window: 4,
                scale_out_permille: 800,
                scale_in_permille: 200,
                cooldown: 3,
            }),
        }
    }

    fn samples(per_block: u64, lanes: u32, count: u64) -> Vec<SumeragiLaneSample> {
        (0..count)
            .map(|index| SumeragiLaneSample {
                height: index + 1,
                time_ms: index * 1000,
                transactions: per_block,
                lanes,
            })
            .collect()
    }

    #[expect(
        clippy::unnecessary_wraps,
        reason = "The fixture implements the optional committee-selection callback contract."
    )]
    fn pool(_incarnation: &[u8; 32], size: u32) -> Option<Vec<SumeragiLaneMember>> {
        let mut committee = (1..=u8::try_from(size).unwrap())
            .map(|seed| member(seed + 10))
            .collect::<Vec<_>>();
        committee.sort_by(|left, right| left.peer.cmp(&right.peer));
        Some(committee)
    }

    #[test]
    fn exhausted_custody_defers_creation_without_blocking_closure() {
        let world = World::default();
        let world = world.block();
        let mut state = SumeragiLaneState::default();
        let policy = policy();
        reconcile(
            &mut state,
            &LaneStepInput::default(),
            Some(&policy),
            &network(),
            1,
            (0, u64::MAX),
            pool,
        );
        assert!(state.lanes.is_empty());
        assert_eq!(state.incarnations, 0);
        state.samples = samples(9, 1, 5).try_into().unwrap();
        reconcile(
            &mut state,
            &LaneStepInput::default(),
            Some(&policy),
            &network(),
            20,
            (1, u64::MAX),
            pool,
        );
        assert_eq!(
            state.lanes.len(),
            1,
            "fixed creation consumed the one free obligation"
        );
        assert!(state.lane(LaneId::new(16)).is_none());
        assert_eq!(state.last_transition, 0);
        reconcile(
            &mut state,
            &LaneStepInput::default(),
            None,
            &network(),
            21,
            (0, u64::MAX),
            pool,
        );
        assert_eq!(state.lanes[0].closing, Some(22));
        retire(&mut state, &world, 27, std::collections::BTreeSet::new).unwrap();
        assert!(state.lanes.is_empty());
    }

    #[test]
    fn pending_retirement_consumes_a_record_until_the_last_hold_releases() {
        let world = World::default();
        let world = world.block();
        let policy = policy();
        let fixed = &policy.fixed[0];
        let elastic = policy.autoscale.as_ref().unwrap().min_lane;
        let mut state = SumeragiLaneState {
            samples: samples(9, 1, 5).try_into().unwrap(),
            ..SumeragiLaneState::default()
        };
        for index in 0..MAX_ACTIVE_EXECUTION_LANES {
            let mut old = create(
                &mut state,
                &policy,
                &network(),
                LaneId::new(100 + u32::try_from(index).unwrap()),
                fixed.dataspace,
                fixed.committee.clone(),
                1,
            );
            if index < 2 {
                old.closing = Some(19);
            }
            state.upsert(old);
        }
        let held = Hash::from_marked_bytes(state.lanes[0].incarnation).unwrap();
        let due = state.lanes[0].retirement_height().unwrap();
        let initial = state.incarnations;
        let step = |state: &mut SumeragiLaneState, height| {
            reconcile(
                state,
                &LaneStepInput::default(),
                Some(&policy),
                &network(),
                height,
                (usize::MAX, u64::MAX),
                pool,
            );
            assert_eq!(
                state.lanes.len(),
                MAX_ACTIVE_EXECUTION_LANES,
                "retained lane records count against the authenticated restore limit"
            );
        };
        step(&mut state, 20);
        assert_eq!(state.incarnations, initial);
        assert!(state.lanes.iter().all(|record| record.closing.is_some()));
        assert_eq!(state.last_transition, 0);

        // Only one of the two due records leaves. Fixed creation takes that slot.
        retire(&mut state, &world, due, || [held].into_iter().collect()).unwrap();
        step(&mut state, due);
        assert_eq!(state.incarnations, initial + 1);
        assert_eq!(state.lane(fixed.lane).unwrap().created_at, due);
        assert!(state.lane(elastic).is_none());
        assert_eq!(state.last_transition, 0);

        retire(&mut state, &world, due + 1, std::collections::BTreeSet::new).unwrap();
        step(&mut state, due + 1);
        assert_eq!(state.incarnations, initial + 2);
        assert_eq!(state.lane(elastic).unwrap().created_at, due + 1);
        assert_eq!(state.last_transition, due + 1);
    }

    #[test]
    fn scale_out_stops_at_the_global_execution_ceiling() {
        let policy = policy();
        let loaded = SumeragiLaneState {
            samples: samples(9, 1, 5).try_into().unwrap(),
            ..SumeragiLaneState::default()
        };
        // Eleven input slots per one-second block hold one 10 tx/s lane: lane 0 alone.
        assert_eq!(autoscale_lane_ceiling(11, 1_000, 10), 1);
        assert_eq!(
            autoscale_decision(&loaded, &policy, 20, 1),
            None,
            "scale-out never exceeds the global execution ceiling"
        );
        let mut state = loaded.clone();
        reconcile(
            &mut state,
            &LaneStepInput::default(),
            Some(&policy),
            &network(),
            20,
            (usize::MAX, 1),
            pool,
        );
        assert!(state.lane(LaneId::new(16)).is_none());
        // Twenty slots hold lane 0 and one elastic lane, not a second one.
        assert_eq!(autoscale_lane_ceiling(20, 1_000, 10), 2);
        assert_eq!(
            autoscale_decision(&loaded, &policy, 20, 2),
            Some(Transition::Open(LaneId::new(16)))
        );
        reconcile(
            &mut state,
            &LaneStepInput::default(),
            Some(&policy),
            &network(),
            20,
            (usize::MAX, 2),
            pool,
        );
        assert!(state.lane(LaneId::new(16)).is_some());
        assert_eq!(autoscale_decision(&state, &policy, 30, 2), None);
        assert_eq!(
            autoscale_decision(&state, &policy, 30, 3),
            Some(Transition::Open(LaneId::new(17)))
        );
        // The ceiling never blocks scale-in.
        state.samples = samples(1, 2, 5).try_into().unwrap();
        assert_eq!(
            autoscale_decision(&state, &policy, 30, 1),
            Some(Transition::Close(LaneId::new(16)))
        );
        assert_eq!(autoscale_lane_ceiling(11, 1_000, 0), u64::MAX);
        let capacity = u64::try_from(usize::MAX).unwrap_or(u64::MAX);
        assert_eq!(
            autoscale_lane_ceiling(usize::MAX, 1, 1),
            capacity.saturating_mul(1000)
        );
    }

    #[test]
    fn utilization_needs_a_full_window() {
        // One lane at 10 tx/s over one-second intervals carrying 8 tx each: 800 ‰.
        assert_eq!(utilization_permille(&samples(8, 1, 5), 4, 10), Some(800));
        assert_eq!(utilization_permille(&samples(8, 1, 4), 4, 10), None);
        // Two lanes halve it.
        assert_eq!(utilization_permille(&samples(8, 2, 5), 4, 10), Some(400));
        // No elapsed time offers no capacity.
        let mut still = samples(8, 1, 5);
        for sample in &mut still {
            sample.time_ms = 0;
        }
        assert_eq!(utilization_permille(&still, 4, 10), None);
    }

    #[test]
    fn genesis_policy_creates_fixed_lanes_with_distinct_incarnations() {
        let world = World::default();
        let world = world.block();
        let mut state = SumeragiLaneState::default();
        let policy = policy();
        reconcile(
            &mut state,
            &LaneStepInput::default(),
            Some(&policy),
            &network(),
            1,
            (usize::MAX, u64::MAX),
            pool,
        );
        crate::state::validate_sumeragi_lane_state(network(), 1, &state)
            .expect("authored policy materializes canonical native lane state");
        let record = state.lane(LaneId::new(2)).expect("fixed lane");
        assert_eq!(record.active_from, 3);
        assert_eq!(record.anchor_freshness, 4);
        assert_eq!(record.merged.height, 0);
        assert_eq!(state.incarnations, 1);
        let first = record.incarnation;
        // Removing it from the policy closes it; after retirement a relisting recreates it.
        let mut without = policy.clone();
        without.fixed.clear();
        reconcile(
            &mut state,
            &LaneStepInput::default(),
            Some(&without),
            &network(),
            5,
            (usize::MAX, u64::MAX),
            pool,
        );
        assert_eq!(state.lane(LaneId::new(2)).unwrap().closing, Some(6));
        retire(&mut state, &world, 10, || {
            unreachable!("no lane is due before c + A + 1")
        })
        .unwrap();
        assert!(
            state.lane(LaneId::new(2)).is_some(),
            "retires at c + A + 1 = 11"
        );
        // A registered private-settlement bundle on the incarnation holds its retirement, and
        // the held lane id is not recreated meanwhile.
        let held = std::collections::BTreeSet::from([
            Hash::from_marked_bytes(first).expect("marked incarnation")
        ]);
        retire(&mut state, &world, 11, || held.clone()).unwrap();
        assert_eq!(state.lane(LaneId::new(2)).unwrap().incarnation, first);
        reconcile(
            &mut state,
            &LaneStepInput::default(),
            Some(&policy),
            &network(),
            12,
            (usize::MAX, u64::MAX),
            pool,
        );
        assert_eq!(state.lane(LaneId::new(2)).unwrap().incarnation, first);
        retire(&mut state, &world, 11, std::collections::BTreeSet::new).unwrap();
        assert!(state.lane(LaneId::new(2)).is_none());
        reconcile(
            &mut state,
            &LaneStepInput::default(),
            Some(&policy),
            &network(),
            12,
            (usize::MAX, u64::MAX),
            pool,
        );
        assert_ne!(state.lane(LaneId::new(2)).unwrap().incarnation, first);
        // Without a policy every lane closes.
        reconcile(
            &mut state,
            &LaneStepInput::default(),
            None,
            &network(),
            13,
            (usize::MAX, u64::MAX),
            pool,
        );
        assert_eq!(state.lane(LaneId::new(2)).unwrap().closing, Some(14));
    }

    #[test]
    fn autoscale_opens_under_load_and_closes_when_idle_with_cooldown() {
        let policy = policy();
        let input = LaneStepInput {
            parent_elastic: Some(LaneId::new(16)..LaneId::new(18)),
            ..LaneStepInput::default()
        };
        let mut state = SumeragiLaneState {
            samples: samples(9, 1, 5).try_into().unwrap(),
            ..SumeragiLaneState::default()
        };
        reconcile(
            &mut state,
            &input,
            Some(&policy),
            &network(),
            20,
            (usize::MAX, u64::MAX),
            pool,
        );
        let opened = state.lane(LaneId::new(16)).expect("scaled out");
        assert_eq!(opened.committee.len(), 4);
        assert_eq!(state.last_transition, 20);
        // Within the cooldown nothing changes, even under load.
        reconcile(
            &mut state,
            &input,
            Some(&policy),
            &network(),
            22,
            (usize::MAX, u64::MAX),
            pool,
        );
        assert!(state.lane(LaneId::new(17)).is_none());
        reconcile(
            &mut state,
            &input,
            Some(&policy),
            &network(),
            23,
            (usize::MAX, u64::MAX),
            pool,
        );
        assert!(
            state.lane(LaneId::new(17)).is_some(),
            "the next free elastic id"
        );
        // The range is exhausted: no further lane.
        reconcile(
            &mut state,
            &input,
            Some(&policy),
            &network(),
            26,
            (usize::MAX, u64::MAX),
            pool,
        );
        assert_eq!(state.lanes.len(), 3);
        // Idle: the highest active elastic lane closes.
        state.samples = samples(0, 3, 5).try_into().unwrap();
        reconcile(
            &mut state,
            &input,
            Some(&policy),
            &network(),
            29,
            (usize::MAX, u64::MAX),
            pool,
        );
        assert_eq!(state.lane(LaneId::new(17)).unwrap().closing, Some(30));
        assert_eq!(state.lane(LaneId::new(16)).unwrap().closing, None);
    }

    #[test]
    fn elastic_to_fixed_and_fixed_owner_changes_wait_for_original_retirement() {
        let world = World::default();
        let world = world.block();
        let mut policy = policy();
        let elastic = LaneId::new(16);
        let fixed = policy.fixed[0].lane;
        let input = LaneStepInput {
            parent_elastic: Some(elastic..LaneId::new(18)),
            executed: [(elastic, 3), (fixed, 5)].into_iter().collect(),
            ..LaneStepInput::default()
        };
        let mut state = SumeragiLaneState {
            samples: samples(9, 1, 5).try_into().unwrap(),
            ..SumeragiLaneState::default()
        };
        let capacity = (usize::MAX, 2);
        reconcile(
            &mut state,
            &input,
            Some(&policy),
            &network(),
            20,
            capacity,
            pool,
        );
        let original = state.lane(elastic).unwrap().clone();
        let other = state.lane(fixed).unwrap().clone();
        // Same data space and exactly the same members, but different staking custody.
        policy.autoscale.as_mut().unwrap().min_lane = LaneId::new(17);
        policy.fixed.push(SumeragiFixedLane {
            lane: elastic,
            dataspace: original.dataspace,
            committee: original.committee.clone(),
        });
        policy.fixed[0].dataspace = DataSpaceId::new(1);
        validate_policy(&policy).unwrap();
        let budget = iroha_allocation::AllocationBudget::new(1 << 20);
        record_sample(&mut state, Some(&policy), &input, 23, 23_000, &budget).unwrap();
        let sample = state.samples.last().unwrap();
        assert_eq!((sample.lanes, sample.transactions), (2, 3));
        reconcile(
            &mut state,
            &input,
            Some(&policy),
            &network(),
            23,
            capacity,
            pool,
        );
        for old in [&other, &original] {
            let draining = state.lane(old.lane).unwrap();
            assert_eq!(draining.incarnation, old.incarnation);
            assert_eq!(draining.dataspace, old.dataspace);
            assert_eq!(draining.closing, Some(23));
            assert!(draining.admits_anchor(22));
            assert!(!draining.admits_anchor(23));
        }
        let due = state.lane(elastic).unwrap().retirement_height().unwrap();
        let held = Hash::from_marked_bytes(original.incarnation).unwrap();
        retire(&mut state, &world, due, || [held].into_iter().collect()).unwrap();
        let next = LaneStepInput {
            parent_elastic: Some(LaneId::new(17)..LaneId::new(18)),
            ..LaneStepInput::default()
        };
        reconcile(
            &mut state,
            &next,
            Some(&policy),
            &network(),
            due,
            capacity,
            pool,
        );
        assert_eq!(
            state.lane(elastic).unwrap().incarnation,
            original.incarnation
        );
        let replaced = state.lane(fixed).unwrap();
        assert_ne!(replaced.incarnation, other.incarnation);
        assert_eq!(replaced.dataspace, policy.fixed[0].dataspace);
        retire(&mut state, &world, due + 1, std::collections::BTreeSet::new).unwrap();
        reconcile(
            &mut state,
            &next,
            Some(&policy),
            &network(),
            due + 1,
            capacity,
            pool,
        );
        let replacement = state.lane(elastic).unwrap();
        assert_ne!(replacement.incarnation, original.incarnation);
        assert_eq!(replacement.active_from, due + 3);
        assert_eq!(replacement.closing, None);
    }

    #[test]
    fn merges_advance_frontiers_and_stalled_lanes_close() {
        let policy = policy();
        let mut state = SumeragiLaneState::default();
        reconcile(
            &mut state,
            &LaneStepInput::default(),
            Some(&policy),
            &network(),
            1,
            (usize::MAX, u64::MAX),
            pool,
        );
        let lane = LaneId::new(2);
        let incarnation = state.lane(lane).unwrap().incarnation;
        let merge = SumeragiLaneMerge {
            lane,
            incarnation,
            from: 1,
            to: 3,
            tip_hash: [7; 32],
            tip_result: [8; 32],
        };
        let input = LaneStepInput {
            merges: vec![merge],
            ..LaneStepInput::default()
        };
        apply_merges(&mut state, &input, 5).expect("merge");
        let record = state.lane(lane).unwrap();
        assert_eq!(record.merged.height, 3);
        assert_eq!(record.merged_at, 5);
        // Rescued load without merges for the stall window closes the lane.
        let rescued = LaneStepInput {
            rescued: [(lane, 2)].into_iter().collect(),
            ..LaneStepInput::default()
        };
        apply_merges(&mut state, &rescued, 6).expect("rescued");
        reconcile(
            &mut state,
            &LaneStepInput::default(),
            Some(&policy),
            &network(),
            14,
            (usize::MAX, u64::MAX),
            pool,
        );
        assert_eq!(state.lane(lane).unwrap().closing, None);
        reconcile(
            &mut state,
            &LaneStepInput::default(),
            Some(&policy),
            &network(),
            15,
            (usize::MAX, u64::MAX),
            pool,
        );
        assert_eq!(state.lane(lane).unwrap().closing, Some(16));
        // A merge naming a lane without a record is an error.
        let mut empty = SumeragiLaneState::default();
        assert!(
            matches!(apply_merges(&mut empty, &input, 5), Err(LaneStepError::MissingLane(actual)) if actual == lane)
        );
    }

    #[test]
    fn lane_policy_clock_drift_bound_applies_to_the_pinned_incarnation() {
        use iroha_data_model::parameter::system::MAX_CLOCK_DRIFT_BOUND_MS;

        let mut policy = policy();
        policy.lane_params.due_work_max_lag_ms = std::num::NonZeroU64::new(124_000).unwrap();
        for value in [0, MAX_CLOCK_DRIFT_BOUND_MS] {
            policy.lane_params.max_clock_drift_ms = value;
            assert_eq!(validate_policy(&policy), Ok(()));
        }
        policy.lane_params.max_clock_drift_ms = 1_000;
        policy.lane_params.due_work_max_lag_ms = std::num::NonZeroU64::new(5_999).unwrap();
        assert!(
            validate_policy(&policy)
                .unwrap_err()
                .contains("due_work_max_lag_ms")
        );
        for value in [MAX_CLOCK_DRIFT_BOUND_MS + 1, u64::MAX] {
            policy.lane_params.max_clock_drift_ms = value;
            assert!(
                validate_policy(&policy)
                    .unwrap_err()
                    .contains("exceeds the protocol bound"),
                "lane policy must reject an unbounded committed clock allowance"
            );
        }
    }

    #[test]
    fn policy_validation_rejects_noncanonical_valid_pop_committees() {
        let valid = policy();
        assert_eq!(validate_policy(&valid), Ok(()));
        for mutation in 0..3 {
            let mut invalid = valid.clone();
            match mutation {
                0 => invalid.fixed[0].committee.swap(0, 1),
                1 => {
                    invalid.fixed[0].committee.pop();
                }
                2 => invalid.autoscale.as_mut().unwrap().committee_size = 5,
                _ => unreachable!(),
            }
            for member in &invalid.fixed[0].committee {
                iroha_crypto::consensus_pop_verify(member.peer.public_key(), &member.pop).unwrap();
            }
            assert!(validate_policy(&invalid).is_err());
        }
    }

    #[test]
    fn policy_validation_checks_proofs_of_possession() {
        let valid = policy();
        assert_eq!(validate_policy(&valid), Ok(()));
        let mut forged = valid;
        forged.fixed[0].committee[0].pop = member(9).pop;
        assert!(validate_policy(&forged).is_err());
    }
}

#[cfg(test)]
#[path = "step/sample_owner_tests.rs"]
mod sample_owner_tests;
