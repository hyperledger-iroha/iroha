//! Explicit, all-four-validator scheduling of one keyed State step on Taira.
//!
//! Taira adopts the keyed State commitment through the two ordinary governed change sets: the
//! kernel adoption, then the profile cutover. Each is scheduled by its own certificate. The
//! certificate takes the place of Parliament's approval and of nothing else. Core compares its
//! whole change set with the only step the release catalog allows from the committed selection and
//! records it `Scheduled`; every validator still attests, and the change set still activates at
//! the start of its effective height (`specs/runtime/taira_keyed_state_v1.md`). Verifying the
//! signatures here establishes only the signed plan.

use iroha_crypto::{Hash, PublicKey, Signature};
use iroha_model_base::chain::ChainId;

use super::lifecycle::{ChangeSetV1, RootScopeV1, RuntimeNoticeV1};
use crate::NetworkId;

/// Sole supported certificate version.
pub const TAIRA_KEYED_STATE_VERSION_V1: u16 = 1;
/// Exact number of scheduled validators that must independently authorize each step.
pub const TAIRA_KEYED_STATE_COMMITTEE_SIZE_V1: usize = 4;
/// Maximum canonical plan or certificate bytes, below the signed transaction size limit.
pub const TAIRA_KEYED_STATE_MAX_CERTIFICATE_BYTES_V1: usize = 8 * 1024 * 1024;
/// Domain separator for all four signatures over the canonical plan.
pub const TAIRA_KEYED_STATE_SIGNATURE_DOMAIN_V1: &[u8] =
    b"iroha:runtime:taira-keyed-state:signature:v1\0";
/// Domain separator for the content-addressed plan identity.
pub const TAIRA_KEYED_STATE_ID_DOMAIN_V1: &[u8] = b"iroha:runtime:taira-keyed-state:plan:v1\0";

/// Exact, independently reviewable authorization for one keyed State change set.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    norito::codec::Encode,
    norito::codec::Decode,
    iroha_schema::IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::runtime::taira_keyed_state::TairaKeyedStatePlanV1")]
#[norito(deny_unknown_fields)]
pub struct TairaKeyedStatePlanV1 {
    /// Fixed protocol version, [`TAIRA_KEYED_STATE_VERSION_V1`].
    pub version: u16,
    /// Exact deployment chain label.
    pub chain_id: ChainId,
    /// Signed-genesis-derived network identity.
    pub network_id: NetworkId,
    /// Nonzero, operator-chosen identity of this single approved operation.
    pub operation_id: [u8; 32],
    /// Exact kernel adoption or profile cutover, including qualification evidence.
    pub change_set: ChangeSetV1,
    /// Notice frozen into the scheduled record, in place of a committed upgrade policy.
    pub notice: RuntimeNoticeV1,
    /// All four scheduled validator keys, in the exact frozen roster order.
    #[norito(json = "crate::runtime::sorafs_repair::four_items_json")]
    pub committee: [PublicKey; TAIRA_KEYED_STATE_COMMITTEE_SIZE_V1],
    /// Last block timestamp, in Unix milliseconds, that may schedule this plan.
    pub expires_at_unix_ms: u64,
    /// Digest of the explicit, bounded owner authorization being exercised.
    pub authorization_digest: [u8; 32],
    /// Digest of the reviewed release artifact evidence.
    pub release_digest: [u8; 32],
    /// Digest of the reviewed immutable definition source closure evidence.
    pub source_closure_digest: [u8; 32],
}

/// Four independent signatures over the complete plan, one per ordered roster slot.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    norito::codec::Encode,
    norito::codec::Decode,
    iroha_schema::IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(
    name = "iroha_data_model::runtime::taira_keyed_state::TairaKeyedStateCertificateV1"
)]
#[norito(deny_unknown_fields)]
pub struct TairaKeyedStateCertificateV1 {
    /// Every context, authority and evidence field authorized by the signers.
    pub plan: TairaKeyedStatePlanV1,
    /// Signature at position `i` must verify with `plan.committee[i]`; no quorum subset suffices.
    #[norito(json = "crate::runtime::sorafs_repair::four_items_json")]
    pub signatures: [Signature; TAIRA_KEYED_STATE_COMMITTEE_SIZE_V1],
}

/// Stable State-independent reasons to reject a keyed State plan or certificate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TairaKeyedStateErrorV1 {
    /// Required fields, root, network, notice or roster invariants are invalid.
    #[error("invalid Taira keyed State shape: {0}")]
    Shape(&'static str),
    /// The canonical frame exceeds the fixed certificate bound.
    #[error("Taira keyed State plan exceeds its canonical byte bound")]
    TooLarge,
    /// A frame cannot be encoded or is not an exact canonical encoding.
    #[error("invalid Taira keyed State canonical encoding")]
    Encoding,
    /// One of the four exact roster signatures does not verify.
    #[error("invalid Taira keyed State signature at roster index {0}")]
    BadSignature(usize),
}

impl TairaKeyedStatePlanV1 {
    /// Validate all State-independent invariants and the encoded size bound.
    ///
    /// # Errors
    /// Rejects missing commitments, an inconsistent change set, a zero notice or repeated keys.
    /// The roster, exact catalog equality, expiry and once-only scheduling belong to Core.
    pub fn validate(&self) -> Result<(), TairaKeyedStateErrorV1> {
        if self.version != TAIRA_KEYED_STATE_VERSION_V1 {
            return Err(TairaKeyedStateErrorV1::Shape("unsupported version"));
        }
        if self.change_set.root != RootScopeV1::Universal
            || self.change_set.network != self.network_id
            || self.change_set.predecessor == self.change_set.successor
        {
            return Err(TairaKeyedStateErrorV1::Shape(
                "inconsistent successor selection",
            ));
        }
        // Scheduling must land before the block whose start activates the change set.
        if self.notice.blocks == 0 || self.change_set.effective_height < 2 {
            return Err(TairaKeyedStateErrorV1::Shape(
                "activation requires a later block start",
            ));
        }
        if self.expires_at_unix_ms == 0
            || [
                self.operation_id,
                self.change_set.qualification,
                self.authorization_digest,
                self.release_digest,
                self.source_closure_digest,
            ]
            .contains(&[0; 32])
        {
            return Err(TairaKeyedStateErrorV1::Shape(
                "missing commitment or expiry",
            ));
        }
        for (index, key) in self.committee.iter().enumerate() {
            if self.committee[..index].contains(key) {
                return Err(TairaKeyedStateErrorV1::Shape("repeated committee key"));
            }
        }
        check_size(self)
    }

    /// Canonical unsigned plan, bounded and validated before allocation of its frame.
    ///
    /// # Errors
    /// Rejects an invalid plan or an encoding failure.
    pub fn to_bytes(&self) -> Result<Vec<u8>, TairaKeyedStateErrorV1> {
        self.validate()?;
        norito::encode_canonical(self).map_err(|_| TairaKeyedStateErrorV1::Encoding)
    }

    /// Decode an exact canonical, bounded and structurally valid unsigned plan.
    ///
    /// # Errors
    /// Rejects excess size, malformed, noncanonical, trailing or structurally invalid data.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, TairaKeyedStateErrorV1> {
        check_input_size(bytes)?;
        let plan: Self =
            norito::decode_canonical(bytes).map_err(|_| TairaKeyedStateErrorV1::Encoding)?;
        if plan.to_bytes()? != bytes {
            return Err(TairaKeyedStateErrorV1::Encoding);
        }
        Ok(plan)
    }

    /// Domain-separated canonical bytes every roster member must sign verbatim.
    ///
    /// # Errors
    /// Rejects an invalid plan or an encoding failure.
    pub fn signing_bytes(&self) -> Result<Vec<u8>, TairaKeyedStateErrorV1> {
        let bytes = self.to_bytes()?;
        let mut payload =
            Vec::with_capacity(TAIRA_KEYED_STATE_SIGNATURE_DOMAIN_V1.len() + bytes.len());
        payload.extend_from_slice(TAIRA_KEYED_STATE_SIGNATURE_DOMAIN_V1);
        payload.extend_from_slice(&bytes);
        Ok(payload)
    }

    /// Domain-separated identity of every field of the exact canonical plan.
    ///
    /// # Errors
    /// Rejects an invalid plan or an encoding failure.
    pub fn id(&self) -> Result<[u8; 32], TairaKeyedStateErrorV1> {
        Ok(Hash::new_from_chunks(&[TAIRA_KEYED_STATE_ID_DOMAIN_V1, &self.to_bytes()?]).into())
    }
}

impl TairaKeyedStateCertificateV1 {
    /// Verify the bounded plan and every signature in the exact four-seat order.
    ///
    /// # Errors
    /// Rejects invalid shape, excess size or any missing, swapped, repeated or invalid signature.
    /// This does not replace Core's authentication of the roster and selection.
    pub fn verify(&self) -> Result<(), TairaKeyedStateErrorV1> {
        check_size(self)?;
        let bytes = self.plan.signing_bytes()?;
        for (index, (signature, key)) in
            self.signatures.iter().zip(&self.plan.committee).enumerate()
        {
            signature
                .verify(key, &bytes)
                .map_err(|_| TairaKeyedStateErrorV1::BadSignature(index))?;
        }
        Ok(())
    }

    /// Canonical bounded certificate after all four signatures have been verified.
    ///
    /// # Errors
    /// Rejects an invalid certificate or an encoding failure.
    pub fn to_bytes(&self) -> Result<Vec<u8>, TairaKeyedStateErrorV1> {
        self.verify()?;
        norito::encode_canonical(self).map_err(|_| TairaKeyedStateErrorV1::Encoding)
    }

    /// Decode an exact canonical, bounded and fully signed certificate.
    ///
    /// # Errors
    /// Rejects excess size, malformed, noncanonical, trailing or incorrectly signed data.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, TairaKeyedStateErrorV1> {
        check_input_size(bytes)?;
        let certificate: Self =
            norito::decode_canonical(bytes).map_err(|_| TairaKeyedStateErrorV1::Encoding)?;
        if certificate.to_bytes()? != bytes {
            return Err(TairaKeyedStateErrorV1::Encoding);
        }
        Ok(certificate)
    }
}

fn check_size(value: &impl norito::core::NoritoSerialize) -> Result<(), TairaKeyedStateErrorV1> {
    if norito::canonical_frame_len(value).map_err(|_| TairaKeyedStateErrorV1::Encoding)?
        > TAIRA_KEYED_STATE_MAX_CERTIFICATE_BYTES_V1
    {
        return Err(TairaKeyedStateErrorV1::TooLarge);
    }
    Ok(())
}

fn check_input_size(bytes: &[u8]) -> Result<(), TairaKeyedStateErrorV1> {
    if bytes.len() > TAIRA_KEYED_STATE_MAX_CERTIFICATE_BYTES_V1 {
        return Err(TairaKeyedStateErrorV1::TooLarge);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
