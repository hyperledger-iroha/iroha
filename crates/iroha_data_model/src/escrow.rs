//! Generic asset escrow records and identifiers.

use core::num::{NonZeroU32, NonZeroU64};

use iroha_crypto::Hash;
use iroha_primitives::numeric::Quantity;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

use crate::{account::AccountId, asset::AssetDefinitionId, name::Name};

/// Domain-separation prefix for escrow ids derived from Kotodama escrow names.
pub const KOTODAMA_ESCROW_ID_PREFIX: &str = "kotodama-native-escrow:";

/// Domain separator used to bind an external 32-byte conditional-escrow evidence digest.
///
/// The trailing NUL is part of the stable v1 preimage and prevents this prefix from being
/// confused with a future textual suffix. The canonical ledger hash is
/// `Hash::new(domain_separator || raw_digest)`, never `Hash::prehashed(raw_digest)`.
pub const CONDITIONAL_ESCROW_EVIDENCE_DIGEST_DOMAIN_V1: &[u8] =
    b"iroha:conditional-escrow-evidence:v1\0";

/// Bind an arbitrary external 32-byte evidence digest to a domain-separated Iroha hash.
///
/// Hashing the complete digest preserves collision resistance for inputs that differ only in the
/// marker bit used internally by [`Hash`].
#[must_use]
pub fn hash_conditional_escrow_evidence_digest(raw_digest: &[u8; Hash::LENGTH]) -> Hash {
    Hash::new_from_chunks(&[CONDITIONAL_ESCROW_EVIDENCE_DIGEST_DOMAIN_V1, raw_digest])
}

/// Stable identifier for a native asset escrow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Decode, Encode, IntoSchema)]
#[repr(transparent)]
pub struct EscrowId(pub Hash);

#[cfg(feature = "json")]
impl norito::json::FastJsonWrite for EscrowId {
    fn write_json(&self, out: &mut String) {
        norito::json::FastJsonWrite::write_json(&self.0, out);
    }
}

#[cfg(feature = "json")]
impl norito::json::JsonDeserialize for EscrowId {
    fn json_deserialize(
        parser: &mut norito::json::Parser<'_>,
    ) -> Result<Self, norito::json::Error> {
        <Hash as norito::json::JsonDeserialize>::json_deserialize(parser).map(Self)
    }
}

impl EscrowId {
    /// Construct an escrow identifier from a hash.
    #[must_use]
    pub const fn new(hash: Hash) -> Self {
        Self(hash)
    }

    /// Return the inner hash.
    #[must_use]
    pub const fn as_hash(&self) -> &Hash {
        &self.0
    }

    /// Derive the native escrow id used by Kotodama escrow builtins.
    #[must_use]
    pub fn from_kotodama_name(name: &Name) -> Self {
        Self(Hash::new(format!("{KOTODAMA_ESCROW_ID_PREFIX}{name}")))
    }
}

/// Lifecycle state for a native asset escrow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Decode, Encode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
#[cfg_attr(feature = "json", norito(tag = "status", content = "value"))]
#[repr(u8)]
pub enum AssetEscrowStatus {
    /// Seller has locked funds, but no buyer has accepted the offer.
    Open,
    /// Buyer accepted the offer.
    Accepted,
    /// Buyer marked the off-chain payment as sent.
    PaymentSent,
    /// Buyer or seller opened a dispute for court moderation.
    Disputed,
    /// Seller released the escrow to the buyer.
    Released,
    /// Seller cancelled and refunded the escrow before payment was marked.
    Cancelled,
    /// Court resolved the disputed escrow.
    Resolved,
    /// Generic asset lock is active and may support partial drawdown.
    Locked,
    /// Generic asset lock has been fully drawn down.
    DrawnDown,
    /// Generic asset lock expired and refunded remaining custody.
    Expired,
}

/// Native asset escrow behavior family.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Decode, Encode, IntoSchema,
)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
#[cfg_attr(feature = "json", norito(tag = "kind", content = "value"))]
#[repr(u8)]
pub enum AssetEscrowKind {
    /// Seller/buyer escrow with acceptance, payment-sent, dispute, and release lifecycle.
    #[default]
    Marketplace,
    /// Generic conditional custody lock with optional release authority and expiry.
    Lock,
    /// Ordered, attestor-bound conditional custody that releases only when every predicate passes.
    Conditional,
}

/// Typed value supplied by an attestor for a conditional escrow predicate.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Decode, Encode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
#[cfg_attr(feature = "json", norito(tag = "kind", content = "value"))]
pub enum ConditionalEscrowValue {
    /// Boolean value, such as whether a ticket was presented.
    Bool(bool),
    /// Exact UTF-8 text, such as a processor model.
    Text(String),
    /// Non-negative numeric value, such as a delivery-day count.
    Quantity(Quantity),
}

/// Predicate evaluated by the ledger against a typed conditional-escrow attestation.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Decode, Encode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
#[cfg_attr(feature = "json", norito(tag = "kind", content = "value"))]
pub enum ConditionalEscrowPredicate {
    /// Require exact typed equality.
    Equals(ConditionalEscrowValue),
    /// Require a numeric value no greater than this bound.
    QuantityAtMost(Quantity),
}

/// Attestor-bound predicate in an ordered conditional-escrow release policy.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Decode, Encode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
pub struct ConditionalEscrowOracleCondition {
    /// Caller-selected canonical condition identifier.
    pub id: Name,
    /// Account exclusively authorized to attest this condition.
    pub attestor: AccountId,
    /// Predicate evaluated against the attested value.
    pub predicate: ConditionalEscrowPredicate,
    /// One-based attestation sequence. Every lower sequence must pass first.
    pub sequence: NonZeroU32,
}

/// Ledger-time window that bounds all attestations for one conditional escrow.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Decode, Encode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
pub struct ConditionalEscrowWithinCondition {
    /// Caller-selected canonical condition identifier.
    pub id: Name,
    /// Maximum duration from committed escrow creation time.
    pub duration_ms: NonZeroU64,
}

/// One immutable first-class condition in a conditional escrow.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Decode, Encode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
#[cfg_attr(feature = "json", norito(tag = "kind", content = "value"))]
pub enum ConditionalEscrowCondition {
    /// Attestor-signed predicate.
    Oracle(ConditionalEscrowOracleCondition),
    /// Ledger-time window applying to all oracle predicates.
    Within(ConditionalEscrowWithinCondition),
}

impl ConditionalEscrowCondition {
    /// Return the immutable condition identifier.
    #[must_use]
    pub const fn id(&self) -> &Name {
        match self {
            Self::Oracle(condition) => &condition.id,
            Self::Within(condition) => &condition.id,
        }
    }
}

/// Consensus-bound evidence for one satisfied oracle condition.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Decode, Encode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
pub struct ConditionalEscrowAttestation {
    /// Exact account that authorized the attestation transaction.
    pub attestor: AccountId,
    /// Typed value evaluated on-chain.
    pub value: ConditionalEscrowValue,
    /// Optional external evidence digest.
    pub evidence_hash: Option<Hash>,
    /// Committed ledger timestamp in milliseconds.
    pub committed_at_ms: u64,
}

/// Query-visible satisfaction state for one conditional-escrow condition.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Decode, Encode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
pub struct ConditionalEscrowConditionState {
    /// Immutable condition definition.
    pub condition: ConditionalEscrowCondition,
    /// Attestor evidence, present only after an oracle predicate passes.
    pub attestation: Option<ConditionalEscrowAttestation>,
    /// Ledger timestamp at which this condition became satisfied.
    pub satisfied_at_ms: Option<u64>,
}

/// Court resolution details for a disputed escrow.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Decode, Encode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
pub struct AssetEscrowResolution {
    /// Account that resolved the dispute.
    pub resolver: AccountId,
    /// Amount released to the buyer.
    pub buyer_amount: Quantity,
    /// Amount refunded to the seller.
    pub seller_amount: Quantity,
    /// Evidence or judgement hashes attached to the resolution.
    pub evidence_hashes: Vec<Hash>,
    /// Unix timestamp (milliseconds) when the resolution was recorded.
    pub resolved_at_ms: u64,
}

/// Ledger-managed numeric asset escrow.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Decode, Encode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
pub struct AssetEscrowRecord {
    /// Escrow identifier.
    pub id: EscrowId,
    /// Seller that funded the escrow.
    pub seller: AccountId,
    /// Buyer that accepted the offer, if any.
    #[cfg_attr(feature = "json", norito(skip_serializing_if = "Option::is_none"))]
    pub buyer: Option<AccountId>,
    /// Escrowed asset definition.
    pub asset_definition: AssetDefinitionId,
    /// Total amount held by the escrow.
    pub amount: Quantity,
    /// Deterministic protocol custody account holding the locked balance.
    pub custody: AccountId,
    /// Current lifecycle status.
    pub status: AssetEscrowStatus,
    /// Escrow behavior family.
    pub kind: AssetEscrowKind,
    /// Remaining amount still held in custody.
    pub remaining_amount: Quantity,
    /// Optional account required to draw down a generic lock.
    #[cfg_attr(feature = "json", norito(skip_serializing_if = "Option::is_none"))]
    pub release_authority: Option<AccountId>,
    /// Optional Unix timestamp (milliseconds) after which a generic lock may expire.
    #[cfg_attr(feature = "json", norito(skip_serializing_if = "Option::is_none"))]
    pub expires_at_ms: Option<u64>,
    /// Evidence hashes attached by the parties.
    pub evidence_hashes: Vec<Hash>,
    /// Immutable conditional release policy and its consensus satisfaction state.
    ///
    /// This is non-empty exactly when `kind` is [`AssetEscrowKind::Conditional`].
    pub conditions: Vec<ConditionalEscrowConditionState>,
    /// Unix timestamp (milliseconds) when the escrow was opened.
    pub created_at_ms: u64,
    /// Unix timestamp (milliseconds) when a buyer accepted.
    #[cfg_attr(feature = "json", norito(skip_serializing_if = "Option::is_none"))]
    pub accepted_at_ms: Option<u64>,
    /// Unix timestamp (milliseconds) when the buyer marked payment as sent.
    #[cfg_attr(feature = "json", norito(skip_serializing_if = "Option::is_none"))]
    pub payment_sent_at_ms: Option<u64>,
    /// Unix timestamp (milliseconds) when a dispute was opened.
    #[cfg_attr(feature = "json", norito(skip_serializing_if = "Option::is_none"))]
    pub disputed_at_ms: Option<u64>,
    /// Unix timestamp (milliseconds) when the escrow closed.
    #[cfg_attr(feature = "json", norito(skip_serializing_if = "Option::is_none"))]
    pub closed_at_ms: Option<u64>,
    /// Optional court resolution details for resolved disputed escrows.
    #[cfg_attr(feature = "json", norito(skip_serializing_if = "Option::is_none"))]
    pub resolution: Option<AssetEscrowResolution>,
}

/// Proof-linked shielded movement recorded by an anonymous asset escrow.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Decode, Encode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
pub struct AnonymousAssetEscrowProofRecord {
    /// Nullifiers consumed by the shielded transfer proof.
    #[cfg_attr(
        feature = "json",
        norito(with = "crate::json_helpers::fixed_bytes::vec")
    )]
    pub nullifiers: Vec<[u8; 32]>,
    /// Output note commitments appended by the shielded transfer proof.
    #[cfg_attr(
        feature = "json",
        norito(with = "crate::json_helpers::fixed_bytes::vec")
    )]
    pub output_commitments: Vec<[u8; 32]>,
    /// Hash of the verified proof bytes for on-chain auditability.
    #[cfg_attr(feature = "json", norito(with = "crate::json_helpers::fixed_bytes"))]
    pub proof_hash: [u8; 32],
    /// Optional hash of the pointer-ABI verification envelope.
    #[cfg_attr(
        feature = "json",
        norito(with = "crate::json_helpers::fixed_bytes::option")
    )]
    pub envelope_hash: Option<[u8; 32]>,
    /// Recent shielded Merkle root used during proof construction.
    #[cfg_attr(
        feature = "json",
        norito(with = "crate::json_helpers::fixed_bytes::option")
    )]
    pub root_hint: Option<[u8; 32]>,
    /// Unix timestamp (milliseconds) when the proof-backed movement was recorded.
    pub recorded_at_ms: u64,
}

/// Court resolution details for a disputed anonymous asset escrow.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Decode, Encode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
pub struct AnonymousAssetEscrowResolution {
    /// Account that resolved the dispute.
    pub resolver: AccountId,
    /// Output commitments labelled for the accepted buyer.
    #[cfg_attr(
        feature = "json",
        norito(with = "crate::json_helpers::fixed_bytes::vec")
    )]
    pub buyer_output_commitments: Vec<[u8; 32]>,
    /// Output commitments labelled for the seller.
    #[cfg_attr(
        feature = "json",
        norito(with = "crate::json_helpers::fixed_bytes::vec")
    )]
    pub seller_output_commitments: Vec<[u8; 32]>,
    /// Proof-linked shielded movement that spent the escrow note.
    pub proof: AnonymousAssetEscrowProofRecord,
    /// Evidence or judgement hashes attached to the resolution.
    pub evidence_hashes: Vec<Hash>,
    /// Unix timestamp (milliseconds) when the resolution was recorded.
    pub resolved_at_ms: u64,
}

/// Ledger-managed anonymous asset escrow backed by shielded nullifiers and commitments.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Decode, Encode, IntoSchema)]
#[cfg_attr(
    feature = "json",
    derive(crate::DeriveJsonSerialize, crate::DeriveJsonDeserialize)
)]
pub struct AnonymousAssetEscrowRecord {
    /// Escrow identifier.
    pub id: EscrowId,
    /// Seller that opened the escrow and supplied the funding proof.
    pub seller: AccountId,
    /// Buyer that accepted the offer, if any.
    #[cfg_attr(feature = "json", norito(skip_serializing_if = "Option::is_none"))]
    pub buyer: Option<AccountId>,
    /// Shielded asset definition.
    pub asset_definition: AssetDefinitionId,
    /// Escrow note commitment appended when the escrow was opened.
    #[cfg_attr(feature = "json", norito(with = "crate::json_helpers::fixed_bytes"))]
    pub escrow_commitment: [u8; 32],
    /// Current lifecycle status.
    pub status: AssetEscrowStatus,
    /// Evidence hashes attached by the parties.
    pub evidence_hashes: Vec<Hash>,
    /// Proof-linked movement that funded the escrow commitment.
    pub opening: AnonymousAssetEscrowProofRecord,
    /// Proof-linked movement that released the escrow to the buyer, if closed that way.
    #[cfg_attr(feature = "json", norito(skip_serializing_if = "Option::is_none"))]
    pub release: Option<AnonymousAssetEscrowProofRecord>,
    /// Proof-linked movement that cancelled the escrow back to the seller, if closed that way.
    #[cfg_attr(feature = "json", norito(skip_serializing_if = "Option::is_none"))]
    pub cancellation: Option<AnonymousAssetEscrowProofRecord>,
    /// Unix timestamp (milliseconds) when the escrow was opened.
    pub created_at_ms: u64,
    /// Unix timestamp (milliseconds) when a buyer accepted.
    #[cfg_attr(feature = "json", norito(skip_serializing_if = "Option::is_none"))]
    pub accepted_at_ms: Option<u64>,
    /// Unix timestamp (milliseconds) when the buyer marked payment as sent.
    #[cfg_attr(feature = "json", norito(skip_serializing_if = "Option::is_none"))]
    pub payment_sent_at_ms: Option<u64>,
    /// Unix timestamp (milliseconds) when a dispute was opened.
    #[cfg_attr(feature = "json", norito(skip_serializing_if = "Option::is_none"))]
    pub disputed_at_ms: Option<u64>,
    /// Unix timestamp (milliseconds) when the escrow closed.
    #[cfg_attr(feature = "json", norito(skip_serializing_if = "Option::is_none"))]
    pub closed_at_ms: Option<u64>,
    /// Optional court resolution details for resolved disputed escrows.
    #[cfg_attr(feature = "json", norito(skip_serializing_if = "Option::is_none"))]
    pub resolution: Option<AnonymousAssetEscrowResolution>,
}

/// Prelude exports for native escrow records.
pub mod prelude {
    pub use super::{
        AnonymousAssetEscrowProofRecord, AnonymousAssetEscrowRecord,
        AnonymousAssetEscrowResolution, AssetEscrowKind, AssetEscrowRecord, AssetEscrowResolution,
        AssetEscrowStatus, CONDITIONAL_ESCROW_EVIDENCE_DIGEST_DOMAIN_V1,
        ConditionalEscrowAttestation, ConditionalEscrowCondition, ConditionalEscrowConditionState,
        ConditionalEscrowOracleCondition, ConditionalEscrowPredicate, ConditionalEscrowValue,
        ConditionalEscrowWithinCondition, EscrowId, KOTODAMA_ESCROW_ID_PREFIX,
        hash_conditional_escrow_evidence_digest,
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_primitives::numeric::Numeric;
    use norito::codec::{Decode, Encode};

    #[derive(Encode)]
    struct ForgedAssetEscrowRecord {
        id: EscrowId,
        seller: AccountId,
        buyer: Option<AccountId>,
        asset_definition: AssetDefinitionId,
        amount: Numeric,
        custody: AccountId,
        status: AssetEscrowStatus,
        kind: AssetEscrowKind,
        remaining_amount: Numeric,
        release_authority: Option<AccountId>,
        expires_at_ms: Option<u64>,
        evidence_hashes: Vec<Hash>,
        conditions: Vec<ConditionalEscrowConditionState>,
        created_at_ms: u64,
        accepted_at_ms: Option<u64>,
        payment_sent_at_ms: Option<u64>,
        disputed_at_ms: Option<u64>,
        closed_at_ms: Option<u64>,
        resolution: Option<AssetEscrowResolution>,
    }

    fn checked_seed_keypair(seed: u8) -> KeyPair {
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
            .expect("derive checked escrow fixture keypair")
    }

    #[test]
    fn conditional_evidence_digest_binding_is_domain_separated_and_not_marker_lossy() {
        let mut even_lsb = [0x11; Hash::LENGTH];
        even_lsb[Hash::LENGTH - 1] = 0x10;
        let mut odd_lsb = even_lsb;
        odd_lsb[Hash::LENGTH - 1] = 0x11;

        assert_eq!(
            Hash::prehashed(even_lsb),
            Hash::prehashed(odd_lsb),
            "the generic prehashed constructor is intentionally marker-normalizing"
        );
        assert_ne!(
            hash_conditional_escrow_evidence_digest(&even_lsb),
            hash_conditional_escrow_evidence_digest(&odd_lsb),
            "conditional evidence binding must not inherit the marker-bit collision"
        );
        assert_eq!(
            hex::encode(hash_conditional_escrow_evidence_digest(&even_lsb).as_ref()),
            "0afe2cfb1c72f6a1047cbef6aa96664a3b7398f2e10d1fcd6ae1a387fa4a3c13"
        );
        assert_eq!(
            hex::encode(hash_conditional_escrow_evidence_digest(&odd_lsb).as_ref()),
            "fe4bba8076beddbfb0edbae6cbfcb65b53bca24e794bc16428438fd924ffe0e1"
        );
        assert_eq!(
            hash_conditional_escrow_evidence_digest(&even_lsb),
            Hash::new_from_chunks(&[b"iroha:conditional-escrow-evidence:v1\0", &even_lsb,])
        );
    }

    #[test]
    fn asset_escrow_record_roundtrips_norito() {
        let seller_keypair = checked_seed_keypair(0x51);
        let buyer_keypair = checked_seed_keypair(0x52);
        let seller = AccountId::new(seller_keypair.public_key().clone());
        let buyer = AccountId::new(buyer_keypair.public_key().clone());
        let asset_definition: AssetDefinitionId =
            "61CtjvNd9T3THAR65GsMVHr82Bjc".parse().expect("asset id");
        let id = EscrowId::new(Hash::new("escrow-roundtrip"));
        let record = AssetEscrowRecord {
            id,
            seller: seller.clone(),
            buyer: Some(buyer.clone()),
            asset_definition,
            amount: Quantity::from(42_u32),
            custody: seller,
            status: AssetEscrowStatus::PaymentSent,
            kind: AssetEscrowKind::Marketplace,
            remaining_amount: Quantity::from(42_u32),
            release_authority: None,
            expires_at_ms: None,
            evidence_hashes: vec![Hash::new("evidence")],
            conditions: Vec::new(),
            created_at_ms: 1,
            accepted_at_ms: Some(2),
            payment_sent_at_ms: Some(3),
            disputed_at_ms: None,
            closed_at_ms: None,
            resolution: None,
        };

        let bytes = norito::to_bytes(&record).expect("encode");
        let decoded: AssetEscrowRecord = norito::decode_from_bytes(&bytes).expect("decode");
        assert_eq!(decoded, record);
        assert_eq!(decoded.buyer, Some(buyer));
    }

    #[cfg(feature = "json")]
    #[test]
    fn conditional_asset_escrow_record_has_canonical_query_json_shape() {
        let seller = AccountId::new(checked_seed_keypair(0x71).public_key().clone());
        let buyer = AccountId::new(checked_seed_keypair(0x72).public_key().clone());
        let oracle = AccountId::new(checked_seed_keypair(0x73).public_key().clone());
        let asset_definition: AssetDefinitionId =
            "61CtjvNd9T3THAR65GsMVHr82Bjc".parse().expect("asset id");
        let record = AssetEscrowRecord {
            id: EscrowId::new(Hash::new("conditional-json-shape")),
            seller: seller.clone(),
            buyer: Some(buyer),
            asset_definition,
            amount: Quantity::from(42_u32),
            custody: seller,
            status: AssetEscrowStatus::Locked,
            kind: AssetEscrowKind::Conditional,
            remaining_amount: Quantity::from(42_u32),
            release_authority: None,
            expires_at_ms: Some(9_000),
            evidence_hashes: vec![Hash::new("opening-evidence")],
            conditions: vec![
                ConditionalEscrowConditionState {
                    condition: ConditionalEscrowCondition::Oracle(
                        ConditionalEscrowOracleCondition {
                            id: "delivery".parse().expect("condition id"),
                            attestor: oracle.clone(),
                            predicate: ConditionalEscrowPredicate::Equals(
                                ConditionalEscrowValue::Bool(true),
                            ),
                            sequence: NonZeroU32::new(1).expect("sequence"),
                        },
                    ),
                    attestation: Some(ConditionalEscrowAttestation {
                        attestor: oracle,
                        value: ConditionalEscrowValue::Bool(true),
                        evidence_hash: Some(Hash::new("delivery-evidence")),
                        committed_at_ms: 2_000,
                    }),
                    satisfied_at_ms: Some(2_000),
                },
                ConditionalEscrowConditionState {
                    condition: ConditionalEscrowCondition::Within(
                        ConditionalEscrowWithinCondition {
                            id: "window".parse().expect("condition id"),
                            duration_ms: NonZeroU64::new(8_000).expect("duration"),
                        },
                    ),
                    attestation: None,
                    satisfied_at_ms: None,
                },
            ],
            created_at_ms: 1_000,
            accepted_at_ms: None,
            payment_sent_at_ms: None,
            disputed_at_ms: None,
            closed_at_ms: None,
            resolution: None,
        };

        let json = norito::json::to_string_pretty(&record).expect("serialize conditional record");
        println!("{json}");
        let decoded: AssetEscrowRecord =
            norito::json::from_str(&json).expect("decode canonical conditional record JSON");
        assert_eq!(decoded, record);
    }

    #[test]
    fn negative_numeric_payload_cannot_decode_as_durable_asset_escrow_quantity() {
        let seller = AccountId::new(checked_seed_keypair(0x53).public_key().clone());
        let asset_definition: AssetDefinitionId =
            "61CtjvNd9T3THAR65GsMVHr82Bjc".parse().expect("asset id");
        let forged = ForgedAssetEscrowRecord {
            id: EscrowId::new(Hash::new("negative-escrow")),
            seller: seller.clone(),
            buyer: None,
            asset_definition,
            amount: Numeric::new(-1_i32, 0),
            custody: seller,
            status: AssetEscrowStatus::Open,
            kind: AssetEscrowKind::Marketplace,
            remaining_amount: Numeric::zero(),
            release_authority: None,
            expires_at_ms: None,
            evidence_hashes: Vec::new(),
            conditions: Vec::new(),
            created_at_ms: 1,
            accepted_at_ms: None,
            payment_sent_at_ms: None,
            disputed_at_ms: None,
            closed_at_ms: None,
            resolution: None,
        };
        let encoded = forged.encode();

        assert!(
            AssetEscrowRecord::decode(&mut encoded.as_slice()).is_err(),
            "a negative signed payload must not decode as a durable escrow quantity"
        );
    }

    #[test]
    fn kotodama_escrow_id_derivation_is_stable() {
        let name: Name = "aitai_offer".parse().expect("valid name");
        assert_eq!(
            EscrowId::from_kotodama_name(&name),
            EscrowId::new(Hash::new("kotodama-native-escrow:aitai_offer"))
        );
    }

    #[cfg(feature = "json")]
    #[test]
    fn escrow_id_json_is_a_canonical_hash_literal() {
        let id = EscrowId::new(Hash::new("escrow-json"));
        let expected =
            norito::json::to_json(id.as_hash()).expect("serialize canonical escrow hash");
        let encoded = norito::json::to_json(&id).expect("serialize escrow id");
        assert_eq!(encoded, expected);
        assert_eq!(
            norito::json::from_str::<EscrowId>(&encoded).expect("deserialize escrow id"),
            id
        );
        assert!(
            norito::json::from_str::<EscrowId>(&format!("[{encoded}]")).is_err(),
            "the retired tuple-shaped EscrowId JSON must be rejected"
        );
    }

    #[test]
    fn anonymous_asset_escrow_record_roundtrips_norito() {
        let seller_keypair = checked_seed_keypair(0x61);
        let buyer_keypair = checked_seed_keypair(0x62);
        let seller = AccountId::new(seller_keypair.public_key().clone());
        let buyer = AccountId::new(buyer_keypair.public_key().clone());
        let asset_definition: AssetDefinitionId =
            "61CtjvNd9T3THAR65GsMVHr82Bjc".parse().expect("asset id");
        let proof = AnonymousAssetEscrowProofRecord {
            nullifiers: vec![[0x11; 32]],
            output_commitments: vec![[0x22; 32]],
            proof_hash: [0x33; 32],
            envelope_hash: Some([0x44; 32]),
            root_hint: Some([0x55; 32]),
            recorded_at_ms: 10,
        };
        let record = AnonymousAssetEscrowRecord {
            id: EscrowId::new(Hash::new("anon-escrow-roundtrip")),
            seller,
            buyer: Some(buyer.clone()),
            asset_definition,
            escrow_commitment: [0x22; 32],
            status: AssetEscrowStatus::PaymentSent,
            evidence_hashes: vec![Hash::new("anon-evidence")],
            opening: proof,
            release: None,
            cancellation: None,
            created_at_ms: 10,
            accepted_at_ms: Some(11),
            payment_sent_at_ms: Some(12),
            disputed_at_ms: None,
            closed_at_ms: None,
            resolution: None,
        };

        let bytes = norito::to_bytes(&record).expect("encode");
        let decoded: AnonymousAssetEscrowRecord =
            norito::decode_from_bytes(&bytes).expect("decode");
        assert_eq!(decoded, record);
        assert_eq!(decoded.buyer, Some(buyer));
    }
}
