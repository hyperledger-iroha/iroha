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
