//! One scheduled, incumbent-certified change of the native NPoS voting algorithm.
//! Account signing, the threshold beacon and signed genesis have independent policies.

use super::{Algorithm, ConsensusMode, NetworkId, ValidatorEpochContextV1};
use crate::parameter::{CustomParameter, CustomParameterId};
use iroha_primitives::json::Json;

/// The existing preparation and authorization layouts use this discriminator only for
/// the one-way BLS-normal to ML-DSA-65 handoff. It is covered by both signed identities.
pub const VOTING_UPGRADE_VERSION: u16 = 2;

/// A governed election, never a node-local choice or an immediate change of signers.
/// The selecting boundary freezes this decision in its versioned preparation.
#[derive(
    Clone, Copy, Debug, Eq, PartialEq, crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
pub struct ValidatorVotingUpgradeV1 {
    /// The original signed genesis network, unchanged across the handoff.
    pub network_id: NetworkId,
    /// Single selecting epoch E. Preparation occupies E+1 and voting starts at E+2.
    pub selection_epoch: u64,
    /// Required incumbent voting algorithm.
    pub source: Algorithm,
    /// Sole eligible voting algorithm for this election.
    pub target: Algorithm,
}

impl ValidatorVotingUpgradeV1 {
    /// Reserved on-chain governance parameter.
    pub const PARAMETER_ID_STR: &'static str = "validator_voting_upgrade_v1";

    /// Return the unique parameter identity used for publication and original-prestate reads.
    #[must_use]
    pub fn parameter_id() -> CustomParameterId {
        Self::PARAMETER_ID_STR
            .parse()
            .expect("valid fixed parameter id")
    }

    /// Encode the governance proposal. Validation against the actual incumbent is mandatory
    /// when executing the parameter change.
    ///
    /// # Errors
    /// Rejects invalid upgrade geometry, unsupported algorithms or encoding errors.
    pub fn into_custom_parameter(self) -> Result<CustomParameter, norito::Error> {
        self.validate().map_err(norito::Error::Message)?;
        Ok(CustomParameter::new(
            Self::parameter_id(),
            Json::try_new(self)?,
        ))
    }

    /// Decode a closed proposal, preserving the original local decode refusal.
    ///
    /// # Errors
    /// Rejects a foreign parameter identity, malformed data and unsupported transitions.
    pub fn from_custom_parameter(custom: &CustomParameter) -> Result<Self, norito::Error> {
        if custom.id().name().as_ref() != Self::PARAMETER_ID_STR {
            return Err(norito::Error::Message(
                "wrong validator voting parameter".into(),
            ));
        }
        let value = custom.payload().try_into_any_norito::<Self>()?;
        value.validate().map_err(norito::Error::Message)?;
        Ok(value)
    }

    fn validate(&self) -> Result<(), String> {
        if self.network_id.as_bytes() == &[0; 32]
            || self.selection_epoch == 0
            || self.selection_epoch.checked_add(2).is_none()
            || (self.source, self.target) != (Algorithm::BlsNormal, Algorithm::MlDsa)
        {
            return Err("invalid NPoS voting upgrade".into());
        }
        Ok(())
    }

    /// Check a new proposal against the authenticated executing epoch and any prior order.
    ///
    /// # Errors
    /// Rejects foreign networks, fixed committees, late or overlapping requests and downgrades.
    pub fn validate_publication(
        &self,
        current: &ValidatorEpochContextV1,
        previous: Option<Self>,
    ) -> Result<(), String> {
        self.validate()?;
        current.validate()?;
        let epoch = current.authorization.epoch;
        if current.mode != ConsensusMode::Npos
            || current.network_id != self.network_id
            || current.validator_algorithm()? != self.source
            || self.selection_epoch <= epoch
            || previous.is_some_and(|old| {
                old.network_id != self.network_id || old.selection_epoch.saturating_add(2) > epoch
            })
        {
            return Err(
                "voting upgrade requires a future, unreserved election on this NPoS network".into(),
            );
        }
        Ok(())
    }

    /// Whether a candidate may register a target-suite key before selection. This grants
    /// neither voting authority nor a seat. Existing custody and proof rules still apply.
    #[must_use]
    pub fn admits_candidate(
        &self,
        network: NetworkId,
        epoch: u64,
        incumbent: Algorithm,
        candidate: Algorithm,
    ) -> bool {
        self.validate().is_ok()
            && network == self.network_id
            && epoch <= self.selection_epoch
            && incumbent == self.source
            && candidate == self.target
    }

    /// Resolve election eligibility from the E+1 committee actually selected at this boundary.
    /// A failed or missed upgrade does not retry at a later epoch.
    ///
    /// # Errors
    /// Rejects a proposal from another network or a source mismatch at its selecting boundary.
    pub fn election_algorithm(
        &self,
        network: NetworkId,
        epoch: u64,
        preparing: Algorithm,
    ) -> Result<Algorithm, String> {
        self.validate()?;
        if network != self.network_id {
            return Err("voting upgrade belongs to another network".into());
        }
        if !cfg!(all(test, sumeragi_model_mutation = "DM61")) && epoch != self.selection_epoch {
            return Ok(preparing);
        }
        if preparing != self.source {
            return Err("voting upgrade differs from the preparing committee".into());
        }
        Ok(self.target)
    }
}
