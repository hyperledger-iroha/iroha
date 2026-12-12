//! Faucet claim consumption markers (`specs/account_id_commitment.md` section
//! 9.3.4; owner ruling of 2026-12-12: re-derive them at adoption).
//!
//! The consensus faucet records each consumed claim as a
//! `smart_contract_state` row (`iroha_core::tx::faucet_claim_consumption_marker`):
//!
//! - path `faucet_claim_consumed_v1/` followed by the lowercase hex of
//!   `Hash::new_from_chunks([domain, Norito(authority), semantic hash])`, with
//!   [`FAUCET_CLAIM_CONSUMED_KEY_DOMAIN_V1`] as the domain;
//! - value `FaucetClaimConsumptionRecordV1 { marker_version, authority,
//!   semantic_hash, first_transaction_hash }`.
//!
//! The path hashes the authority's Norito bytes, which re-keying changes, so a
//! row carried unchanged would leave the re-keyed authority's claim
//! unconsumed. [`AccountTable::rekey_faucet_claim_markers`] reads each row
//! with the predecessor encoding (`AccountId` encoded as its embedded
//! `AccountController`), checks that the path is the one the record derives,
//! maps the authority through the checkpoint's account table and writes the
//! path and record of the new ID (`AccountId` encoded as its ID bytes). A
//! consumed claim therefore stays consumed, and two rows that would land on one
//! path refuse the import instead of one overwriting the other.

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    account::{AccountController, commitment::AccountIdBytes},
    transaction::{FAUCET_CLAIM_MARKER_VERSION_V1, SignedTransaction},
};
use thiserror::Error;

use super::{
    AccountTable,
    predecessor::{PredecessorAddressError, predecessor_id_bytes},
};

#[cfg(test)]
mod tests;

/// The path prefix of a faucet claim marker in `smart_contract_state`
/// (`iroha_core::tx::FAUCET_CLAIM_CONSUMED_STATE_PREFIX_V1`).
pub const FAUCET_CLAIM_CONSUMED_STATE_PREFIX_V1: &str = "faucet_claim_consumed_v1/";

/// The hash domain of a faucet claim marker's path
/// (`iroha_core::tx::FAUCET_CLAIM_CONSUMED_KEY_DOMAIN_V1`).
pub const FAUCET_CLAIM_CONSUMED_KEY_DOMAIN_V1: &[u8] = b"iroha.faucet.claim.consumed.key.v1\0";

/// `FaucetClaimConsumptionRecordV1` as the predecessor stored it: its
/// `AccountId` was encoded as the controller it embedded.
#[derive(norito::codec::Decode, norito::codec::Encode)]
struct PredecessorRecord {
    marker_version: u64,
    authority: AccountController,
    semantic_hash: [u8; 32],
    first_transaction_hash: HashOf<SignedTransaction>,
}

/// `FaucetClaimConsumptionRecordV1` after the cutover: its `AccountId` is
/// encoded as its ID bytes, a Norito byte sequence.
#[derive(norito::codec::Decode, norito::codec::Encode)]
struct AdoptedRecord {
    marker_version: u64,
    authority: Vec<u8>,
    semantic_hash: [u8; 32],
    first_transaction_hash: HashOf<SignedTransaction>,
}

/// A faucet claim marker row the import refuses to carry (section 9.3.4).
#[derive(Clone, Debug, Error)]
pub enum FaucetMarkerRefusal {
    /// The path is not the prefix followed by 64 lowercase hex digits.
    #[error("`{path}` is not a faucet claim marker path")]
    MalformedPath {
        /// The row's path.
        path: String,
    },
    /// The value is not one predecessor record with nothing after it.
    #[error("the value at `{path}` is not a faucet claim record: {reason}")]
    UndecodableRecord {
        /// The row's path.
        path: String,
        /// Why it does not decode.
        reason: String,
    },
    /// The record names a marker version other than 1.
    #[error("the record at `{path}` has marker version {version}")]
    UnsupportedVersion {
        /// The row's path.
        path: String,
        /// The record's version.
        version: u64,
    },
    /// The path is not the one the record's authority and semantic hash
    /// derive.
    #[error("`{path}` is not the path its record derives, `{derived}`")]
    PathMismatch {
        /// The row's path.
        path: String,
        /// The path the record derives.
        derived: String,
    },
    /// The predecessor decoder refuses the record's authority.
    #[error("the authority of `{path}` is refused: {error}")]
    Authority {
        /// The row's path.
        path: String,
        /// The predecessor decoder's refusal.
        error: PredecessorAddressError,
    },
    /// The record's authority is not in the account table.
    #[error("the authority {} of `{path}` is not in the account table", hex::encode(.retired))]
    AuthorityNotInAccountTable {
        /// The row's path.
        path: String,
        /// The authority's old ID.
        retired: Vec<u8>,
    },
    /// Two rows re-derive to one path.
    #[error("`{first}` and `{second}` both re-derive to `{path}`")]
    Collision {
        /// The re-derived path.
        path: String,
        /// The first row's path.
        first: String,
        /// The second row's path.
        second: String,
    },
    /// The same path is given twice.
    #[error("`{path}` is given twice")]
    DuplicatePath {
        /// The row's path.
        path: String,
    },
}

/// The marker path of an authority whose `AccountId` Norito-encodes to
/// `authority`, for a claim with `semantic_hash`.
#[must_use]
pub fn faucet_claim_marker_path(authority: &[u8], semantic_hash: &[u8; 32]) -> String {
    let key = Hash::new_from_chunks(&[
        FAUCET_CLAIM_CONSUMED_KEY_DOMAIN_V1,
        authority,
        semantic_hash.as_slice(),
    ]);
    let key: &[u8; Hash::LENGTH] = key.as_ref();
    format!(
        "{FAUCET_CLAIM_CONSUMED_STATE_PREFIX_V1}{}",
        hex::encode(key)
    )
}

/// The Norito encoding of the post-cutover `AccountId` with `id`: its ID bytes
/// as a byte sequence, as `AccountId`'s `SerializePayload` writes them.
#[must_use]
pub fn adopted_account_id_norito(id: &AccountIdBytes) -> Vec<u8> {
    norito::codec::Encode::encode(&id.as_bytes().to_vec())
}

impl FaucetMarkerRefusal {
    /// The row's path.
    fn path(&self) -> &str {
        match self {
            Self::MalformedPath { path }
            | Self::UndecodableRecord { path, .. }
            | Self::UnsupportedVersion { path, .. }
            | Self::PathMismatch { path, .. }
            | Self::Authority { path, .. }
            | Self::AuthorityNotInAccountTable { path, .. }
            | Self::DuplicatePath { path } => path,
            Self::Collision { first, .. } => first,
        }
    }
}

impl AccountTable {
    /// Re-derive every faucet claim marker row (`smart_contract_state` rows
    /// under [`FAUCET_CLAIM_CONSUMED_STATE_PREFIX_V1`], as path and value) for
    /// the re-keyed authority, in the new path order.
    ///
    /// # Errors
    ///
    /// Every refusal, by path, and then no row is returned: a malformed path, a
    /// value that is not one record, another marker version, a path the record
    /// does not derive, an authority the predecessor decoder refuses or the
    /// account table lacks, a repeated path and two rows that re-derive to one
    /// path.
    pub fn rekey_faucet_claim_markers(
        &self,
        rows: impl IntoIterator<Item = (String, Vec<u8>)>,
    ) -> Result<BTreeMap<String, Vec<u8>>, Vec<FaucetMarkerRefusal>> {
        let mut given = BTreeSet::new();
        let mut refusals = Vec::new();
        let mut adopted = Vec::new();
        for (path, value) in rows {
            if !given.insert(path.clone()) {
                refusals.push(FaucetMarkerRefusal::DuplicatePath { path });
                continue;
            }
            let row = self.adopt_faucet_claim_marker(&path, &value);
            adopted.push((path, row));
        }
        adopted.sort_by(|left, right| left.0.cmp(&right.0));
        let mut refusals = match collect_adopted(adopted) {
            Ok(rows) if refusals.is_empty() => return Ok(rows),
            Ok(_) => refusals,
            Err(mut more) => {
                refusals.append(&mut more);
                refusals
            }
        };
        refusals.sort_by_cached_key(|refusal| (refusal.path().to_owned(), refusal.to_string()));
        Err(refusals)
    }

    fn adopt_faucet_claim_marker(
        &self,
        path: &str,
        value: &[u8],
    ) -> Result<(String, Vec<u8>), FaucetMarkerRefusal> {
        let well_formed = path
            .strip_prefix(FAUCET_CLAIM_CONSUMED_STATE_PREFIX_V1)
            .is_some_and(|key| {
                key.len() == Hash::LENGTH * 2
                    && key
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            });
        if !well_formed {
            return Err(FaucetMarkerRefusal::MalformedPath {
                path: path.to_owned(),
            });
        }
        let mut cursor = value;
        let record: PredecessorRecord =
            norito::codec::Decode::decode(&mut cursor).map_err(|error| {
                FaucetMarkerRefusal::UndecodableRecord {
                    path: path.to_owned(),
                    reason: error.to_string(),
                }
            })?;
        if !cursor.is_empty() {
            return Err(FaucetMarkerRefusal::UndecodableRecord {
                path: path.to_owned(),
                reason: format!("{} bytes after the record", cursor.len()),
            });
        }
        if record.marker_version != FAUCET_CLAIM_MARKER_VERSION_V1 {
            return Err(FaucetMarkerRefusal::UnsupportedVersion {
                path: path.to_owned(),
                version: record.marker_version,
            });
        }
        let derived = faucet_claim_marker_path(
            &norito::codec::Encode::encode(&record.authority),
            &record.semantic_hash,
        );
        if derived != path {
            return Err(FaucetMarkerRefusal::PathMismatch {
                path: path.to_owned(),
                derived,
            });
        }
        let retired = predecessor_id_bytes(&record.authority).map_err(|error| {
            FaucetMarkerRefusal::Authority {
                path: path.to_owned(),
                error,
            }
        })?;
        let new_id =
            self.new_id(&retired)
                .map_err(|_| FaucetMarkerRefusal::AuthorityNotInAccountTable {
                    path: path.to_owned(),
                    retired,
                })?;
        let authority = adopted_account_id_norito(&new_id);
        let new_path = faucet_claim_marker_path(&authority, &record.semantic_hash);
        let new_record = AdoptedRecord {
            marker_version: record.marker_version,
            authority: new_id.as_bytes().to_vec(),
            semantic_hash: record.semantic_hash,
            first_transaction_hash: record.first_transaction_hash,
        };
        Ok((new_path, norito::codec::Encode::encode(&new_record)))
    }
}

/// Rebuild the adopted rows in path order, refusing two that land on one path.
fn collect_adopted(
    rows: impl IntoIterator<Item = (String, Result<(String, Vec<u8>), FaucetMarkerRefusal>)>,
) -> Result<BTreeMap<String, Vec<u8>>, Vec<FaucetMarkerRefusal>> {
    let mut rebuilt: BTreeMap<String, (String, Vec<u8>)> = BTreeMap::new();
    let mut refusals = Vec::new();
    for (old_path, row) in rows {
        match row {
            Err(refusal) => refusals.push(refusal),
            Ok((new_path, value)) => match rebuilt.entry(new_path) {
                Entry::Occupied(occupied) => refusals.push(FaucetMarkerRefusal::Collision {
                    path: occupied.key().clone(),
                    first: occupied.get().0.clone(),
                    second: old_path,
                }),
                Entry::Vacant(vacant) => {
                    vacant.insert((old_path, value));
                }
            },
        }
    }
    if refusals.is_empty() {
        Ok(rebuilt
            .into_iter()
            .map(|(path, (_, value))| (path, value))
            .collect())
    } else {
        Err(refusals)
    }
}
