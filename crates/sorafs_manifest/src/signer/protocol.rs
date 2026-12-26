//! Canonical public signer roles, purpose bindings and deterministic framing.

use iroha_crypto::Algorithm;
use iroha_primitives::production_identity::is_production_identity_v1;
use norito::{
    codec::{Decode, Encode},
    core::DecodeFromSlice,
};
use std::{fmt, str::FromStr};
/// Maximum public signer/deployment identity length, checked before native allocation.
pub const SIGNER_MAX_ID_BYTES_V1: usize = 128;

/// Signature algorithms admitted by the external signer V1 protocol.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "sorafs_manifest::signer::protocol::SignerKeyAlgorithmV1")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Decode, Encode)]
#[repr(u8)]
pub enum SignerKeyAlgorithmV1 {
    /// Ed25519.
    Ed25519 = 1,
    /// FIPS 204 ML-DSA-65.
    MlDsa = 2,
}
/// Error returned when a signer algorithm or role label is not canonical.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignerValueParseErrorV1;
impl fmt::Display for SignerValueParseErrorV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("invalid external signer value")
    }
}
impl std::error::Error for SignerValueParseErrorV1 {}
impl SignerKeyAlgorithmV1 {
    /// Convert to the workspace cryptography algorithm.
    #[must_use]
    pub const fn algorithm(self) -> Algorithm {
        match self {
            Self::Ed25519 => Algorithm::Ed25519,
            Self::MlDsa => Algorithm::MlDsa,
        }
    }
}
impl TryFrom<Algorithm> for SignerKeyAlgorithmV1 {
    type Error = ();
    fn try_from(value: Algorithm) -> Result<Self, Self::Error> {
        match value {
            Algorithm::Ed25519 => Ok(Self::Ed25519),
            Algorithm::MlDsa => Ok(Self::MlDsa),
            _ => Err(()),
        }
    }
}
impl FromStr for SignerKeyAlgorithmV1 {
    type Err = SignerValueParseErrorV1;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "ed25519" => Ok(Self::Ed25519),
            "ml-dsa-65" => Ok(Self::MlDsa),
            _ => Err(SignerValueParseErrorV1),
        }
    }
}
impl fmt::Display for SignerKeyAlgorithmV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Ed25519 => "ed25519",
            Self::MlDsa => "ml-dsa-65",
        })
    }
}
/// Least-privilege signing domains served by an independently authorized signer.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "sorafs_manifest::signer::protocol::SignerRoleV1")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Decode, Encode)]
#[repr(u8)]
pub enum SignerRoleV1 {
    /// Finalized proof-outcome transaction signing.
    ProofOutcome = 1,
    /// Native repair transaction signing.
    Repair = 2,
    /// Native reserve/rent transaction signing.
    Reserve = 3,
    /// Native orderbook transaction signing.
    Orderbook = 4,
    /// `SoraFS` V1 foundational promotion-envelope signing.
    Promotion = 5,
    /// Governance DAG publisher signing.
    GovernanceDag = 6,
    /// `PoTR` gateway receipt signing.
    PotrGateway = 7,
    /// `PoTR` provider receipt signing.
    PotrProvider = 8,
    /// Governed billing-statement digest signing.
    BillingStatement = 9,
    /// Evidence-viewer receipt, checkpoint, and archive signing.
    EvidenceViewer = 10,
    /// Stream-token issuance signing.
    StreamToken = 11,
    /// `PoP` credential, commitment-root, and revocation signing.
    PopCredentials = 12,
    /// Exact aggregate release-manifest bytes, separate from foundational promotion.
    ReleaseManifest = 13,
    /// Exact final production-promotion provenance, separate from prerequisite and release roles.
    FinalPromotionProvenance = 14,
    /// Authorized account transactions for one final-promotion deployment.
    ///
    /// This account key is separate from the role-14 provenance receipt key.
    FinalPromotionAccountTransaction = 15,
    /// Reviewed deployment topology configuration for one exact release candidate.
    TopologyApproval = 16,
    /// Exact completed Musubi bundle approval; never a transaction signature.
    MusubiProviderAttestation = 17,
}
impl SignerRoleV1 {
    /// Stable role label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ProofOutcome => "proof_outcome",
            Self::Repair => "repair",
            Self::Reserve => "reserve",
            Self::Orderbook => "orderbook",
            Self::Promotion => "promotion",
            Self::GovernanceDag => "governance_dag",
            Self::PotrGateway => "potr_gateway",
            Self::PotrProvider => "potr_provider",
            Self::BillingStatement => "billing_statement",
            Self::EvidenceViewer => "evidence_viewer",
            Self::StreamToken => "stream_token",
            Self::PopCredentials => "pop_credentials",
            Self::ReleaseManifest => "release_manifest",
            Self::FinalPromotionProvenance => "final_promotion_provenance",
            Self::FinalPromotionAccountTransaction => "final_promotion_account_transaction",
            Self::TopologyApproval => "topology_approval",
            Self::MusubiProviderAttestation => "musubi_provider_attestation",
        }
    }
    /// Exact signing domain enforced before any key operation.
    #[must_use]
    pub const fn domain(self) -> &'static str {
        match self {
            Self::ProofOutcome => "sorafs.native-transaction.proof-outcome.v1",
            Self::Repair => "sorafs.native-transaction.repair.v1",
            Self::Reserve => "sorafs.native-transaction.reserve-rent.v1",
            Self::Orderbook => "sorafs.native-transaction.orderbook.v1",
            Self::Promotion => "sorafs.production-readiness.foundational-prerequisites.v1",
            Self::GovernanceDag => "sorafs.governance-dag.publisher.v1",
            Self::PotrGateway => "sorafs.potr.gateway-receipt.v1",
            Self::PotrProvider => "sorafs.potr.provider-receipt.v1",
            Self::BillingStatement => "sorafs.billing.statement-signature.v1",
            Self::EvidenceViewer => "sorafs.evidence-viewer.signing.v1",
            Self::StreamToken => "sorafs.stream-token.signature.v1",
            Self::PopCredentials => "sorafs.pop.issuer-signature.v1",
            Self::ReleaseManifest => "sorafs.release-manifest.signature.v1",
            Self::FinalPromotionProvenance => {
                "sorafs.production-readiness.final-promotion-provenance.v1"
            }
            Self::FinalPromotionAccountTransaction => {
                "sorafs.native-transaction.final-promotion-account.v1"
            }
            Self::TopologyApproval => "sorafs.production-readiness.topology-approval.v1",
            Self::MusubiProviderAttestation => "sorafs.musubi.provider-attestation.v1",
        }
    }
    /// Whether this isolated role admits the requested key algorithm.
    #[must_use]
    pub const fn allows_algorithm(self, algorithm: SignerKeyAlgorithmV1) -> bool {
        match self {
            Self::ProofOutcome
            | Self::Repair
            | Self::Reserve
            | Self::Orderbook
            | Self::MusubiProviderAttestation => true,
            Self::PotrProvider => matches!(algorithm, SignerKeyAlgorithmV1::MlDsa),
            Self::Promotion
            | Self::GovernanceDag
            | Self::PotrGateway
            | Self::BillingStatement
            | Self::EvidenceViewer
            | Self::StreamToken
            | Self::PopCredentials
            | Self::ReleaseManifest
            | Self::FinalPromotionProvenance
            | Self::FinalPromotionAccountTransaction
            | Self::TopologyApproval => {
                matches!(algorithm, SignerKeyAlgorithmV1::Ed25519)
            }
        }
    }
}
impl FromStr for SignerRoleV1 {
    type Err = SignerValueParseErrorV1;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "proof_outcome" => Ok(Self::ProofOutcome),
            "repair" => Ok(Self::Repair),
            "reserve" => Ok(Self::Reserve),
            "orderbook" => Ok(Self::Orderbook),
            "promotion" => Ok(Self::Promotion),
            "governance_dag" => Ok(Self::GovernanceDag),
            "potr_gateway" => Ok(Self::PotrGateway),
            "potr_provider" => Ok(Self::PotrProvider),
            "billing_statement" => Ok(Self::BillingStatement),
            "evidence_viewer" => Ok(Self::EvidenceViewer),
            "stream_token" => Ok(Self::StreamToken),
            "pop_credentials" => Ok(Self::PopCredentials),
            "release_manifest" => Ok(Self::ReleaseManifest),
            "final_promotion_provenance" => Ok(Self::FinalPromotionProvenance),
            "final_promotion_account_transaction" => Ok(Self::FinalPromotionAccountTransaction),
            "topology_approval" => Ok(Self::TopologyApproval),
            "musubi_provider_attestation" => Ok(Self::MusubiProviderAttestation),
            _ => Err(SignerValueParseErrorV1),
        }
    }
}
impl fmt::Display for SignerRoleV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Canonical account frame in a Musubi signer binding.
///
/// The binding never grows these frames. Store only the slice and delegate to
/// Norito's raw byte sequence codec so the signed V1 bytes and decode accounting
/// are identical to those of the original byte vector.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MusubiAccountFrameV1(Box<[u8]>);

impl From<Vec<u8>> for MusubiAccountFrameV1 {
    fn from(bytes: Vec<u8>) -> Self {
        Self(bytes.into_boxed_slice())
    }
}

impl std::ops::Deref for MusubiAccountFrameV1 {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl norito::SerializePayload for MusubiAccountFrameV1 {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::Error> {
        self.0.as_ref().serialize(writer)
    }

    fn encoded_len_hint(&self) -> Option<usize> {
        self.0.as_ref().encoded_len_hint()
    }

    fn encoded_len_exact(&self) -> Option<usize> {
        self.0.as_ref().encoded_len_exact()
    }
}

impl<'de> DecodeFromSlice<'de> for MusubiAccountFrameV1 {
    fn decode_from_slice(bytes: &'de [u8]) -> Result<(Self, usize), norito::Error> {
        Vec::<u8>::decode_from_slice(bytes).map(|(data, used)| (data.into(), used))
    }
}

impl<'de> norito::DeserializePayload<'de> for MusubiAccountFrameV1 {
    fn deserialize(archived: &'de norito::core::Archived<Self>) -> Self {
        Vec::<u8>::deserialize(archived.cast()).into()
    }

    fn try_deserialize(archived: &'de norito::core::Archived<Self>) -> Result<Self, norito::Error> {
        Vec::<u8>::try_deserialize(archived.cast()).map(Self::from)
    }
}

/// Public role-specific authority pinned into independently qualified custody.
///
/// The signer service validates this value itself, so an authenticated client
/// cannot bypass the deployment adapter by submitting a structurally valid
/// payload for a substituted publisher, provider, or issuer identity.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "sorafs_manifest::signer::protocol::SignerPurposeBindingV1")]
#[derive(Clone, Debug, PartialEq, Eq, Decode, Encode)]
pub enum SignerPurposeBindingV1 {
    /// The four ordinary native transaction roles and foundational promotion
    /// carry their authority in the signed payload or public key itself.
    NativeOrPromotion,
    /// Exact aggregate release deployment and reviewed release-policy subject.
    ReleaseManifest {
        /// Canonical deployment identity governed by the signing policy.
        deployment_id: String,
    },
    /// Exact Governance DAG publisher peer identity.
    GovernanceDag {
        /// Canonical publisher peer identifier bytes.
        publisher_peer_id: Vec<u8>,
    },
    /// Exact independently administered `PoTR` gateway signer identity.
    PotrGateway {
        /// Public gateway signer identifier.
        signer_id: [u8; 32],
    },
    /// Exact independently administered `PoTR` provider signer and provider.
    PotrProvider {
        /// Public provider-side signer identifier.
        signer_id: [u8; 32],
        /// Provider identifier authorized for signed receipts.
        provider_id: [u8; 32],
    },
    /// Exact governed billing statement signer identity.
    BillingStatement {
        /// Stable public billing signer identity.
        signer_id: String,
    },
    /// Evidence-viewer authority is the binding handle and Ed25519 key.
    EvidenceViewer,
    /// Exact provider whose stream tokens this signer authorization permits.
    StreamToken {
        /// Nonzero provider identity authorized for the token body.
        provider_id: [u8; 32],
    },
    /// Exact governed `PoP` issuer identity.
    PopCredentials {
        /// Stable public `PoP` credential issuer identity.
        issuer_id: String,
    },
    /// Exact deployment whose complete final promotion statement may be signed.
    FinalPromotionProvenance {
        /// Canonical deployment identity governed by the signing policy.
        deployment_id: String,
    },
    /// Exact deployment whose independently qualified account may sign native transactions.
    ///
    /// Typed native action and reviewed-request authorization remain the account signer owner.
    FinalPromotionAccountTransaction {
        /// Canonical deployment identity governed by the account-key signing policy.
        deployment_id: String,
    },
    /// Exact authority and finalized policy for completed Musubi bundle approvals.
    ///
    /// Account and controller bytes use canonical Norito encoding. Each account
    /// carries its controller next to it (`specs/account_id_commitment.md`
    /// section 6.2), because an account identity does not yield its
    /// controller. The daemon-owned payload validator decodes each controller,
    /// checks that it controls the account beside it, and reads member keys,
    /// weights and the threshold only from the bound controller, all before
    /// any private-key operation.
    MusubiProviderAttestation {
        /// Genesis-derived network identity.
        network_id: [u8; 32],
        /// Admitted provider whose completed bundles may be approved.
        provider_id: [u8; 32],
        /// Canonical provider-owner account identity.
        provider_owner_account_id: MusubiAccountFrameV1,
        /// Canonical Norito `AccountController` of the provider owner, which
        /// must control `provider_owner_account_id`.
        provider_owner_controller: Vec<u8>,
        /// Canonical completion-signing account identity.
        completion_signer_account_id: MusubiAccountFrameV1,
        /// Canonical Norito `AccountController` of the completion signer,
        /// which must control `completion_signer_account_id`; its keys, member
        /// weights and threshold are the approval quorum.
        completion_signer_controller: Vec<u8>,
        /// Stable governed signing-policy identity.
        policy_id: [u8; 32],
        /// Monotonic governed policy revision.
        policy_revision: u64,
        /// Exact preceding policy digest, absent only at revision one.
        predecessor_digest: Option<[u8; 32]>,
        /// Exact governed signer, key, and validity policy digest.
        policy_digest: [u8; 32],
    },
    /// Exact deployment whose candidate-bound topology configuration may be approved.
    TopologyApproval {
        /// Canonical deployment identity governed by the topology signing policy.
        deployment_id: String,
    },
}
impl SignerPurposeBindingV1 {
    /// Whether this authority is well formed for the exact signing role.
    #[must_use]
    pub fn validates_role(&self, role: SignerRoleV1) -> bool {
        match (role, self) {
            (
                SignerRoleV1::ProofOutcome
                | SignerRoleV1::Repair
                | SignerRoleV1::Reserve
                | SignerRoleV1::Orderbook
                | SignerRoleV1::Promotion,
                Self::NativeOrPromotion,
            )
            | (SignerRoleV1::EvidenceViewer, Self::EvidenceViewer) => true,
            (
                SignerRoleV1::MusubiProviderAttestation,
                Self::MusubiProviderAttestation {
                    network_id,
                    provider_id,
                    provider_owner_account_id,
                    provider_owner_controller,
                    completion_signer_account_id,
                    completion_signer_controller,
                    policy_id,
                    policy_revision,
                    predecessor_digest,
                    policy_digest,
                },
            ) => {
                let predecessor_valid = match (policy_revision, predecessor_digest) {
                    (1, None) => true,
                    (2.., Some(digest)) => *digest != [0; 32],
                    _ => false,
                };
                // Every account and controller frame is bounded like a Musubi V1 account
                // identity (`MUSUBI_MAX_ACCOUNT_ID_CANONICAL_BYTES_V1`); the daemon decodes
                // and binds them.
                let bounded = |bytes: &[u8]| !bytes.is_empty() && bytes.len() <= 8 * 1024;
                network_id[31] & 1 == 1
                    && *provider_id != [0; 32]
                    && bounded(provider_owner_account_id)
                    && bounded(provider_owner_controller)
                    && bounded(completion_signer_account_id)
                    && bounded(completion_signer_controller)
                    && *policy_id != [0; 32]
                    && *policy_digest != [0; 32]
                    && predecessor_valid
            }
            (SignerRoleV1::StreamToken, Self::StreamToken { provider_id }) => {
                *provider_id != [0; 32]
            }
            (SignerRoleV1::ReleaseManifest, Self::ReleaseManifest { deployment_id })
            | (
                SignerRoleV1::FinalPromotionProvenance,
                Self::FinalPromotionProvenance { deployment_id },
            )
            | (
                SignerRoleV1::FinalPromotionAccountTransaction,
                Self::FinalPromotionAccountTransaction { deployment_id },
            )
            | (SignerRoleV1::TopologyApproval, Self::TopologyApproval { deployment_id }) => {
                is_production_identity_v1(deployment_id, SIGNER_MAX_ID_BYTES_V1)
            }
            (SignerRoleV1::GovernanceDag, Self::GovernanceDag { publisher_peer_id }) => {
                !publisher_peer_id.is_empty()
                    && publisher_peer_id.len()
                        <= crate::GOVERNANCE_DAG_PUBLISHER_PEER_ID_MAX_BYTES_V1
            }
            (SignerRoleV1::PotrGateway, Self::PotrGateway { signer_id }) => *signer_id != [0; 32],
            (
                SignerRoleV1::PotrProvider,
                Self::PotrProvider {
                    signer_id,
                    provider_id,
                },
            ) => *signer_id != [0; 32] && *provider_id != [0; 32] && signer_id != provider_id,
            (SignerRoleV1::BillingStatement, Self::BillingStatement { signer_id }) => {
                is_production_identity_v1(signer_id, SIGNER_MAX_ID_BYTES_V1)
            }
            (SignerRoleV1::PopCredentials, Self::PopCredentials { issuer_id }) => {
                is_production_identity_v1(issuer_id, SIGNER_MAX_ID_BYTES_V1)
            }
            _ => false,
        }
    }
}

pub(super) fn digest_parts(domain: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(domain);
    for part in parts {
        hasher.update(&u64::try_from(part.len()).unwrap_or(u64::MAX).to_be_bytes());
        hasher.update(part);
    }
    *hasher.finalize().as_bytes()
}
pub(super) fn digest_canonical<T: norito::NoritoSerialize>(
    domain: &[u8],
    value: &T,
) -> Result<[u8; 32], ()> {
    let bytes = norito::encode_canonical(value).map_err(|_| ())?;
    Ok(digest_parts(domain, &[&bytes]))
}

use super::custody::VerifiedSignerCustodyV1;
const INTENT_DOMAIN: &[u8] = b"iroha.sorafs.signer.operation.intent.v1";
/// Ordinary service actions admitted by the operation boundary.
///
/// Terminal administrative transitions are deliberately not ordinary active-key operations.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "sorafs_manifest::signer::protocol::SignerOperationActionV1")]
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Decode,
    Encode,
    PartialOrd,
    Ord,
    iroha_schema::IntoSchema,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
)]
#[norito(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum SignerOperationActionV1 {
    /// One role-authorized payload signature and its audit/provenance/response.
    Sign,
    /// An authenticated qualification observation with its own audit entry.
    Qualify,
    /// An authenticated administrative status observation with its own audit entry.
    Status,
    /// Finalize an old-generation audit before activating an independently qualified successor.
    ActivateCustody,
    /// Finalize an old-generation audit before terminal revocation takes effect.
    RevokeCustody,
}

/// Exactly one ordered sub-signature within an aggregate reserved action.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "sorafs_manifest::signer::protocol::SignerKeyOperationPurposeV1")]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Decode, Encode)]
pub enum SignerKeyOperationPurposeV1 {
    /// Validated exact role-specific signing bytes.
    RolePayload,
    /// Canonical predecessor-bound audit-record signing bytes.
    AuditRecord,
    /// Canonical live provenance signing bytes, including independent custody evidence.
    Provenance,
    /// Canonical final response signing bytes.
    Response,
}

/// Independently expected audit predecessor or successor.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "sorafs_manifest::signer::protocol::SignerOperationAuditHeadV1")]
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Decode,
    Encode,
    PartialOrd,
    Ord,
    iroha_schema::IntoSchema,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
)]
#[norito(deny_unknown_fields)]
pub struct SignerOperationAuditHeadV1 {
    /// Monotonic audit record sequence; zero only before genesis.
    pub sequence: u64,
    /// Exact canonical audit record digest; zero only before genesis.
    pub digest: [u8; 32],
}
impl SignerOperationAuditHeadV1 {
    /// Canonical audit signing message, binding both digest and monotonic sequence.
    #[must_use]
    pub fn signing_message(&self) -> [u8; 32] {
        digest_parts(
            b"iroha.external-signer.audit-attestation.v1",
            &[&self.sequence.to_be_bytes(), &self.digest],
        )
    }
}

/// Exact service action admitted before any provider I/O.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "sorafs_manifest::signer::protocol::SignerOperationIntentV1")]
#[derive(
    Clone,
    Copy,
    PartialEq,
    Eq,
    Decode,
    Encode,
    PartialOrd,
    Ord,
    iroha_schema::IntoSchema,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
)]
#[norito(deny_unknown_fields)]
pub struct SignerOperationIntentV1 {
    /// Exact aggregate action, determining the required sub-signature sequence.
    pub action: SignerOperationActionV1,
    /// Nonzero operation id whose reservation remains durable even on failure.
    pub operation_id: [u8; 32],
    /// Digest of the validated canonical service request, including its expected public binding.
    pub request_digest: [u8; 32],
    /// Independently expected authoritative journal predecessor.
    pub previous_audit: SignerOperationAuditHeadV1,
}

/// Failure to commit a bounded, canonical signer operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SignerOperationDigestErrorV1 {
    /// The operation identity or original audit predecessor is incoherent.
    #[error("invalid signer operation coordinates")]
    InvalidCoordinates,
    /// The ordered signature collection exceeds its declared bounds or is empty.
    #[error("invalid signer operation signature bounds")]
    InvalidSignatureBounds,
    /// Canonical Norito encoding failed.
    #[error("signer operation canonical encoding failed")]
    Encoding,
}

impl SignerOperationIntentV1 {
    /// Canonical intent commitment; rejects inert or incoherent request coordinates.
    ///
    /// # Errors
    /// Returns an error for invalid coordinates or canonical encoding failure.
    pub fn digest(&self) -> Result<[u8; 32], SignerOperationDigestErrorV1> {
        if self.operation_id == [0; 32]
            || self.request_digest == [0; 32]
            || self.previous_audit.sequence == u64::MAX
            || (self.previous_audit.sequence == 0) != (self.previous_audit.digest == [0; 32])
        {
            return Err(SignerOperationDigestErrorV1::InvalidCoordinates);
        }
        digest_canonical(INTENT_DOMAIN, self).map_err(|_| SignerOperationDigestErrorV1::Encoding)
    }
}
impl fmt::Debug for SignerOperationIntentV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SignerOperationIntentV1")
            .field("action", &self.action)
            .finish_non_exhaustive()
    }
}

/// Public reservation coordinates returned only by the injected authoritative state source.
///
/// Possession of this value does not authorize signing: all provider requests are privately
/// constructed and the source must authenticate its exact ownership on every reserved observation.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "sorafs_manifest::signer::protocol::SignerOperationReservationV1")]
#[derive(
    Clone,
    Copy,
    PartialEq,
    Eq,
    Decode,
    Encode,
    PartialOrd,
    Ord,
    iroha_schema::IntoSchema,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
)]
#[norito(deny_unknown_fields)]
pub struct SignerOperationReservationV1 {
    /// Unique nonzero durable reservation id.
    pub reservation_id: [u8; 32],
    /// Positive monotonic fencing generation assigned by authoritative CAS.
    pub fence: u64,
    /// Exclusive expiry in the source's independently trusted Unix milliseconds.
    pub expires_at_unix_ms: u64,
}
impl fmt::Debug for SignerOperationReservationV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SignerOperationReservationV1")
            .field("fence", &self.fence)
            .finish_non_exhaustive()
    }
}

/// Public commitments prepared internally by the service before authoritative completion CAS.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "sorafs_manifest::signer::protocol::SignerOperationCommitmentV1")]
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Decode,
    Encode,
    PartialOrd,
    Ord,
    iroha_schema::IntoSchema,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
)]
#[norito(deny_unknown_fields)]
pub struct SignerOperationCommitmentV1 {
    /// The exact next immutable audit record, persisted before completion can be acknowledged.
    pub audit: SignerOperationAuditHeadV1,
    /// Canonical response digest; recovery must reproduce this exact response.
    pub response_digest: [u8; 32],
}

/// Original custody identity that every durable completion must retain and authenticate.
///
/// The complete record digest commits chain, network, role, key, opaque handle and key/policy
/// generations. The control-state digest additionally fences changes that preserve the same
/// record. These are public claims until compared with an independently verified observation.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "sorafs_manifest::signer::protocol::SignerOperationCustodyV1")]
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Decode,
    Encode,
    PartialOrd,
    Ord,
    iroha_schema::IntoSchema,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
)]
#[norito(deny_unknown_fields)]
pub struct SignerOperationCustodyV1 {
    /// Exact independently qualified record used by the original operation.
    pub record_digest: [u8; 32],
    /// Exact per-role finalized custody control state used by the original operation.
    pub control_state_digest: [u8; 32],
}
impl SignerOperationCustodyV1 {
    /// Bind a completion only to an independently verified custody observation.
    #[must_use]
    pub fn from_verified(custody: &VerifiedSignerCustodyV1) -> Self {
        Self {
            record_digest: custody.record_digest(),
            control_state_digest: custody.current_anchor().state_digest,
        }
    }
}
impl SignerOperationCommitmentV1 {
    /// Canonical signing message for the exact final response digest.
    #[must_use]
    pub fn response_signing_message(&self) -> [u8; 32] {
        digest_parts(
            b"iroha.external-signer.response-attestation.v1",
            &[&self.response_digest],
        )
    }
}

/// Maximum exact reviewed release-manifest payload, consistent with the release verifier.
pub const SIGNER_RELEASE_MANIFEST_MAX_BYTES_V1: usize = 1024 * 1024;

/// Exact released sub-signature, bound to its ordered semantic purpose and message digest.
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "sorafs_manifest::signer::protocol::SignerOperationSignatureV1")]
#[derive(Clone, PartialEq, Eq, Decode, Encode)]
pub struct SignerOperationSignatureV1 {
    /// Position-specific signing purpose.
    pub purpose: SignerKeyOperationPurposeV1,
    /// Domain-separated commitment to exact signed bytes.
    pub message_digest: [u8; 32],
    /// Canonical signature bytes; never private key material.
    pub signature: Vec<u8>,
}
impl fmt::Debug for SignerOperationSignatureV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SignerOperationSignatureV1")
            .field("purpose", &self.purpose)
            .finish_non_exhaustive()
    }
}

/// Commit exact signing bytes with the runtime operation domain.
#[must_use]
pub fn signer_operation_message_digest_v1(message: &[u8]) -> [u8; 32] {
    digest_parts(b"iroha.sorafs.signer.operation.message.v1", &[message])
}

/// Commit the exact ordered signatures using the runtime completion domain.
///
/// # Errors
/// Rejects empty/oversized signature collections or canonical serialization failures.
pub fn signer_operation_signatures_digest_v1(
    signatures: &[SignerOperationSignatureV1],
) -> Result<[u8; 32], SignerOperationDigestErrorV1> {
    if signatures.is_empty()
        || signatures.len() > 4
        || signatures
            .iter()
            .any(|signature| signature.signature.is_empty() || signature.signature.len() > 4096)
    {
        return Err(SignerOperationDigestErrorV1::InvalidSignatureBounds);
    }
    let manifest = signatures
        .iter()
        .map(|signature| {
            (
                signature.purpose,
                signature.message_digest,
                digest_parts(
                    b"iroha.sorafs.signer.operation.signature.v1",
                    &[signature.signature.as_slice()],
                ),
            )
        })
        .collect::<Vec<_>>();
    digest_canonical(b"iroha.sorafs.signer.operation.signatures.v1", &manifest)
        .map_err(|_| SignerOperationDigestErrorV1::Encoding)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intent_digest_rejects_incoherent_coordinates_without_relabeling_them() {
        let intent = SignerOperationIntentV1 {
            action: SignerOperationActionV1::Sign,
            operation_id: [1; 32],
            request_digest: [2; 32],
            previous_audit: SignerOperationAuditHeadV1 {
                sequence: 0,
                digest: [0; 32],
            },
        };
        let expected = intent.digest().expect("coherent first operation");
        let mut next = intent;
        next.previous_audit.sequence = 1;
        next.previous_audit.digest = [3; 32];
        assert_ne!(next.digest().unwrap(), expected);
        for changed in [
            SignerOperationIntentV1 {
                operation_id: [0; 32],
                ..intent
            },
            SignerOperationIntentV1 {
                request_digest: [0; 32],
                ..intent
            },
            SignerOperationIntentV1 {
                previous_audit: SignerOperationAuditHeadV1 {
                    sequence: 0,
                    digest: [1; 32],
                },
                ..intent
            },
            SignerOperationIntentV1 {
                previous_audit: SignerOperationAuditHeadV1 {
                    sequence: 1,
                    digest: [0; 32],
                },
                ..intent
            },
            SignerOperationIntentV1 {
                previous_audit: SignerOperationAuditHeadV1 {
                    sequence: u64::MAX,
                    digest: [1; 32],
                },
                ..intent
            },
        ] {
            assert_eq!(
                changed.digest(),
                Err(SignerOperationDigestErrorV1::InvalidCoordinates)
            );
        }
    }

    #[test]
    fn canonical_role_labels_domains_and_release_purpose_are_distinct() {
        let roles = [
            SignerRoleV1::ProofOutcome,
            SignerRoleV1::Repair,
            SignerRoleV1::Reserve,
            SignerRoleV1::Orderbook,
            SignerRoleV1::Promotion,
            SignerRoleV1::GovernanceDag,
            SignerRoleV1::PotrGateway,
            SignerRoleV1::PotrProvider,
            SignerRoleV1::BillingStatement,
            SignerRoleV1::EvidenceViewer,
            SignerRoleV1::StreamToken,
            SignerRoleV1::PopCredentials,
            SignerRoleV1::ReleaseManifest,
            SignerRoleV1::FinalPromotionProvenance,
            SignerRoleV1::FinalPromotionAccountTransaction,
        ];
        let mut domains = std::collections::BTreeSet::new();
        for role in roles {
            assert_eq!(role.as_str().parse::<SignerRoleV1>().unwrap(), role);
            assert_eq!(role.to_string(), role.as_str());
            assert!(domains.insert(role.domain()));
            let bytes = norito::encode_canonical(&role).unwrap();
            assert_eq!(
                norito::decode_canonical::<SignerRoleV1>(&bytes).unwrap(),
                role
            );
        }
        for invalid in [
            "ReleaseManifest",
            "release-manifest",
            "release_manifest ",
            "software",
            "",
        ] {
            assert!(invalid.parse::<SignerRoleV1>().is_err());
        }
        let release = SignerPurposeBindingV1::ReleaseManifest {
            deployment_id: "production-primary".into(),
        };
        assert!(release.validates_role(SignerRoleV1::ReleaseManifest));
        assert!(!release.validates_role(SignerRoleV1::Promotion));
        assert!(
            !SignerPurposeBindingV1::NativeOrPromotion
                .validates_role(SignerRoleV1::ReleaseManifest)
        );
        assert!(SignerRoleV1::ReleaseManifest.allows_algorithm(SignerKeyAlgorithmV1::Ed25519));
        assert!(!SignerRoleV1::ReleaseManifest.allows_algorithm(SignerKeyAlgorithmV1::MlDsa));
    }

    #[test]
    fn signatures_commit_exact_order_bytes_messages_and_enforce_input_bounds() {
        let signature = SignerOperationSignatureV1 {
            purpose: SignerKeyOperationPurposeV1::RolePayload,
            message_digest: [1; 32],
            signature: vec![2; 64],
        };
        let mut other = signature.clone();
        other.purpose = SignerKeyOperationPurposeV1::AuditRecord;
        let expected =
            signer_operation_signatures_digest_v1(&[signature.clone(), other.clone()]).unwrap();
        assert_ne!(
            signer_operation_signatures_digest_v1(&[other.clone(), signature.clone()]).unwrap(),
            expected
        );
        other.signature[0] ^= 1;
        assert_ne!(
            signer_operation_signatures_digest_v1(&[signature.clone(), other.clone()]).unwrap(),
            expected
        );
        assert_eq!(
            signer_operation_signatures_digest_v1(&[]),
            Err(SignerOperationDigestErrorV1::InvalidSignatureBounds)
        );
        assert!(signer_operation_signatures_digest_v1(&vec![signature.clone(); 5]).is_err());
        other.signature = vec![0; 4097];
        assert!(signer_operation_signatures_digest_v1(&[other]).is_err());
        assert_ne!(
            signer_operation_message_digest_v1(b"ab"),
            signer_operation_message_digest_v1(b"a\0b")
        );
    }
}

#[cfg(test)]
#[path = "protocol/stream_token_purpose_tests.rs"]
mod stream_token_purpose_tests;

#[cfg(test)]
include!("protocol/captured_owner_identity_tests.rs");

#[cfg(test)]
#[path = "protocol/final_promotion_purpose_tests.rs"]
mod final_promotion_purpose_tests;

#[cfg(test)]
#[path = "protocol/final_promotion_account_purpose_tests.rs"]
mod final_promotion_account_purpose_tests;

#[cfg(test)]
#[path = "protocol/production_identity_tests.rs"]
mod production_identity_tests;

#[cfg(test)]
mod musubi_purpose_tests {
    use super::*;
    use norito::core::{WireLayout, WireLayoutGuard};

    #[test]
    fn account_frames_use_the_exact_norito_byte_payload() {
        use norito::{DeserializePayload as _, SerializePayload as _};

        for raw in [Vec::new(), vec![0, 1, 255], vec![42; 8 * 1024]] {
            let frame = MusubiAccountFrameV1::from(raw.clone());
            assert_eq!(&*frame, raw.as_slice());
            assert_eq!(frame.encode(), raw.encode());
            for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
                let _guard = WireLayoutGuard::enter(layout);
                let (mut bytes, _) = norito::codec::encode_with_header_flags(&raw);
                let length = bytes.len();
                assert!(MusubiAccountFrameV1::decode_from_slice(&bytes[..length - 1]).is_err());
                bytes.push(0xff);
                let (decoded, used) = MusubiAccountFrameV1::decode_from_slice(&bytes).unwrap();
                assert_eq!(used, length);
                assert_eq!(decoded, frame);
            }
            assert_eq!(frame.encoded_len_hint(), raw.encoded_len_hint());
            assert_eq!(frame.encoded_len_exact(), raw.encoded_len_exact());
            let bytes = norito::core::to_bytes(&raw).unwrap();
            let view = norito::core::from_bytes::<Vec<u8>>(&bytes).unwrap();
            let archived = view.archived().cast();
            norito::core::with_payload_ctx(view.bytes(), || {
                assert_eq!(MusubiAccountFrameV1::deserialize(archived), frame);
                assert_eq!(
                    MusubiAccountFrameV1::try_deserialize(archived).unwrap(),
                    frame
                );
            });
            norito::core::with_payload_ctx(&view.bytes()[..0], || {
                assert!(MusubiAccountFrameV1::try_deserialize(archived).is_err());
            });
        }
    }

    #[test]
    fn musubi_purpose_keeps_exact_subject_and_policy_tuple() {
        let role = SignerRoleV1::MusubiProviderAttestation;
        assert_eq!(role.as_str().parse::<SignerRoleV1>().unwrap(), role);
        assert_ne!(role.domain(), SignerRoleV1::ProofOutcome.domain());
        assert!(role.allows_algorithm(SignerKeyAlgorithmV1::Ed25519));
        assert!(role.allows_algorithm(SignerKeyAlgorithmV1::MlDsa));
        let binding = SignerPurposeBindingV1::MusubiProviderAttestation {
            network_id: [1; 32],
            provider_id: [2; 32],
            provider_owner_account_id: vec![3; 32].into(),
            provider_owner_controller: vec![8; 40],
            completion_signer_account_id: vec![7; 32].into(),
            completion_signer_controller: vec![9; 40],
            policy_id: [4; 32],
            policy_revision: 2,
            predecessor_digest: Some([5; 32]),
            policy_digest: [6; 32],
        };
        assert!(binding.validates_role(role));
        assert!(!binding.validates_role(SignerRoleV1::ProofOutcome));
        let bytes = norito::encode_canonical(&binding).unwrap();
        assert_eq!(
            hex::encode(&bytes),
            concat!(
                "4e5254300000f3e897f0546ef4968ae5aee5c2d9b3a3008801000000000000226084a9d0bf759602",
                "0b000000200101010101010101010101010101010101010101010101010101010101010101200202",
                "02020202020202020202020202020202020202020202020202020202020228200000000000000003",
                "03030303030303030303030303030303030303030303030303030303030303302800000000000000",
                "08080808080808080808080808080808080808080808080808080808080808080808080808080808",
                "28200000000000000007070707070707070707070707070707070707070707070707070707070707",
                "07302800000000000000090909090909090909090909090909090909090909090909090909090909",
                "09090909090909090909200404040404040404040404040404040404040404040404040404040404",
                "04040408020000000000000042014001050105010501050105010501050105010501050105010501",
                "05010501050105010501050105010501050105010501050105010501050105010501050105010520",
                "0606060606060606060606060606060606060606060606060606060606060606",
            )
        );
        assert_eq!(
            norito::decode_canonical::<SignerPurposeBindingV1>(&bytes).unwrap(),
            binding
        );
        for index in 0..14 {
            let mut altered = binding.clone();
            let SignerPurposeBindingV1::MusubiProviderAttestation {
                network_id,
                provider_id,
                provider_owner_account_id,
                provider_owner_controller,
                completion_signer_account_id,
                completion_signer_controller,
                policy_id,
                policy_revision,
                predecessor_digest,
                policy_digest,
            } = &mut altered
            else {
                unreachable!()
            };
            match index {
                0 => *network_id = [0; 32],
                1 => *provider_id = [0; 32],
                2 => *provider_owner_account_id = MusubiAccountFrameV1::default(),
                3 => *policy_id = [0; 32],
                4 => *policy_revision = 1,
                5 => *predecessor_digest = None,
                6 => *policy_digest = [0; 32],
                7 => *completion_signer_account_id = MusubiAccountFrameV1::default(),
                8 => *completion_signer_account_id = vec![7; 8 * 1024 + 1].into(),
                9 => *provider_owner_account_id = vec![3; 8 * 1024 + 1].into(),
                10 => provider_owner_controller.clear(),
                11 => *provider_owner_controller = vec![8; 8 * 1024 + 1],
                12 => completion_signer_controller.clear(),
                _ => *completion_signer_controller = vec![9; 8 * 1024 + 1],
            }
            assert!(!altered.validates_role(role));
        }
    }

    #[test]
    fn musubi_purpose_carries_each_controller_after_its_account() {
        // Pin the V1 discriminant independently of the production variant order.
        // Each controller follows its account, with all four frames encoded as byte vectors.
        #[derive(Encode)]
        enum ExpectedLayout {
            #[codec(index = 11)]
            MusubiProviderAttestation {
                network_id: [u8; 32],
                provider_id: [u8; 32],
                provider_owner_account_id: Vec<u8>,
                provider_owner_controller: Vec<u8>,
                completion_signer_account_id: Vec<u8>,
                completion_signer_controller: Vec<u8>,
                policy_id: [u8; 32],
                policy_revision: u64,
                predecessor_digest: Option<[u8; 32]>,
                policy_digest: [u8; 32],
            },
        }
        let binding = SignerPurposeBindingV1::MusubiProviderAttestation {
            network_id: [1; 32],
            provider_id: [2; 32],
            provider_owner_account_id: vec![3; 32].into(),
            provider_owner_controller: vec![8; 40],
            completion_signer_account_id: vec![7; 32].into(),
            completion_signer_controller: vec![9; 40],
            policy_id: [4; 32],
            policy_revision: 1,
            predecessor_digest: None,
            policy_digest: [6; 32],
        };
        let expected = ExpectedLayout::MusubiProviderAttestation {
            network_id: [1; 32],
            provider_id: [2; 32],
            provider_owner_account_id: vec![3; 32],
            provider_owner_controller: vec![8; 40],
            completion_signer_account_id: vec![7; 32],
            completion_signer_controller: vec![9; 40],
            policy_id: [4; 32],
            policy_revision: 1,
            predecessor_digest: None,
            policy_digest: [6; 32],
        };
        let pinned = hex::decode(concat!(
            "0b000000200101010101010101010101010101010101010101010101010101010101010101200202",
            "02020202020202020202020202020202020202020202020202020202020228200000000000000003",
            "03030303030303030303030303030303030303030303030303030303030303302800000000000000",
            "08080808080808080808080808080808080808080808080808080808080808080808080808080808",
            "28200000000000000007070707070707070707070707070707070707070707070707070707070707",
            "07302800000000000000090909090909090909090909090909090909090909090909090909090909",
            "09090909090909090909200404040404040404040404040404040404040404040404040404040404",
            "04040408010000000000000001002006060606060606060606060606060606060606060606060606",
            "06060606060606",
        ))
        .unwrap();
        assert_eq!(binding.encode(), pinned);
        assert_eq!(
            SignerPurposeBindingV1::decode(&mut &pinned[..]).unwrap(),
            binding
        );
        for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
            let _guard = WireLayoutGuard::enter(layout);
            let encoded = norito::codec::encode_with_header_flags(&binding);
            assert_eq!(encoded, norito::codec::encode_with_header_flags(&expected));
            let (bytes, actual) = encoded;
            let _actual = norito::core::DecodeFlagsGuard::enter(actual);
            let (decoded, used) =
                norito::core::decode_field_canonical::<SignerPurposeBindingV1>(&bytes).unwrap();
            assert_eq!(used, bytes.len());
            assert_eq!(decoded, binding);
        }
        // The controllers are part of the canonical binding, so any custody binding,
        // enrollment or policy digest over it covers them.
        let mut other = binding.clone();
        let SignerPurposeBindingV1::MusubiProviderAttestation {
            completion_signer_controller,
            ..
        } = &mut other
        else {
            unreachable!()
        };
        completion_signer_controller[0] ^= 1;
        assert_ne!(
            norito::encode_canonical(&other).unwrap(),
            norito::encode_canonical(&binding).unwrap()
        );
    }
}
