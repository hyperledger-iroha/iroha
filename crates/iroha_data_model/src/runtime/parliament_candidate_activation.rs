//! Four-validator consent to schedule the anonymous Parliament candidate for testing.
//!
//! The original signed genesis must select both candidate testing and the separate grant
//! below. Core authenticates that source, the network, the scheduled roster, the exact
//! addition, expiry and one-time scheduling. This certificate confers no ballot qualification,
//! production purpose or authority to enact a proposal.

use iroha_crypto::{Hash, PublicKey, Signature};
use iroha_model_base::chain::ChainId;
use iroha_primitives::json::Json;

use super::lifecycle::{ChangeSetV1, RootScopeV1, RuntimeNoticeV1};
use crate::{
    NetworkId,
    parameter::{CustomParameter, CustomParameterId},
};

/// Exact canonical payload signed by the original genesis authority.
pub const PARLIAMENT_CANDIDATE_ACTIVATION_GRANT_JSON_V1: &str =
    r#"{"module":"iroha.governance.parliament.anonymous.v1","version":1}"#;
/// Required scheduled validator count. All four must authorize the same plan.
pub const PARLIAMENT_CANDIDATE_ACTIVATION_COMMITTEE_SIZE_V1: usize = 4;
/// Upper bound for either canonical frame, below the transaction size limit.
pub const PARLIAMENT_CANDIDATE_ACTIVATION_MAX_CERTIFICATE_BYTES_V1: usize = 8 * 1024 * 1024;
/// Signature domain for this test-network operation alone.
pub const PARLIAMENT_CANDIDATE_ACTIVATION_SIGNATURE_DOMAIN_V1: &[u8] =
    b"iroha:runtime:parliament-candidate-activation:signature:v1\0";
/// Plan identity domain, distinct from every signature domain.
pub const PARLIAMENT_CANDIDATE_ACTIVATION_ID_DOMAIN_V1: &[u8] =
    b"iroha:runtime:parliament-candidate-activation:plan:v1\0";

/// Original-genesis grant identifier. Later opaque writes convey no authority.
#[must_use]
pub fn parliament_candidate_activation_grant_id_v1() -> &'static CustomParameterId {
    static ID: std::sync::OnceLock<CustomParameterId> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        "parliament_candidate_activation_v1"
            .parse()
            .expect("static candidate activation parameter identity")
    })
}

/// Author the separate grant in a fresh test network's genesis. Only the signed original
/// can supply authority. Verification compares the exact id and canonical payload bytes.
#[must_use]
pub fn parliament_candidate_activation_grant_v1() -> CustomParameter {
    CustomParameter::new(
        parliament_candidate_activation_grant_id_v1().clone(),
        Json::from_str_norito(PARLIAMENT_CANDIDATE_ACTIVATION_GRANT_JSON_V1)
            .expect("static canonical candidate activation grant"),
    )
}

/// The complete V1 consent statement. No proposer, permission or policy can be granted here.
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
    name = "iroha_data_model::runtime::parliament_candidate_activation::ParliamentCandidateActivationPlanV1"
)]
#[norito(deny_unknown_fields)]
pub struct ParliamentCandidateActivationPlanV1 {
    /// Exact chain label.
    pub chain_id: ChainId,
    /// Network identity derived from the original signed genesis.
    pub network_id: NetworkId,
    /// Complete addition, including predecessor, successor, effective height and evidence.
    pub change_set: ChangeSetV1,
    /// Notice frozen for the ordinary activation checks.
    pub notice: RuntimeNoticeV1,
    /// The four validators in the exact order of the scheduled roster.
    #[norito(json = "crate::runtime::sorafs_repair::four_items_json")]
    pub committee: [PublicKey; PARLIAMENT_CANDIDATE_ACTIVATION_COMMITTEE_SIZE_V1],
    /// Last committed block timestamp at which scheduling is authorized, in Unix milliseconds.
    pub expires_at_unix_ms: u64,
}

/// Unanimous authorization of a single test-network plan.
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
    name = "iroha_data_model::runtime::parliament_candidate_activation::ParliamentCandidateActivationCertificateV1"
)]
#[norito(deny_unknown_fields)]
pub struct ParliamentCandidateActivationCertificateV1 {
    /// The exact plan every validator signed.
    pub plan: ParliamentCandidateActivationPlanV1,
    /// Each signature must verify against the key at its own roster position.
    #[norito(json = "crate::runtime::sorafs_repair::four_items_json")]
    pub signatures: [Signature; PARLIAMENT_CANDIDATE_ACTIVATION_COMMITTEE_SIZE_V1],
}

/// State-independent failures of candidate activation verification.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParliamentCandidateActivationErrorV1 {
    /// Invalid change, notice, expiry or committee.
    #[error("invalid Parliament candidate activation plan: {0}")]
    Shape(&'static str),
    /// The frame exceeds the fixed byte bound.
    #[error("Parliament candidate activation exceeds its canonical byte bound")]
    TooLarge,
    /// A frame could not be encoded or was not exact canonical Norito.
    #[error("invalid Parliament candidate activation encoding")]
    Encoding,
    /// Local resource refusal leaves validity undecided.
    #[error("Parliament candidate activation codec unavailable: {0}")]
    Unavailable(norito::core::DecodeLocalRefusal),
    /// Ordered index of the failed signature.
    #[error("invalid Parliament candidate activation signature at roster index {0}")]
    BadSignature(usize),
}

impl ParliamentCandidateActivationPlanV1 {
    /// Check shape and the exact frame length before allocating the encoded plan.
    ///
    /// # Errors
    /// Rejects inconsistent changes, absent notice, expiry or evidence, and repeated keys.
    pub fn validate(&self) -> Result<(), ParliamentCandidateActivationErrorV1> {
        use ParliamentCandidateActivationErrorV1::Shape;

        let change = &self.change_set;
        if change.root != RootScopeV1::Universal
            || change.network != self.network_id
            || change.predecessor == change.successor
            || change.transitions.is_empty()
            || change.qualification == [0; 32]
        {
            return Err(Shape("inconsistent change set or missing change evidence"));
        }
        if self.notice.blocks == 0 || change.effective_height <= self.notice.blocks {
            return Err(Shape(
                "activation requires a later block start after notice",
            ));
        }
        if self.expires_at_unix_ms == 0 {
            return Err(Shape("missing scheduling expiry"));
        }
        for (index, key) in self.committee.iter().enumerate() {
            if self.committee[..index].contains(key) {
                return Err(Shape("repeated committee key"));
            }
        }
        check_size(codec(|| norito::canonical_frame_len(self))?)
    }

    /// Encode the exact canonical unsigned plan.
    ///
    /// # Errors
    /// Rejects an invalid plan or a codec failure.
    pub fn to_bytes(&self) -> Result<Vec<u8>, ParliamentCandidateActivationErrorV1> {
        self.validate()?;
        codec(|| norito::encode_canonical(self))
    }

    /// Decode exactly one canonical unsigned plan.
    ///
    /// # Errors
    /// Rejects excessive, malformed, noncanonical, trailing or structurally invalid data.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ParliamentCandidateActivationErrorV1> {
        check_size(bytes.len())?;
        let plan: Self = codec(|| norito::decode_canonical(bytes))?;
        plan.validate()?;
        Ok(plan)
    }

    /// Domain-separated canonical bytes every validator must sign.
    ///
    /// # Errors
    /// Rejects an invalid plan or a codec failure.
    pub fn signing_bytes(&self) -> Result<Vec<u8>, ParliamentCandidateActivationErrorV1> {
        self.validate()?;
        codec(|| {
            norito::encode_canonical_with_prefix(
                self,
                PARLIAMENT_CANDIDATE_ACTIVATION_SIGNATURE_DOMAIN_V1,
            )
        })
    }

    /// Domain-separated content identity of the complete plan.
    ///
    /// # Errors
    /// Rejects an invalid plan or a codec failure.
    pub fn id(&self) -> Result<[u8; 32], ParliamentCandidateActivationErrorV1> {
        Ok(Hash::new_from_chunks(&[
            PARLIAMENT_CANDIDATE_ACTIVATION_ID_DOMAIN_V1,
            &self.to_bytes()?,
        ])
        .into())
    }
}

impl ParliamentCandidateActivationCertificateV1 {
    /// Check the full frame bound and each signature over the exact plan in roster order.
    ///
    /// # Errors
    /// Rejects an invalid plan, oversized certificate or any wrong signature.
    pub fn verify(&self) -> Result<(), ParliamentCandidateActivationErrorV1> {
        check_size(codec(|| norito::canonical_frame_len(self))?)?;
        let bytes = self.plan.signing_bytes()?;
        for (index, (signature, key)) in
            self.signatures.iter().zip(&self.plan.committee).enumerate()
        {
            signature
                .verify(key, &bytes)
                .map_err(|_| ParliamentCandidateActivationErrorV1::BadSignature(index))?;
        }
        Ok(())
    }

    /// Encode the exact canonical certificate, including all four signatures.
    ///
    /// # Errors
    /// Rejects an invalid certificate or a codec failure.
    pub fn to_bytes(&self) -> Result<Vec<u8>, ParliamentCandidateActivationErrorV1> {
        self.verify()?;
        codec(|| norito::encode_canonical(self))
    }

    /// Decode exactly one canonical certificate and verify every signature.
    ///
    /// # Errors
    /// Rejects excessive, noncanonical, trailing or incorrectly signed data.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ParliamentCandidateActivationErrorV1> {
        check_size(bytes.len())?;
        let certificate: Self = codec(|| norito::decode_canonical(bytes))?;
        certificate.verify()?;
        Ok(certificate)
    }
}

fn check_size(size: usize) -> Result<(), ParliamentCandidateActivationErrorV1> {
    if size > PARLIAMENT_CANDIDATE_ACTIVATION_MAX_CERTIFICATE_BYTES_V1 {
        return Err(ParliamentCandidateActivationErrorV1::TooLarge);
    }
    Ok(())
}

fn codec<T>(
    operation: impl FnOnce() -> Result<T, norito::Error>,
) -> Result<T, ParliamentCandidateActivationErrorV1> {
    norito::core::classify_decode_attempt(operation).map_err(|error| {
        match error.into_local_refusal() {
            Ok(original) => ParliamentCandidateActivationErrorV1::Unavailable(original),
            Err(_) => ParliamentCandidateActivationErrorV1::Encoding,
        }
    })
}

#[cfg(test)]
mod tests;
