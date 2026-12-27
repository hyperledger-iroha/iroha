//! Schedule the anonymous Parliament candidate on an explicitly consenting test network.

use super::*;

isi! {
    /// Submit one plan signed by the four validators selected at scheduling time.
    #[derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)]
    #[norito(deny_unknown_fields)]
    #[norito_schema(
        name = "iroha_data_model::isi::parliament_candidate_activation::ScheduleParliamentCandidateActivationV1"
    )]
    pub struct ScheduleParliamentCandidateActivationV1 {
        /// The exact candidate change set and its four ordered signatures.
        pub certificate:
            crate::runtime::parliament_candidate_activation::ParliamentCandidateActivationCertificateV1,
    }
}

impl crate::seal::Instruction for ScheduleParliamentCandidateActivationV1 {}

impl ScheduleParliamentCandidateActivationV1 {
    /// Dedicated wire identity. Only an original signed-genesis grant can authorize scheduling.
    pub const WIRE_ID: &'static str = "iroha.runtime.parliament_candidate_activation.schedule.v1";
}
