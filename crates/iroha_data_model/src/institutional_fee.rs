//! Exact institutional payment consent under a separately selected native service.
//! These types never extend or reinterpret the frozen retail/pricing-policy codecs.

use std::collections::BTreeSet;

use crate::{
    NetworkId,
    account::AccountId,
    asset::AssetId,
    runtime::{definition::DefinitionId, lifecycle::ExpectationV1},
    validation_fee::honiara_month_bounds,
};
use iroha_crypto::Hash;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

/// Maximum exact institutional approval window, further clipped by proposal and month.
pub const INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS: u64 = 86_400_000;
/// Bounded source-qualified institutional account selector.
pub const MAX_INSTITUTIONAL_FEE_ACCOUNTS: usize = 32;
/// Complete canonical selector-frame bound, including all embedded controller identities.
pub const MAX_INSTITUTIONAL_FEE_SELECTOR_FRAME_BYTES: usize = 64 * 1024;
/// Domain separating original institutional execution-closure commitments.
pub const INSTITUTIONAL_EXECUTION_EXPECTATION_HASH_DOMAIN_V1: &[u8] =
    b"iroha.institutional_fee.execution_expectation.v1\0";

/// Bind every original native execution expectation field without publishing the World.
/// # Errors
/// Encoding the exact native expectation fails.
pub fn institutional_execution_expectation_hash_v1(
    expectation: &ExpectationV1,
) -> Result<Hash, norito::Error> {
    commitment(
        INSTITUTIONAL_EXECUTION_EXPECTATION_HASH_DOMAIN_V1,
        expectation,
    )
}

/// Fixed protocol declaration parameter identity.
pub const INSTITUTIONAL_FEE_PROTOCOL_NAME: &str = "iroha.institutional_fee.protocol.v1";
/// Immutable selector parameter name; generic parameter mutation grants no authority.
pub const INSTITUTIONAL_FEE_SELECTOR_NAME: &str = "iroha.institutional_fee.window_policy.v1";

macro_rules! record {
    ($(#[$m:meta])* pub struct $name:ident { $($(#[$f:meta])* pub $field:ident: $ty:ty,)* }) => {
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Encode, Decode,
            norito::NoritoSchema, IntoSchema, crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)]
        $(#[$m])*
        #[norito(deny_unknown_fields)]
        pub struct $name { $($(#[$f])* pub $field: $ty,)* }
    };
}

record! {
    /// Source-qualified selector governed as its own immutable runtime definition.
    #[norito_schema(name = "iroha_data_model::institutional_fee::InstitutionalFeeWindowPolicyV1")]
    pub struct InstitutionalFeeWindowPolicyV1 {
        /// Exact schema of this separate protocol.
        pub schema_version: u16,
        /// Exact genesis-derived network.
        pub network_id: NetworkId,
        /// Fixed maximum; callers cannot request an arbitrary duration.
        #[norito(json = "crate::json_helpers::u64_string")]
        pub max_approval_window_ms: u64,
        /// Canonical native AccountId order; never text sorted or inferred from enrollment.
        pub institutional_multisig_accounts: Vec<AccountId>,
    }
}

impl InstitutionalFeeWindowPolicyV1 {
    /// Validate the immutable selector; an empty/default policy never enables the protocol.
    /// # Errors
    /// Wrong schema/network/window or an empty, excessive, unordered or nonmultisig selector.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema_version != 1 || self.network_id.as_bytes() == &[0; 32] {
            return Err("institutional selector requires schema one and exact nonzero network");
        }
        if self.max_approval_window_ms != INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS {
            return Err("institutional selector must retain the exact 24-hour maximum");
        }
        let accounts = &self.institutional_multisig_accounts;
        if accounts.is_empty()
            || accounts.len() > MAX_INSTITUTIONAL_FEE_ACCOUNTS
            || accounts.windows(2).any(|pair| pair[0] >= pair[1])
            || accounts
                .iter()
                .any(|account| account.multisig_policy().is_none())
        {
            return Err("institutional selector requires bounded sorted unique multisig accounts");
        }
        if norito::canonical_frame_len(self)
            .map_err(|_| "institutional selector cannot be canonically measured")?
            > MAX_INSTITUTIONAL_FEE_SELECTOR_FRAME_BYTES
        {
            return Err("institutional selector exceeds its 64 KiB canonical frame bound");
        }
        Ok(())
    }

    /// Domain-separated commitment, independent of the frozen pricing-policy hash.
    /// # Errors
    /// Canonical encoding fails; validation remains a separate admission requirement.
    pub fn selector_hash(&self) -> Result<Hash, norito::Error> {
        commitment(b"iroha.institutional_fee.selector.v1\0", self)
    }
}

record! {
    /// Complete immutable exact-payment terms signed by the maker and retained for checkers.
    #[norito_schema(name = "iroha_data_model::institutional_fee::InstitutionalFeeTermsV1")]
    pub struct InstitutionalFeeTermsV1 {
        /// Exact schema; no retail-assessment fallback exists.
        pub schema_version: u16,
        /// Exact genesis-derived network.
        pub network_id: NetworkId,
        /// Selected immutable selector definition.
        pub selector_definition_id: DefinitionId,
        /// Canonical complete selector commitment.
        #[norito(json = "crate::institutional_fee::hash_json")]
        pub selector_hash: Hash,
        /// Original transitive execution closure, including its services profile.
        pub execution_expectation: ExpectationV1,
        /// Registered institutional multisig payer.
        pub account_id: AccountId,
        /// Complete original native multisig specification, including proposal TTL.
        #[norito(json = "crate::institutional_fee::hash_json")]
        pub multisig_spec_hash: Hash,
        /// Exact principal asset holding, including its scope.
        pub source_asset_id: AssetId,
        /// Exact principal beneficiary.
        pub destination_account_id: AccountId,
        /// Exact positive principal in governed minor units.
        #[norito(json = "crate::json_helpers::u64_string")]
        pub principal_minor_units: u64,
        /// Exact payer holding charged; no third-party payer is admitted.
        pub fee_source_asset_id: AssetId,
        /// Exact governed treasury holding.
        pub fee_destination_asset_id: AssetId,
        /// Complete unchanged Parliament pricing policy commitment.
        #[norito(json = "crate::institutional_fee::hash_json")]
        pub pricing_policy_hash: Hash,
        /// Exact unchanged pricing revision.
        #[norito(json = "crate::json_helpers::u64_string")]
        pub pricing_policy_revision: u64,
        /// Original Honiara earning month.
        #[norito(json = "crate::json_helpers::u64_string")]
        pub billing_month_start_ms: u64,
        /// Exact positive fee, never a maximum-price authorization.
        #[norito(json = "crate::json_helpers::u64_string")]
        pub fee_minor_units: u64,
        /// Original exclusive deadline; no retry may slide it.
        #[norito(json = "crate::json_helpers::u64_string")]
        pub expires_at_ms: u64,
    }
}

impl InstitutionalFeeTermsV1 {
    /// Validate shape without claiming current membership, pricing or signature authority.
    /// # Errors
    /// Schema, network, amount, payer, asset or month inconsistencies.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema_version != 1 || self.network_id.as_bytes() == &[0; 32] {
            return Err("institutional terms require schema one and exact nonzero network");
        }
        if self.account_id.multisig_policy().is_none()
            || self.source_asset_id.account() != &self.account_id
            || self.fee_source_asset_id != self.source_asset_id
            || self.fee_destination_asset_id.definition() != self.source_asset_id.definition()
            || self.destination_account_id == self.account_id
            || self.fee_destination_asset_id.account() == &self.account_id
            || self.principal_minor_units == 0
            || self.fee_minor_units == 0
            || self.pricing_policy_revision == 0
        {
            return Err(
                "institutional terms require one exact positive payer-owned payment and fee",
            );
        }
        let (start, end) = honiara_month_bounds(self.billing_month_start_ms)
            .map_err(|_| "institutional terms have an invalid billing month")?;
        if start != self.billing_month_start_ms
            || self.expires_at_ms <= start
            || self.expires_at_ms > end
        {
            return Err("institutional terms must expire within their original Honiara month");
        }
        Ok(())
    }

    /// Enforce the authenticated original native proposal window, never approval-relative time.
    /// # Errors
    /// Invalid terms, original timestamps, overflow or any wider deadline.
    pub fn validate_proposal_window(
        &self,
        proposed_at_ms: u64,
        proposal_expires_at_ms: u64,
    ) -> Result<(), &'static str> {
        self.validate()?;
        let (start, end) = honiara_month_bounds(proposed_at_ms)
            .map_err(|_| "institutional proposal time is outside the calendar")?;
        let limit = proposed_at_ms
            .checked_add(INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS)
            .ok_or("institutional proposal deadline overflow")?
            .min(proposal_expires_at_ms)
            .min(end);
        if start != self.billing_month_start_ms
            || proposed_at_ms >= proposal_expires_at_ms
            || proposed_at_ms >= self.expires_at_ms
            || self.expires_at_ms > limit
        {
            return Err("institutional terms exceed their original native proposal window");
        }
        Ok(())
    }

    /// Canonical commitment approved by every participant.
    /// # Errors
    /// Canonical encoding fails.
    pub fn terms_hash(&self) -> Result<Hash, norito::Error> {
        commitment(b"iroha.institutional_fee.terms.v1\0", self)
    }
}

/// Terminal state is retained; a transport failure or local expiry cannot manufacture it.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Encode,
    Decode,
    norito::NoritoSchema,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito_schema(name = "iroha_data_model::institutional_fee::InstitutionalFeeProposalStatusV1")]
#[norito(tag = "kind", content = "content")]
pub enum InstitutionalFeeProposalStatusV1 {
    /// Original consent is awaiting quorum and has produced no monetary result.
    Pending,
    /// Principal, exact fee and receipt committed atomically.
    Executed,
    /// Exact quorum-derived cancellation committed without executing the target.
    Canceled,
    /// A native deadline check committed the nonexecution outcome.
    Expired,
}

record! {
    /// Original native occurrence and approvals, separate from frozen multisig storage.
    #[norito_schema(name = "iroha_data_model::institutional_fee::InstitutionalFeeProposalV1")]
    pub struct InstitutionalFeeProposalV1 {
        /// Exact protocol schema.
        pub schema_version: u16,
        /// Domain-separated occurrence derived from network, payer and nonce.
        #[norito(json = "crate::institutional_fee::hash_json")]
        pub proposal_id: Hash,
        /// Signed maker nonce; never reused for a replacement.
        #[norito(json = "crate::json_helpers::fixed_bytes_hex")]
        pub proposal_nonce: [u8; 32],
        /// Complete original financial and execution custody.
        pub terms: InstitutionalFeeTermsV1,
        /// Exact canonical registered MultisigSpec frame retained before any controller change.
        #[norito(json = "crate::json_helpers::base64_vec")]
        pub original_multisig_spec: Vec<u8>,
        /// Original canonical terms commitment.
        #[norito(json = "crate::institutional_fee::hash_json")]
        pub terms_hash: Hash,
        /// Exact maker identity; checker must be a distinct native subject.
        pub proposer: AccountId,
        /// Exact signed creation transaction.
        #[norito(json = "crate::institutional_fee::hash_json")]
        pub proposal_transaction_hash: Hash,
        /// Original native creation time.
        #[norito(json = "crate::json_helpers::u64_string")]
        pub proposed_at_ms: u64,
        /// Original actual account-proposal deadline.
        #[norito(json = "crate::json_helpers::u64_string")]
        pub proposal_expires_at_ms: u64,
        /// Distinct native approving identities.
        pub approvals: BTreeSet<AccountId>,
        /// Original occurrence lifecycle.
        pub status: InstitutionalFeeProposalStatusV1,
    }
}

record! {
    /// Exact immutable institutional receipt; not a RetailFeeReceiptV1 projection.
    #[norito_schema(name = "iroha_data_model::institutional_fee::InstitutionalFeeReceiptV1")]
    pub struct InstitutionalFeeReceiptV1 {
        /// Exact protocol schema.
        pub schema_version: u16,
        /// Exact execution network.
        pub network_id: NetworkId,
        /// Original institutional payer.
        pub account_id: AccountId,
        /// Monotonic sequence in this distinct receipt family.
        #[norito(json = "crate::json_helpers::u64_string")]
        pub sequence: u64,
        /// Explicitly null only at sequence one.
        #[norito(required)]
        #[norito(json = "crate::institutional_fee::hash_json::option")]
        pub previous_receipt_hash: Option<Hash>,
        /// Domain-separated immutable result identity.
        #[norito(json = "crate::institutional_fee::hash_json")]
        pub receipt_id: Hash,
        /// Exact retained native occurrence.
        #[norito(json = "crate::institutional_fee::hash_json")]
        pub proposal_id: Hash,
        /// Exact original terms commitment.
        #[norito(json = "crate::institutional_fee::hash_json")]
        pub terms_hash: Hash,
        /// Full original consent; never a substituted assessment.
        pub terms: InstitutionalFeeTermsV1,
        /// Original signed proposal transaction.
        #[norito(json = "crate::institutional_fee::hash_json")]
        pub proposal_transaction_hash: Hash,
        /// Actual successful approval transaction.
        #[norito(json = "crate::institutional_fee::hash_json")]
        pub execution_transaction_hash: Hash,
        /// Original native creation time.
        #[norito(json = "crate::json_helpers::u64_string")]
        pub proposed_at_ms: u64,
        /// Original actual proposal deadline.
        #[norito(json = "crate::json_helpers::u64_string")]
        pub proposal_expires_at_ms: u64,
        /// Actual certified execution height.
        #[norito(json = "crate::json_helpers::u64_string")]
        pub recorded_at_height: u64,
        /// Actual native execution-header time.
        #[norito(json = "crate::json_helpers::u64_string")]
        pub recorded_at_ms: u64,
        /// Exact reviewed fee.
        #[norito(json = "crate::json_helpers::u64_string")]
        pub scheduled_minor_units: u64,
        /// Exact amount actually collected.
        #[norito(json = "crate::json_helpers::u64_string")]
        pub collected_minor_units: u64,
        /// Always zero for this exact-fee protocol.
        #[norito(json = "crate::json_helpers::u64_string")]
        pub waived_minor_units: u64,
    }
}

record! {
    /// Committed head of the distinct institutional receipt chain.
    #[norito_schema(name = "iroha_data_model::institutional_fee::InstitutionalFeeHeadV1")]
    pub struct InstitutionalFeeHeadV1 {
        /// Exact protocol schema.
        pub schema_version: u16,
        /// Original canonical payer.
        pub account_id: AccountId,
        /// Last retained sequence.
        #[norito(json = "crate::json_helpers::u64_string")]
        pub sequence: u64,
        /// Hash of the exact complete last receipt.
        #[norito(json = "crate::institutional_fee::hash_json")]
        pub receipt_hash: Hash,
    }
}

/// Derive an occurrence in this separate protocol; no financial terms are omitted from its row.
/// # Errors
/// Canonical encoding fails.
pub fn institutional_proposal_id_v1(
    network: &NetworkId,
    account: &AccountId,
    nonce: &[u8; 32],
) -> Result<Hash, norito::Error> {
    commitment(
        b"iroha.institutional_fee.occurrence.v1\0",
        &(*network, account.clone(), *nonce),
    )
}

/// Application-admission bound for a transported occurrence preimage frame.
/// This does not restrict the separately owned native occurrence derivation.
pub const MAX_INSTITUTIONAL_COMMITMENT_PREIMAGE_FRAME_BYTES: usize = 8 * 1024;

/// Expose the exact frame hashed after the institutional occurrence domain.
/// This is syntax evidence only; it grants no proposal or signing authority.
/// # Errors
/// Returns a counting-pass size refusal before output allocation, or a native codec failure.
pub fn institutional_proposal_id_preimage_frame_v1(
    network: &NetworkId,
    account: &AccountId,
    nonce: &[u8; 32],
) -> Result<Vec<u8>, norito::core::BoundedEncodeError> {
    let _canonical = norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
    norito::core::to_bytes_bounded(
        &(*network, account.clone(), *nonce),
        MAX_INSTITUTIONAL_COMMITMENT_PREIMAGE_FRAME_BYTES,
    )
}

fn commitment<T: norito::NoritoSerialize>(domain: &[u8], value: &T) -> Result<Hash, norito::Error> {
    let bytes = norito::encode_canonical(value)?;
    Ok(Hash::new_from_chunks(&[domain, &bytes]))
}

impl InstitutionalFeeProposalV1 {
    /// Validate immutable row custody without claiming signature or current policy authority.
    /// # Errors
    /// An occurrence, terms commitment, original window or maker approval is inconsistent.
    pub fn validate(&self) -> Result<(), String> {
        self.terms
            .validate_proposal_window(self.proposed_at_ms, self.proposal_expires_at_ms)?;
        let occurrence = institutional_proposal_id_v1(
            &self.terms.network_id,
            &self.terms.account_id,
            &self.proposal_nonce,
        )
        .map_err(|e| e.to_string())?;
        if self.schema_version != 1
            || self.proposal_id != occurrence
            || self.terms_hash != self.terms.terms_hash().map_err(|e| e.to_string())?
            || self.original_multisig_spec.is_empty()
            || Hash::new(&self.original_multisig_spec) != self.terms.multisig_spec_hash
            || self.proposer.multisig_policy().is_some()
            || !self.approvals.contains(&self.proposer)
            || self
                .approvals
                .iter()
                .any(|account| account.multisig_policy().is_some())
        {
            return Err("institutional proposal occurrence, terms or maker custody differs".into());
        }
        Ok(())
    }
}

/// Identity of one actual successful approval; distinct from the full receipt-chain hash.
/// # Errors
/// Canonical encoding fails.
pub fn institutional_receipt_id_v1(
    proposal_id: Hash,
    execution_transaction_hash: Hash,
) -> Result<Hash, norito::Error> {
    commitment(
        b"iroha.institutional_fee.result.v1\0",
        &(proposal_id, execution_transaction_hash),
    )
}

impl InstitutionalFeeReceiptV1 {
    /// Validate exact amounts, original consent, execution time and chain-head shape.
    /// # Errors
    /// Any identity, custody, deadline or collection field is inconsistent.
    pub fn validate(&self) -> Result<(), String> {
        self.terms
            .validate_proposal_window(self.proposed_at_ms, self.proposal_expires_at_ms)?;
        if self.schema_version != 1
            || self.network_id != self.terms.network_id
            || self.account_id != self.terms.account_id
            || self.sequence == 0
            || (self.sequence == 1) != self.previous_receipt_hash.is_none()
            || self.terms_hash != self.terms.terms_hash().map_err(|e| e.to_string())?
            || self.receipt_id
                != institutional_receipt_id_v1(self.proposal_id, self.execution_transaction_hash)
                    .map_err(|e| e.to_string())?
            || self.recorded_at_height == 0
            || self.recorded_at_ms < self.proposed_at_ms
            || self.recorded_at_ms >= self.terms.expires_at_ms
            || self.recorded_at_ms >= self.proposal_expires_at_ms
            || self.scheduled_minor_units != self.terms.fee_minor_units
            || self.collected_minor_units != self.scheduled_minor_units
            || self.waived_minor_units != 0
        {
            return Err(
                "institutional receipt identity, window or exact collection differs".into(),
            );
        }
        Ok(())
    }

    /// Canonical full receipt commitment, including original consent and predecessor.
    /// # Errors
    /// Canonical encoding fails.
    pub fn receipt_hash(&self) -> Result<Hash, norito::Error> {
        commitment(b"iroha.institutional_fee.receipt.v1\0", self)
    }
}

impl InstitutionalFeeHeadV1 {
    /// Validate head shape; the restore join must separately match its exact receipt.
    /// # Errors
    /// The schema, payer controller or sequence is invalid.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema_version != 1
            || self.sequence == 0
            || self.account_id.multisig_policy().is_none()
        {
            return Err("institutional receipt head is malformed");
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "institutional_fee_tests.rs"]
mod tests;

/// Strict JSON for this new protocol; frozen native hash literals are not reinterpreted.
pub(crate) mod hash_json {
    use iroha_crypto::Hash;
    use norito::json::{self, BoundedJsonError, JsonWriteSink, Parser};
    pub fn serialize(value: &Hash, out: &mut String) {
        crate::json_helpers::fixed_bytes_hex::serialize(value.as_ref(), out);
    }
    pub fn serialize_bounded(
        value: &Hash,
        out: &mut dyn JsonWriteSink,
    ) -> Result<(), BoundedJsonError> {
        crate::json_helpers::fixed_bytes_hex::serialize_bounded(value.as_ref(), out)
    }
    pub fn deserialize(parser: &mut Parser<'_>) -> Result<Hash, json::Error> {
        let raw = parser.parse_string()?;
        if raw.len() != 64
            || !raw
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(json::Error::Message(
                "expected exactly 64 lowercase hexadecimal characters".into(),
            ));
        }
        let mut bytes = [0; 32];
        hex::decode_to_slice(raw.as_bytes(), &mut bytes)
            .map_err(|e| json::Error::Message(e.to_string()))?;
        Hash::from_marked_bytes(bytes).ok_or_else(|| {
            json::Error::Message("expected a native hash with its marker bit set".into())
        })
    }
    pub mod option {
        use super::*;
        pub fn serialize(value: &Option<Hash>, out: &mut String) {
            match value {
                Some(hash) => super::serialize(hash, out),
                None => out.push_str("null"),
            }
        }
        pub fn serialize_bounded(
            value: &Option<Hash>,
            out: &mut dyn JsonWriteSink,
        ) -> Result<(), BoundedJsonError> {
            match value {
                Some(hash) => super::serialize_bounded(hash, out),
                None => out.push_str("null"),
            }
        }
        pub fn deserialize(parser: &mut Parser<'_>) -> Result<Option<Hash>, json::Error> {
            parser.skip_ws();
            if parser.try_consume_null()? {
                return Ok(None);
            }
            super::deserialize(parser).map(Some)
        }
    }
}

record! {
    /// Fixed public declaration of the separate exact-payment protocol and its evidence family.
    #[norito_schema(name = "iroha_data_model::institutional_fee::InstitutionalFeeProtocolV1")]
    pub struct InstitutionalFeeProtocolV1 {
        /// Exact declaration schema.
        pub schema_version: u16,
        /// Exact instruction identities, sorted.
        pub instruction_wire_ids: Vec<String>,
        /// Bounded approval duration, clipped by native spec and original Honiara month.
        #[norito(json="crate::json_helpers::u64_string")]
        pub max_approval_window_ms: u64,
        /// Maximum explicit source-qualified accounts.
        pub max_institutional_accounts: u16,
        /// Separate certified current-policy/runtime projection family.
        pub verified_projection_schema: String,
    }
}

/// Exact fixed immutable protocol declaration; does not select any account or activate a root.
/// # Errors
/// Canonical encoding fails.
pub fn protocol_descriptor_v1()
-> Result<crate::runtime::definition::DefinitionDescriptorV1, norito::Error> {
    use crate::runtime::definition::*;
    let value = InstitutionalFeeProtocolV1 {
        schema_version: 1,
        instruction_wire_ids: vec![
            "iroha.institutional_fee.approve_payment.v1".into(),
            "iroha.institutional_fee.cancel_payment.v1".into(),
            "iroha.institutional_fee.propose_payment.v1".into(),
        ],
        max_approval_window_ms: INSTITUTIONAL_FEE_APPROVAL_WINDOW_MS,
        max_institutional_accounts: 32,
        verified_projection_schema: "iroha.validation_fee.verified_policy_projection.v2".into(),
    };
    Ok(DefinitionDescriptorV1::Parameter(ParameterDescriptorV1 {
        name: INSTITUTIONAL_FEE_PROTOCOL_NAME.into(),
        schema: schema_for::<InstitutionalFeeProtocolV1>(),
        initial: norito::encode_canonical(&value)?,
    }))
}
/// Canonical immutable selector descriptor; caller must also validate source authorization.
/// # Errors
/// Canonical encoding fails. Shape validation remains explicit via `policy.validate()`.
pub fn selector_descriptor_v1(
    policy: &InstitutionalFeeWindowPolicyV1,
) -> Result<crate::runtime::definition::DefinitionDescriptorV1, norito::Error> {
    use crate::runtime::definition::*;
    Ok(DefinitionDescriptorV1::Parameter(ParameterDescriptorV1 {
        name: INSTITUTIONAL_FEE_SELECTOR_NAME.into(),
        schema: schema_for::<InstitutionalFeeWindowPolicyV1>(),
        initial: norito::encode_canonical(policy)?,
    }))
}
fn schema_for<T: norito::NoritoSchema>() -> crate::runtime::definition::SchemaV1 {
    crate::runtime::definition::SchemaV1::Codec(format!(
        "norito:{}@{}.{}.{}",
        norito::schema::identity::nominal_name::<T>(),
        norito::core::VERSION_MAJOR,
        norito::core::VERSION_MINOR,
        norito::core::default_encode_flags()
    ))
}
/// Reference closure of exact institutional consent and its dedicated bounded V2 evidence key.
/// Frozen baseline fee service publication and pricing witnesses remain unchanged.
#[must_use]
pub fn institutional_fee_service_reference_v1() -> [u8; 32] {
    Hash::new_from_chunks(&[
        b"iroha:runtime:addition:v1\0",
        b"iroha.institutional_fee.payment.v1",
        &[0],
        b"service",
        b"fees:exact-payment-contained-admission-policy-projection-v2-complete-accounting-v2",
    ])
    .into()
}
