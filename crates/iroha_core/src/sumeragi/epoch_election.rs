//! Authenticated boundary source cuts and bounded equal-vote committee selection.
//!
//! Selection borrows one reconciled prestate. It cannot confer finality or mutate World.
//! The native boundary owner materializes the selected references with the original execution
//! allocation custody before any transaction runs, and only the incumbent-certified result
//! may publish that preparation.

mod owned;
mod phragmen;
mod upgrade_rehearsal;
pub use upgrade_rehearsal::{
    UpgradeElectionRehearsal, UpgradeRotation, UpgradeSeatSupport, assess_upgrade_rotation,
    rehearse_upgrade_election,
};
mod plan;
mod pq;
use crate::execution_attempt::ExecutionAttemptError as Attempt;
pub use owned::{
    BoundaryCaptureError, FrozenEpochBoundary, capture_continuation, retain_outcome_schedule,
    retain_schedule,
};
use plan::{BoundaryInputs, boundary_inputs};
pub use pq::PqElectionV1;

impl From<String> for Attempt<BoundaryCaptureError> {
    fn from(message: String) -> Self {
        Self::Rejected(BoundaryCaptureError::Invalid(message))
    }
}
impl From<&str> for Attempt<BoundaryCaptureError> {
    fn from(message: &str) -> Self {
        Self::Rejected(BoundaryCaptureError::Invalid(message.into()))
    }
}

use iroha_allocation::{AllocationBudget, ChargedBuffer};
use iroha_crypto::Algorithm;
use iroha_data_model::sumeragi::epoch::{BeaconEpochBindingV1, InstalledBeaconEpochBindingV1};
use iroha_data_model::{
    NetworkId,
    asset::{AssetBalancePolicy, AssetBalanceScope, AssetId},
    consensus::{ConsensusKeyRecord, ConsensusKeyRole, GlobalThresholdBeaconChainAnchorV1},
    nexus::{
        PublicLaneStakeShare, PublicLaneValidatorRecord, ValidatorCommitteeTransitionV1,
        ValidatorElectionPolicyV1,
    },
    sumeragi::epoch::{
        MAX_VALIDATORS, ValidatorCommitteeMemberV1, ValidatorEpochContextV1, validator_seat_rank,
    },
};
use iroha_model_base::{peer::PeerId, topology::LaneId};
use iroha_primitives::numeric::{Quantity, QuantityAccumulator};
use mv::storage::StorageReadOnly;

use crate::{
    beacon::{
        GlobalThresholdBeaconSessionBindingV1,
        authenticated_global_threshold_beacon_roster_hash_iter_v1,
        global_threshold_beacon_npos_successor_seed_v1,
        validate_persisted_global_threshold_beacon_pulse_v1,
        verify_finalized_global_threshold_beacon_pulse_v1,
    },
    smartcontracts::isi::staking::{
        validator_election_eligible_at_height, validator_tenure_contains_height,
    },
    state::{
        BlockHashRead, GLOBAL_THRESHOLD_BEACON_SINGLETON_KEY, WorldReadOnly,
        validate_public_lane_stake_reserves,
    },
};

/// A verified preparation which this boundary is cancelling. Only the fresh draw
/// consults it. The old roster and the retained incumbent keep their original authority.
pub(super) struct CancelledPreparation<'a> {
    pub(super) attempt: &'a ValidatorCommitteeTransitionV1,
    pub(super) pq: bool,
    pub(super) incumbents: &'a [ValidatorCommitteeMemberV1],
}

impl CancelledPreparation<'_> {
    fn defer_candidate(&self, peer: &PeerId) -> bool {
        if self.pq || self.attempt.credentials.is_some() {
            return missing_seat_proof(self.attempt, peer, self.pq);
        }
        // The DKG never gave individual seats a chance to prove possession. Attribute
        // no fault. Give other candidates one draw and preserve incumbent availability.
        self.attempt
            .preparation
            .committee
            .iter()
            .any(|seat| &seat.validator == peer)
            && !self.incumbents.iter().any(|seat| &seat.validator == peer)
    }
}

// PqV1 challenges every selected seat directly. An empty proof list is
// meaningful even when no threshold transcript exists. Use the verified
// beacon mode, never the presence of a first proof, to select the list.
fn missing_seat_proof(attempt: &ValidatorCommitteeTransitionV1, peer: &PeerId, pq: bool) -> bool {
    let Ok(index) = attempt
        .preparation
        .committee
        .binary_search_by(|seat| seat.validator.cmp(peer))
    else {
        return false;
    };
    if pq {
        attempt
            .pq_readiness
            .binary_search_by_key(&index, |ready| ready.validator_index as usize)
            .is_err()
    } else {
        attempt.credentials.is_some()
            && attempt
                .readiness
                .binary_search_by_key(&index, |ready| ready.validator_index as usize)
                .is_err()
    }
}

/// Reuse the same seat predicate at publication, restoration and renewal.
/// A cancelled attempt retains the incumbent's signed beacon mode.
pub(crate) fn missed_readiness(attempt: &ValidatorCommitteeTransitionV1, peer: &PeerId) -> bool {
    attempt.outcome.is_some_and(|outcome| {
        outcome.decision
            == iroha_data_model::sumeragi::epoch::ValidatorEpochDecisionV1::RetainAndCancel
            && missing_seat_proof(attempt, peer, outcome.beacon == BeaconEpochBindingV1::PqV1)
    })
}

/// Immutable, once-reconciled custody source for selection or all-seat readiness.
///
/// The funded reference index rejects duplicate primary-lane peer bindings and never copies
/// account, stake, key or proof storage. Its exact backing remains charged until this view drops.
pub(super) struct CheckedElectionView<'a> {
    policy: &'a ValidatorElectionPolicyV1,
    primary: ChargedBuffer<CheckedSeat<'a>>,
    keys: ChargedBuffer<&'a ConsensusKeyRecord>,
    rule: ElectionRule<'a>,
}

// The authenticated eligibility cut chooses the rule even when there are no nominations.
// Only the weighted implementation retains a nomination index and needs solver scratch.
enum ElectionRule<'a> {
    SeedRank,
    NominationWeighted {
        nominations: ChargedBuffer<&'a PublicLaneStakeShare>,
        budget: AllocationBudget,
    },
}
#[derive(Clone, Copy)]
struct CheckedSeat<'a> {
    record: &'a PublicLaneValidatorRecord,
    custody: Option<&'a (AssetId, Quantity)>,
    self_share: Option<&'a PublicLaneStakeShare>,
}

impl<'a> CheckedElectionView<'a> {
    /// Reconcile all source reserves once and authenticate the frozen XOR definition.
    /// Only XOR identity is compared with today's parameters: previously frozen floors,
    /// committee ceiling and target interval are never reinterpreted after selection.
    pub(super) fn new(
        world: &'a impl WorldReadOnly,
        policy: &'a ValidatorElectionPolicyV1,
        budget: &AllocationBudget,
    ) -> Result<Self, Attempt<BoundaryCaptureError>> {
        policy.validate()?;
        let parameters = world
            .sumeragi_npos_parameters()
            .map_err(|error| error.map_rejection(BoundaryCaptureError::Invalid))?
            .ok_or("validator selection lacks signed NPoS parameters")?;
        if parameters.xor_asset_definition_id != policy.xor_asset_definition_id {
            return Err("frozen election currency differs from network XOR".into());
        }
        let definition = world
            .asset_definitions()
            .get(&policy.xor_asset_definition_id)
            .ok_or("canonical XOR definition is absent")?;
        if definition.spec().scale() != Some(policy.asset_scale)
            || definition.balance_scope_policy() != AssetBalancePolicy::Global
        {
            return Err("canonical XOR must use global nine-decimal custody".into());
        }
        validate_public_lane_stake_reserves(world)
            .map_err(|error| error.map_rejection(BoundaryCaptureError::Invalid))?;
        for (_, (asset, held)) in world.public_lane_stake_custody().iter() {
            if asset.scope() != &AssetBalanceScope::Global
                || held.scale() > policy.asset_scale
                || world
                    .assets()
                    .get(asset)
                    .is_none_or(|balance| balance.as_ref().scale() > policy.asset_scale)
            {
                return Err("staking source contains scoped or over-precision XOR custody".into());
            }
        }
        let count = world
            .public_lane_validators()
            .iter()
            .filter(|(key, _)| key.0 == LaneId::SINGLE)
            .count();
        let mut primary = ChargedBuffer::new(count, budget).map_err(BoundaryCaptureError::from)?;
        let mut custody = world.public_lane_stake_custody().iter().peekable();
        let mut self_shares = world
            .public_lane_stake_shares()
            .iter()
            .filter(|(key, _)| key.0 == LaneId::SINGLE && key.1 == key.2)
            .peekable();
        for (key, record) in world
            .public_lane_validators()
            .iter()
            .filter(|(key, _)| key.0 == LaneId::SINGLE)
        {
            while custody.peek().is_some_and(|(held_key, _)| *held_key < key) {
                custody.next();
            }
            let held = custody
                .peek()
                .filter(|(held_key, _)| *held_key == key)
                .map(|(_, value)| *value);
            while self_shares.peek().is_some_and(|(id, _)| id.1 < key.1) {
                self_shares.next();
            }
            let self_share = self_shares
                .peek()
                .filter(|(id, _)| id.1 == key.1)
                .map(|(_, share)| *share);
            primary
                .try_push(CheckedSeat {
                    record,
                    custody: held,
                    self_share,
                })
                .map_err(|_| "election source changed during capture")?;
        }
        primary
            .as_mut_slice()
            .sort_unstable_by(|a, b| a.record.peer_id.cmp(&b.record.peer_id));
        if primary
            .as_slice()
            .windows(2)
            .any(|pair| pair[0].record.peer_id == pair[1].record.peer_id)
        {
            return Err("canonical primary-lane custody repeats a consensus peer".into());
        }
        let key_count = world
            .consensus_keys()
            .iter()
            .filter(|(id, _)| id.role == ConsensusKeyRole::Validator)
            .count();
        let mut keys = ChargedBuffer::new(key_count, budget).map_err(BoundaryCaptureError::from)?;
        for (id, key) in world
            .consensus_keys()
            .iter()
            .filter(|(id, _)| id.role == ConsensusKeyRole::Validator)
        {
            if id != &key.id {
                return Err("candidate key has a noncanonical store identity".into());
            }
            keys.try_push(key)
                .map_err(|_| "candidate key source changed during capture")?;
        }
        keys.as_mut_slice()
            .sort_unstable_by(|a, b| a.public_key.cmp(&b.public_key));
        let rule = if crate::runtime::nomination_weighted_election(world.runtime_selection())
            .map_err(|error| BoundaryCaptureError::Invalid(error.to_string()))?
        {
            let third_party = || {
                world
                    .public_lane_stake_shares()
                    .iter()
                    .filter(|(key, _)| key.0 == LaneId::SINGLE && key.1 != key.2)
            };
            let mut nominations = ChargedBuffer::new(third_party().count(), budget)
                .map_err(BoundaryCaptureError::from)?;
            for (_, share) in third_party() {
                nominations
                    .try_push(share)
                    .map_err(|_| "nomination source changed during capture")?;
            }
            ElectionRule::NominationWeighted {
                nominations,
                budget: budget.clone(),
            }
        } else {
            ElectionRule::SeedRank
        };
        Ok(Self {
            rule,
            policy,
            primary,
            keys,
        })
    }

    #[cfg(test)]
    /// Exact source for one peer, if it retains enough real XOR throughout the target tenure.
    /// Missing custody fails the target attempt; it never permits a smaller activation roster.
    pub(super) fn eligible(
        &self,
        peer: &PeerId,
        first: u64,
        last: u64,
    ) -> Option<&'a PublicLaneValidatorRecord> {
        let index = self
            .primary
            .as_slice()
            .binary_search_by(|seat| seat.record.peer_id.cmp(peer))
            .ok()?;
        let seat = &self.primary.as_slice()[index];
        self.eligible_record(seat, first, last)
            .then_some(seat.record)
    }

    #[cfg(test)]
    /// Readiness of an already frozen seat ignores a later voluntary election exit request.
    /// Its actual tenure, custody and frozen minimum remain binding through the target epoch.
    /// Mutable fresh validator registration is deliberately not consulted here.
    pub(super) fn ready(
        &self,
        peer: &PeerId,
        first: u64,
        last: u64,
    ) -> Option<&'a PublicLaneValidatorRecord> {
        self.ready_under(self.policy, peer, first, last)
    }

    /// Apply an existing attempt's immutable eligibility floors to the same reconciled source.
    pub(super) fn ready_under(
        &self,
        policy: &ValidatorElectionPolicyV1,
        peer: &PeerId,
        first: u64,
        last: u64,
    ) -> Option<&'a PublicLaneValidatorRecord> {
        if policy.validate().is_err()
            || policy.xor_asset_definition_id != self.policy.xor_asset_definition_id
        {
            return None;
        }
        let index = self
            .primary
            .as_slice()
            .binary_search_by(|seat| seat.record.peer_id.cmp(peer))
            .ok()?;
        let seat = &self.primary.as_slice()[index];
        (first > 0
            && last >= first
            && validator_tenure_contains_height(seat.record, first).is_ok_and(|contains| contains)
            && validator_tenure_contains_height(seat.record, last).is_ok_and(|contains| contains)
            && Self::has_custody_under(seat, policy, first, Some(last)))
        .then_some(seat.record)
    }

    fn eligible_record(&self, seat: &CheckedSeat<'_>, first: u64, last: u64) -> bool {
        let record = seat.record;
        if first == 0
            || last < first
            || !validator_election_eligible_at_height(record, first)
            || !validator_election_eligible_at_height(record, last)
        {
            return false;
        }
        Self::has_custody_under(seat, self.policy, first, None)
    }

    fn has_custody_under(
        seat: &CheckedSeat<'_>,
        policy: &ValidatorElectionPolicyV1,
        first: u64,
        frozen_last: Option<u64>,
    ) -> bool {
        if seat.record.self_stake.scale() > policy.asset_scale
            || seat.record.total_stake.scale() > policy.asset_scale
        {
            return false;
        }
        // new() already reconciled shares, aggregate reserve and additive reward backing.
        let (Some((asset, held)), Some(share)) = (seat.custody, seat.self_share) else {
            return false;
        };
        if asset.definition() != &policy.xor_asset_definition_id
            || asset.scope() != &AssetBalanceScope::Global
            || held < &policy.min_self_bond
        {
            return false;
        }
        // A withdrawal cannot veto an already frozen target if its self principal
        // remains liable for every duty. Pending principal never buys a future seat.
        let mut backing = QuantityAccumulator::zero();
        for (_, amount) in share.lots.range(..=first) {
            if backing.try_add(amount).is_err() {
                return false;
            }
        }
        if let Some(last) = frozen_last {
            for request in share.pending_unbonds.values() {
                if request.slashable_through_height >= last {
                    for (_, amount) in request.lots.range(..=first) {
                        if backing.try_add(amount).is_err() {
                            return false;
                        }
                    }
                }
            }
        }
        !backing.cmp_quantity(&policy.min_self_bond).is_lt()
    }

    /// Elect a bounded equal-vote committee from the charged, reconciled prestate.
    /// E+1 prepares the target beacon transcript after this E election; selection requires
    /// the exact consented validator identity and real `PoP`, never future beacon-share readiness.
    pub(super) fn select(
        &self,
        validator_algorithm: Algorithm,
        network: NetworkId,
        selection_epoch: u64,
        election_seed: [u8; 32],
        first: u64,
        last: u64,
        cancelled: Option<CancelledPreparation<'_>>,
    ) -> Result<SelectedCommittee<'a>, Attempt<BoundaryCaptureError>> {
        self.select_excluding(
            validator_algorithm,
            network,
            selection_epoch,
            election_seed,
            first,
            last,
            cancelled,
            &[],
        )
    }

    // Both paths retain the native cancellation rule. Only the read-only
    // governance rehearsal adds a proposed one-election exclusion.
    fn select_excluding(
        &self,
        validator_algorithm: Algorithm,
        network: NetworkId,
        selection_epoch: u64,
        election_seed: [u8; 32],
        first: u64,
        last: u64,
        cancelled: Option<CancelledPreparation<'_>>,
        excluded: &[iroha_crypto::PublicKey],
    ) -> Result<SelectedCommittee<'a>, Attempt<BoundaryCaptureError>> {
        if last
            .checked_sub(first)
            .and_then(|distance| distance.checked_add(1))
            != Some(self.policy.epoch_length_blocks)
        {
            return Err("selection target differs from its frozen policy interval".into());
        }
        let preparation_delay = if cfg!(all(test, sumeragi_core_mutation = "HC100")) {
            1
        } else {
            2
        };
        let target_epoch = selection_epoch
            .checked_add(preparation_delay)
            .ok_or("target epoch overflows")?;
        let mut ranked = SelectedCommittee::empty();
        let mut weighted = match &self.rule {
            ElectionRule::SeedRank => None,
            ElectionRule::NominationWeighted {
                nominations,
                budget,
            } => {
                let candidates = ChargedBuffer::new(self.primary.as_slice().len(), budget)
                    .map_err(BoundaryCaptureError::from)?;
                Some((candidates, nominations, budget))
            }
        };
        for seat in self.primary.as_slice() {
            let record = seat.record;
            // Filter before ranking and truncation. Foreign seats must never displace a
            // compatible seat or turn an insufficient pool into a mixed committee.
            if !cfg!(all(test, sumeragi_core_mutation = "HC1000"))
                && record.peer_id.public_key().try_algorithm().ok() != Some(validator_algorithm)
            {
                continue;
            }
            if !self.eligible_record(seat, first, last) {
                continue;
            }
            let Some(proof) = selection_pop(self.keys.as_slice(), &record.peer_id, first, last)?
            else {
                continue;
            };
            if !cfg!(all(test, sumeragi_core_mutation = "HC889"))
                && cancelled
                    .as_ref()
                    .is_some_and(|previous| previous.defer_candidate(&record.peer_id))
            {
                continue;
            }
            if excluded.contains(record.peer_id.public_key()) {
                continue;
            }
            let rank = validator_seat_rank(
                network,
                selection_epoch,
                target_epoch,
                election_seed,
                &record.peer_id,
            )?;
            let candidate = RankedSeat {
                record,
                proof,
                rank,
            };
            if let Some((candidates, _, _)) = &mut weighted {
                let share = seat
                    .self_share
                    .ok_or("eligible candidate lacks self custody")?;
                candidates
                    .try_push(phragmen::Candidate::new(candidate, share, first)?)
                    .map_err(|_| "candidate source changed during selection")?;
            } else {
                ranked.insert_ranked(candidate, self.policy.max_validators as usize);
            }
        }
        if let Some((mut candidates, nominations, budget)) = weighted {
            return phragmen::elect(
                candidates.as_mut_slice(),
                nominations.as_slice(),
                self.policy,
                first,
                budget,
            );
        }
        ranked.count = committee_size(ranked.count);
        ranked.seats[ranked.count..].fill(None);
        ranked.finish();
        Ok(ranked)
    }
}

/// Largest valid 3f+1 committee within the eligible pool and the signed ceiling.
fn committee_size(cap: usize) -> usize {
    if cap < 4 { 0 } else { 1 + 3 * ((cap - 1) / 3) }
}

/// An ordered borrowed target seat. The original prestate owns its identities and real proof.
#[derive(Clone, Copy)]
pub(super) struct RankedSeat<'a> {
    pub(super) record: &'a PublicLaneValidatorRecord,
    pub(super) proof: &'a [u8],
    rank: [u8; 32],
}

/// At most 31 seats, all equal votes; no selected peer or proof is cloned here.
pub(super) struct SelectedCommittee<'a> {
    seats: [Option<RankedSeat<'a>>; MAX_VALIDATORS],
    count: usize,
}
impl<'a> SelectedCommittee<'a> {
    fn empty() -> Self {
        Self {
            seats: [None; MAX_VALIDATORS],
            count: 0,
        }
    }
    // The baseline retains only the best `cap` candidates while scanning the full pool.
    fn insert_ranked(&mut self, seat: RankedSeat<'a>, cap: usize) {
        let position = self.seats[..self.count].partition_point(|entry| {
            let current = entry.as_ref().expect("initialized rank prefix");
            (current.rank, &current.record.peer_id) < (seat.rank, &seat.record.peer_id)
        });
        if position >= cap {
            return;
        }
        self.count = (self.count + 1).min(cap);
        self.seats
            .copy_within(position..self.count - 1, position + 1);
        self.seats[position] = Some(seat);
    }
    fn finish(&mut self) {
        let count = self.count;
        self.seats[..count].sort_unstable_by(|left, right| {
            left.as_ref()
                .expect("initialized selected prefix")
                .record
                .peer_id
                .cmp(
                    &right
                        .as_ref()
                        .expect("initialized selected prefix")
                        .record
                        .peer_id,
                )
        });
    }
    pub(super) fn seats(&self) -> impl ExactSizeIterator<Item = &RankedSeat<'a>> {
        self.seats[..self.count]
            .iter()
            .map(|seat| seat.as_ref().expect("initialized selected prefix"))
    }
}

/// Read only a complete, unbounded Validator-role key, with an actual proof of possession.
/// Invalid matching stored proofs refuse the source rather than silently altering the pool.
/// A randomized suite admits many valid proofs for one key, and separate records may retain
/// different ones. Every record is still verified, and the smallest proof is canonical, so
/// one key owner cannot stop the epoch boundary.
fn selection_pop<'a>(
    keys: &[&'a ConsensusKeyRecord],
    peer: &PeerId,
    first: u64,
    last: u64,
) -> Result<Option<&'a [u8]>, String> {
    if !matches!(
        peer.public_key().algorithm(),
        Algorithm::BlsNormal | Algorithm::MlDsa
    ) {
        return Ok(None);
    }
    let mut found: Option<&[u8]> = None;
    let start = keys.partition_point(|key| key.public_key < *peer.public_key());
    for key in keys[start..]
        .iter()
        .copied()
        .take_while(|key| key.public_key == *peer.public_key())
    {
        if key.expiry_height.is_some()
            || !key.is_live_at(first, 0, 0)
            || !key.is_live_at(last, 0, 0)
        {
            continue;
        }
        let pop = key
            .pop
            .as_deref()
            .ok_or("candidate consensus key lacks its original PoP")?;
        iroha_crypto::consensus_pop_verify(peer.public_key(), pop)
            .map_err(|error| error.to_string())?;
        found = Some(found.map_or(pop, |previous| previous.min(pop)));
    }
    Ok(found)
}

/// Fresh entropy authenticated against the exact last committed pre-boundary block.
pub(super) struct BoundaryEntropy {
    pub(super) leader_seed: [u8; 32],
    pub(super) election_seed: [u8; 32],
    pub(super) beacon: BeaconEpochBindingV1,
}

/// Reverify the unique B−1 threshold pulse against its actual B−2 parent and incumbent session.
/// A decoded pulse or the latest-pointer alone is never authoritative randomness.
pub(super) fn authenticated_boundary_entropy(
    world: &impl WorldReadOnly,
    hashes: &(impl BlockHashRead + ?Sized),
    current: &ValidatorEpochContextV1,
    boundary_height: u64,
) -> Result<BoundaryEntropy, String> {
    current.validate()?;
    if current.mode != iroha_data_model::parameter::system::ConsensusMode::Npos
        || current.authorization.last_height != boundary_height
    {
        return Err("entropy is not requested at the current epoch boundary".into());
    }
    let pulse_height = boundary_height
        .checked_sub(1)
        .ok_or("boundary lacks pulse height")?;
    let anchor_height = pulse_height
        .checked_sub(1)
        .filter(|height| *height > 0)
        .ok_or("boundary lacks authenticated pulse parent")?;
    if u64::try_from(hashes.hash_count()).ok() != Some(pulse_height) {
        return Err("boundary source is not its exact committed prestate".into());
    }
    let anchor_index =
        usize::try_from(anchor_height - 1).map_err(|_| "pulse parent index overflows")?;
    let anchor = GlobalThresholdBeaconChainAnchorV1 {
        height: anchor_height,
        block_hash: *hashes
            .hash_at(anchor_index)
            .ok_or("pulse parent is absent")?,
    };
    let mut at_height = world
        .global_beacon_pulses()
        .iter()
        .filter(|(_, pulse)| pulse.height == pulse_height);
    let (key, pulse) = at_height
        .next()
        .ok_or("mandatory fresh preboundary pulse is absent")?;
    let incumbent_epoch = current.authorization.epoch;
    if at_height.next().is_some()
        || key != &pulse.pulse_id
        || world
            .global_beacon_pulses()
            .iter()
            .any(|(_, other)| other.height > pulse_height)
        || pulse.network_id != current.network_id
        || pulse.context.epoch != incumbent_epoch
        || pulse.context.epoch_context_id != current.context_id()?
        || pulse.finalized_chain_anchor != anchor
        || world.active_global_beacon_key_session() != Some(pulse.session_id)
    {
        return Err("preboundary pulse differs from exact incumbent prestate".into());
    }
    let record = world
        .global_beacon_key_sessions()
        .get(&pulse.session_id)
        .ok_or("incumbent beacon is absent")?;
    record.validate().map_err(|error| error.to_string())?;
    if !record.is_active_at(pulse_height)
        || !record.is_active_at(boundary_height)
        || record.session.adaptive_dkg.session.authority_generation
            != current.authorization.authority_generation
    {
        return Err("incumbent beacon is not active through its boundary".into());
    }
    let peers = current.committee.iter().map(|member| &member.validator);
    let roster_hash =
        authenticated_global_threshold_beacon_roster_hash_iter_v1(&record.session, peers)
            .map_err(|error| error.to_string())?;
    let beacon = InstalledBeaconEpochBindingV1 {
        session_id: pulse.session_id,
        transcript_hash: pulse.transcript_hash,
    };
    if current.authorization.beacon != BeaconEpochBindingV1::Bootstrap
        && current.authorization.beacon != BeaconEpochBindingV1::Installed(beacon)
    {
        return Err("fresh pulse changed the incumbent authorized beacon".into());
    }
    let binding = GlobalThresholdBeaconSessionBindingV1 {
        network_id: current.network_id,
        session_id: pulse.session_id,
        roster_hash,
        transcript_hash: pulse.transcript_hash,
    };
    let session = &record.session;
    session
        .check_binding(&binding)
        .map_err(|error| error.to_string())?;
    // The stored pulse was inserted only by pristine native admission and its complete epoch
    // binding is checked above. Its native parent identities remain signed in that exact row.
    let verified =
        verify_finalized_global_threshold_beacon_pulse_v1(session, pulse, anchor, &pulse.context)
            .map_err(|error| error.to_string())?;
    if validate_persisted_global_threshold_beacon_pulse_v1(pulse)
        .map_err(|error| error.to_string())?
        != verified
        || world
            .global_beacon_latest_pulse()
            .get(&GLOBAL_THRESHOLD_BEACON_SINGLETON_KEY)
            != Some(&verified)
    {
        return Err("preboundary pulse is not the canonical authenticated history tail".into());
    }
    let next_epoch = current
        .authorization
        .epoch
        .checked_add(1)
        .ok_or("successor epoch overflows")?;
    let leader_seed =
        global_threshold_beacon_npos_successor_seed_v1(pulse, boundary_height, next_epoch);
    let election_seed = election_seed(current.network_id, current.authorization.epoch, pulse)?;
    if leader_seed == [0; 32] || election_seed == [0; 32] {
        return Err("boundary entropy is zero".into());
    }
    Ok(BoundaryEntropy {
        leader_seed,
        election_seed,
        beacon: BeaconEpochBindingV1::Installed(beacon),
    })
}

/// Canonical independent election entropy projection from the genuinely certified B−1 pulse.
/// Runtime and history readers share this exact domain; the caller must authenticate the pulse.
pub use iroha_data_model::sumeragi_finality::election_seed;

/// Freeze the exact original-prestate boundary with complete retained allocation custody.
/// The returned sealed capability is the only input accepted by the native boundary finalizer.
pub fn freeze_boundary(
    world: &impl WorldReadOnly,
    hashes: &(impl BlockHashRead + ?Sized),
    current: &ValidatorEpochContextV1,
    policy: &ValidatorElectionPolicyV1,
    height: u64,
    original_budget: &AllocationBudget,
) -> Result<Option<FrozenEpochBoundary>, Attempt<BoundaryCaptureError>> {
    let Some(inputs) = boundary_inputs(
        world,
        hashes,
        current,
        policy,
        height,
        original_budget,
        world,
        None,
    )?
    else {
        return Ok(None);
    };
    owned::materialize(&inputs, original_budget)
        .map(Some)
        .map_err(Into::into)
}

#[cfg(test)]
mod tests;
