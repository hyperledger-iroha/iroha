//! Pre-vote verification of public evidence for the signed PQ scheduling mode.
//! A freeze proposal establishes no release authority. The opening phase requires
//! a retained freeze checked against the original certified predecessor.

use iroha_data_model::{
    block::{BlockHeader, consensus::SumeragiRootScope},
    parameter::system::ConsensusMode,
    sumeragi::epoch::{BeaconEpochBindingV1, ValidatorEpochContextV1},
    sumeragi_finality::pq_beacon::{BeaconError, FrozenV1, OutcomeV1, RoundV1, Word},
};
use iroha_sumeragi::message::BlockHeader as NativeHeader;

/// Lease on one validated proposal, rechecked at the pristine schedule cut.
/// Only admission through the native header source can mint this lease.
pub(crate) struct CheckedControl {
    height: u64,
    opening: Option<Word>,
    context: iroha_data_model::consensus::GlobalThresholdBeaconPulseContextV1,
    boundary: parking_lot::Mutex<Option<Box<crate::sumeragi::epoch_election::FrozenEpochBoundary>>>,
}

impl CheckedControl {
    pub(super) fn new(
        height: u64,
        context: iroha_data_model::consensus::GlobalThresholdBeaconPulseContextV1,
        draw: Option<OutcomeV1>,
        boundary: Option<crate::sumeragi::epoch_election::FrozenEpochBoundary>,
    ) -> Self {
        Self {
            height,
            opening: draw.map(|outcome| outcome.pulse()),
            context,
            boundary: parking_lot::Mutex::new(boundary.map(Box::new)),
        }
    }

    pub(crate) fn matches(
        &self,
        height: u64,
        context: Option<iroha_data_model::consensus::GlobalThresholdBeaconPulseContextV1>,
    ) -> bool {
        self.height == height && Some(self.context) == context
    }

    /// Available only after the certified freeze and the whole opening were checked.
    pub(crate) fn opening(&self) -> Option<&Word> {
        self.opening.as_ref()
    }

    pub(crate) fn take_boundary(
        &self,
    ) -> Option<crate::sumeragi::epoch_election::FrozenEpochBoundary> {
        self.boundary.lock().take().map(|boundary| *boundary)
    }
}

/// Borrowed frames for a single native vote attempt. No copy of the public
/// table or of its authenticated dealer and receipt signatures is retained.
#[derive(Clone, Copy)]
pub enum PqEvidence<'a> {
    /// Proposed canonical table, before any row can be disclosed.
    Freeze(&'a [u8]),
    /// Public reconstruction panel for the exact B−2 native decision.
    Opening {
        /// Original, fully verified B−2 table and its authenticated parent.
        frozen: &'a FrozenV1,
        /// Canonical B−1 panel of rows from the selected dealers.
        frame: &'a [u8],
    },
}

/// Validate the PQ control against the original native proposal, returning
/// the independently reconstructed draw only at B−1. The native source must
/// first bind the proposal bytes, committed State parent, instance and epoch.
/// Callers must retain the public frames through the original decision.
///
/// # Errors
/// Rejects other root policies, missing or surplus evidence, changed parents,
/// invalid tables or panels, and any discrepancy in the pulse or either seed.
pub fn validate_control(
    scope: SumeragiRootScope,
    current: &ValidatorEpochContextV1,
    proposal: &BlockHeader,
    header: &NativeHeader,
    evidence: Option<PqEvidence<'_>>,
) -> Result<Option<OutcomeV1>, BeaconError> {
    let auth = &current.authorization;
    if scope != SumeragiRootScope::Global
        || current.mode != ConsensusMode::Npos
        || auth.beacon != BeaconEpochBindingV1::PqV1
        || header.epoch.epoch != auth.epoch
        || header.height != proposal.height().get()
        || header.origin_view != proposal.view_change_index()
        || header.height <= 1
        || !(auth.first_height..=auth.last_height).contains(&header.height)
    {
        return Err(BeaconError::Authority);
    }
    let control = header.control_witness.as_slice();
    match (auth.last_height - header.height, evidence) {
        (2, Some(PqEvidence::Freeze(frame))) => {
            if control.len() != size_of::<Word>() || control == [0; 48] {
                return Err(BeaconError::Commitment);
            }
            if current.context_id() != Ok(header.epoch.context.0) {
                return Err(BeaconError::Authority);
            }
            let round = RoundV1::new(header.instance.0, current)?;
            if control != round.freeze_marker(frame)? {
                return Err(BeaconError::Commitment);
            }
            Ok(None)
        }
        (1, Some(PqEvidence::Opening { frozen, frame })) => {
            if !frozen.matches_successor(current, header, proposal) {
                return Err(BeaconError::Parent);
            }
            let draw = frozen.verify_opening(frame)?;
            if control != draw.control() {
                return Err(BeaconError::Output);
            }
            Ok(Some(draw))
        }
        (1 | 2, _) | (_, Some(_)) => Err(BeaconError::Frame),
        (_, None) if control.is_empty() && current.context_id() == Ok(header.epoch.context.0) => {
            Ok(None)
        }
        (_, None) => Err(BeaconError::Authority),
    }
}

#[cfg(test)]
mod tests;
