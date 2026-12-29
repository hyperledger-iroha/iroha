//! Strict offline reconstruction of a predecessor's replay index and receipts.
//!
//! Unauthenticated inputs and target readback can establish equality, never
//! finality. Use [RetainedHistory::audit] through [RetainedHistoryAudit::finish]
//! on the complete, independently selected native archive before accepting
//! either. These digests supplement the retained original proofs and block
//! bodies. They do not replace them or attest to executing retired actions.

/// Lossless transaction and receipt pages for the offline migration.
pub mod producer;

use std::{
    collections::BTreeMap,
    io::{BufRead, Read as _},
};

use crate::{
    OLD_SNAPSHOT_LIMIT,
    transition_consensus::{Progress, TransitionConsensus, TransitionError},
};
use iroha_crypto::{Hash, HashOf, MerkleTree};
use iroha_data_model::{
    block::execution_output::ExecutionOutputV1,
    sumeragi_finality::{
        ExecutionResultCommitment, SumeragiFinalityProof,
        taira_history::{
            TairaHistoryV1, TairaOriginV1, TairaSourceAnchorV1,
            migration::{FOUNDATION_BLOCK, FOUNDATION_HEIGHT},
            same_archived_execution,
        },
    },
    transaction::TransactionEntrypoint,
};
use norito::{Decode, Encode, core as codec};
use sha2::{Digest as _, Sha256};
use thiserror::Error;

const HEADER: &[u8] =
    b"entrypoint_hex\theight\tposition\tanonymous\trejected\tinput_sha256\toutput_sha256\n";
const MAX_LINE: u64 = 256;
/// Maximum receipts or replay entries in either independent scan.
///
/// Every transaction of the old network is a row, also a rejected one, and anybody can send some
/// for small fees. So the limit is far above the real number (24,676 rows at block 22,508). It
/// only keeps a damaged file from filling the memory: this many rows take about 4 GB.
pub const MAX_ENTRIES: usize = 1 << 24;
const MAX_IMAGE: usize = OLD_SNAPSHOT_LIMIT;
// The longest line has 231 bytes, so the number of rows always ends before the size of the table.
const _: () = assert!(HEADER.len() + MAX_ENTRIES * 231 <= MAX_IMAGE);

/// Input refusals never echo transaction or account data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum HistoryError {
    /// The retained NPoS window or election history failed reconstruction.
    #[error(transparent)]
    Consensus(#[from] TransitionError),
    /// The source could not be read to completion.
    #[error("unable to read retained history")]
    Read,
    /// Bounds on the offline projection were exceeded.
    #[error("retained history exceeds its import bound")]
    Limit,
    /// The seven-column receipt export was not canonical.
    #[error("invalid predecessor receipt encoding")]
    Format,
    /// The typed publication image was missing or malformed.
    #[error("invalid retained history image")]
    Encoding,
    /// Duplicate, unordered, missing or out-of-range records.
    #[error("invalid retained replay index or positions")]
    Index,
    /// Independently read target data differed.
    #[error("retained history readback differs")]
    Readback,
    /// The original native archive did not authenticate through the selected cut.
    #[error("source history is incomplete or unauthenticated")]
    Source,
    /// No compatible projection of these exact archival bytes is defined.
    #[error("invalid or unsupported archive receipt layout")]
    Layout,
    /// The certified source and inventory disagree.
    #[error("retained receipt differs from authenticated history")]
    Receipt,
}

/// One replay-prevention row. Rejected external inputs remain indexed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::adoption::RetainedReplayEntryV1")]
pub struct RetainedReplayEntryV1 {
    /// External unsigned-intent entrypoint identity.
    pub entrypoint: [u8; 32],
    /// Original inclusion height.
    pub height: u64,
}

/// One network input and its original output. Internal invocations have no
/// input row. Anonymous ballots are retained but never enter the external index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::adoption::RetainedReceiptV1")]
pub struct RetainedReceiptV1 {
    /// Original entrypoint identity.
    pub entrypoint: [u8; 32],
    /// Original inclusion height.
    pub height: u64,
    /// Zero-based input position, independent of the output's phase offset.
    pub position: u32,
    /// True only for an anonymous ballot.
    pub anonymous: bool,
    /// Original network output was a rejection.
    pub rejected: bool,
    /// SHA-256 of the complete original entrypoint field.
    pub input_sha256: [u8; 32],
    /// SHA-256 of the complete original network output field.
    pub output_sha256: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::adoption::RetainedHistoryV1")]
struct Inventory {
    through: u64,
    external_index: Vec<RetainedReplayEntryV1>,
    receipts: Vec<RetainedReceiptV1>,
}

/// A checked inventory, with no source authority. The separately materialized
/// replay index permits comparison with an independent export of both stores.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RetainedHistory {
    image: Inventory,
    positions: BTreeMap<(u64, u32), usize>,
}

fn line(source: &mut impl BufRead, buf: &mut Vec<u8>) -> Result<bool, HistoryError> {
    buf.clear();
    let bytes = source
        .take(MAX_LINE + 1)
        .read_until(b'\n', buf)
        .map_err(|_| HistoryError::Read)?;
    if bytes == 0 {
        return Ok(false);
    }
    if bytes > 256 {
        return Err(HistoryError::Limit);
    }
    if buf.last() != Some(&b'\n') {
        return Err(HistoryError::Format);
    }
    Ok(true)
}

fn digest(field: &str) -> Result<[u8; 32], HistoryError> {
    let mut bytes = [0; 32];
    if field.len() != 64 || field.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return Err(HistoryError::Format);
    }
    hex::decode_to_slice(field, &mut bytes).map_err(|_| HistoryError::Format)?;
    Ok(bytes)
}

fn decimal<T: std::str::FromStr>(field: &str) -> Result<T, HistoryError> {
    if !field.bytes().all(|b| b.is_ascii_digit()) || (field.len() > 1 && field.starts_with('0')) {
        return Err(HistoryError::Format);
    }
    field.parse().map_err(|_| HistoryError::Format)
}

fn bit(field: &str) -> Result<bool, HistoryError> {
    match field {
        "0" => Ok(false),
        "1" => Ok(true),
        _ => Err(HistoryError::Format),
    }
}

/// Read a record that must be the exact encoding of its value, also one above 64 MiB.
///
/// The codec takes at most 64 MiB as one frame. That limit is one value for the whole process, so
/// nothing here changes it. The value is read from the bytes behind the header, with the limits
/// that follow from their length. Then its encoding must be the same bytes again. This also covers
/// the type, the layout, the length and the checksum in the header.
///
/// # Errors
/// Refuses a short, damaged or noncanonical record.
pub fn exact_record<T>(bytes: &[u8]) -> Result<T, HistoryError>
where
    T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
{
    let start =
        codec::Header::SIZE + codec::payload_padding_for_layout::<T>(codec::WireLayout::Compact);
    let value = bytes.get(start..).ok_or(HistoryError::Encoding)?;
    let value: T = norito::codec::decode_adaptive(value).map_err(|_| HistoryError::Encoding)?;
    if norito::encode_canonical(&value).map_err(|_| HistoryError::Encoding)? != bytes {
        return Err(HistoryError::Encoding);
    }
    Ok(value)
}

/// Read the rows of the predecessor TSV, at most `maximum`.
fn read_rows(
    mut receipts: impl BufRead,
    maximum: usize,
) -> Result<Vec<RetainedReceiptV1>, HistoryError> {
    let mut buf = Vec::new();
    if !line(&mut receipts, &mut buf)? || buf != HEADER {
        return Err(HistoryError::Format);
    }
    let mut rows = Vec::new();
    while line(&mut receipts, &mut buf)? {
        if rows.len() == maximum {
            return Err(HistoryError::Limit);
        }
        buf.pop();
        let text = std::str::from_utf8(&buf).map_err(|_| HistoryError::Format)?;
        let mut fields = text.split('\t');
        let mut next = || fields.next().ok_or(HistoryError::Format);
        rows.push(RetainedReceiptV1 {
            entrypoint: digest(next()?)?,
            height: decimal(next()?)?,
            position: decimal(next()?)?,
            anonymous: bit(next()?)?,
            rejected: bit(next()?)?,
            input_sha256: digest(next()?)?,
            output_sha256: digest(next()?)?,
        });
        if fields.next().is_some() {
            return Err(HistoryError::Format);
        }
    }
    Ok(rows)
}

impl RetainedHistory {
    /// Read exactly the ordered, lowercase seven-column predecessor TSV.
    /// Heights with no inputs have no rows. Audit against every native edge
    /// to distinguish such heights from omissions.
    ///
    /// # Errors
    /// Refuses malformed fields, duplicate keys, invalid positions or missing genesis.
    pub fn read(receipts: impl BufRead, through: u64) -> Result<Self, HistoryError> {
        Self::from_rows(through, read_rows(receipts, MAX_ENTRIES)?)
    }

    fn from_rows(through: u64, rows: Vec<RetainedReceiptV1>) -> Result<Self, HistoryError> {
        let external = rows
            .iter()
            .filter(|row| !row.anonymous)
            .map(|row| RetainedReplayEntryV1 {
                entrypoint: row.entrypoint,
                height: row.height,
            })
            .collect();
        Self::from_target(through, external, rows)
    }

    /// Reconstruct the source table from consecutive original proofs. The caller
    /// selects the final height, ledger hash and execution result independently.
    /// Never use this table in place of a scan of the restored target store.
    ///
    /// # Errors
    /// Rejects a missing decision, an unauthenticated projection, an unexpected
    /// foundation or tip, duplicate entrypoints and oversized inventories.
    pub fn from_archive(
        through: u64,
        block: [u8; 32],
        result: [u8; 32],
        mut load: impl FnMut(u64) -> Result<SumeragiFinalityProof, HistoryError>,
    ) -> Result<Self, HistoryError> {
        if through < 2 {
            return Err(HistoryError::Source);
        }
        let mut rows = Vec::new();
        let mut collect = |row| {
            if rows.len() == MAX_ENTRIES {
                return Err(HistoryError::Limit);
            }
            rows.push(row);
            Ok(())
        };
        let genesis = load(1)?;
        let origin = TairaOriginV1::authenticate(&genesis).map_err(|_| HistoryError::Source)?;
        checked_projection(&genesis, origin.commitment(), &mut collect)?;
        let mut history = origin.into_history();
        for height in 2..=through {
            let proof = load(height)?;
            let anchor = advance_source(&mut history, &proof)?;
            if anchor.height() != height
                || (height == through
                    && (anchor.block_hash().as_ref() != &block || anchor.result() != result))
            {
                return Err(HistoryError::Source);
            }
            checked_projection(&proof, anchor.commitment(), &mut collect)?;
        }
        rows.sort_unstable_by_key(|row| row.entrypoint);
        Self::from_rows(through, rows)
    }

    /// Encode the ordered source export consumed by [Self::read].
    ///
    /// # Errors
    /// Refuses a receipt table larger than the offline import limit.
    pub fn to_tsv(&self) -> Result<Vec<u8>, HistoryError> {
        use std::io::Write as _;
        let mut bytes = HEADER.to_vec();
        for row in self.receipts() {
            writeln!(
                bytes,
                "{}\t{}\t{}\t{}\t{}\t{}\t{}",
                hex::encode(row.entrypoint),
                row.height,
                row.position,
                u8::from(row.anonymous),
                u8::from(row.rejected),
                hex::encode(row.input_sha256),
                hex::encode(row.output_sha256),
            )
            .map_err(|_| HistoryError::Encoding)?;
            if bytes.len() > MAX_IMAGE {
                return Err(HistoryError::Limit);
            }
        }
        Ok(bytes)
    }

    /// Validate the independently exported external replay table and complete
    /// receipt store. Both exports must be in ascending entrypoint order.
    ///
    /// # Errors
    /// Refuses non-unique or missing positions, invalid rows and any divergence
    /// of the external index, including a ballot promoted to a replay entry.
    pub fn from_target(
        through: u64,
        external_index: Vec<RetainedReplayEntryV1>,
        receipts: Vec<RetainedReceiptV1>,
    ) -> Result<Self, HistoryError> {
        if receipts.len() > MAX_ENTRIES || external_index.len() > MAX_ENTRIES {
            return Err(HistoryError::Limit);
        }
        let mut positions = BTreeMap::new();
        let mut previous = None;
        let mut external = external_index.iter();
        for (i, row) in receipts.iter().enumerate() {
            if previous.is_some_and(|prev| prev >= row.entrypoint)
                || row.entrypoint[31] & 1 != 1
                || row.input_sha256 == [0; 32]
                || row.output_sha256 == [0; 32]
                || !(1..=through).contains(&row.height)
                || (row.height == 1 && row.anonymous)
                || positions.insert((row.height, row.position), i).is_some()
            {
                return Err(HistoryError::Index);
            }
            previous = Some(row.entrypoint);
            if !row.anonymous
                && external.next().is_none_or(|entry| {
                    entry.entrypoint != row.entrypoint || entry.height != row.height
                })
            {
                return Err(HistoryError::Index);
            }
        }
        if external.next().is_some() || !positions.contains_key(&(1, 0)) {
            return Err(HistoryError::Index);
        }
        for &(height, position) in positions.keys() {
            if position != 0 && !positions.contains_key(&(height, position - 1)) {
                return Err(HistoryError::Index);
            }
        }
        Ok(Self {
            image: Inventory {
                through,
                external_index,
                receipts,
            },
            positions,
        })
    }

    /// Independently selected final source height.
    #[must_use]
    pub fn through(&self) -> u64 {
        self.image.through
    }

    /// All network inputs, including ballots and rejections, in entrypoint order.
    #[must_use]
    pub fn receipts(&self) -> &[RetainedReceiptV1] {
        &self.image.receipts
    }

    /// Only external replay entries, including rejections, in entrypoint order.
    #[must_use]
    pub fn external_index(&self) -> &[RetainedReplayEntryV1] {
        &self.image.external_index
    }

    /// Look up the original network input by its exact coordinates.
    #[must_use]
    pub fn receipt(&self, height: u64, position: u32) -> Option<&RetainedReceiptV1> {
        self.positions
            .get(&(height, position))
            .map(|&index| &self.receipts()[index])
    }

    /// Original SHA-256 commitments to the external index, external receipts,
    /// all-input index and all-input receipts, respectively. The all-input
    /// index is an audit digest only. It does not govern external replay.
    #[must_use]
    pub fn commitments(&self) -> [[u8; 32]; 4] {
        let pair = |all: bool, count: usize| {
            let mut index = Sha256::new();
            let mut receipts = Sha256::new();
            index.update(b"taira.all-transactions.v1\0");
            receipts.update(b"taira.input-receipts.v1\0");
            let n = (count as u64).to_be_bytes();
            index.update(n);
            receipts.update(n);
            for row in self.receipts().iter().filter(|row| all || !row.anonymous) {
                index.update(row.entrypoint);
                index.update(row.height.to_be_bytes());
                receipts.update(row.entrypoint);
                receipts.update(row.height.to_be_bytes());
                receipts.update(row.position.to_be_bytes());
                receipts.update([u8::from(row.anonymous), u8::from(row.rejected)]);
                receipts.update(row.input_sha256);
                receipts.update(row.output_sha256);
            }
            [index.finalize().into(), receipts.finalize().into()]
        };
        let [external, signed] = pair(false, self.external_index().len());
        let [all, full] = pair(true, self.receipts().len());
        [external, signed, all, full]
    }

    /// Encode the complete checked inventory as one canonical Norito image.
    ///
    /// # Errors
    /// Encoding or bounded image allocation failed.
    pub fn to_bytes(&self) -> Result<Vec<u8>, HistoryError> {
        let bytes = norito::encode_canonical(&self.image).map_err(|_| HistoryError::Encoding)?;
        if bytes.len() > MAX_IMAGE {
            return Err(HistoryError::Limit);
        }
        Ok(bytes)
    }

    /// Read an independent canonical export, rechecking both tables.
    ///
    /// # Errors
    /// Refuses unbounded, malformed or noncanonical input and invalid tables.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, HistoryError> {
        if bytes.len() > MAX_IMAGE {
            return Err(HistoryError::Limit);
        }
        let image: Inventory = exact_record(bytes)?;
        Self::from_target(image.through, image.external_index, image.receipts)
    }

    /// Compare the full independently read target image against this source.
    ///
    /// # Errors
    /// Refuses any changed coordinate, receipt, index or cut height.
    pub fn verify_readback(&self, bytes: &[u8]) -> Result<(), HistoryError> {
        if Self::from_bytes(bytes)? != *self {
            return Err(HistoryError::Readback);
        }
        Ok(())
    }

    /// Authenticate the pinned genesis and inspect its complete original input
    /// and output projection. Continue with one [RetainedHistoryAudit::advance]
    /// per successor and require [RetainedHistoryAudit::finish] at the cut.
    ///
    /// # Errors
    /// Genesis, its committed projection or this inventory disagrees.
    pub fn audit(
        &self,
        genesis: &SumeragiFinalityProof,
    ) -> Result<RetainedHistoryAudit<'_>, HistoryError> {
        let origin = TairaOriginV1::authenticate(genesis).map_err(|_| HistoryError::Source)?;
        let seen = self.verify_block(genesis, origin.commitment())?;
        Ok(RetainedHistoryAudit {
            inventory: self,
            consensus: Progress::begin(&origin)?,
            history: origin.into_history(),
            seen,
            penultimate: None,
            last: None,
            failed: false,
        })
    }

    fn verify_block(
        &self,
        proof: &SumeragiFinalityProof,
        commitment: &ExecutionResultCommitment,
    ) -> Result<usize, HistoryError> {
        let height = proof.height();
        let count = checked_projection(proof, commitment, |row| {
            if self.receipt(height, row.position) != Some(&row) {
                return Err(HistoryError::Receipt);
            }
            Ok(())
        })?;
        if count
            != self
                .positions
                .range((height, 0)..=(height, u32::MAX))
                .count()
        {
            return Err(HistoryError::Receipt);
        }
        Ok(count)
    }
}

// Both reconstruction and independent readback use the exact same certified
// projection, including outputs that do not correspond to network inputs.
fn checked_projection(
    proof: &SumeragiFinalityProof,
    commitment: &ExecutionResultCommitment,
    mut accept: impl FnMut(RetainedReceiptV1) -> Result<(), HistoryError>,
) -> Result<usize, HistoryError> {
    let execution = &commitment.execution;
    let mut inputs = MerkleTree::<TransactionEntrypoint>::default();
    let mut outputs = MerkleTree::<ExecutionOutputV1>::default();
    let mut count = 0;
    project(
        proof.height(),
        &proof.block_wire,
        |row| {
            accept(row)?;
            inputs.add(HashOf::from_untyped_unchecked(Hash::prehashed(
                row.entrypoint,
            )));
            count += 1;
            Ok(())
        },
        |hash| outputs.add(HashOf::from_untyped_unchecked(hash)),
    )?;
    if inputs.root() != proof.block_header.merkle_root()
        || inputs.commitment() != execution.transaction_input_commitment
        || outputs.commitment() != execution.transaction_output_commitment
    {
        return Err(HistoryError::Receipt);
    }
    Ok(count)
}

fn advance_source(
    history: &mut TairaHistoryV1,
    proof: &SumeragiFinalityProof,
) -> Result<TairaSourceAnchorV1, HistoryError> {
    let anchor = history
        .advance_with_source_anchor(proof)
        .map_err(|_| HistoryError::Source)?;
    if anchor.height() == FOUNDATION_HEIGHT && anchor.block_hash().as_ref() != &FOUNDATION_BLOCK {
        return Err(HistoryError::Source);
    }
    Ok(anchor)
}

/// One streaming pass over a complete authenticated archive. Any refusal
/// permanently invalidates this audit, including an attempted extra edge.
pub struct RetainedHistoryAudit<'a> {
    inventory: &'a RetainedHistory,
    consensus: Progress,
    history: TairaHistoryV1,
    seen: usize,
    penultimate: Option<TairaSourceAnchorV1>,
    last: Option<TairaSourceAnchorV1>,
    failed: bool,
}

impl RetainedHistoryAudit<'_> {
    /// Native history only. Clone immediately before the final advance to
    /// check a handoff. This does not attest to a complete receipt audit.
    #[must_use]
    pub fn history(&self) -> &TairaHistoryV1 {
        &self.history
    }

    /// Check the consecutive BLS/NPoS decision and every original receipt.
    ///
    /// # Errors
    /// Refuses failed audits, extra or invalid proofs, an altered foundation,
    /// an unsupported layout and any mismatch with the inventory.
    pub fn advance(&mut self, proof: &SumeragiFinalityProof) -> Result<(), HistoryError> {
        if std::mem::replace(&mut self.failed, true) || proof.height() > self.inventory.through() {
            return Err(HistoryError::Source);
        }
        let anchor = advance_source(&mut self.history, proof)?;
        self.seen += self.inventory.verify_block(proof, anchor.commitment())?;
        self.consensus.advance(&anchor)?;
        if anchor.height() == self.inventory.through() {
            self.last = Some(anchor);
        } else if anchor.height().checked_add(1) == Some(self.inventory.through()) {
            self.penultimate = Some(anchor);
        }
        self.failed = false;
        Ok(())
    }

    /// Return the authenticated source anchor only after every input was
    /// accounted for through the requested final BLS decision.
    ///
    /// # Errors
    /// Refuses a partial, failed or genesis-only pass.
    pub fn finish(self) -> Result<TairaSourceAnchorV1, HistoryError> {
        self.finish_with_consensus().map(|(anchor, _)| anchor)
    }

    /// Return the final source anchor and the NPoS projection reconstructed
    /// from the very same authenticated walk.
    ///
    /// # Errors
    /// Refuses incomplete receipt coverage or inconsistent consensus history.
    pub fn finish_with_consensus(
        self,
    ) -> Result<(TairaSourceAnchorV1, TransitionConsensus), HistoryError> {
        self.finish_checked()
            .map(|(_, last, consensus)| (last, consensus))
    }

    /// Return A−1 and A from the same completed receipt and election audit.
    /// Neither is a transaction receipt or a native execution owner.
    ///
    /// # Errors
    /// Refuses missing, incomplete or failed audits and cuts before height three.
    pub fn finish_with_archive_parent(
        self,
    ) -> Result<
        (
            TairaSourceAnchorV1,
            TairaSourceAnchorV1,
            TransitionConsensus,
        ),
        HistoryError,
    > {
        let (previous, last, consensus) = self.finish_checked()?;
        Ok((previous.ok_or(HistoryError::Source)?, last, consensus))
    }

    fn finish_checked(
        self,
    ) -> Result<
        (
            Option<TairaSourceAnchorV1>,
            TairaSourceAnchorV1,
            TransitionConsensus,
        ),
        HistoryError,
    > {
        if self.failed || self.seen != self.inventory.receipts().len() {
            return Err(HistoryError::Source);
        }
        let anchor = self.last.ok_or(HistoryError::Source)?;
        let consensus = self.consensus.finish(self.history, &anchor)?;
        Ok((self.penultimate, anchor, consensus))
    }
}

// The caller authenticates the whole historical execution wire first. Read
// only the fixed predecessor field envelopes. Retired payloads, actions,
// signatures and rejection reasons never enter a current execution codec.
fn field<'a>(rest: &mut &'a [u8]) -> Result<&'a [u8], HistoryError> {
    let (len, prefix) = codec::inspect_len_from_slice(rest).map_err(|_| HistoryError::Layout)?;
    let bytes = rest.get(prefix..).ok_or(HistoryError::Layout)?;
    let (head, tail) = bytes.split_at_checked(len).ok_or(HistoryError::Layout)?;
    *rest = tail;
    Ok(head)
}

fn fields<const N: usize>(mut rest: &[u8]) -> Result<[&[u8]; N], HistoryError> {
    let mut parts = [&[][..]; N];
    for part in &mut parts {
        *part = field(&mut rest)?;
    }
    if !rest.is_empty() {
        return Err(HistoryError::Layout);
    }
    Ok(parts)
}

fn tagged(bytes: &[u8]) -> Result<(u32, &[u8]), HistoryError> {
    let (tag, body) = bytes.split_first_chunk::<4>().ok_or(HistoryError::Layout)?;
    let [payload] = fields(body)?;
    Ok((u32::from_le_bytes(*tag), payload))
}

fn vector(bytes: &[u8]) -> Result<(usize, &[u8]), HistoryError> {
    let (prefix, rows) = bytes.split_first_chunk::<8>().ok_or(HistoryError::Layout)?;
    let count = usize::try_from(u64::from_le_bytes(*prefix)).map_err(|_| HistoryError::Limit)?;
    // Each row has at least its length, and nothing reserves memory for this number.
    if count > rows.len() {
        return Err(HistoryError::Limit);
    }
    Ok((count, rows))
}

fn identity(input: &[u8], height: u64) -> Result<([u8; 32], bool), HistoryError> {
    let (tag, bytes) = tagged(input)?;
    match tag {
        0 => {
            // Entry identity is the external tag and exact length-prefixed
            // unsigned intent. The receipt separately binds all signatures.
            let mut rest = bytes;
            field(&mut rest)?;
            let intent = rest;
            field(&mut rest)?;
            let encoded = &intent[..intent.len() - rest.len()];
            let [_witness] = fields(rest)?;
            Ok((Hash::new_from_chunks(&[&input[..4], encoded]).into(), false))
        }
        4 if height > 1 => Ok((Hash::new(input).into(), true)),
        _ => Err(HistoryError::Layout),
    }
}

/// Read one original Kura frame against the exact proof passed to the source
/// audit. Witnesses may differ. Project the physical bytes, never the proof's
/// copy. This equality check grants no finality or custody assurance.
///
/// # Errors
/// Refuses a mismatched execution or unsupported original receipt layout.
pub fn restored_receipts(
    proof: &SumeragiFinalityProof,
    wire: &[u8],
) -> Result<Vec<RetainedReceiptV1>, HistoryError> {
    same_archived_execution(proof, wire).map_err(|_| HistoryError::Readback)?;
    let mut rows = Vec::new();
    project(
        proof.height(),
        wire,
        |row| {
            rows.push(row);
            Ok(())
        },
        |_| {},
    )?;
    Ok(rows)
}

fn project(
    height: u64,
    wire: &[u8],
    mut accept: impl FnMut(RetainedReceiptV1) -> Result<(), HistoryError>,
    leaf: impl FnMut(Hash),
) -> Result<(), HistoryError> {
    project_original(height, wire, |row, _, _| accept(row), leaf)
}

fn project_original(
    height: u64,
    wire: &[u8],
    mut accept: impl FnMut(RetainedReceiptV1, &[u8], &[u8]) -> Result<(), HistoryError>,
    mut leaf: impl FnMut(Hash),
) -> Result<(), HistoryError> {
    let _flags = codec::DecodeFlagsGuard::enter(codec::default_encode_flags());
    let payload = wire
        .get(1 + codec::Header::SIZE..)
        .ok_or(HistoryError::Layout)?;
    let [_, body, result, _] = fields(payload)?;
    let [_, network, _, _, _, _, _, _] = fields(body)?;
    let (count, mut inputs) = vector(network)?;
    let [applied] = fields(result.strip_prefix(&[1]).ok_or(HistoryError::Layout)?)?;
    let [events, _, _, _, _, _, _] = fields(applied)?;
    let (output_count, mut outputs) = vector(events)?;
    let mut position = 0;
    let mut timer = false;
    for _ in 0..output_count {
        let event = field(&mut outputs)?;
        // All output bytes contribute to the certified root, including
        // governance terminal records and timers with no network owner.
        leaf(Hash::new(event));
        let (variant, body) = tagged(event)?;
        let network = match variant {
            6 if position == 0 && !timer => continue,
            5 if position == count => {
                timer = true;
                continue;
            }
            0 => body,
            3 => fields::<2>(body)?[0],
            _ => return Err(HistoryError::Layout),
        };
        let [index, result, _] = fields(network)?;
        let index = u32::from_le_bytes(index.try_into().map_err(|_| HistoryError::Layout)?);
        if index as usize != position || position >= count || timer {
            return Err(HistoryError::Layout);
        }
        let [status, _, _, _] = fields(result)?;
        let (tag, detail) = status.split_first().ok_or(HistoryError::Layout)?;
        let [_] = fields(detail)?;
        let rejected = match *tag {
            0 => false,
            1 => true,
            _ => return Err(HistoryError::Layout),
        };
        let input = field(&mut inputs)?;
        let (entrypoint, anonymous) = identity(input, height)?;
        accept(
            RetainedReceiptV1 {
                entrypoint,
                height,
                position: index,
                anonymous,
                rejected,
                input_sha256: Sha256::digest(input).into(),
                output_sha256: Sha256::digest(event).into(),
            },
            input,
            event,
        )?;
        position += 1;
    }
    if position != count || !inputs.is_empty() || !outputs.is_empty() {
        return Err(HistoryError::Layout);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
