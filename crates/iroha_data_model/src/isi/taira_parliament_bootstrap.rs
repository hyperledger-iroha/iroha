//! Typed carrier of the one owner-authorized, all-four-validator anonymous Parliament
//! activation on Taira.

use super::*;

isi! {
    /// Record the exact certified anonymous Parliament activation as scheduled, once.
    #[derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)]
    #[norito(deny_unknown_fields)]
    #[norito_schema(
        name = "iroha_data_model::isi::taira_parliament_bootstrap::ScheduleTairaParliamentBootstrapV1"
    )]
    pub struct ScheduleTairaParliamentBootstrapV1 {
        /// Exact plan and all four scheduled validator signatures.
        pub certificate:
            crate::runtime::taira_parliament_bootstrap::TairaParliamentBootstrapCertificateV1,
    }
}

impl crate::seal::Instruction for ScheduleTairaParliamentBootstrapV1 {}

impl ScheduleTairaParliamentBootstrapV1 {
    /// Stable wire identity. No selection binds it: Core recognizes only the exact certified
    /// boundary, and every other envelope stays an ordinary unbound rejection.
    pub const WIRE_ID: &'static str = "iroha.runtime.taira_parliament_bootstrap.schedule.v1";
}

isi! {
    /// Schedule the same certified activation from a self-contained indexed certificate.
    #[derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)]
    #[norito(deny_unknown_fields)]
    #[norito_schema(
        name = "iroha_data_model::isi::taira_parliament_bootstrap::ScheduleCompactTairaParliamentBootstrapV1"
    )]
    pub struct ScheduleCompactTairaParliamentBootstrapV1 {
        /// Canonical dense IndexedCertificateV1 frame. The signed object remains the V1 plan.
        pub payload: Vec<u8>,
    }
}

impl crate::seal::Instruction for ScheduleCompactTairaParliamentBootstrapV1 {}

impl ScheduleCompactTairaParliamentBootstrapV1 {
    /// Distinct identity to preserve the bytes of previously certified schedules.
    pub const WIRE_ID: &'static str =
        "iroha.runtime.taira_parliament_bootstrap.schedule_compact.v1";
}
