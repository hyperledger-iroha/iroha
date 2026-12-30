//! Lane history that a Taira seat certified before the network's canonical encoding changed.
//!
//! The change is one global height. Below it a lane keeps its original frames, byte for byte:
//! nothing here rewrites, re-signs or converts them, and seats may hold different valid
//! certificates for one block. [`LaneCutTip`](crate::sumeragi::lanes::original::LaneCutTip) names the last such block of one lane
//! incarnation. It is learned only from the authenticated walk over the archived global
//! chain, so neither configuration nor the moving merge cursor can select an encoding.

use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    block::BlockHeader as GlobalHeader, sumeragi_lanes::SumeragiLaneFrontier,
    transaction::TransactionEntrypoint,
};
use iroha_sumeragi::{
    message::{BlockHeader, Qc},
    preimage::committee_digest_preimage,
    types::{Hash32, HeightConfig},
};
use norito::core as ncore;
use std::io;

pub mod cut;
pub mod table;

pub use table::{OriginalLaneRow, original_lane_rows};

use super::{LaneResult, chain_hash};
use crate::sumeragi::{durable_record_codec::field_range, schedule::ChainParamsRecord};

/// The last block of one lane incarnation in the original encoding.
///
/// An incarnation without such a block has no cut tip: every one of its frames is current.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LaneCutTip {
    /// Lane height of the block.
    pub height: u64,
    /// Its consensus block hash.
    pub block_hash: Hash32,
    /// Its certified result.
    pub result: Hash32,
}

impl LaneCutTip {
    /// The cut tip named by the merged frontier of the last archived global State.
    #[must_use]
    pub fn from_frontier(frontier: &SumeragiLaneFrontier) -> Option<Self> {
        (frontier.height != 0).then_some(Self {
            height: frontier.height,
            block_hash: Hash32(frontier.block_hash),
            result: Hash32(frontier.result),
        })
    }

    /// Join one certified block to this cut tip: the block at its height is the cut tip, and
    /// the next block names it as parent. Other heights are joined by their own neighbours.
    ///
    /// # Errors
    /// The certified block belongs to another branch.
    pub(in crate::sumeragi) fn join(&self, header: &BlockHeader, qc: &Qc) -> io::Result<()> {
        let joined = if header.height == self.height {
            qc.block_hash == self.block_hash && qc.result == self.result
        } else if self.height.checked_add(1) == Some(header.height) {
            header.parent_hash == self.block_hash && header.parent_result == self.result
        } else {
            true
        };
        // SPEC: §13.4 HC1101 — the first current block continues the archived lane tip.
        if joined || cfg!(all(test, sumeragi_core_mutation = "HC1101")) {
            Ok(())
        } else {
            Err(invalid(format!(
                "lane block {} does not join the lane cut tip {}",
                header.height, self.height
            )))
        }
    }
}

/// The encoding of one lane frame, selected by its height alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::sumeragi) enum LaneFrameFormat {
    /// Written by the original release, at or below the lane cut tip.
    Original,
    /// The current canonical record.
    #[default]
    Current,
}

impl LaneFrameFormat {
    /// The only encoding admitted at `height`. Neither the bytes nor a failed attempt with
    /// the other encoding takes part in this decision.
    pub(in crate::sumeragi) fn at(cut: Option<LaneCutTip>, height: u64) -> Self {
        match cut {
            Some(cut) if height <= cut.height => Self::Original,
            _ => Self::Current,
        }
    }
}

/// Refuse the transactions of an original lane block as inputs of a merge. The cursor passed
/// every such block before the encoding changed, and a merge starts right after the cursor.
///
/// # Errors
/// `height` is at or below the lane cut tip.
pub(super) fn require_current_batch(cut: Option<LaneCutTip>, height: u64) -> io::Result<()> {
    // SPEC: §13.4 HC1102 — an original lane block is never a merge input again.
    if LaneFrameFormat::at(cut, height) == LaneFrameFormat::Current
        || cfg!(all(test, sumeragi_core_mutation = "HC1102"))
    {
        return Ok(());
    }
    Err(invalid(format!(
        "lane block {height} is archived history, not a merge input"
    )))
}

/// The certified facts of an original lane payload. Its transactions stay opaque: only the
/// hash each one contributed to the certified result is derived.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct OriginalBatch {
    /// Global height of the anchor.
    pub(super) anchor_height: u64,
    /// Global block hash of the anchor.
    pub(super) anchor_hash: HashOf<GlobalHeader>,
    /// Entrypoint hashes in batch order.
    pub(super) tx_hashes: Vec<HashOf<TransactionEntrypoint>>,
}

impl OriginalBatch {
    /// Read `payload` and require that it reproduces `result`, which the lane committee signed.
    ///
    /// # Errors
    /// Malformed bytes, an entry other than a signed transaction, or another result.
    pub(super) fn read(payload: &[u8], config: &HeightConfig, result: Hash32) -> io::Result<Self> {
        let batch = Self::parse(payload)
            .map_err(|error| invalid(format!("original lane payload: {error}")))?;
        let certified = LaneResult {
            anchor_height: batch.anchor_height,
            anchor_hash: batch.anchor_hash,
            tx_hashes: batch.tx_hashes.clone(),
            payload_bytes: payload.len() as u64,
            next_committee_digest: chain_hash(&committee_digest_preimage(&config.committee)).0,
            next_params: ChainParamsRecord::from_core(&config.params),
        }
        .hash();
        // SPEC: §13.4 HC1103 — hashes read from opaque bytes count only under the certificate.
        if certified != result && !cfg!(all(test, sumeragi_core_mutation = "HC1103")) {
            return Err(invalid(
                "original lane payload does not reproduce its certified result",
            ));
        }
        Ok(batch)
    }

    fn parse(payload: &[u8]) -> Result<Self, norito::Error> {
        let _flags = ncore::DecodeFlagsGuard::enter(ncore::default_encode_flags());
        let mut offset = 0;
        let anchor_height = exact::<u64>(&payload[field_range(payload, &mut offset)?])?;
        let anchor_hash =
            exact::<HashOf<GlobalHeader>>(&payload[field_range(payload, &mut offset)?])?;
        let entries = &payload[field_range(payload, &mut offset)?];
        if offset != payload.len() {
            return Err(norito::Error::LengthMismatch);
        }
        let (count, mut offset) = ncore::inspect_seq_len_slice(entries)?;
        // Every entry takes at least its tag, so a claimed count cannot size this table alone.
        if count > entries.len() / ENTRY_TAG_BYTES {
            return Err(norito::Error::LengthMismatch);
        }
        let mut tx_hashes = Vec::with_capacity(count);
        for _ in 0..count {
            tx_hashes.push(entry_hash(&entries[field_range(entries, &mut offset)?])?);
        }
        if offset != entries.len() {
            return Err(norito::Error::LengthMismatch);
        }
        Ok(Self {
            anchor_height,
            anchor_hash,
            tx_hashes,
        })
    }
}

const ENTRY_TAG_BYTES: usize = size_of::<u32>();
/// `TransactionEntrypoint::External`, the only entry the original lanes carried.
const EXTERNAL_TAG: [u8; ENTRY_TAG_BYTES] = 0u32.to_le_bytes();

/// The entrypoint hash of one original signed transaction: its tag and its signed payload,
/// without the authorization fields.
fn entry_hash(entry: &[u8]) -> Result<HashOf<TransactionEntrypoint>, norito::Error> {
    let signed = entry
        .strip_prefix(&EXTERNAL_TAG)
        .ok_or_else(|| norito::Error::Message("unknown original lane entry".into()))?;
    let mut offset = 0;
    let transaction = &signed[field_range(signed, &mut offset)?];
    if offset != signed.len() {
        return Err(norito::Error::LengthMismatch);
    }
    let mut offset = 0;
    field_range(transaction, &mut offset)?;
    let start = offset;
    field_range(transaction, &mut offset)?;
    // The length prefix of the payload field is part of the hashed projection.
    let payload = start..offset;
    field_range(transaction, &mut offset)?;
    if offset != transaction.len() {
        return Err(norito::Error::LengthMismatch);
    }
    let mut preimage = Vec::with_capacity(ENTRY_TAG_BYTES + payload.len());
    preimage.extend_from_slice(&EXTERNAL_TAG);
    preimage.extend_from_slice(&transaction[payload]);
    Ok(HashOf::from_untyped_unchecked(Hash::new(preimage)))
}

fn exact<T>(bytes: &[u8]) -> Result<T, norito::Error>
where
    T: for<'de> ncore::DeserializePayload<'de> + ncore::SerializePayload,
{
    let (value, used) = ncore::decode_field_canonical::<T>(bytes)?;
    if used == bytes.len() {
        Ok(value)
    } else {
        Err(norito::Error::LengthMismatch)
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[cfg(test)]
pub(super) mod tests;
