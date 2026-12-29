//! Four-validator certificate for the one activation of the anonymous Parliament family on Taira
//! (`specs/runtime/taira_parliament_bootstrap_v1.md`).
//!
//! The plan names the exact change set, which Core recomputes from committed State with the
//! release catalog, and the one runtime proposer the activated certificate stands in for. The
//! 2536 authorization also pins the installed predecessor, notice and proposer. Core checks
//! the roster, exact change set, expiry and once-only scheduling.

use iroha_crypto::{Hash, PublicKey, Signature};
use iroha_model_base::chain::ChainId;

use super::lifecycle::{ChangeSetV1, RootScopeV1, RuntimeNoticeV1};
use crate::{
    NetworkId,
    account::AccountId,
    governance::anonymous_ballot::{
        TAIRA_2536_COMMITTED_AUTHORIZATION, TAIRA_2536_COMMITTED_PLAN,
        TAIRA_2536_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1,
        TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1,
    },
};

// These commitments name only the 2536 Parliament bootstrap. Other certified
// transitions keep their own deployment checks.
const TAIRA_2536_NETWORK: [u8; 32] = [
    0x25, 0x36, 0xf5, 0x96, 0x28, 0xad, 0x89, 0x45, 0x1c, 0x8b, 0x54, 0xa4, 0x3a, 0xd3, 0x7d, 0x59,
    0xc7, 0xa0, 0x02, 0x38, 0x1d, 0x38, 0x04, 0x1a, 0x68, 0x26, 0x24, 0x62, 0x4f, 0xfa, 0xee, 0x5b,
];
const TAIRA_2536_PREDECESSOR: [u8; 32] = [
    0x65, 0xda, 0x35, 0x00, 0xa8, 0xb7, 0xd8, 0x50, 0xc0, 0xf6, 0xb3, 0x02, 0xc5, 0x92, 0xc2, 0x9a,
    0xe8, 0x6e, 0x73, 0x1c, 0xd2, 0x44, 0x35, 0x6b, 0xba, 0xcf, 0x52, 0x61, 0x53, 0x9a, 0xf2, 0x91,
];
const TAIRA_2536_PROPOSER_SHA256: [u8; 32] = [
    0x43, 0x18, 0xb7, 0x2a, 0x8f, 0x67, 0xe4, 0xd2, 0xf8, 0xc4, 0x70, 0xef, 0x98, 0x27, 0x2e, 0x6e,
    0x54, 0x80, 0x0f, 0xd1, 0xb9, 0x85, 0x91, 0x4e, 0xf1, 0x0e, 0x16, 0x32, 0x75, 0xcd, 0x84, 0x3a,
];
const TAIRA_2536_NOTICE: RuntimeNoticeV1 = RuntimeNoticeV1 {
    blocks: 100,
    ms: 86_400_000,
    approval_cushion_ms: 3_600_000,
};

/// Exact network covered by the 2536 Parliament decision.
#[must_use]
pub fn is_taira_2536_parliament_deployment(chain: &ChainId, network: NetworkId) -> bool {
    chain.as_str() == "fc56984b-2be7-431d-840e-21514d1883f0"
        && network.as_bytes() == &TAIRA_2536_NETWORK
}

/// Sole supported certificate version.
pub const TAIRA_PARLIAMENT_BOOTSTRAP_VERSION_V1: u16 = 1;
/// Exact number of scheduled validators that must independently authorize the plan.
pub const TAIRA_PARLIAMENT_BOOTSTRAP_COMMITTEE_SIZE_V1: usize = 4;
/// Maximum canonical plan or certificate bytes, below the signed transaction size limit.
pub const TAIRA_PARLIAMENT_BOOTSTRAP_MAX_CERTIFICATE_BYTES_V1: usize = 8 * 1024 * 1024;
/// Domain separator for all four signatures over the canonical plan.
pub const TAIRA_PARLIAMENT_BOOTSTRAP_SIGNATURE_DOMAIN_V1: &[u8] =
    b"iroha:runtime:taira-parliament-bootstrap:signature:v1\0";
/// Domain separator for the content-addressed plan identity.
pub const TAIRA_PARLIAMENT_BOOTSTRAP_ID_DOMAIN_V1: &[u8] =
    b"iroha:runtime:taira-parliament-bootstrap:plan:v1\0";

/// Exact, independently reviewable authorization of the anonymous Parliament activation.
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
    name = "iroha_data_model::runtime::taira_parliament_bootstrap::TairaParliamentBootstrapPlanV1"
)]
#[norito(deny_unknown_fields)]
pub struct TairaParliamentBootstrapPlanV1 {
    /// Fixed protocol version, [`TAIRA_PARLIAMENT_BOOTSTRAP_VERSION_V1`].
    pub version: u16,
    /// Exact deployment chain label.
    pub chain_id: ChainId,
    /// Signed-genesis-derived network identity.
    pub network_id: NetworkId,
    /// Nonzero, operator-chosen identity of this single approved operation.
    pub operation_id: [u8; 32],
    /// Exact activation of the anonymous Parliament family, including qualification evidence.
    pub change_set: ChangeSetV1,
    /// Notice frozen into the scheduled record, in place of a committed upgrade policy.
    pub notice: RuntimeNoticeV1,
    /// All four scheduled validator keys, in the exact frozen roster order.
    #[norito(json = "crate::runtime::sorafs_repair::four_items_json")]
    pub committee: [PublicKey; TAIRA_PARLIAMENT_BOOTSTRAP_COMMITTEE_SIZE_V1],
    /// Last block timestamp, in Unix milliseconds, that may schedule this plan.
    pub expires_at_unix_ms: u64,
    /// SHA-256 of the owner decision for this deployment.
    pub authorization_digest: [u8; 32],
    /// Digest of the reviewed release artifact evidence.
    pub release_digest: [u8; 32],
    /// Digest of the reviewed immutable definition source closure evidence.
    pub source_closure_digest: [u8; 32],
    /// The one account that, after activation, may create anonymous runtime-upgrade attempts
    /// in place of `CanProposeRuntimeChangeSet`, which no Taira account holds.
    pub runtime_proposer: AccountId,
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
    name = "iroha_data_model::runtime::taira_parliament_bootstrap::TairaParliamentBootstrapCertificateV1"
)]
#[norito(deny_unknown_fields)]
pub struct TairaParliamentBootstrapCertificateV1 {
    /// Every context, authority and evidence field authorized by the signers.
    pub plan: TairaParliamentBootstrapPlanV1,
    /// Signature at position `i` must verify with `plan.committee[i]`; no quorum subset suffices.
    #[norito(json = "crate::runtime::sorafs_repair::four_items_json")]
    pub signatures: [Signature; TAIRA_PARLIAMENT_BOOTSTRAP_COMMITTEE_SIZE_V1],
}

/// Stable State-independent reasons to reject a Parliament bootstrap plan or certificate.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TairaParliamentBootstrapErrorV1 {
    /// Required fields, root, network, notice, authorization or roster invariants are invalid.
    #[error("invalid Taira Parliament bootstrap shape: {0}")]
    Shape(&'static str),
    /// The canonical frame exceeds the fixed certificate bound.
    #[error("Taira Parliament bootstrap plan exceeds its canonical byte bound")]
    TooLarge,
    /// A frame cannot be encoded or is not an exact canonical encoding.
    #[error("invalid Taira Parliament bootstrap canonical encoding")]
    Encoding,
    /// A local codec limit or allocator prevented verification of otherwise undecided bytes.
    #[error("Taira Parliament bootstrap codec unavailable: {0}")]
    Unavailable(norito::core::DecodeLocalRefusal),
    /// One of the four exact roster signatures does not verify.
    #[error("invalid Taira Parliament bootstrap signature at roster index {0}")]
    BadSignature(usize),
}

impl TairaParliamentBootstrapPlanV1 {
    fn matches_2536_decision(&self, proposer_sha256: [u8; 32]) -> bool {
        is_taira_2536_parliament_deployment(&self.chain_id, self.network_id)
            && self.authorization_digest == TAIRA_2536_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1
            && self.change_set.predecessor.0 == TAIRA_2536_PREDECESSOR
            && self.notice == TAIRA_2536_NOTICE
            && proposer_sha256 == TAIRA_2536_PROPOSER_SHA256
    }

    /// Select the already executed decision for the block and queue checks.
    /// This discriminator alone does not authenticate a plan.
    #[must_use]
    pub fn is_committed_2536(&self) -> bool {
        self.authorization_digest == TAIRA_2536_COMMITTED_AUTHORIZATION
    }

    /// This receipt predates the published 2536 notice. Bind every byte of
    /// its canonical plan, including the original notice, roster and expiry.
    /// Calling id() here would recurse through validate().
    fn matches_committed_2536(
        &self,
        proposer_sha256: [u8; 32],
    ) -> Result<bool, TairaParliamentBootstrapErrorV1> {
        if !self.is_committed_2536()
            || !is_taira_2536_parliament_deployment(&self.chain_id, self.network_id)
            || self.change_set.predecessor.0 != TAIRA_2536_PREDECESSOR
            || proposer_sha256 != TAIRA_2536_PROPOSER_SHA256
        {
            return Ok(false);
        }
        check_size(self)?;
        let bytes = codec(|| norito::encode_canonical(self))?;
        let id = Hash::new_from_chunks(&[TAIRA_PARLIAMENT_BOOTSTRAP_ID_DOMAIN_V1, &bytes]);
        Ok(id.as_ref() == &TAIRA_2536_COMMITTED_PLAN)
    }

    /// Validate all State-independent invariants and the encoded size bound.
    ///
    /// # Errors
    /// Rejects another version or owner authorization, an inconsistent change set, a zero
    /// notice, missing commitments or repeated keys. The roster, exact catalog equality,
    /// expiry and once-only scheduling belong to Core.
    pub fn validate(&self) -> Result<(), TairaParliamentBootstrapErrorV1> {
        use TairaParliamentBootstrapErrorV1::Shape;
        if self.version != TAIRA_PARLIAMENT_BOOTSTRAP_VERSION_V1 {
            return Err(Shape("unsupported version"));
        }
        if self.network_id.as_bytes() == &TAIRA_2536_NETWORK {
            use sha2::{Digest, Sha256};
            let proposer: [u8; 32] =
                Sha256::digest(self.runtime_proposer.id_bytes().as_bytes()).into();
            if !self.matches_2536_decision(proposer) && !self.matches_committed_2536(proposer)? {
                return Err(Shape("plan differs from the Taira 2536 owner decision"));
            }
        } else if self.authorization_digest != TAIRA_PARLIAMENT_BOOTSTRAP_AUTHORIZATION_V1 {
            return Err(Shape(
                "the owner authorization is not the one this release names",
            ));
        }
        let change = &self.change_set;
        if change.root != RootScopeV1::Universal
            || change.network != self.network_id
            || change.predecessor == change.successor
            || change.transitions.is_empty()
        {
            return Err(Shape("inconsistent change set"));
        }
        // Scheduling must land before the block whose start activates the change set.
        if self.notice.blocks == 0 || change.effective_height < 2 {
            return Err(Shape("activation requires a later block start"));
        }
        if self.expires_at_unix_ms == 0
            || [
                self.operation_id,
                change.qualification,
                self.release_digest,
                self.source_closure_digest,
            ]
            .contains(&[0; 32])
        {
            return Err(Shape("missing commitment or expiry"));
        }
        for (index, key) in self.committee.iter().enumerate() {
            if self.committee[..index].contains(key) {
                return Err(Shape("repeated committee key"));
            }
        }
        check_size(self)
    }

    /// Canonical unsigned plan, bounded and validated before allocation of its frame.
    ///
    /// # Errors
    /// Rejects an invalid plan or an encoding failure.
    pub fn to_bytes(&self) -> Result<Vec<u8>, TairaParliamentBootstrapErrorV1> {
        self.validate()?;
        codec(|| norito::encode_canonical(self))
    }

    /// Decode an exact canonical, bounded and structurally valid unsigned plan.
    ///
    /// # Errors
    /// Rejects excess size, malformed, noncanonical, trailing or structurally invalid data.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, TairaParliamentBootstrapErrorV1> {
        check_input_size(bytes)?;
        let plan: Self = codec(|| norito::decode_canonical(bytes))?;
        plan.validate()?;
        Ok(plan)
    }

    /// Domain-separated canonical bytes every roster member must sign verbatim.
    ///
    /// # Errors
    /// Rejects an invalid plan or an encoding failure.
    pub fn signing_bytes(&self) -> Result<Vec<u8>, TairaParliamentBootstrapErrorV1> {
        let bytes = self.to_bytes()?;
        let mut payload =
            Vec::with_capacity(TAIRA_PARLIAMENT_BOOTSTRAP_SIGNATURE_DOMAIN_V1.len() + bytes.len());
        payload.extend_from_slice(TAIRA_PARLIAMENT_BOOTSTRAP_SIGNATURE_DOMAIN_V1);
        payload.extend_from_slice(&bytes);
        Ok(payload)
    }

    /// Domain-separated identity of every field of the exact canonical plan.
    ///
    /// # Errors
    /// Rejects an invalid plan or an encoding failure.
    pub fn id(&self) -> Result<[u8; 32], TairaParliamentBootstrapErrorV1> {
        Ok(
            Hash::new_from_chunks(&[TAIRA_PARLIAMENT_BOOTSTRAP_ID_DOMAIN_V1, &self.to_bytes()?])
                .into(),
        )
    }
}

impl TairaParliamentBootstrapCertificateV1 {
    /// Verify the bounded plan and every signature in the exact four-seat order.
    ///
    /// # Errors
    /// Rejects invalid shape, excess size or any missing, swapped, repeated or invalid signature.
    /// This does not replace Core's authentication of the roster and selection.
    pub fn verify(&self) -> Result<(), TairaParliamentBootstrapErrorV1> {
        check_size(self)?;
        let bytes = self.plan.signing_bytes()?;
        for (index, (signature, key)) in
            self.signatures.iter().zip(&self.plan.committee).enumerate()
        {
            signature
                .verify(key, &bytes)
                .map_err(|_| TairaParliamentBootstrapErrorV1::BadSignature(index))?;
        }
        Ok(())
    }

    /// Canonical bounded certificate after all four signatures have been verified.
    ///
    /// # Errors
    /// Rejects an invalid certificate or an encoding failure.
    pub fn to_bytes(&self) -> Result<Vec<u8>, TairaParliamentBootstrapErrorV1> {
        self.verify()?;
        codec(|| norito::encode_canonical(self))
    }

    /// Decode an exact canonical, bounded and fully signed certificate.
    ///
    /// # Errors
    /// Rejects excess size, malformed, noncanonical, trailing or incorrectly signed data.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, TairaParliamentBootstrapErrorV1> {
        check_input_size(bytes)?;
        let certificate: Self = codec(|| norito::decode_canonical(bytes))?;
        certificate.verify()?;
        Ok(certificate)
    }
}

fn codec<T>(
    operation: impl FnOnce() -> Result<T, norito::Error>,
) -> Result<T, TairaParliamentBootstrapErrorV1> {
    norito::core::classify_decode_attempt(operation).map_err(|error| {
        match error.into_local_refusal() {
            Ok(original) => TairaParliamentBootstrapErrorV1::Unavailable(original),
            Err(_) => TairaParliamentBootstrapErrorV1::Encoding,
        }
    })
}

fn check_size(
    value: &impl norito::core::NoritoSerialize,
) -> Result<(), TairaParliamentBootstrapErrorV1> {
    if codec(|| norito::canonical_frame_len(value))?
        > TAIRA_PARLIAMENT_BOOTSTRAP_MAX_CERTIFICATE_BYTES_V1
    {
        return Err(TairaParliamentBootstrapErrorV1::TooLarge);
    }
    Ok(())
}

fn check_input_size(bytes: &[u8]) -> Result<(), TairaParliamentBootstrapErrorV1> {
    if bytes.len() > TAIRA_PARLIAMENT_BOOTSTRAP_MAX_CERTIFICATE_BYTES_V1 {
        return Err(TairaParliamentBootstrapErrorV1::TooLarge);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
