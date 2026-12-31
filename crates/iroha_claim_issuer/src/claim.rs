//! SORA 2 burn identities and current Minamoto recipients.

use std::sync::Arc;

use iroha_data_model::account::{
    MultisigPolicy,
    commitment::{AccountAlgorithmError, AccountClass, AccountIdBytes, AccountIdBytesError},
};
use iroha_primitives::numeric::Numeric;
use thiserror::Error;

/// The remark's `type`.
pub const CLAIM_REMARK_TYPE: &str = "soraNexusXorClaim";

/// The chain discriminant of claim recipients: Minamoto's `sora` sentinel
/// (753), the only one the burn page writes.
pub const CLAIM_CHAIN_DISCRIMINANT: u16 = 0x02F1;

/// The first SORA 2 block from which each burned XOR reserves one Minamoto XOR
/// (section 9.3.5). A burn in an earlier block is never paid automatically: it
/// goes to review until its eligibility and amount are established.
pub const RESERVATION_START_BLOCK: u64 = 25_867_650;

/// The account a claim pays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClaimRecipient {
    /// A single-key ID.
    SingleKey(AccountIdBytes),
    /// A multisig ID. Without a controller record it is first registered with
    /// its policy (permissionless, section 7.3) in its own transaction,
    /// because the claim exemption covers exactly one mint.
    Multisig {
        /// The ID.
        id: AccountIdBytes,
        /// The policy, which a version 1 recipient reveals; a version 2
        /// recipient's policy comes from its holder.
        policy: Option<MultisigPolicy>,
    },
}

impl ClaimRecipient {
    /// The ID to pay.
    #[must_use]
    pub fn id(&self) -> AccountIdBytes {
        match self {
            Self::SingleKey(id) | Self::Multisig { id, .. } => *id,
        }
    }
}

/// Why a literal cannot be accepted for automatic issuance.
#[derive(Clone, Copy, Debug, Error)]
pub enum LiteralReview {
    /// The literal has surrounding whitespace, which the burn page never
    /// writes: a character that Rust's `str::trim` or JavaScript's
    /// `String.prototype.trim` removes.
    #[error("the recipient has surrounding whitespace")]
    SurroundingWhitespace,
    /// Version 2: section 2's parser refuses the literal.
    #[error("version 2 recipient refused as {code}: {0}", code = .0.code())]
    CommitmentLiteral(AccountIdBytesError),
    /// Version 2: the literal parses but is not the canonical spelling.
    #[error("version 2 recipient is not the canonical I105 spelling")]
    NonCanonicalSpelling,
    /// Version 2: a protocol ID, which no key controls.
    #[error("version 2 recipient is a protocol account")]
    ProtocolAccount,
    /// Version 2: a single-key ID whose curve names no algorithm, which
    /// implicit receive refuses.
    #[error("version 2 recipient has the unassigned curve {0:#04x}")]
    UnassignedCurve(u8),
}

/// Apply the same literal boundary rule as the burn page and the executor.
///
/// # Errors
/// Rejects leading or trailing characters trimmed by Rust or JavaScript.
/// Their union adds only U+FEFF to Rust's whitespace set.
pub fn check_literal_whitespace(recipient: &str) -> Result<(), LiteralReview> {
    if recipient.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}') != recipient {
        return Err(LiteralReview::SurroundingWhitespace);
    }
    Ok(())
}

/// Version 2 (plan step 2): section 2's parser, single key or multisig only.
///
/// # Errors
/// Rejects noncanonical, unspendable or foreign-network literals.
pub fn resolve_v2(literal: &str) -> Result<ClaimRecipient, LiteralReview> {
    check_literal_whitespace(literal)?;
    let id = AccountIdBytes::from_i105_for_discriminant(literal, CLAIM_CHAIN_DISCRIMINANT)
        .map_err(LiteralReview::CommitmentLiteral)?;
    if id.to_i105(CLAIM_CHAIN_DISCRIMINANT) != literal {
        return Err(LiteralReview::NonCanonicalSpelling);
    }
    match id.class() {
        AccountClass::Protocol => Err(LiteralReview::ProtocolAccount),
        AccountClass::Multisig => Ok(ClaimRecipient::Multisig { id, policy: None }),
        AccountClass::SingleKey => match id.single_key_algorithm() {
            Ok(_) => Ok(ClaimRecipient::SingleKey(id)),
            Err(AccountAlgorithmError::UnassignedCurve(curve)) => {
                Err(LiteralReview::UnassignedCurve(curve))
            }
            Err(AccountAlgorithmError::NotSingleKey) => Err(LiteralReview::ProtocolAccount),
        },
    }
}

/// A SORA 2 transaction hash: 32 bytes, keyed in the consumed set as 64
/// lowercase hex digits without `0x`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Sora2TxHash([u8; 32]);

impl Sora2TxHash {
    /// A hash from its bytes, as SORA 2's history gives them.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// A hash as a record of SORA 2's history spells it in text: exactly 64
    /// lowercase hex digits without a prefix, the one spelling
    /// [`Self::to_hex`] writes. `None` for any other spelling, so a reader
    /// refuses the record instead of indexing two spellings of one transaction
    /// apart.
    #[must_use]
    pub fn from_hex(value: &str) -> Option<Self> {
        if value.len() != 64
            || value
                .bytes()
                .any(|digit| !matches!(digit, b'0'..=b'9' | b'a'..=b'f'))
        {
            return None;
        }
        Self::from_digits(value.as_bytes())
    }

    /// The executor's reading of a `sora_v2_claim_tx_hash` value
    /// (`metadata_string`, then `is_sora_v2_tx_hash_literal`): trimmed with
    /// `str::trim`, an optional lowercase `0x`, then exactly 64 hex digits of
    /// either case. `None` where the executor would not treat the transaction
    /// as a claim of a SORA 2 hash.
    #[must_use]
    pub fn normalize(value: &str) -> Option<Self> {
        let trimmed = value.trim();
        Self::from_digits(trimmed.strip_prefix("0x").unwrap_or(trimmed).as_bytes())
    }

    fn from_digits(digits: &[u8]) -> Option<Self> {
        if digits.len() != 64 {
            return None;
        }
        let mut hash = [0_u8; 32];
        hex::decode_to_slice(digits, &mut hash).ok()?;
        Some(Self(hash))
    }

    /// The hash bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// The consumed set's key: 64 lowercase hex digits without `0x`.
    #[must_use]
    pub fn to_hex(self) -> String {
        hex::encode(self.0)
    }
}

/// A burn's remark as SORA 2's history gives it. The reader of that history
/// decides which form applies, and never drops a verified burn for its remark.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::minamoto::claim::RemarkV1")]
pub enum Remark {
    /// Exactly the claim object, with an unsigned integer `version` and a text
    /// `recipient`. The version may still have no recipient parser.
    Claim {
        /// The remark's `version` integer.
        version: u64,
        /// The original recipient literal, never accepted as a request alias.
        recipient: String,
    },
    /// The original bytes of any other remark, empty when the burn has none.
    /// Such a burn goes to review.
    Unreadable(Vec<u8>),
}

/// One burn as SORA 2's history gives it: its transaction, its position in the
/// transaction, block and amount, and its remark.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BurnRemark {
    /// The SORA 2 transaction hash.
    pub sora2_tx_hash: Sora2TxHash,
    /// The burn's index within its transaction (its event order).
    pub burn_index: u32,
    /// The SORA 2 block.
    pub sora2_block: u64,
    /// The burned amount, exactly as SORA 2 records it.
    pub amount: Numeric,
    /// The original remark. The index, table and reviews share the same bytes
    /// even when its literal exceeds the decoder's bound.
    pub remark: Arc<Remark>,
}

/// A claim request: the SORA 2 transaction it claims and, if it names one, a
/// recipient. The burn's remark decides the recipient; the request's is only
/// compared with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClaimRequest<'a> {
    /// The `sora_v2_claim_tx_hash` value as given.
    pub sora2_tx_hash: &'a str,
    /// Optional canonical Minamoto commitment address. Historical remarks
    /// determine the mapping but cannot supply another request spelling.
    pub stated_recipient: Option<&'a str>,
}

impl<'a> ClaimRequest<'a> {
    /// Return the mismatched address for review. A hash alone is sufficient
    /// because the authenticated history always determines the destination.
    #[must_use]
    pub fn mismatched_recipient(self, recipient: &ClaimRecipient) -> Option<&'a str> {
        self.stated_recipient
            .filter(|stated| *stated != recipient.id().to_i105(CLAIM_CHAIN_DISCRIMINANT))
    }
}
