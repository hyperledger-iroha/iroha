//! Separate native exact-payment approval instructions; no retail codec or TTL changes.
use super::*;
isi! {
    /// Propose one exact institutional payment under the selected protocol.
    #[derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)]
    #[norito(deny_unknown_fields)]
    #[norito_schema(name="iroha_data_model::isi::institutional_fee::ProposeInstitutionalPaymentV1")]
    pub struct ProposeInstitutionalPaymentV1 {
        /// Maker-chosen occurrence nonce, signed with the full terms.
        #[norito(json="crate::json_helpers::fixed_bytes_hex")]
        pub proposal_nonce: [u8; 32],
        /// Original exact fee, principal and selected native execution closure.
        pub terms: crate::institutional_fee::InstitutionalFeeTermsV1,
    }
}
impl crate::seal::Instruction for ProposeInstitutionalPaymentV1 {}
impl ProposeInstitutionalPaymentV1 {
    /// Stable additive wire identity.
    pub const WIRE_ID: &'static str = "iroha.institutional_fee.propose_payment.v1";
}
isi! {
    /// Approve the original exact occurrence; execute only at genuine distinct-party quorum.
    #[derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)]
    #[norito(deny_unknown_fields)]
    #[norito_schema(name="iroha_data_model::isi::institutional_fee::ApproveInstitutionalPaymentV1")]
    pub struct ApproveInstitutionalPaymentV1 {
        /// Original institutional payer.
        pub account_id: crate::account::AccountId,
        /// Exact immutable occurrence.
        #[norito(json="crate::institutional_fee::hash_json")]
        pub proposal_id: iroha_crypto::Hash,
        /// Exact complete original consent commitment.
        #[norito(json="crate::institutional_fee::hash_json")]
        pub terms_hash: iroha_crypto::Hash,
    }
}
impl crate::seal::Instruction for ApproveInstitutionalPaymentV1 {}
impl ApproveInstitutionalPaymentV1 {
    /// Stable additive wire identity.
    pub const WIRE_ID: &'static str = "iroha.institutional_fee.approve_payment.v1";
}
isi! {
    /// Cancel only this occurrence under the account's native quorum authority.
    #[derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)]
    #[norito(deny_unknown_fields)]
    #[norito_schema(name="iroha_data_model::isi::institutional_fee::CancelInstitutionalPaymentV1")]
    pub struct CancelInstitutionalPaymentV1 {
        /// Original institutional payer; must be the authenticated executing account.
        pub account_id: crate::account::AccountId,
        /// Exact immutable occurrence, never a replacement.
        #[norito(json="crate::institutional_fee::hash_json")]
        pub proposal_id: iroha_crypto::Hash,
        /// Exact original consent commitment.
        #[norito(json="crate::institutional_fee::hash_json")]
        pub terms_hash: iroha_crypto::Hash,
    }
}
impl crate::seal::Instruction for CancelInstitutionalPaymentV1 {}
impl CancelInstitutionalPaymentV1 {
    /// Stable additive wire identity.
    pub const WIRE_ID: &'static str = "iroha.institutional_fee.cancel_payment.v1";
}
