//! Priced private settlement ("private swap") wire types.
//!
//! A priced private settlement is a payment-versus-payment between two governed
//! private-note pools at the price of a single-LP swap pool
//! (`specs/private_swap.md`). It is a NEW definition family beside
//! `AtomicPrivateSettlementV1`: it reuses the ordinary leg statement, delta,
//! route, fee intent and committee roster records with their existing layouts,
//! and defines its own intent, manifest, phase body, Prepare barrier, receipt
//! and release records under separate nominal identities and hash domains.
//!
//! Identities (`SWAP_LEDGER_DESIGN.md` §1):
//!
//! - the ledger hash `H(d, x)` is
//!   `Hash::new_from_chunks(&[d, &u64_le(len(b)), &b])` with `b` the canonical
//!   Norito frame of `x`;
//! - the pool identifier, configuration digest, order commitment, book root and
//!   proof digest are raw SHA-256 values. They are kept in distinct newtypes
//!   that preserve all 256 bits; `iroha_crypto::Hash` would set the low bit of
//!   the last byte.
//!
//! Nothing in this module carries an amount, a party, an asset identifier or a
//! note opening.

mod certificates;
mod intent;
mod validation;

pub use certificates::*;
pub use intent::*;
pub use validation::*;

use super::{
    PrivateSettlementRouteV1, decode_private_settlement_storage_key_v1,
    encode_private_settlement_storage_key_v1, encode_private_settlement_storage_key_v1_to,
};
use crate::{NetworkId, account::AccountId, privacy::PrivacyPoolIdV1};
use iroha_crypto::Hash;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};
use sha2::{Digest as _, Sha256};

/// Priced private-settlement wire version.
pub const PRICED_PRIVATE_SETTLEMENT_VERSION_V1: u8 = 1;
/// Exact number of legs of one priced private settlement.
pub const PRICED_PRIVATE_SETTLEMENT_LEGS_V1: usize = 2;
/// Swap protocol identifier carried by the ledger swap statement.
pub const PRIVATE_SWAP_PROTOCOL_V1: u8 = 1;
/// Proof profile identifier carried by the ledger swap statement.
pub const PRIVATE_SWAP_PROFILE_APX1: [u8; 4] = *b"APX1";
/// Only book depth admitted by the first selected profile (64 bins).
pub const PRIVATE_SWAP_DEPTH_V1: u8 = 6;
/// Number of bins of the first selected profile.
pub const PRIVATE_SWAP_BIN_COUNT_V1: u32 = 1 << PRIVATE_SWAP_DEPTH_V1;
/// Largest visit bound a pool configuration may declare.
pub const PRIVATE_SWAP_MAX_VISITS_V1: u8 = 4;
/// Largest asset scale a pool configuration may declare.
pub const PRIVATE_SWAP_MAX_SCALE_V1: u8 = 28;
/// Fee denominator; a configured fee is strictly below it.
pub const PRIVATE_SWAP_FEE_PIPS_DENOMINATOR_V1: u32 = 1_000_000;
/// Largest bin step in pips.
pub const PRIVATE_SWAP_MAX_BIN_STEP_V1: u32 = 100_000;
/// Largest absolute bin identifier of any rank.
pub const PRIVATE_SWAP_MAX_ABS_BIN_ID_V1: i32 = 200_000;
/// Shared note-resource locks one priced leg holds: two nullifiers, three
/// outputs and three recipients. No lock covers the note-pool head: a leg
/// anchors at a retained root and finalization appends to the current head.
pub const PRICED_SETTLEMENT_RESOURCE_LOCKS_PER_LEG_V1: usize = 8;
/// Shared note-resource locks one registered priced bundle holds.
pub const PRICED_SETTLEMENT_RESOURCE_LOCKS_V1: usize =
    PRICED_PRIVATE_SETTLEMENT_LEGS_V1 * PRICED_SETTLEMENT_RESOURCE_LOCKS_PER_LEG_V1;
/// Upper bound of the canonical priced Prepare barrier, receipt and release.
pub const PRICED_SETTLEMENT_MAX_RECORD_BYTES_V1: usize =
    super::PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1;
/// Canonical signed-transaction frame available to every continuation of a
/// registered priced bundle (one Commit certificate, or one release request).
pub const PRICED_SETTLEMENT_MAX_CONTINUATION_TRANSACTION_BYTES_V1: u64 = 64 * 1024;
/// Initial ceiling of the swap proof wire, including required padding.
pub const PRIVATE_SWAP_MAX_PROOF_BYTES_V1: usize = 8 * 1024 * 1024;

const POOL_ID_DOMAIN_V1: &[u8] = b"iroha:private-swap:pool-id:v1";
const CONFIG_DIGEST_DOMAIN_V1: &[u8] = b"iroha:private-swap:config:v1";
const ORDER_COMMITMENT_DOMAIN_V1: &[u8] = b"iroha:private-swap:order:v1";
const LADDER_RULE_ID_V1: &[u8] = b"LadderV1";
const APX_PROOF_DIGEST_DOMAIN_V1: &[u8] = b"iroha:nexus:priced-private-settlement:apx-proof:v1\0";

/// Structural validation failures of priced private-settlement records.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PrivateSwapValidationErrorV1 {
    /// An unsupported wire version was supplied.
    #[error("unsupported priced private settlement version {actual}")]
    UnsupportedVersion {
        /// Actual version.
        actual: u8,
    },
    /// A value could not be canonically encoded.
    #[error("priced private settlement record cannot be canonically encoded")]
    CanonicalEncoding,
    /// A canonical record exceeds its byte bound.
    #[error("priced private settlement record exceeds its canonical byte bound")]
    TooLarge,
    /// A pool configuration is outside the first selected profile.
    #[error("private swap pool configuration is invalid")]
    InvalidPoolConfig,
    /// A pool head is outside its configuration or carries a reserved root.
    #[error("private swap pool head is invalid")]
    InvalidPoolHead,
    /// The swap term of an intent is malformed.
    #[error("private swap term is invalid")]
    InvalidSwapTerm,
    /// A priced settlement has exactly two legs.
    #[error("priced private settlement has {count} legs; exactly two are required")]
    LegCount {
        /// Actual leg count.
        count: usize,
    },
    /// The embedded ordinary intent material violates the ordinary rules.
    #[error("priced settlement ordinary intent material is invalid: {0}")]
    OrdinaryIntent(super::PrivateSettlementValidationError),
    /// The intent's bundle identifier differs from its recomputed value.
    #[error("priced settlement bundle identifier does not match its material")]
    BundleIdMismatch,
    /// The ledger swap statement disagrees with the intent or its own bounds.
    #[error("ledger swap statement is invalid")]
    InvalidSwapStatement,
    /// The priced manifest is malformed or disagrees with its intent.
    #[error("priced settlement manifest is invalid")]
    InvalidManifest,
    /// The authority catalog is malformed for the two priced routes.
    #[error("priced settlement authority catalog is invalid")]
    InvalidAuthorityCatalog,
    /// A phase vote has a malformed shape.
    #[error("priced settlement phase vote is invalid")]
    InvalidPhaseVote,
    /// A phase certificate has a malformed shape or an unexpected body.
    #[error("priced settlement phase certificate is invalid")]
    InvalidPhaseCertificate,
    /// The Prepare barrier is incomplete, misaligned or mis-digested.
    #[error("priced settlement Prepare barrier is invalid")]
    InvalidPrepareBarrier,
    /// A recorded Commit certificate or its position is invalid.
    #[error("priced settlement Commit record is invalid")]
    InvalidCommitRecord,
    /// A terminal receipt is malformed.
    #[error("priced settlement receipt is invalid")]
    InvalidReceipt,
    /// A terminal release is malformed.
    #[error("priced settlement release is invalid")]
    InvalidRelease,
    /// A live registration row is malformed.
    #[error("priced settlement registration is invalid")]
    InvalidRegistration,
}

fn hash_is_zero(hash: &Hash) -> bool {
    *hash == Hash::prehashed([0; Hash::LENGTH])
}

/// The ledger hash `H(domain, value)` of this family.
///
/// It is `Hash::new_from_chunks(&[domain, &u64_le(len(b)), &b])` where `b` is
/// the canonical Norito frame of `value`, the convention of the ordinary
/// settlement helper.
pub(crate) fn priced_canonical_hash<T: norito::NoritoSerialize>(
    domain: &[u8],
    value: &T,
) -> Result<Hash, norito::Error> {
    let encoded = norito::encode_canonical(value)?;
    let encoded_len = u64::try_from(encoded.len())
        .map_err(|_| norito::Error::Io(std::io::Error::other("canonical payload is too large")))?;
    Ok(Hash::new_from_chunks(&[
        domain,
        &encoded_len.to_le_bytes(),
        encoded.as_slice(),
    ]))
}

/// Length-framed signature preimage `domain || u64_le(n) || canonical(body)`.
pub(crate) fn priced_signature_preimage<T: norito::NoritoSerialize>(
    domain: &[u8],
    body: &T,
) -> Result<Vec<u8>, norito::Error> {
    let encoded = norito::encode_canonical(body)?;
    let encoded_len = u64::try_from(encoded.len())
        .map_err(|_| norito::Error::Io(std::io::Error::other("signed body is too large")))?;
    let mut preimage = Vec::with_capacity(domain.len() + 8 + encoded.len());
    preimage.extend_from_slice(domain);
    preimage.extend_from_slice(&encoded_len.to_le_bytes());
    preimage.extend_from_slice(&encoded);
    Ok(preimage)
}

/// JSON codec of a fixed two-element array.
///
/// Norito's general JSON array implementation is byte-specific. The binary
/// and Rust representations stay fixed at two, and a different JSON arity is
/// refused before any item is parsed.
pub(crate) mod two_items_json {
    use norito::json::{
        BoundedJsonError, Error, JsonDeserialize, JsonSerialize, JsonWriteSink, Parser,
    };

    pub(crate) fn serialize<T: JsonSerialize>(values: &[T; 2], out: &mut String) {
        out.push('[');
        for (index, value) in values.iter().enumerate() {
            if index != 0 {
                out.push(',');
            }
            value.json_serialize(out);
        }
        out.push(']');
    }

    pub(crate) fn serialize_bounded<T: JsonSerialize>(
        values: &[T; 2],
        out: &mut dyn JsonWriteSink,
    ) -> Result<(), BoundedJsonError> {
        out.begin_container()?;
        let result = (|| {
            out.push('[')?;
            for (index, value) in values.iter().enumerate() {
                if index != 0 {
                    out.push(',')?;
                }
                value.json_serialize_to(out)?;
            }
            out.push(']')
        })();
        out.end_container();
        result
    }

    pub(crate) fn deserialize<T: JsonDeserialize>(
        parser: &mut Parser<'_>,
    ) -> Result<[T; 2], Error> {
        let (items, _) = parser.parse_array_with(
            |count| {
                if count != 2 {
                    return Err(Error::Message(
                        "a priced settlement record requires exactly two items".into(),
                    ));
                }
                Ok(([None, None], 0usize))
            },
            T::json_deserialize,
            |(items, index), item| {
                if let Some(slot) = items.get_mut(*index) {
                    *slot = Some(item);
                }
                *index += 1;
            },
        )?;
        let [first, second] = items;
        let missing = || Error::Message("a priced settlement item is missing".into());
        Ok([first.ok_or_else(missing)?, second.ok_or_else(missing)?])
    }
}

macro_rules! swap_raw_digest {
    ($(#[$meta:meta])* $name:ident, $len:literal, $schema_name:literal) => {
        $(#[$meta])*
        #[derive(
            Clone,
            Copy,
            Debug,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            Decode,
            Encode,
            IntoSchema,
            norito::NoritoSchema,
        )]
        #[norito_schema(name = $schema_name)]
        #[repr(transparent)]
        pub struct $name(
            /// The exact digest bytes; every bit is significant.
            pub [u8; $len],
        );
        impl $name {
            /// Wrap the exact digest bytes.
            #[must_use]
            pub const fn new(bytes: [u8; $len]) -> Self {
                Self(bytes)
            }
            /// Borrow the exact digest bytes.
            #[must_use]
            pub const fn as_bytes(&self) -> &[u8; $len] {
                &self.0
            }
            /// Return the exact digest bytes.
            #[must_use]
            pub const fn into_bytes(self) -> [u8; $len] {
                self.0
            }
            /// Whether every byte is zero, the reserved value.
            #[must_use]
            pub fn is_zero(&self) -> bool {
                self.0.iter().all(|byte| *byte == 0)
            }
        }
        impl norito::json::JsonSerialize for $name {
            fn json_serialize(&self, out: &mut String) {
                crate::json_helpers::fixed_bytes_hex::serialize(&self.0, out);
            }
            fn json_serialize_to(
                &self,
                out: &mut dyn norito::json::JsonWriteSink,
            ) -> Result<(), norito::json::BoundedJsonError> {
                crate::json_helpers::fixed_bytes_hex::serialize_bounded(&self.0, out)
            }
        }
        impl norito::json::JsonDeserialize for $name {
            fn json_deserialize(
                parser: &mut norito::json::Parser<'_>,
            ) -> Result<Self, norito::json::Error> {
                crate::json_helpers::fixed_bytes_hex::deserialize(parser).map(Self)
            }
        }
    };
}

swap_raw_digest!(
    /// Opaque identifier of one single-LP swap pool: a raw SHA-256 value.
    SwapPoolIdV1,
    32,
    "iroha_data_model::nexus::private_swap::SwapPoolIdV1"
);
swap_raw_digest!(
    /// Root of one committed swap book: a raw SHA-256 value, never a note-pool root.
    SwapBookRootV1,
    32,
    "iroha_data_model::nexus::private_swap::SwapBookRootV1"
);
swap_raw_digest!(
    /// Digest of one complete pool configuration: a raw SHA-256 value.
    SwapConfigDigestV1,
    32,
    "iroha_data_model::nexus::private_swap::SwapConfigDigestV1"
);
swap_raw_digest!(
    /// Commitment to the payer's private order: a raw SHA-256 value.
    SwapOrderCommitmentV1,
    32,
    "iroha_data_model::nexus::private_swap::SwapOrderCommitmentV1"
);
swap_raw_digest!(
    /// Digest of the exact accepted swap proof wire: a raw SHA-256 value.
    SwapProofDigestV1,
    32,
    "iroha_data_model::nexus::private_swap::SwapProofDigestV1"
);
swap_raw_digest!(
    /// The swap proof's public-input digest, all 48 bytes.
    SwapStatementDigestV1,
    48,
    "iroha_data_model::nexus::private_swap::SwapStatementDigestV1"
);

/// Identifier of one priced private-settlement bundle.
///
/// The wrapped value is also the `bundle_id` of both leg statements and
/// deltas, and the owner recorded by the shared note-resource locks.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Decode,
    Encode,
    IntoSchema,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::PricedBundleIdV1")]
#[repr(transparent)]
pub struct PricedBundleIdV1(
    /// The ledger hash of the priced identifier material.
    pub Hash,
);

impl PricedBundleIdV1 {
    /// The identifier as the plain hash stored by leg records and lock rows.
    #[must_use]
    pub const fn as_hash(&self) -> &Hash {
        &self.0
    }
}

impl norito::json::JsonSerialize for PricedBundleIdV1 {
    fn json_serialize(&self, out: &mut String) {
        norito::json::JsonSerialize::json_serialize(&self.0, out);
    }
    fn json_serialize_to(
        &self,
        out: &mut dyn norito::json::JsonWriteSink,
    ) -> Result<(), norito::json::BoundedJsonError> {
        norito::json::JsonSerialize::json_serialize_to(&self.0, out)
    }
}

impl norito::json::JsonDeserialize for PricedBundleIdV1 {
    fn json_deserialize(
        parser: &mut norito::json::Parser<'_>,
    ) -> Result<Self, norito::json::Error> {
        <Hash as norito::json::JsonDeserialize>::json_deserialize(parser).map(Self)
    }
}

/// Which asset the payer supplies. The variant order is the APX1 direction byte.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(
    tag = "direction",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::SwapDirectionV1")]
pub enum SwapDirectionV1 {
    /// The payer supplies the quote asset and receives the base asset (byte 0).
    QuoteIn,
    /// The payer supplies the base asset and receives the quote asset (byte 1).
    BaseIn,
}

impl SwapDirectionV1 {
    /// The direction byte of the APX1 frames.
    #[must_use]
    pub const fn apx_tag(self) -> u8 {
        match self {
            Self::QuoteIn => 0,
            Self::BaseIn => 1,
        }
    }
}

/// Pricing rule of a swap pool.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(
    tag = "rule",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::SwapRuleV1")]
pub enum SwapRuleV1 {
    /// The conventional ladder walk of `specs/private_swap.md` §4.
    LadderV1,
}

/// Public route and governed private asset binding of one pool side.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::SwapAssetBindingV1")]
pub struct SwapAssetBindingV1 {
    /// Exact settlement route of this side's note pool.
    pub route: PrivateSettlementRouteV1,
    /// Governed private-note pool on that route.
    pub note_pool_id: PrivacyPoolIdV1,
    /// Governed, salted commitment to the asset definition; its stored bytes.
    pub asset_binding_commitment: Hash,
}

impl SwapAssetBindingV1 {
    fn bind(&self, hash: &mut Sha256) {
        hash.update(self.route.dataspace_id.as_u64().to_be_bytes());
        hash.update(self.route.lane_id.as_u32().to_be_bytes());
        hash.update(AsRef::<[u8; Hash::LENGTH]>::as_ref(
            &self.route.lane_incarnation,
        ));
        hash.update(self.note_pool_id.as_bytes());
        hash.update(AsRef::<[u8; Hash::LENGTH]>::as_ref(
            &self.asset_binding_commitment,
        ));
    }

    fn is_well_formed(&self) -> bool {
        !hash_is_zero(&self.route.lane_incarnation)
            && !self.note_pool_id.is_zero()
            && !hash_is_zero(&self.asset_binding_commitment)
    }
}

/// Immutable public configuration of one swap pool.
///
/// The scales are an LP-configured quote convention: the ledger checks their
/// range only and does not authenticate them against an issuer's precision.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::SwapPoolConfigV1")]
pub struct SwapPoolConfigV1 {
    /// Identifier derived from the network, the owner and a creation nonce.
    pub pool_id: SwapPoolIdV1,
    /// Binding of the base asset.
    pub base: SwapAssetBindingV1,
    /// Binding of the quote asset.
    pub quote: SwapAssetBindingV1,
    /// Base asset scale, `0..=28`.
    pub base_scale: u8,
    /// Quote asset scale, `0..=28`.
    pub quote_scale: u8,
    /// Fee in pips, `0..1_000_000`.
    pub fee_pips: u32,
    /// Bin step in pips, `1..=100_000`.
    pub bin_step: u32,
    /// Bin identifier of rank zero.
    pub first_bin_id: i32,
    /// Book depth `d`; the book holds `2^d` bins. Only six is admitted.
    pub depth: u8,
    /// Largest number of visits of one swap, `1..=4`.
    pub max_visits: u8,
    /// Pricing rule.
    pub rule: SwapRuleV1,
}

impl SwapPoolConfigV1 {
    /// Number of bins, `2^depth`, when it fits.
    #[must_use]
    pub fn bin_count(&self) -> Option<u32> {
        1_u32.checked_shl(u32::from(self.depth))
    }

    /// The configuration digest `C`.
    ///
    /// Raw SHA-256 of ASCII `iroha:private-swap:config:v1`, the pool
    /// identifier, the base binding, the quote binding, both `u8` scales, the
    /// `u32` fee, the `u32` step, the `i32` first bin, the depth as `u32`, the
    /// visit bound as `u32` and ASCII `LadderV1`. A binding is the `u64` data
    /// space identifier, the `u32` lane identifier, the 32 incarnation bytes,
    /// the 32 note-pool bytes and the 32 asset-binding bytes. Integers are
    /// big-endian.
    #[must_use]
    pub fn digest(&self) -> SwapConfigDigestV1 {
        let mut hash = Sha256::new();
        hash.update(CONFIG_DIGEST_DOMAIN_V1);
        hash.update(self.pool_id.as_bytes());
        self.base.bind(&mut hash);
        self.quote.bind(&mut hash);
        hash.update([self.base_scale, self.quote_scale]);
        hash.update(self.fee_pips.to_be_bytes());
        hash.update(self.bin_step.to_be_bytes());
        hash.update(self.first_bin_id.to_be_bytes());
        hash.update(u32::from(self.depth).to_be_bytes());
        hash.update(u32::from(self.max_visits).to_be_bytes());
        match self.rule {
            SwapRuleV1::LadderV1 => hash.update(LADDER_RULE_ID_V1),
        }
        SwapConfigDigestV1(hash.finalize().into())
    }

    /// Binding of the asset the payer supplies under `direction`.
    #[must_use]
    pub const fn input_binding(&self, direction: SwapDirectionV1) -> &SwapAssetBindingV1 {
        match direction {
            SwapDirectionV1::QuoteIn => &self.quote,
            SwapDirectionV1::BaseIn => &self.base,
        }
    }

    /// Binding of the asset the payer receives under `direction`.
    #[must_use]
    pub const fn output_binding(&self, direction: SwapDirectionV1) -> &SwapAssetBindingV1 {
        match direction {
            SwapDirectionV1::QuoteIn => &self.base,
            SwapDirectionV1::BaseIn => &self.quote,
        }
    }

    /// Validate every bound of the first selected profile.
    ///
    /// The book has exactly 64 bins, both scales are at most 28, the fee is
    /// below 1 000 000 pips, the step is in `1..=100_000`, every bin
    /// identifier is within ±200 000, the visit bound is in `1..=4`, both
    /// bindings are complete and the two sides are in distinct data spaces.
    ///
    /// The price-range bound of the reference arithmetic (the geometric price
    /// of both array endpoints at most `20_000 * 10^28`, as computed by
    /// `iroha_private_swap_math::LadderConfigV1::validate`) is not checked
    /// here: this crate does not depend on the arithmetic. `iroha_core`
    /// enforces it at pool registration and on every restore path.
    ///
    /// # Errors
    ///
    /// Returns [`PrivateSwapValidationErrorV1::InvalidPoolConfig`].
    pub fn validate(&self) -> Result<(), PrivateSwapValidationErrorV1> {
        let invalid = PrivateSwapValidationErrorV1::InvalidPoolConfig;
        if self.pool_id.is_zero() || self.depth != PRIVATE_SWAP_DEPTH_V1 {
            return Err(invalid);
        }
        let bin_count = self.bin_count().ok_or(invalid)?;
        let first = i64::from(self.first_bin_id);
        let last = first + i64::from(bin_count) - 1;
        let limit = i64::from(PRIVATE_SWAP_MAX_ABS_BIN_ID_V1);
        if bin_count != PRIVATE_SWAP_BIN_COUNT_V1
            || self.base_scale > PRIVATE_SWAP_MAX_SCALE_V1
            || self.quote_scale > PRIVATE_SWAP_MAX_SCALE_V1
            || self.fee_pips >= PRIVATE_SWAP_FEE_PIPS_DENOMINATOR_V1
            || !(1..=PRIVATE_SWAP_MAX_BIN_STEP_V1).contains(&self.bin_step)
            || first < -limit
            || last > limit
            || !(1..=PRIVATE_SWAP_MAX_VISITS_V1).contains(&self.max_visits)
            || !self.base.is_well_formed()
            || !self.quote.is_well_formed()
            || self.base.route.dataspace_id == self.quote.route.dataspace_id
        {
            return Err(invalid);
        }
        Ok(())
    }
}

/// Public head of one swap book.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::SwapPoolHeadV1")]
pub struct SwapPoolHeadV1 {
    /// Number of transitions applied since pool creation.
    pub epoch: u64,
    /// Active rank of the book.
    pub active_rank: u32,
    /// Root of the committed book.
    pub root: SwapBookRootV1,
}

impl SwapPoolHeadV1 {
    /// Validate the head against its pool configuration.
    ///
    /// # Errors
    ///
    /// Returns [`PrivateSwapValidationErrorV1::InvalidPoolHead`] when the rank
    /// is outside the book or the root is the reserved zero value.
    pub fn validate_for(
        &self,
        config: &SwapPoolConfigV1,
    ) -> Result<(), PrivateSwapValidationErrorV1> {
        let bin_count = config
            .bin_count()
            .ok_or(PrivateSwapValidationErrorV1::InvalidPoolHead)?;
        if self.active_rank >= bin_count || self.root.is_zero() {
            return Err(PrivateSwapValidationErrorV1::InvalidPoolHead);
        }
        Ok(())
    }

    /// The head that follows this one with a new rank and root.
    ///
    /// Returns `None` when the epoch would overflow.
    #[must_use]
    pub fn successor(&self, active_rank: u32, root: SwapBookRootV1) -> Option<Self> {
        Some(Self {
            epoch: self.epoch.checked_add(1)?,
            active_rank,
            root,
        })
    }
}

/// Number of visits of a swap that moves the active rank from `old` to `new`.
///
/// Base input walks to lower ranks and quote input to higher ranks. Returns
/// `None` when the move is against the direction.
#[must_use]
pub fn private_swap_visit_count_v1(
    direction: SwapDirectionV1,
    old_active_rank: u32,
    new_active_rank: u32,
) -> Option<u32> {
    let delta = match direction {
        SwapDirectionV1::BaseIn => old_active_rank.checked_sub(new_active_rank),
        SwapDirectionV1::QuoteIn => new_active_rank.checked_sub(old_active_rank),
    }?;
    delta.checked_add(1)
}

/// Canonical value of `world.private_swap_pools`.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::SwapPoolRecordV1")]
pub struct SwapPoolRecordV1 {
    /// The LP that registered the pool and may update its book.
    pub owner: AccountId,
    /// Nonce chosen by the owner at registration.
    #[norito(json = "crate::json_helpers::fixed_bytes_hex")]
    pub creation_nonce: [u8; 32],
    /// Immutable configuration.
    pub config: SwapPoolConfigV1,
    /// Digest of `config`.
    pub config_digest: SwapConfigDigestV1,
    /// Head installed at registration, at epoch zero.
    pub initial_head: SwapPoolHeadV1,
    /// Current head.
    pub head: SwapPoolHeadV1,
}

impl SwapPoolRecordV1 {
    /// Validate the row against the network it is stored on.
    ///
    /// # Errors
    ///
    /// Returns a typed error when the configuration, the derived identifier,
    /// the digest or either head is inconsistent.
    pub fn validate(&self, network_id: &NetworkId) -> Result<(), PrivateSwapValidationErrorV1> {
        self.config.validate()?;
        let pool_id = private_swap_pool_id_v1(network_id, &self.owner, &self.creation_nonce)
            .map_err(|_| PrivateSwapValidationErrorV1::CanonicalEncoding)?;
        if pool_id != self.config.pool_id {
            return Err(PrivateSwapValidationErrorV1::InvalidPoolConfig);
        }
        self.validate_structure()
    }

    /// Validate everything about the row that does not depend on the network:
    /// the configuration, its digest and both heads.
    ///
    /// A snapshot is decoded before the node knows which network it serves;
    /// [`Self::validate`] adds the derived identifier once it does.
    ///
    /// # Errors
    ///
    /// Returns a typed error when the configuration, the digest or either
    /// head is inconsistent.
    pub fn validate_structure(&self) -> Result<(), PrivateSwapValidationErrorV1> {
        self.config.validate()?;
        if self.config.digest() != self.config_digest {
            return Err(PrivateSwapValidationErrorV1::InvalidPoolConfig);
        }
        self.initial_head.validate_for(&self.config)?;
        self.head.validate_for(&self.config)?;
        if self.initial_head.epoch != 0
            || self.head.epoch < self.initial_head.epoch
            || (self.head.epoch == 0 && self.head != self.initial_head)
        {
            return Err(PrivateSwapValidationErrorV1::InvalidPoolHead);
        }
        Ok(())
    }
}

/// Position of one executed transaction: block height and entrypoint index.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::LedgerPositionV1")]
pub struct LedgerPositionV1 {
    /// Global block height.
    pub height: u64,
    /// Index of the transaction among the block's entrypoints.
    pub transaction_index: u32,
}

/// Canonical value of `world.private_swap_head_locks`.
///
/// At most one live priced registration holds a swap pool. The same key is
/// the compare-and-set exclusion of an LP update.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::SwapHeadLockV1")]
pub struct SwapHeadLockV1 {
    /// Exact head the registered swap transition starts from.
    pub predecessor: SwapPoolHeadV1,
    /// The registered bundle that holds the pool.
    pub bundle_id: PricedBundleIdV1,
    /// Prepared-bundle digest of that registration.
    pub prepared_digest: Hash,
}

/// Canonical key of `world.private_swap_transitions`.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::SwapTransitionKeyV1")]
pub struct SwapTransitionKeyV1 {
    /// Swap pool.
    pub pool_id: SwapPoolIdV1,
    /// Epoch of the head the transition replaced.
    pub old_epoch: u64,
}

/// What authorized one swap-pool transition.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(
    tag = "cause",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::SwapTransitionCauseV1")]
pub enum SwapTransitionCauseV1 {
    /// The pool owner replaced the book.
    LpUpdate {
        /// Entrypoint hash of the owner's signed transaction.
        transaction: Hash,
    },
    /// A priced settlement completed.
    Settlement {
        /// The completed bundle.
        bundle_id: PricedBundleIdV1,
        /// Digest of its terminal receipt.
        receipt_digest: Hash,
    },
}

/// Canonical value of `world.private_swap_transitions`.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::SwapTransitionRecordV1")]
pub struct SwapTransitionRecordV1 {
    /// Head before the transition.
    pub old: SwapPoolHeadV1,
    /// Head after the transition; its epoch is `old.epoch + 1`.
    pub new: SwapPoolHeadV1,
    /// Position of the transaction that applied it.
    pub position: LedgerPositionV1,
    /// Authorization of the transition.
    pub cause: SwapTransitionCauseV1,
}

macro_rules! private_swap_json_key {
    ($($key:ty),+ $(,)?) => { $(
        impl norito::json::JsonKeyCodec for $key {
            fn encode_json_key(&self, out: &mut String) {
                encode_private_settlement_storage_key_v1(self, out);
            }
            fn encode_json_key_to(
                &self,
                out: &mut dyn norito::json::JsonWriteSink,
            ) -> Result<(), norito::json::BoundedJsonError> {
                encode_private_settlement_storage_key_v1_to(self, out)
            }
            fn decode_json_key(encoded: &str) -> Result<Self, norito::json::Error> {
                decode_private_settlement_storage_key_v1(encoded)
            }
        }
    )+ };
}
private_swap_json_key!(SwapPoolIdV1, PricedBundleIdV1, SwapTransitionKeyV1);

/// Events of the private swap family.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Decode,
    Encode,
    IntoSchema,
    crate::DeriveJsonSerialize,
    crate::DeriveJsonDeserialize,
)]
#[norito(
    tag = "event",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::nexus::private_swap::PrivateSwapEventV1")]
pub enum PrivateSwapEventV1 {
    /// A swap pool was registered at epoch zero.
    PoolRegistered {
        /// The new pool.
        pool_id: SwapPoolIdV1,
        /// Digest of its immutable configuration.
        config_digest: SwapConfigDigestV1,
        /// Its initial head.
        head: SwapPoolHeadV1,
    },
    /// The pool owner replaced the book.
    PoolUpdated {
        /// The pool.
        pool_id: SwapPoolIdV1,
        /// Head before the update.
        old: SwapPoolHeadV1,
        /// Head after the update.
        new: SwapPoolHeadV1,
    },
    /// A priced Prepare barrier was registered and took its locks.
    PrepareRegistered {
        /// The bundle.
        bundle_id: PricedBundleIdV1,
        /// Its prepared-bundle digest.
        prepared_bundle_digest: Hash,
        /// The swap pool it holds.
        pool_id: SwapPoolIdV1,
        /// Last height at which it can complete.
        expiry_height: u64,
    },
    /// One Commit certificate was recorded.
    CommitRecorded {
        /// The bundle.
        bundle_id: PricedBundleIdV1,
        /// Leg ordinal of the certificate.
        leg_ordinal: u8,
        /// Digest of the certified Commit body.
        body_digest: Hash,
    },
    /// Both legs and the swap transition were applied.
    Completed {
        /// The bundle.
        bundle_id: PricedBundleIdV1,
        /// Digest of its terminal receipt.
        receipt_digest: Hash,
        /// The swap pool it advanced.
        pool_id: SwapPoolIdV1,
        /// The pool's new head.
        successor: SwapPoolHeadV1,
    },
    /// The locks of an expired registration were released.
    Released {
        /// The bundle.
        bundle_id: PricedBundleIdV1,
        /// Its prepared-bundle digest.
        prepared_bundle_digest: Hash,
    },
}

/// Derive the opaque identifier of a swap pool.
///
/// `SHA256("iroha:private-swap:pool-id:v1" || network_id.as_bytes() ||
/// le64(len(owner_bytes)) || owner_bytes || creation_nonce)` with
/// `owner_bytes` the canonical Norito frame of the owner account. A second
/// account cannot claim the identifier first.
///
/// # Errors
///
/// Returns a Norito error when the owner cannot be encoded.
pub fn private_swap_pool_id_v1(
    network_id: &NetworkId,
    owner: &AccountId,
    creation_nonce: &[u8; 32],
) -> Result<SwapPoolIdV1, norito::Error> {
    let owner_bytes = norito::encode_canonical(owner)?;
    let owner_len = u64::try_from(owner_bytes.len())
        .map_err(|_| norito::Error::Io(std::io::Error::other("pool owner is too large")))?;
    let mut hash = Sha256::new();
    hash.update(POOL_ID_DOMAIN_V1);
    hash.update(network_id.as_bytes());
    hash.update(owner_len.to_le_bytes());
    hash.update(&owner_bytes);
    hash.update(creation_nonce);
    Ok(SwapPoolIdV1(hash.finalize().into()))
}

/// Commit to a payer's private order.
///
/// Raw SHA-256 of ASCII `iroha:private-swap:order:v1`, the pool identifier,
/// the direction byte, `u128be(amount_in)`, `u128be(min_out)`, the 32-byte
/// payee spending-authority digest, `u64be(expiry_height)` and the 32-byte
/// blind. Only the commitment travels on the ledger.
#[must_use]
pub fn private_swap_order_commitment_v1(
    pool_id: &SwapPoolIdV1,
    direction: SwapDirectionV1,
    amount_in: u128,
    min_out: u128,
    payee_authority: &[u8; 32],
    expiry_height: u64,
    blind: &[u8; 32],
) -> SwapOrderCommitmentV1 {
    let mut hash = Sha256::new();
    hash.update(ORDER_COMMITMENT_DOMAIN_V1);
    hash.update(pool_id.as_bytes());
    hash.update([direction.apx_tag()]);
    hash.update(amount_in.to_be_bytes());
    hash.update(min_out.to_be_bytes());
    hash.update(payee_authority);
    hash.update(expiry_height.to_be_bytes());
    hash.update(blind);
    SwapOrderCommitmentV1(hash.finalize().into())
}

/// Digest `P` of the exact accepted swap proof wire.
///
/// Raw `SHA256("iroha:nexus:priced-private-settlement:apx-proof:v1\0" ||
/// le64(len(proof)) || proof)`. The whole wire is hashed, required padding
/// included.
#[must_use]
pub fn private_swap_proof_digest_v1(proof: &[u8]) -> SwapProofDigestV1 {
    let mut hash = Sha256::new();
    hash.update(APX_PROOF_DIGEST_DOMAIN_V1);
    hash.update(u64::try_from(proof.len()).unwrap_or(u64::MAX).to_le_bytes());
    hash.update(proof);
    SwapProofDigestV1(hash.finalize().into())
}

#[cfg(test)]
pub(crate) mod tests;
