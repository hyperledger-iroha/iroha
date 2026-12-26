//! Sumeragi post-quantum epoch beacon producer.
//!
//! This reducer owns one proposal and one committed freeze. A header marker
//! is a proposal until the voter authenticates the original Global decision.
//! Availability signatures never stand in for the native decision. The
//! reducer does not install a chain policy or a threshold signing credential.

pub use super::epoch_election::{BoundaryCaptureError, PqElectionV1};
pub mod ceremony;
mod handoff;
mod inbox;
pub mod live;
pub use handoff::{HandoffError, PulseProposalV1};
pub(super) use inbox::ReplaySources;
mod staging;
pub(crate) use staging::{BeaconStaging, next_block_applies_election};
mod transport;

use iroha_data_model::sumeragi_finality::{
    VerifiedSumeragiBlock,
    pq_beacon::{
        BeaconError, DealV1, FreezeV1, FrozenV1, MAX_FREEZE_BYTES, MAX_OPENING_BYTES, OpeningV1,
        OutcomeV1, RevealV1, RoundV1, RowV1,
    },
};
use iroha_sumeragi::types::ControlWitness;

/// The proposer retains this full public frame for dissemination. Signing the
/// compact marker alone cannot establish availability or order the proposal.
pub struct ProposalV1 {
    wire: Vec<u8>,
    control: ControlWitness,
}

impl ProposalV1 {
    /// Build a candidate from exactly 2f+1 qualified dealer packages.
    /// The native decision selects one candidate before any honest release.
    ///
    /// # Errors
    /// Rejects malformed tables, noncanonical order, invalid ML-DSA-65 signatures,
    /// missing seats, duplicate receipts or excessive framing.
    pub fn new(round: &RoundV1, deals: Vec<DealV1>) -> Result<Self, BeaconError> {
        if deals.len() != round.quorum() {
            return Err(BeaconError::Shape);
        }
        let frame = FreezeV1 {
            slot: *round.slot(),
            deals,
        };
        let len = norito::canonical_frame_len(&frame).map_err(|_| BeaconError::Frame)?;
        if len > MAX_FREEZE_BYTES {
            return Err(BeaconError::Frame);
        }
        let wire = norito::encode_canonical(&frame).map_err(|_| BeaconError::Frame)?;
        let marker = round.freeze_marker(&wire)?;
        let control = ControlWitness::try_from_slice(&marker).map_err(|_| BeaconError::Frame)?;
        Ok(Self { wire, control })
    }
    /// Complete original public evidence for independent replay.
    pub fn evidence(&self) -> &[u8] {
        &self.wire
    }
    /// Compact native header marker for height B−2.
    pub const fn control(&self) -> &ControlWitness {
        &self.control
    }
}

/// A committed opening reducer. Rows are accepted only from the receipted
/// set, verified before insertion and kept in ascending order. A missing
/// dealer cannot silently disappear from the output.
pub struct ProducerV1 {
    frozen: FrozenV1,
    proof: OpeningV1,
}

impl ProducerV1 {
    /// Enter the opening phase from the original native parent. Restart uses
    /// the same operation and the original encrypted inventory.
    ///
    /// # Errors
    /// The candidate does not match this exact certified B−2 decision.
    pub fn from_parent(
        round: &RoundV1,
        parent: &VerifiedSumeragiBlock,
        freeze: &[u8],
    ) -> Result<Self, BeaconError> {
        let frozen = round.freeze(parent, freeze)?;
        let proof = OpeningV1 {
            parent: *frozen.parent(),
            reveals: frozen
                .deals()
                .iter()
                .map(|d| RevealV1 {
                    dealer: d.commitment.dealer,
                    rows: Vec::with_capacity(round.threshold()),
                })
                .collect(),
        };
        Ok(Self { frozen, proof })
    }

    /// Release capability for independently retained original rows.
    pub const fn frozen(&self) -> &FrozenV1 {
        &self.frozen
    }

    /// Check one public row. A retransmission or an additional valid row
    /// after a dealer is complete leaves the already accepted panel unchanged.
    ///
    /// # Errors
    /// Rejects an unselected dealer, a foreign recipient or failed cross-point check.
    pub fn accept(&mut self, dealer: u8, row: RowV1) -> Result<bool, BeaconError> {
        let index = self
            .proof
            .reveals
            .binary_search_by_key(&dealer, |d| d.dealer)
            .map_err(|_| BeaconError::Shape)?;
        self.frozen
            .check_custody(&self.frozen.deals()[index].commitment, &row)?;
        let threshold = self.frozen.deals().len().div_ceil(2);
        let rows = &mut self.proof.reveals[index].rows;
        let Err(pos) = rows.binary_search_by_key(&row.seat, |r| r.seat) else {
            return Ok(false);
        };
        if rows.len() == threshold {
            return Ok(false);
        }
        rows.insert(pos, row);
        Ok(true)
    }

    /// Return the complete public openings and the compact pulse only when
    /// every frozen contribution is recoverable. Independent verification is
    /// repeated on the encoded evidence before publication.
    ///
    /// # Errors
    /// Returns the original frame or verification error without changing any row.
    pub fn outcome(&self) -> Result<Option<(OutcomeV1, Vec<u8>)>, BeaconError> {
        let threshold = self.frozen.deals().len().div_ceil(2);
        if self.proof.reveals.iter().any(|d| d.rows.len() != threshold) {
            return Ok(None);
        }
        let len = norito::canonical_frame_len(&self.proof).map_err(|_| BeaconError::Frame)?;
        if len > MAX_OPENING_BYTES {
            return Err(BeaconError::Frame);
        }
        let wire = norito::encode_canonical(&self.proof).map_err(|_| BeaconError::Frame)?;
        let result = self.frozen.verify_opening(&wire)?;
        Ok(Some((result, wire)))
    }
}

#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod tests;
