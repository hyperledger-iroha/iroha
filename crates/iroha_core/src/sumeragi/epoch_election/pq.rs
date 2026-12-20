//! Reconstruct an epoch decision from two independently executed State cuts.
//! Stake and immutable preparations come from B−2, before disclosure. The
//! schedule barrier, custody recheck and application anchor come from B−1.

use super::*;
use crate::state::StateReadOnly;
use iroha_data_model::sumeragi::epoch::ValidatorEpochBoundaryV1;
use iroha_data_model::sumeragi_finality::{VerifiedSumeragiBlock, pq_beacon::RoundV1};

fn require_original(
    state: &impl StateReadOnly,
    block: &VerifiedSumeragiBlock,
) -> Result<(), String> {
    let tip = state
        .native_execution_tip()
        .ok_or("missing authenticated execution tip")?;
    if state.network_id() != &block.commitment().schedule.current.network_id
        || tip.root_scope() != block.root_scope()
        || tip.height() != block.height()
        || tip.iroha_hash() != block.header().hash()
        || tip.core_hash() != block.core_hash()
        || tip.result() != block.result()
        || state.block_hashes().last() != Some(&tip.iroha_hash())
        || u64::try_from(state.height()).ok() != Some(block.height())
    {
        return Err("PQ election State cut differs from the original execution".into());
    }
    Ok(())
}

/// A locally reconstructed, allocation-funded election. Only the incumbent
/// certificate can authorize it. A consumer cannot import an alleged draw,
/// eligible peer list or handoff from a publisher.
pub struct PqElectionV1(FrozenEpochBoundary);

impl PqElectionV1 {
    /// Reconstruct the exact decision at B. Both State views must be original
    /// executed views at their indicated heights. They may come from isolated
    /// authenticated replays. The opening may use any fully checked panel.
    ///
    /// # Errors
    /// Missing native execution authority, mixed cuts, invalid rows or
    /// original allocation refusal. Mutable election parameters are frozen
    /// at B−2. A target that loses custody before B cannot activate.
    pub fn prepare(
        eligibility: &impl StateReadOnly,
        prestate: &impl StateReadOnly,
        parent: &VerifiedSumeragiBlock,
        pulse: &VerifiedSumeragiBlock,
        freeze: &[u8],
        opening: &[u8],
    ) -> Result<Self, Attempt<BoundaryCaptureError>> {
        require_original(eligibility, parent)?;
        if eligibility.chain_id() != prestate.chain_id()
            || eligibility.network_id() != prestate.network_id()
        {
            return Err("PQ election changes network or chain".into());
        }
        Self::from_original_world(
            eligibility.world(),
            prestate,
            parent,
            pulse,
            freeze,
            opening,
        )
    }

    /// The retained path checks the predecessor and its committed root on
    /// the owning State. Replay instead supplies the verified original view.
    pub(crate) fn from_original_world(
        eligibility: &impl WorldReadOnly,
        prestate: &impl StateReadOnly,
        parent: &VerifiedSumeragiBlock,
        pulse: &VerifiedSumeragiBlock,
        freeze: &[u8],
        opening: &[u8],
    ) -> Result<Self, Attempt<BoundaryCaptureError>> {
        require_original(prestate, pulse)?;
        pulse
            .verify_immediate_global_successor_of(
                parent,
                *prestate.network_id(),
                prestate.chain_id().as_str(),
            )
            .map_err(|error| error.to_string())?;
        let round = RoundV1::from_parent(parent).map_err(|error| error.to_string())?;
        let frozen = round
            .freeze(parent, freeze)
            .map_err(|error| error.to_string())?;
        let draw = frozen
            .verify_pulse(pulse, opening)
            .map_err(|error| error.to_string())?;
        let current = &pulse.commitment().schedule.current;
        if eligibility
            .consensus_schedule()
            .ready(pulse.height())
            .map_err(|error| error.to_string())?
            .epoch
            != *current
        {
            return Err("PQ election freeze changed the original schedule".into());
        }
        let parameters = eligibility
            .sumeragi_npos_parameters()
            .map_err(|error| error.map_rejection(BoundaryCaptureError::Invalid))?
            .ok_or("missing pre-opening NPoS policy")?;
        let policy = ValidatorElectionPolicyV1::from_npos_parameters(&parameters)?;
        let budget = prestate.execution_budget();
        let inputs = boundary_inputs(
            prestate.world(),
            prestate.block_hashes(),
            current,
            &policy,
            round.boundary(),
            &budget,
            eligibility,
            Some(draw),
        )?
        .ok_or("missing PQ election boundary")?;
        Ok(Self(owned::materialize(&inputs, &budget)?))
    }

    /// Reacquire the original result for a proposal without consuming its
    /// source. All nested fields are constructed from the same funded recipe.
    pub(crate) fn for_attempt(
        &self,
        budget: &AllocationBudget,
    ) -> Result<FrozenEpochBoundary, BoundaryCaptureError> {
        let original = &self.0.execution_inputs().schedule;
        let decision = self.boundary();
        let prep = decision.preparation.as_ref();
        let seats = prep.map_or(&[][..], |p| p.committee.as_slice());
        let inputs = BoundaryInputs {
            current: &original.current,
            selection_anchor: decision.selection_anchor,
            authorization: decision.next.authorization,
            committee: &decision.next.committee,
            entropy: BoundaryEntropy {
                beacon: decision.next.authorization.beacon,
                leader_seed: decision.next.leader_seed,
                election_seed: prep.map_or([0; 32], |p| p.election_seed),
            },
            future: plan::FutureMembers::new(
                seats
                    .iter()
                    .map(|seat| (&seat.validator, seat.proof_of_possession.as_slice())),
            )?,
            preparation_version: prep.map_or(1, |p| p.version),
            policy: prep.map(|p| &p.eligibility),
            future_first: prep.map_or(0, |p| p.first_height),
            future_last: prep.map_or(0, |p| p.last_height),
            next_params: *original.next.params(),
            after_next_params: *original.after_next.params(),
        };
        let admitted = owned::materialize(&inputs, budget)?;
        if &admitted.execution_inputs().schedule != original {
            return Err("retried PQ election differs from the frozen decision".into());
        }
        Ok(admitted)
    }

    /// The precise proposal for comparison against the incumbent's certified B.
    #[must_use]
    pub fn boundary(&self) -> &ValidatorEpochBoundaryV1 {
        self.0.boundary()
    }
}
