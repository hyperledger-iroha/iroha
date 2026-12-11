//! SORA 2 burn claims across Minamoto's re-keying
//! (`specs/account_id_commitment.md` section 9.3.5).
//!
//! A burn on SORA 2 carries the immutable remark
//! `{"type":"soraNexusXorClaim","version":N,"recipient":"<literal>"}`. The
//! remark's explicit `version` alone selects the recipient parser, and nothing
//! inspects the literal's bytes to choose one:
//!
//! - version 1: the private `remark_v1` module reads a retired-layout literal
//!   and applies `R`, the derived table `D` first, so the keys that controlled
//!   the retired ID control the new one;
//! - version 2: section 2's parser reads a commitment-form literal; the
//!   recipient is a single-key or multisig ID.
//!
//! The chain records no consumed burn: execution does not refuse a repeated
//! `sora_v2_claim_tx_hash` (`iroha_core` `executor.rs`
//! `successful_claim_fee_exempt_instructions`), and State holds no claim
//! registry. Consumed burns are the claim transactions in Minamoto's block
//! history and the claim application's own store. The import therefore carries
//! nothing for them. The consumed set is extracted from the certified blocks at
//! or below `H` with the archived predecessor release, keyed by the normalized
//! SORA 2 transaction hash, and published with `T`: [`ConsumedBurns`]. Its key
//! never involves a recipient, so a consumed burn stays refused after adoption
//! whatever recipient a later claim names, in either layout. Each entry's
//! recipient is the mint's destination account, which [`ConsumedBurns::carry`]
//! maps through `R`.
//!
//! The remark's JSON is not parsed here: the claim application and
//! `scripts/sora2_claim_recipient_table.py` read it, and hand over its
//! `version` and `recipient`.
//!
//! TODO(account-id cutover): the claim path lives outside the node (section
//! 9.3.6). This module is its reference implementation over the data model's
//! codecs, and no node, Torii route or SDK calls it. At the flip it leaves the
//! data model with the retired-layout decoder; `remark_v1` is deleted at the
//! version 1 issuance end (plan step 6).

use std::collections::BTreeMap;

use iroha_primitives::numeric::Numeric;
use thiserror::Error;

use super::{AdoptionRekey, RekeyRefusal, RetiredRefusalCategory, domain_text};
use crate::account::{
    AccountAddressError, MultisigPolicy,
    address::CHAIN_DISCRIMINANT_SORA,
    commitment::{AccountAlgorithmError, AccountClass, AccountIdBytes, AccountIdBytesError},
    protocol_domains::ProtocolDomain,
};

mod remark_v1;
#[cfg(test)]
mod tests;

/// The remark's `type`.
pub const CLAIM_REMARK_TYPE: &str = "soraNexusXorClaim";

/// The chain discriminant of claim recipients: Minamoto's `sora` sentinel
/// (753), the only one the burn page writes.
pub const CLAIM_CHAIN_DISCRIMINANT: u16 = CHAIN_DISCRIMINANT_SORA;

/// The remark version, as its explicit `version` field names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ClaimRemarkVersion {
    /// A retired-layout recipient.
    V1,
    /// A commitment-form recipient.
    V2,
}

impl ClaimRemarkVersion {
    /// The version a remark's `version` integer names; `None` for every other
    /// value.
    #[must_use]
    pub const fn from_number(version: u64) -> Option<Self> {
        match version {
            1 => Some(Self::V1),
            2 => Some(Self::V2),
            _ => None,
        }
    }
}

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

/// A resolved remark recipient.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedRecipient {
    /// The retired ID a version 1 recipient names; `None` for version 2.
    pub retired: Option<Vec<u8>>,
    /// The account to pay.
    pub recipient: ClaimRecipient,
}

/// Why a remark recipient goes to manual review instead of being paid
/// (section 9.3.5, plan steps 1 and 2).
#[derive(Clone, Debug, Error)]
pub enum RecipientReview {
    /// The literal has surrounding whitespace, which the burn page never
    /// writes.
    #[error("the recipient has surrounding whitespace")]
    SurroundingWhitespace,
    /// Version 1: the retired-layout parser refuses the literal (a
    /// non-canonical header or encoding, an invalid key, a policy that breaks
    /// section 3.2, an unassigned curve, a malformed or wrong-network literal,
    /// or a commitment-form literal).
    #[error(
        "version 1 recipient refused as {category}: {0}",
        category = RetiredRefusalCategory::of(.0).as_str()
    )]
    RetiredLiteral(AccountAddressError),
    /// Version 1: a derived account of `D`, which maps to a protocol ID that
    /// nobody can spend from.
    #[error(
        "version 1 recipient is a derived {} account, which maps to {protocol_id:?}",
        domain_text(.domain)
    )]
    DerivedAccount {
        /// The domain.
        domain: ProtocolDomain,
        /// The protocol ID it maps to.
        protocol_id: AccountIdBytes,
    },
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

/// Resolve a remark recipient with the parser its version selects.
///
/// # Errors
///
/// The [`RecipientReview`] reason when the recipient goes to manual review.
pub fn resolve_recipient(
    version: ClaimRemarkVersion,
    recipient: &str,
    rekey: &AdoptionRekey,
) -> Result<ResolvedRecipient, RecipientReview> {
    if recipient.trim() != recipient {
        return Err(RecipientReview::SurroundingWhitespace);
    }
    match version {
        ClaimRemarkVersion::V1 => remark_v1::resolve(recipient, rekey),
        ClaimRemarkVersion::V2 => resolve_v2(recipient).map(|recipient| ResolvedRecipient {
            retired: None,
            recipient,
        }),
    }
}

/// Version 2 (plan step 2): section 2's parser, single key or multisig only.
fn resolve_v2(literal: &str) -> Result<ClaimRecipient, RecipientReview> {
    let id = AccountIdBytes::from_i105_for_discriminant(literal, CLAIM_CHAIN_DISCRIMINANT)
        .map_err(RecipientReview::CommitmentLiteral)?;
    if id.to_i105(CLAIM_CHAIN_DISCRIMINANT) != literal {
        return Err(RecipientReview::NonCanonicalSpelling);
    }
    match id.class() {
        AccountClass::Protocol => Err(RecipientReview::ProtocolAccount),
        AccountClass::Multisig => Ok(ClaimRecipient::Multisig { id, policy: None }),
        AccountClass::SingleKey => match id.single_key_algorithm() {
            Ok(_) => Ok(ClaimRecipient::SingleKey(id)),
            Err(AccountAlgorithmError::UnassignedCurve(curve)) => {
                Err(RecipientReview::UnassignedCurve(curve))
            }
            Err(AccountAlgorithmError::NotSingleKey) => Err(RecipientReview::ProtocolAccount),
        },
    }
}

/// A SORA 2 transaction hash, normalized as the consumed set keys it: 32
/// bytes, written as 64 lowercase hex digits without `0x`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Sora2TxHash([u8; 32]);

impl Sora2TxHash {
    /// The executor's reading of a `sora_v2_claim_tx_hash` value
    /// (`metadata_string`, then `is_sora_v2_tx_hash_literal`): trimmed with
    /// `str::trim`, an optional lowercase `0x`, then exactly 64 hex digits of
    /// either case. `None` where the executor would not treat the transaction
    /// as a claim of a SORA 2 hash.
    #[must_use]
    pub fn normalize(value: &str) -> Option<Self> {
        let trimmed = value.trim();
        let digits = trimmed.strip_prefix("0x").unwrap_or(trimmed).as_bytes();
        if digits.len() != 64 {
            return None;
        }
        let mut hash = [0_u8; 32];
        for (byte, pair) in hash.iter_mut().zip(digits.chunks_exact(2)) {
            *byte = (hex_value(pair[0])? << 4) | hex_value(pair[1])?;
        }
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

const fn hex_value(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        b'A'..=b'F' => Some(digit - b'A' + 10),
        _ => None,
    }
}

/// A claim transaction committed on Minamoto, as read from predecessor
/// history with the archived release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommittedClaim {
    /// The block height.
    pub height: u64,
    /// Whether the transaction was applied. Only applied claims count as
    /// consumed (open item 20).
    pub applied: bool,
    /// The `sora_v2_claim_tx_hash` metadata value as committed.
    pub sora2_tx_hash: String,
    /// The `sora_nexus_claim_recipient` metadata value as committed: an I105
    /// literal or an alias.
    pub recipient_literal: String,
    /// The mint's destination account, as retired ID bytes. The consumed
    /// set's recipient is this account, not the metadata string.
    pub destination: Vec<u8>,
    /// The minted amount.
    pub amount: Numeric,
}

/// One consumption of a SORA 2 burn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsumedClaim {
    /// The Minamoto height of the claim.
    pub height: u64,
    /// The `sora_nexus_claim_recipient` metadata value.
    pub recipient_literal: String,
    /// The mint's destination, as retired ID bytes.
    pub destination: Vec<u8>,
    /// `R` of the destination, once carried.
    pub carried_destination: Option<AccountIdBytes>,
    /// The minted amount.
    pub amount: Numeric,
}

/// Why the claim application refuses a claim.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum ClaimRefusal {
    /// The value is not a SORA 2 transaction hash the executor accepts.
    #[error("not a SORA 2 transaction hash the executor accepts")]
    NotAClaimHash,
    /// The burn was already claimed.
    #[error("the SORA 2 burn was already claimed")]
    AlreadyClaimed,
}

/// The consumed set: every consumed SORA 2 burn, keyed by its normalized
/// transaction hash (section 9.3.5, plan step 3).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConsumedBurns {
    by_hash: BTreeMap<Sora2TxHash, Vec<ConsumedClaim>>,
    unreadable: Vec<CommittedClaim>,
}

impl ConsumedBurns {
    /// The consumed set at the checkpoint: every applied claim at or below
    /// `checkpoint`, kept in height order under its normalized hash. A
    /// committed claim whose hash the executor's check does not accept (so it
    /// paid fees) names no burn the set can key; it is kept in
    /// [`Self::unreadable_claims`] for reconciliation, not dropped.
    #[must_use]
    pub fn at_checkpoint(claims: &[CommittedClaim], checkpoint: u64) -> Self {
        let mut consumed = Self::default();
        let mut ordered: Vec<&CommittedClaim> = claims
            .iter()
            .filter(|claim| claim.applied && claim.height <= checkpoint)
            .collect();
        ordered.sort_by_key(|claim| claim.height);
        for claim in ordered {
            match Sora2TxHash::normalize(&claim.sora2_tx_hash) {
                Some(hash) => consumed.record(
                    hash,
                    ConsumedClaim {
                        height: claim.height,
                        recipient_literal: claim.recipient_literal.clone(),
                        destination: claim.destination.clone(),
                        carried_destination: None,
                        amount: claim.amount.clone(),
                    },
                ),
                None => consumed.unreadable.push(claim.clone()),
            }
        }
        consumed
    }

    /// Committed claims whose hash value names no SORA 2 transaction the
    /// executor accepts, listed for reconciliation with the claim
    /// application's store.
    #[must_use]
    pub fn unreadable_claims(&self) -> &[CommittedClaim] {
        &self.unreadable
    }

    /// Carry the set across adoption: each destination maps through `R`, and
    /// every key stays its hash.
    ///
    /// # Errors
    ///
    /// Every destination that `R` refuses.
    pub fn carry(&self, rekey: &AdoptionRekey) -> Result<Self, Vec<RekeyRefusal>> {
        let mut refusals = Vec::new();
        let mut carried = self.clone();
        for claim in carried.by_hash.values_mut().flatten() {
            match rekey.rekey(&claim.destination) {
                Ok(id) => claim.carried_destination = Some(id),
                Err(error) => refusals.push(RekeyRefusal::Controller {
                    retired: claim.destination.clone(),
                    error,
                }),
            }
        }
        if refusals.is_empty() {
            Ok(carried)
        } else {
            Err(refusals)
        }
    }

    /// Record a consumption, such as a claim the application makes after
    /// `H`.
    pub fn record(&mut self, hash: Sora2TxHash, claim: ConsumedClaim) {
        self.by_hash.entry(hash).or_default().push(claim);
    }

    /// Whether the burn was consumed.
    #[must_use]
    pub fn contains(&self, hash: &Sora2TxHash) -> bool {
        self.by_hash.contains_key(hash)
    }

    /// The consumptions of one burn, in height order.
    #[must_use]
    pub fn claims(&self, hash: &Sora2TxHash) -> &[ConsumedClaim] {
        self.by_hash.get(hash).map_or(&[], Vec::as_slice)
    }

    /// The burns claimed more than once, listed for reconciliation.
    #[must_use]
    pub fn claimed_more_than_once(&self) -> Vec<Sora2TxHash> {
        self.by_hash
            .iter()
            .filter(|(_, claims)| claims.len() > 1)
            .map(|(hash, _)| *hash)
            .collect()
    }

    /// The burns whose claim named an alias, listed for resolution against
    /// State at `H` (open item 20).
    #[must_use]
    pub fn alias_recipients(&self) -> Vec<Sora2TxHash> {
        self.by_hash
            .iter()
            .filter(|(_, claims)| {
                claims
                    .iter()
                    .any(|claim| claim.recipient_literal.contains('@'))
            })
            .map(|(hash, _)| *hash)
            .collect()
    }

    /// The number of consumed burns.
    #[must_use]
    pub fn len(&self) -> usize {
        self.by_hash.len()
    }

    /// Whether no burn was consumed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_hash.is_empty()
    }

    /// The consumed hashes in order.
    pub fn hashes(&self) -> impl Iterator<Item = Sora2TxHash> + '_ {
        self.by_hash.keys().copied()
    }
}

/// Whether the claim application must refuse a claim of the hash `value`:
/// the hash alone decides, never the recipient.
#[must_use]
pub fn claim_refusal(value: &str, consumed: &ConsumedBurns) -> Option<ClaimRefusal> {
    match Sora2TxHash::normalize(value) {
        None => Some(ClaimRefusal::NotAClaimHash),
        Some(hash) if consumed.contains(&hash) => Some(ClaimRefusal::AlreadyClaimed),
        Some(_) => None,
    }
}

/// A claim request: a SORA 2 burn and its remark's version and recipient.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClaimRequest<'a> {
    /// The SORA 2 transaction hash as given.
    pub sora2_tx_hash: &'a str,
    /// How many burns that transaction holds.
    pub burns_in_transaction: usize,
    /// The remark's version.
    pub version: ClaimRemarkVersion,
    /// The remark's recipient.
    pub recipient: &'a str,
}

/// What the claim application does with a claim request.
#[derive(Clone, Debug)]
pub enum ClaimDecision {
    /// Refused.
    Refuse(ClaimRefusal),
    /// Several burns in one SORA 2 transaction: manual review, because a claim
    /// names only the transaction hash.
    ReviewSeveralBurns,
    /// The recipient goes to manual review.
    ReviewRecipient(RecipientReview),
    /// Pay this recipient.
    Pay(ResolvedRecipient),
}

/// Decide a claim request: the hash first, then the burn count, then the
/// recipient.
#[must_use]
pub fn decide_claim(
    request: &ClaimRequest<'_>,
    consumed: &ConsumedBurns,
    rekey: &AdoptionRekey,
) -> ClaimDecision {
    if let Some(refusal) = claim_refusal(request.sora2_tx_hash, consumed) {
        return ClaimDecision::Refuse(refusal);
    }
    if request.burns_in_transaction > 1 {
        return ClaimDecision::ReviewSeveralBurns;
    }
    match resolve_recipient(request.version, request.recipient, rekey) {
        Ok(resolved) => ClaimDecision::Pay(resolved),
        Err(review) => ClaimDecision::ReviewRecipient(review),
    }
}

/// One burn as SORA 2's history gives it: its transaction, block and amount,
/// and its remark's `version` and `recipient` as written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BurnRemark {
    /// The SORA 2 transaction hash as the history spells it.
    pub sora2_tx_hash: String,
    /// The SORA 2 block.
    pub sora2_block: u64,
    /// The burned amount.
    pub amount: Numeric,
    /// The remark's `version` integer.
    pub version: u64,
    /// The remark's `recipient`.
    pub recipient: String,
}

/// Why a recipient-table entry is not paid automatically.
#[derive(Clone, Debug, Error)]
pub enum TableReview {
    /// The transaction hash is not one the executor accepts as a claim.
    #[error("the SORA 2 transaction hash is not one the executor accepts")]
    NotAClaimHash,
    /// The SORA 2 transaction holds several burns, and a claim names only the
    /// transaction.
    #[error("the SORA 2 transaction holds {0} burns")]
    SeveralBurns(usize),
    /// No recipient parser exists for the remark's version.
    #[error("remark version {0} has no recipient parser")]
    UnknownVersion(u64),
    /// The recipient goes to review.
    #[error(transparent)]
    Recipient(#[from] RecipientReview),
}

/// One entry of the recipient table (section 9.3.5, plan step 4).
#[derive(Clone, Debug)]
pub struct RecipientTableEntry {
    /// The normalized SORA 2 transaction hash; `None` when the executor would
    /// not accept the spelling.
    pub sora2_tx_hash: Option<Sora2TxHash>,
    /// The burn and its remark, with the old recipient as written.
    pub burn: BurnRemark,
    /// The new recipient, or the reason for review.
    pub resolution: Result<ResolvedRecipient, TableReview>,
    /// Whether the burn is consumed.
    pub consumed: bool,
}

impl RecipientTableEntry {
    /// The recipient to pay: an unconsumed burn whose recipient resolves.
    #[must_use]
    pub fn payable(&self) -> Option<&ResolvedRecipient> {
        if self.consumed {
            return None;
        }
        self.resolution.as_ref().ok()
    }
}

/// The recipient table over every burn remark (section 9.3.5, plan step 4),
/// in a deterministic order: SORA 2 block, normalized hash, version,
/// recipient, amount, then the hash as written. The input order does not
/// matter.
///
/// Each entry is resolved as [`decide_claim`] resolves a claim, except that a
/// consumed burn keeps its resolution and is marked consumed instead of being
/// refused, so the table shows what a consumed burn was paid to and never
/// pays it again ([`RecipientTableEntry::payable`]).
#[must_use]
pub fn recipient_table(
    burns: &[BurnRemark],
    consumed: &ConsumedBurns,
    rekey: &AdoptionRekey,
) -> Vec<RecipientTableEntry> {
    let hashes: Vec<Option<Sora2TxHash>> = burns
        .iter()
        .map(|burn| Sora2TxHash::normalize(&burn.sora2_tx_hash))
        .collect();
    let mut burns_per_hash: BTreeMap<Sora2TxHash, usize> = BTreeMap::new();
    for hash in hashes.iter().flatten() {
        *burns_per_hash.entry(*hash).or_default() += 1;
    }
    let mut table: Vec<RecipientTableEntry> = burns
        .iter()
        .zip(hashes)
        .map(|(burn, hash)| {
            let resolution = match hash {
                None => Err(TableReview::NotAClaimHash),
                Some(hash) => match burns_per_hash[&hash] {
                    1 => match ClaimRemarkVersion::from_number(burn.version) {
                        None => Err(TableReview::UnknownVersion(burn.version)),
                        Some(version) => resolve_recipient(version, &burn.recipient, rekey)
                            .map_err(TableReview::Recipient),
                    },
                    several => Err(TableReview::SeveralBurns(several)),
                },
            };
            RecipientTableEntry {
                consumed: hash.is_some_and(|hash| consumed.contains(&hash)),
                sora2_tx_hash: hash,
                burn: burn.clone(),
                resolution,
            }
        })
        .collect();
    table.sort_by(|left, right| {
        (
            left.burn.sora2_block,
            left.sora2_tx_hash,
            left.burn.version,
            &left.burn.recipient,
            &left.burn.amount,
            &left.burn.sora2_tx_hash,
        )
            .cmp(&(
                right.burn.sora2_block,
                right.sora2_tx_hash,
                right.burn.version,
                &right.burn.recipient,
                &right.burn.amount,
                &right.burn.sora2_tx_hash,
            ))
    });
    table
}
