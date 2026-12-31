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
//! history and the claim application's own store. Any account may attach the
//! claim metadata to any transaction, so the metadata alone proves no payment:
//! only an applied mint of the pinned network XOR definition consumes a burn.
//! A mint of another asset is kept as evidence and never consumes, holds or
//! blocks a claim. The frozen table carries
//! payment exclusions. The consumed set is extracted from the certified blocks at
//! or below `H` with the archived predecessor release, keyed by the normalized
//! SORA 2 transaction hash, and published with `T`: [`ConsumedBurns`]. Its key
//! never involves a recipient, so a consumed burn stays refused after adoption
//! whatever recipient a later claim names, in either layout. Each entry's
//! recipient is the mint's destination account, which [`ConsumedBurns::carry`]
//! maps through `R`.
//!
//! The remark's JSON is not parsed here: the claim application and
//! `scripts/sora2_claim_recipient_table.py` read it, and hand over each burn's
//! [`Remark`] in a [`BurnRemark`], with its transaction hash typed as SORA 2's
//! history gives it (32 bytes, one spelling). A remark that cannot be read
//! keeps its original bytes and its burn goes to review. A claim decision
//! ([`decide_claims`]) takes:
//!
//! - the burns read from SORA 2's finalized history ([`VerifiedBurns`]), from
//!   which it derives the burn count, recipient and amount, never from the
//!   request;
//! - the current payment exclusions ([`PaymentExclusions`]): the consumed set
//!   at `H`, every claim applied after `H`, and the claim application's store
//!   with its reservations, so it cannot pay without them;
//! - `R` with evidence that its `D` is the complete derived inventory at `H`
//!   ([`ClaimRekey`]); without the evidence no version 1 recipient is paid.
//!
//! While section 11 item 20 is open, the conservative default is to hold
//! all automatic payments until each applied XOR mint with an unreadable burn
//! hash is reconciled. Of several eligible requests for one burn, only
//! one is payable, selected independently of the batch order.
//! The offline decision is stateless. After the last finalized version 1
//! issuance block, [`iroha_claim_issuer`] uses only the approved frozen lookup and
//! canonical version 2 parser. It reserves a burn before signing and durably
//! retains the exact signed intent until certified settlement, rejection
//! or a complete finalized history proving expiry without payment.
//!
//! `fixtures/account/sora2_claim_recipient_vectors.json` pins the answers of
//! this module and of the Python tool: both give the answers pinned for every
//! case.
//!
//! The claim path lives outside the node (section 9.3.6). This module is its
//! reference implementation over the predecessor decoder and the data model's
//! commitment codec, and no node, Torii route or SDK calls it; `remark_v1` is
//! deleted at the version 1 issuance end (plan step 6).

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use iroha_claim_issuer::{
    BurnRemark, CLAIM_CHAIN_DISCRIMINANT, ClaimRecipient, ClaimRequest, LiteralReview,
    RESERVATION_START_BLOCK, Remark, Sora2TxHash, check_literal_whitespace, resolve_v2,
};
use iroha_data_model::{
    account::{commitment::AccountIdBytes, protocol_domains::ProtocolDomain},
    asset::AssetDefinitionId,
};
use iroha_primitives::numeric::{Numeric, Quantity, XOR_QUANTITY_SCALE, XorQuantity};
use sha2::{Digest as _, Sha256};
use thiserror::Error;

use super::{
    AdoptionRekey, RekeyRefusal, RetiredRefusalCategory, domain_text,
    predecessor::PredecessorAddressError,
};

mod freeze;
pub use freeze::freeze;
mod remark_v1;
#[cfg(test)]
mod tests;

/// The domain of [`DerivedInventory::of`]'s digest.
pub const DERIVED_INVENTORY_DOMAIN: &[u8] = b"iroha:sora2-claim:derived-inventory:v1";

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
// A derived account's review names the protocol ID it maps to.
#[allow(variant_size_differences)]
#[derive(Clone, Copy, Debug, Error)]
pub enum RecipientReview {
    /// A noncanonical remark or invalid current commitment.
    #[error(transparent)]
    Literal(#[from] LiteralReview),
    /// Version 1: the retired-layout parser refuses the literal (a
    /// non-canonical header or encoding, an invalid key, a policy that breaks
    /// section 3.2, an unassigned curve, a malformed or wrong-network literal,
    /// a commitment-form literal, or a literal over the bound).
    #[error(
        "version 1 recipient refused as {category}: {0}",
        category = RetiredRefusalCategory::of(.0).as_str()
    )]
    RetiredLiteral(PredecessorAddressError),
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
}

/// Resolve a remark recipient with the parser its version selects. A version
/// 1 literal is bounded first, its surrounding whitespace included, then
/// checked for that whitespace; a version 2 literal is checked for
/// whitespace, then section 2's parser bounds it.
///
/// # Errors
///
/// The [`RecipientReview`] reason when the recipient goes to manual review.
pub fn resolve_recipient(
    version: ClaimRemarkVersion,
    recipient: &str,
    rekey: &AdoptionRekey,
) -> Result<ResolvedRecipient, RecipientReview> {
    match version {
        ClaimRemarkVersion::V1 => remark_v1::resolve(recipient, rekey),
        ClaimRemarkVersion::V2 => Ok(ResolvedRecipient {
            retired: None,
            recipient: resolve_v2(recipient)?,
        }),
    }
}

/// One mint of a Minamoto transaction that carries a SORA 2 burn hash, as read
/// from the block history. An applied transaction has one record per mint it
/// executed, of any asset, including mints by contracts and triggers. A
/// rejected transaction has one per mint its instructions name. Only an applied
/// mint of the network XOR definition consumes a burn.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    norito::Encode,
    norito::Decode,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha::minamoto::CommittedClaimV1")]
pub struct CommittedClaim {
    /// The block height.
    pub height: u64,
    /// Whether the transaction was applied. Only applied mints count as
    /// consumed (open item 20).
    pub applied: bool,
    /// The `sora_v2_claim_tx_hash` metadata value as committed.
    pub sora2_tx_hash: String,
    /// The `sora_nexus_claim_recipient` metadata value as committed: an I105
    /// literal or an alias.
    pub recipient_literal: String,
    /// The transaction's signing authority: at or below `H` retired ID bytes,
    /// above `H` the adopted 50-byte ID. It never decides whether a mint
    /// counts as a payment.
    pub authority: Vec<u8>,
    /// The minted asset definition. Re-keying does not change it.
    pub definition: AssetDefinitionId,
    /// The mint's destination account: at or below `H` retired ID bytes, read
    /// with the archived predecessor release; above `H` the adopted 50-byte
    /// ID. The consumed set's recipient is this account, not the metadata
    /// string.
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
    /// The signing authority, as retired ID bytes.
    pub authority: Vec<u8>,
    /// The mint's destination, as retired ID bytes.
    pub destination: Vec<u8>,
    /// `R` of the destination, once carried.
    pub carried_destination: Option<AccountIdBytes>,
    /// The minted amount.
    pub amount: Numeric,
}

/// Why a hash is held from payment until it is reconciled (section 9.3.5,
/// plan step 3), in the order the recipient table lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Error)]
pub enum PaymentHold {
    /// An applied XOR mint for the hash after the checkpoint, or the claim
    /// application's own payment since.
    #[error("the SORA 2 burn was claimed after the checkpoint")]
    ClaimedAfterCheckpoint,
    /// The claim application's store marks the hash claimed (a durable
    /// reservation or a payment) while no applied claim at or below the
    /// checkpoint consumes it.
    #[error("the claim application's store marks the SORA 2 burn claimed")]
    ReservedInStore,
    /// The claim application's store marks claimed a value the executor would
    /// not accept as a hash, which may name any burn: every claim waits for
    /// reconciliation.
    #[error("the claim application's store marks an unreadable hash claimed")]
    UnresolvedStoreRecord,
    /// An applied XOR mint on either side of the checkpoint cannot be
    /// attributed to a burn. Hold all payments pending reconciliation (open
    /// item 20).
    #[error("an applied claim has an unreadable SORA 2 transaction hash")]
    UnresolvedAppliedClaim,
}

impl PaymentHold {
    /// The code of `scripts/sora2_claim_recipient_table.py`'s `payment_holds`.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::ClaimedAfterCheckpoint => "claimed_after_height",
            Self::ReservedInStore => "store_claimed_not_consumed_at_height",
            Self::UnresolvedStoreRecord => "store_has_unparseable_claimed_hash",
            Self::UnresolvedAppliedClaim => "unparseable_applied_claim_hash",
        }
    }
}

/// Why the claim application refuses a claim.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum ClaimRefusal {
    /// The value is not a SORA 2 transaction hash the executor accepts.
    #[error("not a SORA 2 transaction hash the executor accepts")]
    NotAClaimHash,
    /// The burn was claimed at or below the checkpoint.
    #[error("the SORA 2 burn was already claimed")]
    AlreadyClaimed,
    /// The hash is held until it is reconciled.
    #[error("payment held: {0}")]
    Held(PaymentHold),
    /// The SORA 2 transaction holds no burn, so it reserves nothing.
    #[error("the SORA 2 transaction holds no burn")]
    NoBurn,
    /// Another eligible request in this call was selected for this burn.
    #[error("another request in this call was selected for this SORA 2 burn")]
    RequestedTwice,
}

/// The consumed set: every consumed SORA 2 burn, keyed by its normalized
/// transaction hash (section 9.3.5, plan step 3), with the network XOR
/// definition whose mints consume.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsumedBurns {
    checkpoint: u64,
    definition: AssetDefinitionId,
    by_hash: BTreeMap<Sora2TxHash, Vec<ConsumedClaim>>,
    unreadable: Vec<CommittedClaim>,
    other_assets: Vec<CommittedClaim>,
}

impl ConsumedBurns {
    /// The consumed set at the checkpoint: every applied mint of `definition`,
    /// the pinned network XOR, at or below `checkpoint`, kept in height order
    /// under its normalized hash, whoever signed it. Claims
    /// at one height (several in one block) are ordered by their remaining
    /// fields, so the set does not depend on the order of `claims`. A
    /// claim whose hash fails the executor's fee exemption check names no
    /// burn the set can key. Its mint is still applied and kept in
    /// [`Self::unreadable_claims`] for reconciliation, not dropped. A mint of
    /// another asset pays nobody network XOR: it is kept in
    /// [`Self::other_asset_mints`], whether or not its hash is readable.
    #[must_use]
    pub fn at_checkpoint(
        claims: &[CommittedClaim],
        checkpoint: u64,
        definition: &AssetDefinitionId,
    ) -> Self {
        let mut consumed = Self {
            checkpoint,
            definition: definition.clone(),
            by_hash: BTreeMap::new(),
            unreadable: Vec::new(),
            other_assets: Vec::new(),
        };
        let mut ordered: Vec<&CommittedClaim> = claims
            .iter()
            .filter(|claim| claim.applied && claim.height <= checkpoint)
            .collect();
        ordered.sort_unstable();
        for claim in ordered {
            if claim.definition != *definition {
                consumed.other_assets.push(claim.clone());
                continue;
            }
            match Sora2TxHash::normalize(&claim.sora2_tx_hash) {
                Some(hash) => consumed.record(
                    hash,
                    ConsumedClaim {
                        height: claim.height,
                        recipient_literal: claim.recipient_literal.clone(),
                        authority: claim.authority.clone(),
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

    /// Applied XOR mints whose hash value names no SORA 2 transaction the
    /// executor accepts, listed for reconciliation with the claim
    /// application's store.
    #[must_use]
    pub fn unreadable_claims(&self) -> &[CommittedClaim] {
        &self.unreadable
    }

    /// Applied mints of other assets that carry a burn hash, in order. Evidence
    /// only: they consume, hold and block nothing, and their accounts are not
    /// mapped through `R`.
    #[must_use]
    pub fn other_asset_mints(&self) -> &[CommittedClaim] {
        &self.other_assets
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

    /// Record a consumption in the checkpoint extract.
    fn record(&mut self, hash: Sora2TxHash, claim: ConsumedClaim) {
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

/// The applied mints of `definition` whose signing authority is not in
/// `expected`, the accounts approved to sign claims, in order. For the report
/// only: each still counts as a payment, because paying twice is worse than
/// stopping.
#[must_use]
pub fn unexpected_authorities(
    claims: &[CommittedClaim],
    definition: &AssetDefinitionId,
    expected: &BTreeSet<Vec<u8>>,
) -> Vec<CommittedClaim> {
    let mut found: Vec<CommittedClaim> = claims
        .iter()
        .filter(|claim| {
            claim.applied && claim.definition == *definition && !expected.contains(&claim.authority)
        })
        .cloned()
        .collect();
    found.sort_unstable();
    found
}

/// A record of the claim application's store export.
#[derive(Clone, Debug, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::minamoto::ClaimStoreRecordV1")]
pub struct ClaimStoreRecord {
    /// The `sora_v2_claim_tx_hash` value the store keeps.
    pub sora2_tx_hash: String,
    /// Whether the store marks it claimed: reserved before signing, or paid.
    pub claimed: bool,
}

/// What excludes a SORA 2 burn from payment now (section 9.3.5, plan step 3):
/// the consumed set at the checkpoint, the claims applied after it, and the
/// claim application's store. It has no empty default: a decision is made
/// against all three, and the claim application records its own payments and
/// reservations in them before the next decision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaymentExclusions {
    consumed: ConsumedBurns,
    claimed_after: BTreeSet<Sora2TxHash>,
    reserved: BTreeSet<Sora2TxHash>,
    unresolved: Vec<String>,
    unreadable_later: Vec<CommittedClaim>,
    other_assets_later: Vec<CommittedClaim>,
}

impl PaymentExclusions {
    /// The exclusions from `consumed`, the consumed set at the checkpoint
    /// ([`ConsumedBurns::at_checkpoint`], carried or not); `later`, the claims
    /// committed after the checkpoint and the claim application's payments
    /// since, of which the applied mints of the set's XOR definition hold their
    /// burns; and `store`, the
    /// claim application's store export, whose claimed records hold their
    /// burns unless consumed at the checkpoint, and whose claimed records with
    /// an unreadable hash hold every burn. An applied XOR mint with unreadable
    /// metadata also holds every burn until the operator reconciles it, on
    /// either side of the checkpoint. A mint of another asset holds nothing.
    #[must_use]
    pub fn new(
        consumed: ConsumedBurns,
        later: &[CommittedClaim],
        store: &[ClaimStoreRecord],
    ) -> Self {
        let mut claimed_after = BTreeSet::new();
        let mut unreadable_later = Vec::new();
        let mut other_assets_later = Vec::new();
        for claim in later.iter().filter(|claim| claim.applied) {
            if claim.definition != consumed.definition {
                other_assets_later.push(claim.clone());
                continue;
            }
            match Sora2TxHash::normalize(&claim.sora2_tx_hash) {
                Some(hash) => {
                    claimed_after.insert(hash);
                }
                None => unreadable_later.push(claim.clone()),
            }
        }
        unreadable_later.sort_unstable();
        other_assets_later.sort_unstable();
        let mut reserved = BTreeSet::new();
        let mut unresolved = Vec::new();
        for record in store.iter().filter(|record| record.claimed) {
            match Sora2TxHash::normalize(&record.sora2_tx_hash) {
                Some(hash) if !consumed.contains(&hash) => {
                    reserved.insert(hash);
                }
                Some(_) => {}
                None => unresolved.push(record.sora2_tx_hash.clone()),
            }
        }
        unresolved.sort();
        Self {
            consumed,
            claimed_after,
            reserved,
            unresolved,
            unreadable_later,
            other_assets_later,
        }
    }

    /// The consumed set at the checkpoint.
    #[must_use]
    pub fn consumed(&self) -> &ConsumedBurns {
        &self.consumed
    }

    /// The store values marked claimed that the executor would not accept.
    #[must_use]
    pub fn unresolved_store_records(&self) -> &[String] {
        &self.unresolved
    }

    /// Applied XOR mints without readable hashes after the checkpoint. Earlier
    /// ones are kept by [`ConsumedBurns::unreadable_claims`].
    #[must_use]
    pub fn unreadable_later_claims(&self) -> &[CommittedClaim] {
        &self.unreadable_later
    }

    /// Applied mints of other assets after the checkpoint, evidence only.
    /// Earlier ones are kept by [`ConsumedBurns::other_asset_mints`].
    #[must_use]
    pub fn other_asset_later_mints(&self) -> &[CommittedClaim] {
        &self.other_assets_later
    }

    /// The holds on a hash, in the order the recipient table lists them.
    #[must_use]
    pub fn holds(&self, hash: &Sora2TxHash) -> Vec<PaymentHold> {
        let mut holds = Vec::new();
        if self.claimed_after.contains(hash) {
            holds.push(PaymentHold::ClaimedAfterCheckpoint);
        }
        if self.reserved.contains(hash) {
            holds.push(PaymentHold::ReservedInStore);
        }
        if !self.unresolved.is_empty() {
            holds.push(PaymentHold::UnresolvedStoreRecord);
        }
        // Conservative default while section 11 item 20 is open. An applied
        // mint with no readable burn hash can correspond to any payment.
        if !self.consumed.unreadable.is_empty() || !self.unreadable_later.is_empty() {
            holds.push(PaymentHold::UnresolvedAppliedClaim);
        }
        holds
    }
}

/// Why the claim application must refuse a claim of the hash `value` now,
/// from the hash alone: not a hash the executor accepts, consumed at the
/// checkpoint, then the first hold of `exclusions`. `None` leaves the decision
/// to the burns ([`decide_claims`]).
#[must_use]
pub fn claim_refusal(value: &str, exclusions: &PaymentExclusions) -> Option<ClaimRefusal> {
    let Some(hash) = Sora2TxHash::normalize(value) else {
        return Some(ClaimRefusal::NotAClaimHash);
    };
    hash_refusal(&hash, exclusions)
}

fn hash_refusal(hash: &Sora2TxHash, exclusions: &PaymentExclusions) -> Option<ClaimRefusal> {
    if exclusions.consumed.contains(hash) {
        return Some(ClaimRefusal::AlreadyClaimed);
    }
    exclusions
        .holds(hash)
        .first()
        .copied()
        .map(ClaimRefusal::Held)
}

/// Why burn records are not a SORA 2 history.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum BurnHistoryError {
    /// Two records name one burn.
    #[error("burn {index} of SORA 2 transaction {hash} repeats", hash = .0.to_hex(), index = .1)]
    RepeatedBurn(Sora2TxHash, u32),
    /// A burned amount below zero.
    #[error("burn {index} of SORA 2 transaction {hash} has a negative amount", hash = .0.to_hex(), index = .1)]
    NegativeAmount(Sora2TxHash, u32),
}

/// The burns read from SORA 2's finalized history: what a claim decision
/// derives its burn count, recipient and amount from. Each burn has a typed
/// hash, so every burn of a transaction counts in its transaction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VerifiedBurns {
    by_hash: BTreeMap<Sora2TxHash, Vec<BurnRemark>>,
}

impl VerifiedBurns {
    /// Index `burns` by hash, each transaction's burns in burn index order.
    /// Cloning a record shares its remark allocation with the source.
    ///
    /// # Errors
    ///
    /// Two records with one hash and burn index, or a negative amount, which
    /// SORA 2's history cannot hold: the input is refused whole.
    pub fn new(burns: &[BurnRemark]) -> Result<Self, BurnHistoryError> {
        let mut verified = Self::default();
        for burn in burns {
            if burn.amount.mantissa().is_negative() {
                return Err(BurnHistoryError::NegativeAmount(
                    burn.sora2_tx_hash,
                    burn.burn_index,
                ));
            }
            let transaction = verified.by_hash.entry(burn.sora2_tx_hash).or_default();
            match transaction.binary_search_by_key(&burn.burn_index, |known| known.burn_index) {
                Ok(_) => {
                    return Err(BurnHistoryError::RepeatedBurn(
                        burn.sora2_tx_hash,
                        burn.burn_index,
                    ));
                }
                Err(at) => transaction.insert(at, burn.clone()),
            }
        }
        Ok(verified)
    }

    /// The burns of one SORA 2 transaction, in burn index order.
    #[must_use]
    pub fn burns(&self, hash: &Sora2TxHash) -> &[BurnRemark] {
        self.by_hash.get(hash).map_or(&[], Vec::as_slice)
    }

    /// Every burn, in the recipient table's order: SORA 2 block, hash, burn
    /// index.
    #[must_use]
    pub fn in_table_order(&self) -> Vec<&BurnRemark> {
        let mut burns: Vec<&BurnRemark> = self.by_hash.values().flatten().collect();
        burns.sort_by_key(|burn| (burn.sora2_block, burn.sora2_tx_hash, burn.burn_index));
        burns
    }
}

/// Evidence that a re-keying table's `D` is the complete derived inventory at
/// the checkpoint: its height, count and digest, as published with the State
/// inventory at `H` (section 9.3.1, adoption blocker 2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DerivedInventory {
    /// The checkpoint height.
    pub height: u64,
    /// The number of `D` entries.
    pub count: u64,
    /// SHA-256 over [`DERIVED_INVENTORY_DOMAIN`], then for each entry in the
    /// byte order of its retired ID: the retired ID, the domain's bytes and
    /// the number of fields, then each field; every byte string preceded by
    /// its length, every length and count an unsigned 64-bit big-endian
    /// integer (`derived_inventory_sha256` in
    /// `scripts/sora2_claim_recipient_table.py`).
    pub sha256: [u8; 32],
}

impl DerivedInventory {
    /// The inventory of `rekey`'s `D` at `height`, as its publisher computes
    /// it.
    #[must_use]
    pub fn of(rekey: &AdoptionRekey, height: u64) -> Self {
        fn length(value: usize) -> [u8; 8] {
            u64::try_from(value)
                .expect("a length fits in 64 bits")
                .to_be_bytes()
        }
        let mut digest = Sha256::new();
        digest.update(DERIVED_INVENTORY_DOMAIN);
        for (retired, entry) in &rekey.derived {
            let domain = entry.domain.as_bytes();
            digest.update(length(retired.len()));
            digest.update(retired);
            digest.update(length(domain.len()));
            digest.update(domain);
            digest.update(length(entry.fields.len()));
            for field in &entry.fields {
                digest.update(length(field.len()));
                digest.update(field);
            }
        }
        Self {
            height,
            count: u64::try_from(rekey.derived.len()).expect("a count fits in 64 bits"),
            sha256: digest.finalize().into(),
        }
    }
}

/// Why derived inventory evidence does not match a re-keying table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("the derived inventory evidence {evidence:?} does not match D at {checkpoint}: {actual:?}")]
pub struct DerivedInventoryMismatch {
    /// The checkpoint the claims are decided at.
    pub checkpoint: u64,
    /// The evidence given.
    pub evidence: DerivedInventory,
    /// The inventory of the table's `D`.
    pub actual: DerivedInventory,
}

/// `R` as claim decisions use it: the re-keying table, and whether evidence
/// shows that its `D` is the complete derived inventory at the checkpoint.
/// Without the evidence a version 1 recipient that would be paid goes to
/// review ([`TableReview::DerivedInventoryUnattested`]), because a derived
/// account cannot be recognized from its bytes.
#[derive(Clone, Copy, Debug)]
pub struct ClaimRekey<'a> {
    rekey: &'a AdoptionRekey,
    attested_at: Option<u64>,
}

impl<'a> ClaimRekey<'a> {
    /// `rekey` with `evidence` for its `D` at `checkpoint`. The caller must
    /// authenticate the independently published inventory. Computing a
    /// digest from the supplied rows alone cannot establish completeness.
    /// Payment also requires that the consumed set names this checkpoint.
    ///
    /// # Errors
    ///
    /// [`DerivedInventoryMismatch`] when the evidence names another height,
    /// count or digest than `rekey`'s `D` at `checkpoint` has.
    pub fn attested(
        rekey: &'a AdoptionRekey,
        evidence: &DerivedInventory,
        checkpoint: u64,
    ) -> Result<Self, DerivedInventoryMismatch> {
        let actual = DerivedInventory::of(rekey, checkpoint);
        if *evidence != actual {
            return Err(DerivedInventoryMismatch {
                checkpoint,
                evidence: *evidence,
                actual,
            });
        }
        Ok(Self {
            rekey,
            attested_at: Some(checkpoint),
        })
    }

    /// `rekey` without evidence for its `D`: no version 1 recipient is paid.
    #[must_use]
    pub const fn unattested(rekey: &'a AdoptionRekey) -> Self {
        Self {
            rekey,
            attested_at: None,
        }
    }

    /// The re-keying table.
    #[must_use]
    pub const fn rekey(&self) -> &'a AdoptionRekey {
        self.rekey
    }

    /// Whether its `D` is attested.
    #[must_use]
    pub const fn is_attested(&self) -> bool {
        self.attested_at.is_some()
    }
}

/// What a claim pays: the burn's own recipient and amount.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaimPayment {
    /// The SORA 2 transaction hash, which the claim application reserves
    /// durably before it signs the mint.
    pub sora2_tx_hash: Sora2TxHash,
    /// The burn's SORA 2 block.
    pub sora2_block: u64,
    /// The burned amount, exactly, as the network XOR quantity: one Minamoto
    /// XOR per burned XOR.
    pub amount: XorQuantity,
    /// The remark's recipient, resolved.
    pub recipient: ResolvedRecipient,
}

/// What the claim application does with a claim request.
#[derive(Clone, Debug)]
pub enum ClaimDecision<'a> {
    /// Refused.
    Refuse(ClaimRefusal),
    /// The burn goes to manual review (several burns in its transaction, a
    /// block before [`RESERVATION_START_BLOCK`], an amount that is not a
    /// network XOR quantity, an unreadable remark, an unknown remark version,
    /// its recipient, or a version 1 recipient without evidence for `D`).
    ReviewBurn(TableReview),
    /// The request names a recipient other than the burn's: manual review,
    /// never a payment to either.
    ReviewStatedRecipient {
        /// Borrow the request's literal even when it is arbitrarily long.
        stated: &'a str,
        /// The original remark, shared with the verified burn.
        remark: Arc<Remark>,
    },
    /// Pay this burn.
    Pay(ClaimPayment),
}

/// Decide claim requests against the verified burns, the current payment
/// exclusions and `R` with its evidence. Each request is decided on its own,
/// in order: the hash (not a claim hash, consumed at the checkpoint, held),
/// the burns of its transaction (none is a refusal, several a review), the
/// burn's block, amount, version and recipient, then the request's stated
/// recipient. Only eligible requests compete for a payment. For one hash,
/// choose the shortest hash spelling, then byte order of the spelling and
/// stated recipient (absent first). Only identical requests tie, in which
/// case the first copy wins. The others get [`ClaimRefusal::RequestedTwice`].
/// Return decisions in request order.
///
/// A decision is not a payment. The claim application reserves the hash of
/// each payment durably before it signs the mint, records it in the
/// exclusions of its next call, and reconciles a retried request against the
/// reservation before it issues another mint (section 9.3.1, adoption blocker
/// 1): this function cannot make deciding and paying atomic.
#[must_use]
pub fn decide_claims<'a>(
    requests: &[ClaimRequest<'a>],
    burns: &VerifiedBurns,
    exclusions: &PaymentExclusions,
    rekey: &ClaimRekey<'_>,
) -> Vec<ClaimDecision<'a>> {
    let mut winners = BTreeMap::new();
    let mut decisions = Vec::with_capacity(requests.len());
    for (index, request) in requests.iter().enumerate() {
        let decision = decide_claim(request, burns, exclusions, rekey);
        if let ClaimDecision::Pay(payment) = &decision {
            let spelling = request.sora2_tx_hash;
            let priority = (spelling.len(), spelling, request.stated_recipient);
            let winner = winners
                .entry(payment.sora2_tx_hash)
                .or_insert((priority, index));
            if winner.1 != index {
                let duplicate = ClaimDecision::Refuse(ClaimRefusal::RequestedTwice);
                if priority >= winner.0 {
                    decisions.push(duplicate);
                    continue;
                }
                decisions[winner.1] = duplicate;
                *winner = (priority, index);
            }
        }
        decisions.push(decision);
    }
    decisions
}

/// One request's decision, independent of every other request.
fn decide_claim<'a>(
    request: &ClaimRequest<'a>,
    burns: &VerifiedBurns,
    exclusions: &PaymentExclusions,
    rekey: &ClaimRekey<'_>,
) -> ClaimDecision<'a> {
    let Some(hash) = Sora2TxHash::normalize(request.sora2_tx_hash) else {
        return ClaimDecision::Refuse(ClaimRefusal::NotAClaimHash);
    };
    if let Some(refusal) = hash_refusal(&hash, exclusions) {
        return ClaimDecision::Refuse(refusal);
    }
    let found = burns.burns(&hash);
    let [burn] = found else {
        return if found.is_empty() {
            ClaimDecision::Refuse(ClaimRefusal::NoBurn)
        } else {
            ClaimDecision::ReviewBurn(TableReview::SeveralBurns(found.len()))
        };
    };
    let (recipient, amount) = match burn_resolution(burn, 1, exclusions.consumed.checkpoint, rekey)
    {
        Ok(resolved) => resolved,
        Err(review) => return ClaimDecision::ReviewBurn(review),
    };
    if let Some(stated) = request.mismatched_recipient(&recipient.recipient) {
        return ClaimDecision::ReviewStatedRecipient {
            stated,
            remark: Arc::clone(&burn.remark),
        };
    }
    ClaimDecision::Pay(ClaimPayment {
        sora2_tx_hash: hash,
        sora2_block: burn.sora2_block,
        amount,
        recipient,
    })
}

/// A burn's resolution, in the order of review: several burns in its
/// transaction, a block before [`RESERVATION_START_BLOCK`], an amount that is
/// not a network XOR quantity, an unreadable remark, the remark version, the
/// recipient, then a version 1 recipient without evidence for `D`. With the
/// recipient, the exact amount to pay.
fn burn_resolution(
    burn: &BurnRemark,
    burns_in_transaction: usize,
    checkpoint: u64,
    rekey: &ClaimRekey<'_>,
) -> Result<(ResolvedRecipient, XorQuantity), TableReview> {
    if burns_in_transaction > 1 {
        return Err(TableReview::SeveralBurns(burns_in_transaction));
    }
    if burn.sora2_block < RESERVATION_START_BLOCK {
        return Err(TableReview::BeforeReservationStart(burn.sora2_block));
    }
    let amount = Quantity::try_from_numeric(burn.amount.clone())
        .ok()
        .and_then(|quantity| XorQuantity::try_from_quantity(quantity).ok())
        .ok_or_else(|| TableReview::AmountNotXorQuantity(burn.amount.scale()))?;
    if amount.as_quantity().is_zero() {
        return Err(TableReview::ZeroAmount);
    }
    let Remark::Claim {
        version: number,
        recipient,
    } = burn.remark.as_ref()
    else {
        return Err(TableReview::UnreadableRemark);
    };
    let version =
        ClaimRemarkVersion::from_number(*number).ok_or(TableReview::UnknownVersion(*number))?;
    let resolved = resolve_recipient(version, recipient, rekey.rekey)?;
    if version == ClaimRemarkVersion::V1 && rekey.attested_at != Some(checkpoint) {
        return Err(TableReview::DerivedInventoryUnattested);
    }
    Ok((resolved, amount))
}

/// Why a recipient-table entry is not paid automatically.
#[derive(Clone, Copy, Debug, Error)]
pub enum TableReview {
    /// The SORA 2 transaction holds several burns, and a claim names only the
    /// transaction.
    #[error("the SORA 2 transaction holds {0} burns")]
    SeveralBurns(usize),
    /// The burn's block is before [`RESERVATION_START_BLOCK`]: its eligibility
    /// and amount need review.
    #[error("burned in SORA 2 block {0}, before the reservation start block")]
    BeforeReservationStart(u64),
    /// The burned amount has more fractional digits (the scale given) than
    /// the network XOR quantity ([`XOR_QUANTITY_SCALE`]), or is negative.
    #[error(
        "the burned amount has {0} fractional digits; network XOR has {max}",
        max = XOR_QUANTITY_SCALE
    )]
    AmountNotXorQuantity(u32),
    /// A zero amount cannot produce a valid network XOR mint.
    #[error("zero amount cannot be minted")]
    ZeroAmount,
    /// The burn's remark is not a claim remark. The burn itself is verified.
    #[error("the burn's remark cannot be read as a claim")]
    UnreadableRemark,
    /// No recipient parser exists for the remark's version.
    #[error("remark version {0} has no recipient parser")]
    UnknownVersion(u64),
    /// The recipient goes to review.
    #[error(transparent)]
    Recipient(#[from] RecipientReview),
    /// A version 1 recipient that would be paid, read without evidence that
    /// `D` is the complete derived inventory at the checkpoint: it may be a
    /// derived account.
    #[error("version 1 recipient read without evidence for the derived table")]
    DerivedInventoryUnattested,
}

/// The review code of the shared vectors and of the Python tool.
fn review_code(review: &TableReview) -> String {
    match review {
        TableReview::SeveralBurns(_) => "several_burns".to_owned(),
        TableReview::BeforeReservationStart(_) => "before_reservation_start".to_owned(),
        TableReview::AmountNotXorQuantity(_) => "amount_not_xor_quantity".to_owned(),
        TableReview::ZeroAmount => "zero_amount".to_owned(),
        TableReview::UnreadableRemark | TableReview::UnknownVersion(_) => "remark".to_owned(),
        TableReview::DerivedInventoryUnattested => "derived_inventory_unattested".to_owned(),
        TableReview::Recipient(review) => match review {
            RecipientReview::RetiredLiteral(error) => {
                format!("retired:{}", RetiredRefusalCategory::of(error).as_str())
            }
            RecipientReview::DerivedAccount { .. } => "derived_account".to_owned(),
            RecipientReview::Literal(reason) => match reason {
                LiteralReview::SurroundingWhitespace => "surrounding_whitespace".to_owned(),
                LiteralReview::CommitmentLiteral(error) => format!("commitment:{}", error.code()),
                LiteralReview::NonCanonicalSpelling => "non_canonical_spelling".to_owned(),
                LiteralReview::ProtocolAccount => "protocol_account".to_owned(),
                LiteralReview::UnassignedCurve(_) => "unassigned_curve".to_owned(),
            },
        },
    }
}

/// One entry of the recipient table (section 9.3.5, plan step 4).
#[derive(Clone, Debug)]
pub struct RecipientTableEntry {
    /// The burn and its remark, sharing the index's original remark bytes.
    pub burn: BurnRemark,
    /// The new recipient, or the reason for review.
    pub resolution: Result<ResolvedRecipient, TableReview>,
    /// Whether the burn is consumed at the checkpoint.
    pub consumed: bool,
    /// What holds the burn now.
    pub holds: Vec<PaymentHold>,
}

impl RecipientTableEntry {
    /// The recipient to pay: a burn neither consumed nor held that resolves
    /// (one burn in its transaction, from [`RESERVATION_START_BLOCK`], a
    /// network XOR amount, a recipient that resolves, evidence for `D` for
    /// version 1).
    #[must_use]
    pub fn payable(&self) -> Option<&ResolvedRecipient> {
        if self.consumed || !self.holds.is_empty() {
            return None;
        }
        self.resolution.as_ref().ok()
    }
}

/// The recipient table over every verified burn (section 9.3.5, plan step 4),
/// in the order SORA 2 block, hash, burn index, which does not depend on the
/// input order.
///
/// Each entry is resolved as [`decide_claims`] resolves a claim of its burn,
/// except that a consumed or held burn keeps its resolution and is marked
/// instead of being refused, so the table shows the intended recipient
/// and never pays the burn again ([`RecipientTableEntry::payable`]).
#[must_use]
pub fn recipient_table(
    burns: &VerifiedBurns,
    exclusions: &PaymentExclusions,
    rekey: &ClaimRekey<'_>,
) -> Vec<RecipientTableEntry> {
    burns
        .in_table_order()
        .into_iter()
        .map(|burn| RecipientTableEntry {
            resolution: burn_resolution(
                burn,
                burns.burns(&burn.sora2_tx_hash).len(),
                exclusions.consumed.checkpoint,
                rekey,
            )
            .map(|(resolved, _)| resolved),
            consumed: exclusions.consumed.contains(&burn.sora2_tx_hash),
            holds: exclusions.holds(&burn.sora2_tx_hash),
            burn: burn.clone(),
        })
        .collect()
}

/// Each paid hash must be backed by exactly one verified burn and one applied
/// XOR mint to its carried destination for the exact entitlement. Check in both
/// directions so that a paid hash absent from the burn export cannot disappear.
pub(crate) fn verify_consumed(
    recipients: &[RecipientTableEntry],
    exclusions: &PaymentExclusions,
) -> bool {
    let mut matched = 0;
    for row in recipients.iter().filter(|row| row.consumed) {
        let [paid] = exclusions.consumed().claims(&row.burn.sora2_tx_hash) else {
            return false;
        };
        let Ok(recipient) = &row.resolution else {
            return false;
        };
        if paid.carried_destination != Some(recipient.recipient.id())
            || paid.amount != row.burn.amount
        {
            return false;
        }
        matched += 1;
    }
    matched == exclusions.consumed().len()
}
