//! Parameter module split into system and custom parameters.
pub mod custom;
pub mod execution_output;
pub mod fastpq_source;
pub mod governance_clock;
pub mod parliament_ballot;
pub mod parliament_lifecycle;
pub mod runtime_checkpoint_policy;
pub mod runtime_emergency_panel;
pub mod runtime_provenance_policy;
pub mod runtime_upgrade_policy;
pub mod sccp_operator;
pub mod sccp_outbound_seats;
pub mod sccp_transfer_limits;
pub mod trigger_registration;
pub use execution_output::ExecutionOutputPolicyV1;
pub use fastpq_source::{
    FastpqMandatorySourcePolicyV1, FastpqSourceLimitsV1, FastpqSourcePolicyV1,
};
pub use governance_clock::GovernanceClockParametersV1;
pub use parliament_ballot::ParliamentBallotParametersV1;
pub use parliament_lifecycle::ParliamentLifecycleParametersV1;
pub use runtime_checkpoint_policy::RuntimeCheckpointPolicyV1;
pub use runtime_emergency_panel::RuntimeEmergencyPanelV1;
pub use runtime_provenance_policy::RuntimeProvenancePolicyV1;
pub use runtime_upgrade_policy::RuntimeUpgradePolicyV1;
pub mod system;
pub use custom::{
    CustomParameter, CustomParameterId, CustomParameters, CustomParametersAdmissionError,
    CustomParametersJsonAdmissionError,
};
pub use system::{
    BlockParameter, BlockParameters, Parameter, Parameters, SmartContractParameter,
    SmartContractParameters, SumeragiParameter, SumeragiParameters, TransactionParameter,
    TransactionParameters,
};
pub mod prelude {
    //! Prelude: re-export of most commonly used traits, structs and macros in this crate.
    pub use super::{Parameter, Parameters, SmartContractParameters, TransactionParameters};
}

#[cfg(test)]
mod captured_parameter_identity_tests;

#[cfg(test)]
mod execution_output_parameter_tests;
