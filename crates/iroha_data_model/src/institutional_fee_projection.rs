//! Bounded public runtime evidence emitted only by the separately selected fee service.
//!
//! A missing synthetic write is unavailable evidence, never an inactive protocol. The
//! original pricing snapshot and its canonical bytes remain independent and unchanged.

use iroha_crypto::Hash;
use iroha_schema::IntoSchema;
use norito::{Decode, Encode};

pub use crate::execution_witness::INSTITUTIONAL_RUNTIME_SELECTION_WITNESS_KEY_V1;
use crate::{
    NetworkId,
    institutional_fee::{
        InstitutionalFeeWindowPolicyV1, protocol_descriptor_v1, selector_descriptor_v1,
    },
    runtime::{
        definition::{BindingV1, DefinitionId, SelectionId},
        lifecycle::RootScopeV1,
    },
};

/// Maximum canonical commitment size accepted by the portable verifier.
pub const MAX_INSTITUTIONAL_RUNTIME_COMMITMENT_BYTES_V1: usize = 512 * 1024;
/// Maximum exact native multisig specification admitted by this new quote protocol.
pub const MAX_INSTITUTIONAL_MULTISIG_SPEC_BYTES_V1: usize = 8 * 1024;
/// Ordinary-write sparse tree depth, with one sibling per leaf-to-root level.
pub const INSTITUTIONAL_RUNTIME_WITNESS_SIBLINGS_V1: usize = 256;

/// Bounded ineligibility facts; allocation/read failures must never be classified here.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    norito::NoritoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(tag = "kind", content = "content", deny_unknown_fields)]
#[norito_schema(
    name = "iroha_data_model::institutional_fee_projection::InstitutionalSpecRefusalV1"
)]
pub enum InstitutionalSpecRefusalV1 {
    /// The stored original or canonical specification exceeds this protocol's bound.
    Oversize,
    /// The native registered-account reader rejected the exact stored registration.
    InvalidRegistration,
}

/// Original same-cut native registration evidence for one explicitly selected account.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    norito::NoritoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(tag = "kind", content = "content", deny_unknown_fields)]
#[norito_schema(
    name = "iroha_data_model::institutional_fee_projection::InstitutionalMultisigSpecV1"
)]
pub enum InstitutionalMultisigSpecV1 {
    /// The native read proved no registered multisig specification exists.
    Missing,
    /// The exact native registration cannot authorize institutional payment admission.
    Unavailable(InstitutionalSpecRefusalV1),
    /// Exact canonical native MultisigSpec frame; portable readers must decode and validate it.
    Present {
        /// Retained original, not reconstructed fields or a display projection.
        #[norito(json = "crate::json_helpers::base64_vec")]
        canonical_frame: Vec<u8>,
    },
}

/// Protected eligibility facts about a governed institutional account only.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    norito::NoritoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(
    name = "iroha_data_model::institutional_fee_projection::InstitutionalAccountEligibilityV1"
)]
pub struct InstitutionalAccountEligibilityV1 {
    /// Exact selected account; records preserve the selector's native order.
    pub account_id: crate::account::AccountId,
    /// Protected retail enrollment at this exact cut, never a caller eligibility flag.
    pub retail_enrolled: bool,
    /// Exact registered specification or explicit native ineligibility.
    pub multisig_spec: InstitutionalMultisigSpecV1,
}

/// Exact protocol identities and selector authenticated at one execution cut.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    norito::NoritoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(
    name = "iroha_data_model::institutional_fee_projection::InstitutionalSelectedProtocolV1"
)]
pub struct InstitutionalSelectedProtocolV1 {
    /// Fixed immutable protocol declaration, independent of account selection.
    pub protocol_definition_id: DefinitionId,
    /// Exact implementation selected for all three institutional instructions.
    pub implementation_definition_id: DefinitionId,
    /// Exact immutable selector parameter definition.
    pub selector_definition_id: DefinitionId,
    /// Independent domain-separated commitment to the complete selector.
    #[norito(json = "crate::institutional_fee::hash_json")]
    pub selector_hash: Hash,
    /// Domain-separated exact native execution expectation used by this selected service.
    #[norito(json = "crate::institutional_fee::hash_json")]
    pub execution_expectation_hash: Hash,
    /// Complete selector in native account order, including its network and window.
    pub selector: InstitutionalFeeWindowPolicyV1,
    /// Three selected bindings in canonical native wire-ID order.
    pub bindings: Vec<BindingV1>,
    /// Complete bounded eligibility for every selected account at this same native cut.
    pub account_eligibility: Vec<InstitutionalAccountEligibilityV1>,
}

/// Certified protocol status. Missing proof and invalid selections have no variant.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    norito::NoritoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(tag = "kind", content = "content", deny_unknown_fields)]
#[norito_schema(
    name = "iroha_data_model::institutional_fee_projection::InstitutionalProtocolStateV1"
)]
pub enum InstitutionalProtocolStateV1 {
    /// Exact known service whose governed restrictions prohibit new institutional admission.
    Inactive,
    /// Complete exact selection under the qualified institutional fee service.
    Selected(InstitutionalSelectedProtocolV1),
}

/// Native public snapshot bound to the actual certified execution height and time.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    norito::NoritoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(
    name = "iroha_data_model::institutional_fee_projection::InstitutionalRuntimeSelectionCommitmentV1"
)]
pub struct InstitutionalRuntimeSelectionCommitmentV1 {
    /// Exact version of this new runtime commitment.
    pub schema_version: u16,
    /// Genesis-derived network whose execution produced this commitment.
    pub network_id: NetworkId,
    /// Actual certified post-execution height.
    #[norito(json = "crate::json_helpers::u64_string")]
    pub evaluated_height: u64,
    /// Actual certified execution-header timestamp.
    #[norito(json = "crate::json_helpers::u64_string")]
    pub evaluated_timestamp_ms: u64,
    /// Execution root whose selection was evaluated.
    pub root_scope: RootScopeV1,
    /// Exact current root selection identity.
    pub selection_id: SelectionId,
    /// Exact selected services profile identity.
    pub services_profile_id: DefinitionId,
    /// Complete selected protocol facts, never a node-configured hint.
    pub institutional_protocol: InstitutionalProtocolStateV1,
}

impl InstitutionalRuntimeSelectionCommitmentV1 {
    /// Validate portable shape and immutable declaration/selector identities.
    ///
    /// The native publisher additionally requires its exact compiled services profile,
    /// all three compiled interfaces, active dependencies and installed storage. Only
    /// authenticated sparse-tree inclusion can make this data execution evidence.
    /// # Errors
    /// Wrong version/network, malformed identities or unqualified/inconsistent selection.
    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != 1
            || self.evaluated_height == 0
            || self.network_id.as_bytes() == &[0; 32]
            || self.selection_id.0 == [0; 32]
            || self.services_profile_id.0 == [0; 32]
        {
            return Err(
                "institutional runtime commitment has invalid identity or coordinates".into(),
            );
        }
        let InstitutionalProtocolStateV1::Selected(selected) = &self.institutional_protocol else {
            // The selected native service proves containment only after validating every
            // descriptor and binding. Absence of this witness never enters this branch.
            return Ok(());
        };
        selected.selector.validate().map_err(str::to_owned)?;
        if selected.account_eligibility.len() != selected.selector.institutional_multisig_accounts.len()
            || selected.account_eligibility.iter().zip(&selected.selector.institutional_multisig_accounts)
                .any(|(record, account)| &record.account_id != account
                    || matches!(&record.multisig_spec, InstitutionalMultisigSpecV1::Present { canonical_frame }
                        if canonical_frame.is_empty() || canonical_frame.len() > MAX_INSTITUTIONAL_MULTISIG_SPEC_BYTES_V1))
        {
            return Err("institutional runtime eligibility differs from its exact bounded selector".into());
        }
        if selected.selector.network_id != self.network_id
            || selected
                .selector
                .selector_hash()
                .map_err(|e| e.to_string())?
                != selected.selector_hash
            || protocol_descriptor_v1()
                .map_err(|e| e.to_string())?
                .id()
                .map_err(|e| e.to_string())?
                != selected.protocol_definition_id
            || selector_descriptor_v1(&selected.selector)
                .map_err(|e| e.to_string())?
                .id()
                .map_err(|e| e.to_string())?
                != selected.selector_definition_id
            || selected.implementation_definition_id.0 == [0; 32]
            || selected.bindings.len() != 3
            || selected
                .bindings
                .iter()
                .map(|binding| binding.wire_id.as_str())
                .ne([
                    "iroha.institutional_fee.approve_payment.v1",
                    "iroha.institutional_fee.cancel_payment.v1",
                    "iroha.institutional_fee.propose_payment.v1",
                ])
            || selected.bindings.iter().any(|binding| {
                binding.interface.0 == [0; 32]
                    || binding.implementation != selected.implementation_definition_id
            })
        {
            return Err(
                "institutional runtime commitment differs from its exact selector or bindings"
                    .into(),
            );
        }
        Ok(())
    }
}

/// Exact native ordinary-write proof of the separately selected runtime commitment.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    norito::NoritoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(
    name = "iroha_data_model::institutional_fee_projection::InstitutionalRuntimeSelectionWitnessProofV1"
)]
pub struct InstitutionalRuntimeSelectionWitnessProofV1 {
    /// Fixed reserved synthetic key; user data cannot choose this authority.
    pub key: Vec<u8>,
    /// Original canonical commitment bytes.
    pub value: Vec<u8>,
    /// Exactly 256 leaf-to-root sparse-tree siblings.
    pub siblings: Vec<Hash>,
}

impl InstitutionalRuntimeSelectionWitnessProofV1 {
    /// Decode and validate the bounded original canonical commitment.
    /// # Errors
    /// Wrong namespace/depth, excessive size, noncanonical bytes or invalid semantics.
    pub fn commitment(&self) -> Result<InstitutionalRuntimeSelectionCommitmentV1, String> {
        if self.key != INSTITUTIONAL_RUNTIME_SELECTION_WITNESS_KEY_V1
            || self.siblings.len() != INSTITUTIONAL_RUNTIME_WITNESS_SIBLINGS_V1
            || self.value.is_empty()
            || self.value.len() > MAX_INSTITUTIONAL_RUNTIME_COMMITMENT_BYTES_V1
        {
            return Err("institutional runtime witness has invalid namespace or bounds".into());
        }
        let commitment: InstitutionalRuntimeSelectionCommitmentV1 =
            norito::decode_canonical_with_limits(
                &self.value,
                norito::canonical_decode_limits(self.value.len()),
            )
            .map_err(|e| format!("institutional runtime commitment is invalid: {e}"))?;
        commitment.validate()?;
        Ok(commitment)
    }

    /// Authenticate the exact new synthetic write against the certified ordinary-write root.
    #[must_use]
    pub fn verify(&self, expected_ordinary_writes_root: Hash) -> bool {
        if self.commitment().is_err() {
            return false;
        }
        let path = Hash::new(&self.key);
        let value = Hash::new(&self.value);
        let mut leaf = [0; 1 + 2 * Hash::LENGTH];
        leaf[1..1 + Hash::LENGTH].copy_from_slice(path.as_ref());
        leaf[1 + Hash::LENGTH..].copy_from_slice(value.as_ref());
        let mut current = Hash::new(leaf);
        for (level, sibling) in self.siblings.iter().copied().enumerate() {
            let bit = 255 - level;
            let right = path.as_ref()[bit / 8] & (1 << (bit % 8)) != 0;
            let (left, right) = if right {
                (sibling, current)
            } else {
                (current, sibling)
            };
            let mut node = [0; 1 + 2 * Hash::LENGTH];
            node[0] = 1;
            node[1..1 + Hash::LENGTH].copy_from_slice(left.as_ref());
            node[1 + Hash::LENGTH..].copy_from_slice(right.as_ref());
            current = Hash::new(node);
        }
        current == expected_ordinary_writes_root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contained() -> InstitutionalRuntimeSelectionCommitmentV1 {
        InstitutionalRuntimeSelectionCommitmentV1 {
            schema_version: 1,
            network_id: NetworkId::from_genesis_hash(iroha_crypto::HashOf::<
                crate::block::BlockHeader,
            >::from_untyped_unchecked(
                Hash::new(b"institutional projection serialization fixture"),
            )),
            evaluated_height: 42,
            evaluated_timestamp_ms: 1_800_000_000_000,
            root_scope: RootScopeV1::Universal,
            selection_id: SelectionId([2; 32]),
            services_profile_id: DefinitionId([3; 32]),
            institutional_protocol: InstitutionalProtocolStateV1::Inactive,
        }
    }

    #[test]
    fn institutional_runtime_commitment_preserves_exact_binary_and_json_coordinates() {
        let value = contained();
        value.validate().unwrap();
        let bytes = norito::encode_canonical(&value).unwrap();
        let decoded: InstitutionalRuntimeSelectionCommitmentV1 =
            norito::decode_canonical(&bytes).unwrap();
        assert_eq!(value, decoded);
        let json = norito::json::to_json(&value).unwrap();
        assert!(json.contains("\"evaluated_height\":\"42\""));
        assert!(json.contains("\"evaluated_timestamp_ms\":\"1800000000000\""));
        assert_eq!(value, norito::json::from_str(&json).unwrap());
        let mut invalid = value.clone();
        invalid.schema_version = 2;
        assert!(invalid.validate().is_err());
        invalid = value;
        invalid.evaluated_height = 0;
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn absent_old_pricing_or_unbounded_evidence_cannot_certify_inactive() {
        let root = Hash::new(b"unrelated native execution root");
        let mut proof = InstitutionalRuntimeSelectionWitnessProofV1 {
            key: INSTITUTIONAL_RUNTIME_SELECTION_WITNESS_KEY_V1.to_vec(),
            value: norito::encode_canonical(&contained()).unwrap(),
            siblings: vec![Hash::new(b"unrelated sibling"); 256],
        };
        assert!(
            proof.commitment().is_ok(),
            "data decoding alone grants no authority"
        );
        assert!(!proof.verify(root));
        proof.key = crate::execution_witness::VALIDATION_FEE_POLICY_WITNESS_KEY_V1.to_vec();
        assert!(proof.commitment().is_err());
        proof.key = INSTITUTIONAL_RUNTIME_SELECTION_WITNESS_KEY_V1.to_vec();
        proof.siblings.pop();
        assert!(proof.commitment().is_err());
        proof.siblings.push(Hash::new(b"unrelated sibling"));
        proof.value.push(0);
        assert!(
            proof.commitment().is_err(),
            "trailing bytes are not an original frame"
        );
        proof.value = vec![0; MAX_INSTITUTIONAL_RUNTIME_COMMITMENT_BYTES_V1 + 1];
        assert!(proof.commitment().is_err());
        proof.value.clear();
        assert!(proof.commitment().is_err());
    }
}
