//! Proposal payloads admitted by the generic Parliament creator and proposal table.
//!
//! The producer finance instruction owns economic mandates. They participate
//! in the common decision machinery, but have no tag on either of these wires.

use super::ProposalKind as Proposal;
use norito::json::{BoundedJsonError, JsonSerialize, JsonWriteSink};

const ECONOMIC: &str = "economic proposals require the selected producer finance creator";

/// Write a proposal to a bounded generic Parliament record or instruction.
///
/// # Errors
/// Rejects proposals outside this wire and propagates writer errors.
pub fn serialize_bounded(
    proposal: &Proposal,
    out: &mut dyn JsonWriteSink,
) -> Result<(), BoundedJsonError> {
    check(proposal).map_err(|_| BoundedJsonError::Unsupported)?;
    proposal.json_serialize_to(out)
}

macro_rules! proposals {
    ($($(#[$doc:meta])* $tag:literal => $kind:ident($ty:ident)),+ $(,)?) => {
        /// Closed proposal set for the generic creator and its State record.
        #[derive(Clone, Debug, PartialEq, Eq, norito::NoritoSerialize, norito::NoritoDeserialize,
                 iroha_schema::IntoSchema, crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize,
                 norito::NoritoSchema)]
        #[norito(tag = "kind", content = "payload", deny_unknown_fields)]
        #[norito_schema(name = "iroha_data_model::parliament_types::baseline::ProposalKind")]
        pub enum ProposalKind {
            $($(#[$doc])* #[codec(index = $tag)] $kind(super::$ty)),+
        }

        /// Check whether this proposal can be written to a generic Parliament frame.
        ///
        /// # Errors
        /// Refuses proposals whose creator belongs to a separate governed module.
        pub fn check(proposal: &Proposal) -> Result<(), &'static str> {
            match proposal {
                $(Proposal::$kind(_) => Ok(()),)+
                Proposal::EconomicMandate(_) => Err(ECONOMIC),
            }
        }

        impl From<ProposalKind> for Proposal {
            fn from(proposal: ProposalKind) -> Self {
                match proposal {
                    $(ProposalKind::$kind(payload) => Self::$kind(payload)),+
                }
            }
        }

        impl TryFrom<&Proposal> for ProposalKind {
            type Error = &'static str;

            fn try_from(proposal: &Proposal) -> Result<Self, Self::Error> {
                match proposal {
                    $(Proposal::$kind(payload) => Ok(Self::$kind(payload.clone())),)+
                    Proposal::EconomicMandate(_) => Err(ECONOMIC),
                }
            }
        }
    };
}

proposals! {
    /// Deploy an IVM contract.
    0 => DeployContract(DeployContractProposal),
    /// Schedule or cancel a governed runtime change.
    1 => RuntimeUpgrade(RuntimeUpgradeProposal),
    /// Govern an SCCP route.
    2 => SccpRouteGovernance(SccpRouteGovernanceProposal),
    /// Select a validation fee policy.
    3 => ValidationFeePolicy(ValidationFeePolicyProposal),
    /// Govern treasury payouts.
    4 => ValidationFeePayoutLifecycle(ValidationFeePayoutLifecycleProposal),
    /// Govern the Musubi registry.
    5 => MusubiRegistryGovernance(MusubiParliamentActionV1),
    /// Govern SoraFS provider ownership.
    6 => SorafsProviderGovernance(SorafsProviderGovernanceProposal),
    /// Apply an owner-consented contract transition.
    7 => ContractLifecycleGovernance(ContractLifecycleGovernanceProposalV1),
    /// Impose an emergency contract hold.
    8 => ContractEmergencyHold(ContractEmergencyHoldProposalV1),
    /// Grant or revoke global data-trigger authority.
    9 => GlobalDataTriggerPermissionGovernance(GlobalDataTriggerPermissionGovernanceProposalV1),
}
