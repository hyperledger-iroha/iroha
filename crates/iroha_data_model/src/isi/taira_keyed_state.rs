//! Typed carrier of one owner-authorized, all-four-validator keyed State step on Taira.

use super::*;

isi! {
    /// Record the exact certified keyed State change set as scheduled, once per step.
    #[derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)]
    #[norito(deny_unknown_fields)]
    #[norito_schema(name = "iroha_data_model::isi::taira_keyed_state::ScheduleTairaKeyedStateV1")]
    pub struct ScheduleTairaKeyedStateV1 {
        /// Exact plan and all four scheduled validator signatures.
        pub certificate: crate::runtime::taira_keyed_state::TairaKeyedStateCertificateV1,
    }
}

impl crate::seal::Instruction for ScheduleTairaKeyedStateV1 {}

impl ScheduleTairaKeyedStateV1 {
    /// Stable wire identity. No selection binds it: Core recognizes only the exact certified
    /// boundary, and every other envelope stays an ordinary unbound rejection.
    pub const WIRE_ID: &'static str = "iroha.runtime.taira_keyed_state.schedule.v1";
}
