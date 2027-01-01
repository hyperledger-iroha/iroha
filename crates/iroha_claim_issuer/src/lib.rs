//! Minamoto XOR claim issuance after version 1 issuance closes.
//!
//! It reads an immutable published lookup, which no program of this release writes, and
//! authenticates the published Norito file with the independently approved
//! digest before decoding it. A historical request is a lookup by burn hash,
//! never a new reading of a retired literal.
//!
//! Every issuer uses the same [`CertifiedHistory`] authority for both chains
//! and atomic payment reservations. Every submission, including a retry, requires
//! verified mint and recipient access at the same certified heads as the reservation.
//! Each local journal needs an operator-owned
//! directory with exclusive locks, atomic rename and durable file and directory
//! sync. The signer only signs locally. The caller may broadcast only the
//! exact envelope returned by [`Outcome::Submit`].

use std::{collections::BTreeMap, sync::Arc};

use iroha_data_model::{
    account::{AccountId, MultisigPolicy, curve::CurveId},
    crypto_admission_policy::CryptoAdmissionPolicyV1,
};
use iroha_primitives::numeric::{Numeric, Quantity, XorQuantity};
use norito::{Decode, Encode};
use sha2::{Digest as _, Sha256};
use thiserror::Error;

mod claim;
pub use claim::{
    BurnRemark, CLAIM_CHAIN_DISCRIMINANT, CLAIM_REMARK_TYPE, ClaimRecipient, ClaimRequest,
    LiteralReview, RESERVATION_START_BLOCK, Remark, Sora2TxHash, check_literal_whitespace,
    resolve_v2,
};

pub mod custody;
mod journal;
pub use journal::{
    CertifiedHistory, ClaimService, FinalizedHeads, HistoryView, MintReceipt, Outcome, Reservation,
    SubmissionRequest, Supersession,
};
#[cfg(test)]
mod tests;

/// Approved lineage of an immutable, finalized cut of the two ledgers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::minamoto::claim::FreezeAnchorV1")]
pub struct FreezeAnchor {
    /// Minamoto's exact genesis-header network ID.
    pub network: [u8; 32],
    /// Minamoto adoption height H.
    pub checkpoint: u64,
    /// Certified Minamoto block hash at H.
    pub checkpoint_hash: [u8; 32],
    /// Last SORA 2 height permitted to issue version 1 remarks, inclusive.
    pub cutoff: u64,
    /// Finalized SORA 2 block hash at that height.
    pub cutoff_hash: [u8; 32],
}

/// Failures stop issuance. In particular no I/O failure authorizes resubmission
/// with a different transaction.
#[derive(Debug, Error)]
pub enum ServiceError {
    /// The source table or its independently authenticated digest disagrees.
    #[error("unapproved or inconsistent frozen claim table")]
    Freeze,
    /// A finalized source, exclusion, receipt or current mint access could not be verified.
    #[error("missing, stale or contradictory certified claim history")]
    Evidence,
    /// The supplied signature, mint, recipient, network or authority differs.
    #[error("invalid claim transaction")]
    Transaction,
    /// Refuse an inconsistent store, including one opened with a new approval.
    #[error("claim journal does not match the approved issuance context")]
    Journal,
    /// Storage access or durability failed.
    #[error(transparent)]
    Storage(#[from] std::io::Error),
    /// Refuse undecodable or unencodable records.
    #[error(transparent)]
    Wire(#[from] norito::Error),
}

/// Current signing access authenticated by [`CertifiedHistory::verify_issuance`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IssuanceAccess {
    /// Ordinary crypto admission policy committed at the certified Minamoto head.
    pub crypto: CryptoAdmissionPolicyV1,
    /// Exact registered controller policy of a live multisig destination.
    /// Single-key destinations carry no multisig policy.
    pub registered_multisig: Option<MultisigPolicy>,
}

/// Check a signing account against the committed policy at adoption or issuance.
/// A single-key commitment exposes its algorithm. A multisig needs its exact
/// canonical policy and every member must retain signing access, even when a
/// subset could still reach quorum.
///
/// # Errors
/// Returns [`ServiceError::Evidence`] for an invalid or disallowed key or policy,
/// an unassigned curve, a protocol account or a missing or mismatched controller.
pub fn validate_signing_account(
    crypto: &CryptoAdmissionPolicyV1,
    account: &AccountId,
    multisig: Option<&MultisigPolicy>,
) -> Result<(), ServiceError> {
    crypto.validate().map_err(|_| ServiceError::Evidence)?;
    // The borrowed binding checks class, presence, size, canonical member
    // order, weights, threshold and the commitment without copying the policy.
    let Some(policy) = account
        .bind_signer_policy(multisig)
        .map_err(|_| ServiceError::Evidence)?
    else {
        let algorithm = account
            .single_key_algorithm()
            .map_err(|_| ServiceError::Evidence)?;
        return crypto
            .allows(algorithm)
            .then_some(())
            .ok_or(ServiceError::Evidence);
    };
    for member in policy.members() {
        let (algorithm, bytes) = member
            .public_key()
            .try_to_bytes()
            .map_err(|_| ServiceError::Evidence)?;
        if !crypto.allows(algorithm) {
            return Err(ServiceError::Evidence);
        }
        CurveId::from_algorithm(algorithm)
            .admit_public_key(bytes)
            .map_err(|_| ServiceError::Evidence)?;
    }
    Ok(())
}

#[derive(Clone, Debug, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::minamoto::claim::RowV1")]
struct Row {
    hash: [u8; 32],
    index: u32,
    block: u64,
    remark: Remark,
    amount: Numeric,
    destination: Option<String>,
    policy: Option<MultisigPolicy>,
    review: Option<String>,
}

#[derive(Debug, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::minamoto::claim::TableV1")]
struct Table {
    anchor: FreezeAnchor,
    rows: Vec<Row>,
    consumed: Vec<[u8; 32]>,
    reserved: Vec<[u8; 32]>,
}

/// Public evidence for an individual burn, including exceptional and held
/// cases. The status is historical. Only fresh certified history can authorize
/// a payment after adoption.
#[derive(Clone, Copy, Debug)]
pub struct FrozenBurn<'a> {
    /// Canonical transaction identity.
    pub hash: Sora2TxHash,
    /// Burn index in this transaction.
    pub index: u32,
    /// Finalized SORA 2 height.
    pub block: u64,
    /// Original remark retained for audit, including one that cannot be read.
    pub remark: &'a Remark,
    /// Original exact burn amount, including unrepresentable cases.
    pub amount: &'a Numeric,
    /// Canonical destination for resolved recipients.
    pub destination: Option<&'a str>,
    /// Stable reason code for unresolved recipients.
    pub review: Option<&'a str>,
    /// Applied mint through H.
    pub consumed: bool,
    /// Unresolved hold carried from the issuer at H.
    pub reserved: bool,
}

/// An audited source burn and its independently reproduced disposition.
/// A manual review row retains the original burn and a stable reason code.
pub struct PublicationRow {
    /// Immutable finalized burn, in source order.
    pub burn: BurnRemark,
    /// The current spending identity or reason to require manual review.
    pub recipient: Result<ClaimRecipient, String>,
}

/// The verified source table. All decisions through the cut use its exact rows.
#[derive(Debug)]
pub struct FrozenRecipients {
    bytes: Vec<u8>,
    digest: [u8; 32],
    table: Table,
    // A hash with more than one burn stays in the inventory for review.
    index: BTreeMap<[u8; 32], Option<usize>>,
}

impl FrozenRecipients {
    /// Encode an inventory for independent reproduction and approval. This
    /// checks internal consistency only. The importer verifies completeness,
    /// mapping and source evidence before proposing any digest. Issuers must
    /// obtain the approved digest independently.
    ///
    /// # Errors
    /// Rejects unordered rows, inconsistent dispositions and invalid exclusions.
    pub fn prepare(
        anchor: FreezeAnchor,
        rows: impl IntoIterator<Item = PublicationRow>,
        consumed: impl IntoIterator<Item = Sora2TxHash>,
        reserved: impl IntoIterator<Item = Sora2TxHash>,
    ) -> Result<Self, ServiceError> {
        let rows = rows
            .into_iter()
            .map(|PublicationRow { burn, recipient }| {
                let (destination, policy, review) = match recipient {
                    Ok(recipient) => {
                        let destination = recipient.id().to_i105(CLAIM_CHAIN_DISCRIMINANT);
                        let policy = match recipient {
                            ClaimRecipient::Multisig { policy, .. } => policy,
                            ClaimRecipient::SingleKey(_) => None,
                        };
                        (Some(destination), policy, None)
                    }
                    Err(reason) => (None, None, Some(reason)),
                };
                Row {
                    hash: *burn.sora2_tx_hash.as_bytes(),
                    index: burn.burn_index,
                    block: burn.sora2_block,
                    remark: Arc::unwrap_or_clone(burn.remark),
                    amount: burn.amount,
                    destination,
                    policy,
                    review,
                }
            })
            .collect();
        let table = Table {
            anchor,
            rows,
            consumed: consumed.into_iter().map(|hash| *hash.as_bytes()).collect(),
            reserved: reserved.into_iter().map(|hash| *hash.as_bytes()).collect(),
        };
        let bytes = norito::encode_canonical(&table)?;
        Self::open(&bytes, freeze_digest(&bytes))
    }

    /// Check against the governance commitment before interpreting any row.
    ///
    /// # Errors
    /// Refuses a different digest, noncanonical framing or inconsistent inventory.
    pub fn open(bytes: &[u8], approved_digest: [u8; 32]) -> Result<Self, ServiceError> {
        if freeze_digest(bytes) != approved_digest {
            return Err(ServiceError::Freeze);
        }
        let table: Table = norito::decode_canonical(bytes)?;
        let anchor = table.anchor;
        if anchor.network == [0; 32]
            || anchor.checkpoint == 0
            || anchor.checkpoint_hash == [0; 32]
            || anchor.cutoff < RESERVATION_START_BLOCK
            || anchor.cutoff_hash == [0; 32]
            || !table.consumed.windows(2).all(|pair| pair[0] < pair[1])
            || !table.reserved.windows(2).all(|pair| pair[0] < pair[1])
        {
            return Err(ServiceError::Freeze);
        }
        let mut index = BTreeMap::new();
        let mut previous = None;
        for (i, row) in table.rows.iter().enumerate() {
            let key = (row.block, row.hash, row.index);
            if row.block > anchor.cutoff
                || previous.is_some_and(|prev| prev >= key)
                || row.review.is_some() == row.destination.is_some()
                || (row.policy.is_some() && row.destination.is_none())
                || (row.destination.is_some() && row.entitlement().is_none())
            {
                return Err(ServiceError::Freeze);
            }
            previous = Some(key);
            index
                .entry(row.hash)
                .and_modify(|entry| *entry = None)
                .or_insert(Some(i));
        }
        for hash in &table.consumed {
            let Some(Some(i)) = index.get(hash) else {
                return Err(ServiceError::Freeze);
            };
            if table.rows[*i].destination.is_none() || table.reserved.binary_search(hash).is_ok() {
                return Err(ServiceError::Freeze);
            }
        }
        Ok(Self {
            bytes: bytes.to_vec(),
            digest: approved_digest,
            table,
            index,
        })
    }

    /// The exact, header-framed bytes to publish and preserve after adoption.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Domain-separated SHA-256 commitment for governance.
    #[must_use]
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }

    /// Exact lineage and heights bound by this file.
    #[must_use]
    pub fn anchor(&self) -> FreezeAnchor {
        self.table.anchor
    }

    /// Iterate published evidence in block, transaction and burn-index order.
    /// This preserves even a disputed row for independent manual review.
    pub fn rows(&self) -> impl ExactSizeIterator<Item = FrozenBurn<'_>> {
        self.table.rows.iter().map(|row| FrozenBurn {
            hash: Sora2TxHash::from_bytes(row.hash),
            index: row.index,
            block: row.block,
            remark: &row.remark,
            amount: &row.amount,
            destination: row.destination.as_deref(),
            review: row.review.as_deref(),
            consumed: self.table.consumed.binary_search(&row.hash).is_ok(),
            reserved: self.table.reserved.binary_search(&row.hash).is_ok(),
        })
    }

    /// Lookup without re-parsing an old address. A resolved row still requires
    /// current payment and reservation checks before it can be submitted.
    #[must_use]
    pub fn lookup(&self, hash: Sora2TxHash) -> Lookup {
        if self.table.consumed.binary_search(hash.as_bytes()).is_ok() {
            return Lookup::Consumed;
        }
        match self.index.get(hash.as_bytes()) {
            None => Lookup::Missing,
            Some(None) => Lookup::Review,
            Some(Some(index)) => self.table.rows[*index]
                .entitlement()
                .map(Box::new)
                .map_or(Lookup::Review, Lookup::Resolved),
        }
    }
}

fn freeze_digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"iroha:minamoto:frozen-sora2-recipients:v1\0")
        .chain_update(bytes)
        .finalize()
        .into()
}

/// Resolution alone does not authorize payment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lookup {
    /// Already paid on Minamoto through H.
    Consumed,
    /// Missing from finalized history through the cutoff.
    Missing,
    /// Ambiguous, invalid or exceptional burn requiring adjudication.
    Review,
    /// A unique, eligible recipient, subject to payment exclusions.
    Resolved(Box<Entitlement>),
}

/// Payment details obtained solely from authenticated history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entitlement {
    /// Source hash, shared by all accepted spellings.
    pub hash: Sora2TxHash,
    /// Canonical recipient and, for retired multisig recipients, their policy.
    pub recipient: ClaimRecipient,
    /// Exact amount without rounding.
    pub amount: XorQuantity,
}

impl Row {
    fn entitlement(&self) -> Option<Entitlement> {
        let Remark::Claim {
            version: version @ (1 | 2),
            recipient: literal,
        } = &self.remark
        else {
            return None;
        };
        if self.block < RESERVATION_START_BLOCK {
            return None;
        }
        let destination = self.destination.as_ref()?;
        if *version == 2 && literal != destination {
            return None;
        }
        let mut recipient = resolve_v2(destination).ok()?;
        match (&mut recipient, *version, &self.policy) {
            (ClaimRecipient::Multisig { id, policy }, 1, Some(approved)) => {
                if AccountId::new_multisig(approved.clone()).id_bytes() != id {
                    return None;
                }
                *policy = Some(approved.clone());
            }
            (ClaimRecipient::Multisig { .. }, 1, None) | (_, _, Some(_)) => return None,
            _ => {}
        }
        let amount = Quantity::try_from_numeric(self.amount.clone()).ok()?;
        if amount.is_zero() {
            return None;
        }
        let amount = XorQuantity::try_from_quantity(amount).ok()?;
        Some(Entitlement {
            hash: Sora2TxHash::from_bytes(self.hash),
            recipient,
            amount,
        })
    }
}
