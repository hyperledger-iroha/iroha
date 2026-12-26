//! Local handoff from the original native decision to the independent vote publisher.
//! A proposed control may be replaced on view change. Only its matching quorum
//! decision may occupy the immutable height in the public evidence archive.

use super::{
    BeaconError, ControlWitness, FrozenV1, MAX_OPENING_BYTES, OutcomeV1, ProducerV1, ProposalV1,
    RoundV1, VerifiedSumeragiBlock,
};
use crate::sumeragi::finality::pq::archive::{beacon_name, publish_beacon};
use iroha_fs::PrivateDirectory;
use std::io;

/// A protocol refusal or a failure to retain the original public frame.
#[derive(Debug, thiserror::Error)]
#[allow(
    variant_size_differences,
    reason = "Retain the original small I/O error inline"
)]
pub enum HandoffError {
    /// The proposed evidence did not match its actual certified decision.
    #[error(transparent)]
    Invalid(#[from] BeaconError),
    /// A local custody or publication operation failed.
    #[error(transparent)]
    Storage(#[from] io::Error),
}

impl ProposalV1 {
    /// Check an untrusted proposer's exact table against the locally selected
    /// header before voting. Retain the original until the decision is known.
    ///
    /// # Errors
    /// Noncanonical evidence, insufficient availability or a different marker.
    pub fn check(
        round: &RoundV1,
        control: &ControlWitness,
        evidence: &[u8],
    ) -> Result<Self, BeaconError> {
        if control.as_slice() != round.freeze_marker(evidence)? {
            return Err(BeaconError::Commitment);
        }
        Ok(Self {
            control: *control,
            wire: evidence.to_vec(),
        })
    }

    /// Validate the committed parent again and durably publish only the chosen
    /// table before granting this producer access to the opening phase.
    ///
    /// # Errors
    /// Wrong parent, invalid freeze, lost directory or conflicting prior file.
    pub fn commit(
        &self,
        parent: &VerifiedSumeragiBlock,
        archive: &PrivateDirectory,
    ) -> Result<ProducerV1, HandoffError> {
        let round = RoundV1::from_parent(parent)?;
        let producer = ProducerV1::from_parent(&round, parent, self.evidence())?;
        publish_beacon(archive, parent.height(), self.evidence())?;
        Ok(producer)
    }
}

/// A public B−1 proposal verified against the actual B−2 decision. Only the
/// compact control goes into the header. A different panel may certify it.
pub struct PulseProposalV1 {
    control: ControlWitness,
    wire: Vec<u8>,
    outcome: OutcomeV1,
}

impl PulseProposalV1 {
    pub(super) fn into_parts(self) -> (ControlWitness, Vec<u8>) {
        (self.control, self.wire)
    }

    /// Validate a proposal independently before voting on the signed draw.
    ///
    /// # Errors
    /// Missing, substituted or invalid rows, or a different signed control.
    pub fn check(
        frozen: &FrozenV1,
        control: &ControlWitness,
        wire: &[u8],
    ) -> Result<Self, BeaconError> {
        let outcome = frozen.verify_opening(wire)?;
        if control.as_slice() != outcome.control() {
            return Err(BeaconError::Output);
        }
        Ok(Self {
            control: *control,
            wire: wire.to_vec(),
            outcome,
        })
    }
    /// Exact native control for the pulse slot.
    pub const fn control(&self) -> &ControlWitness {
        &self.control
    }
    /// Original publicly verifiable rows.
    pub fn evidence(&self) -> &[u8] {
        &self.wire
    }
    /// Deterministic result, before the pulse decision.
    pub const fn outcome(&self) -> OutcomeV1 {
        self.outcome
    }

    /// Bind B−1 to its native parent and publish the verified evidence.
    /// If a valid different panel already occupies this height, keep the
    /// first complete original and recheck it against the same signed draw.
    ///
    /// # Errors
    /// A different parent or pulse, malformed prior panel or I/O refusal.
    pub fn commit(
        &self,
        frozen: &FrozenV1,
        pulse: &VerifiedSumeragiBlock,
        archive: &PrivateDirectory,
    ) -> Result<OutcomeV1, HandoffError> {
        let outcome = frozen.verify_pulse(pulse, self.evidence())?;
        if outcome != self.outcome {
            return Err(BeaconError::Output.into());
        }
        let name = beacon_name(pulse.height());
        if let Some(bytes) = archive.read_optional(&name, MAX_OPENING_BYTES)? {
            if frozen.verify_pulse(pulse, &bytes)? != outcome {
                return Err(BeaconError::Output.into());
            }
            publish_beacon(archive, pulse.height(), &bytes)?;
        } else {
            publish_beacon(archive, pulse.height(), self.evidence())?;
        }
        Ok(outcome)
    }
}

impl ProducerV1 {
    /// Produce the B−1 control once every frozen dealer has a full valid panel.
    ///
    /// # Errors
    /// The original bounded evidence cannot be verified or encoded.
    pub fn proposal(&self) -> Result<Option<PulseProposalV1>, BeaconError> {
        let Some((outcome, wire)) = self.outcome()? else {
            return Ok(None);
        };
        let control =
            ControlWitness::try_from_slice(&outcome.control()).map_err(|_| BeaconError::Frame)?;
        Ok(Some(PulseProposalV1 {
            control,
            wire,
            outcome,
        }))
    }
}
