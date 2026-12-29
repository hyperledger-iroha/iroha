//! Read a seat's own finality proofs from its exported archive or from its block store.
//!
//! The block store of the old release keeps each block with its old commit certificate. Its
//! signature container has another encoding than the current one, so each frame is rewritten
//! in memory exactly as `taira-proof-export` does it for a downloaded proof: the proposal, the
//! execution, the result and the availability keep their bytes. Nothing here grants finality.
//! The contiguous walk authenticates every proof, whatever its source is.

use super::super::super::{HISTORY_LIMIT, directory, proof, read};
use super::Result;
use iroha_adoption_import::{
    retained_history::{HistoryError, RetainedHistory},
    transition_consensus::TransitionConsensus,
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    block::{
        BlockHeader, CommitCertificate, MAX_PROPOSAL_PREFIX_BYTES, SignedBlock,
        parse_proposal_prefix,
    },
    sumeragi_finality::{
        CertifiedResultScope, CertifiedResultV1, FinalityValidator, MAX_FINALITY_BLOCK_BYTES,
        SumeragiFinalityProof, taira_history::TairaSourceAnchorV1,
    },
};
use iroha_sumeragi::{
    message::{Qc, VoteKind},
    types::{AggregateSignature, Bitmap, EpochId, Hash32},
};
use norito::{
    NoritoSchema,
    core::{self as codec, Encoder, SerializePayload},
};
use std::{
    fs::File,
    io::{Read as _, Seek as _, SeekFrom, Write as _},
    path::{Path, PathBuf},
};

const INDEX: &str = "blocks.index";
const DATA: &str = "blocks.data";
/// One index row: offset and length of a frame, both little endian.
const ROW: usize = 16;

/// Where one seat keeps its blocks 1 to A.
pub(super) enum Archive {
    /// A folder with `{height}.norito`, written by `taira-proof-export`.
    Proofs(PathBuf),
    /// The canonical block store of the old release.
    Store(BlockStore),
}

impl Archive {
    /// Open the folder. A block store must end at `last`: a longer one belongs to another cut.
    pub(super) fn open(path: &Path, last: u64) -> Result<Self> {
        directory(path)?;
        if path.join(INDEX).try_exists()? {
            return Ok(Self::Store(BlockStore::open(path, last)?));
        }
        Ok(Self::Proofs(path.to_owned()))
    }

    /// The unauthenticated proof of one height in the current encoding.
    pub(super) fn proof(&self, height: u64) -> Result<SumeragiFinalityProof> {
        match self {
            Self::Proofs(root) => proof(root, height),
            Self::Store(store) => store.proof(height),
        }
    }
}

/// The index and the open data file of a stopped node.
pub(super) struct BlockStore {
    index: Vec<u8>,
    data: File,
    size: u64,
}

impl BlockStore {
    fn open(root: &Path, last: u64) -> Result<Self> {
        let index = read(&root.join(INDEX), HISTORY_LIMIT)?;
        if index.len() % ROW != 0 || u64::try_from(index.len() / ROW)? != last {
            return Err(format!(
                "the block store holds {} blocks, but the last old block is {last}",
                index.len() / ROW
            )
            .into());
        }
        let path = root.join(DATA);
        if !path.symlink_metadata()?.is_file() {
            return Err("expected a regular block data file".into());
        }
        let data = File::open(path)?;
        let size = data.metadata()?.len();
        Ok(Self { index, data, size })
    }

    fn frame(&self, height: u64) -> Result<Vec<u8>> {
        let row = usize::try_from(height.checked_sub(1).ok_or("no block at height 0")?)?
            .checked_mul(ROW)
            .and_then(|start| self.index.get(start..start.checked_add(ROW)?))
            .ok_or("the block store has no such height")?;
        let (start, length) = row.split_at(8);
        let start = u64::from_le_bytes(start.try_into()?);
        let length = u64::from_le_bytes(length.try_into()?);
        if length == 0
            || length > MAX_FINALITY_BLOCK_BYTES as u64
            || start.checked_add(length).is_none_or(|end| end > self.size)
        {
            return Err("the block store does not hold this block".into());
        }
        let mut frame = vec![0; usize::try_from(length)?];
        let mut data = &self.data;
        data.seek(SeekFrom::Start(start))?;
        data.read_exact(&mut frame)?;
        Ok(frame)
    }

    fn proof(&self, height: u64) -> Result<SumeragiFinalityProof> {
        current_proof(&self.frame(height)?, height)
            .map_err(|error| format!("height {height}: {error}").into())
    }
}

#[derive(norito::Encode, norito::Decode)]
#[norito(decode_fields)]
struct FixedAggregate([u8; 96]);

/// Commit certificate of the old release.
#[derive(norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_sumeragi::Qc")]
#[norito(decode_fields, decode_from_slice)]
struct OldCommit {
    kind: VoteKind,
    instance: Hash32,
    epoch: EpochId,
    height: u64,
    view: u64,
    block_hash: Hash32,
    result: Hash32,
    signers: Bitmap,
    agg_sig: FixedAggregate,
}

/// A block frame whose first three fields keep their original bytes.
struct Frame<'a> {
    original: &'a [u8],
    certificate: Option<CommitCertificate>,
}

impl NoritoSchema for Frame<'_> {
    fn nominal_name() -> String {
        SignedBlock::nominal_name()
    }
    fn frame_name() -> String {
        SignedBlock::frame_name()
    }
}

impl SerializePayload for Frame<'_> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> std::result::Result<(), norito::Error> {
        writer.write_all(self.original)?;
        codec::write_len_prefixed(writer, &self.certificate)
    }
}

fn field(bytes: &[u8]) -> Result<(&[u8], &[u8])> {
    let (len, skip) =
        codec::inspect_raw_len_from_slice_with_flags(bytes, codec::default_encode_flags())?;
    let body = bytes.get(skip..).ok_or("truncated field length")?;
    Ok(body.split_at_checked(len).ok_or("truncated block field")?)
}

fn split_fields(wire: &[u8]) -> Result<(&[u8], CommitCertificate)> {
    let framed = wire.get(1..).ok_or("missing block wire version")?;
    codec::from_bytes_view(framed)?;
    let payload = framed.get(codec::Header::SIZE..).ok_or("short block")?;
    let mut remaining = payload;
    for _ in 0..3 {
        (_, remaining) = field(remaining)?;
    }
    let original = &payload[..payload.len() - remaining.len()];
    let (certificate, tail) = field(remaining)?;
    if !tail.is_empty() {
        return Err("trailing signed block fields".into());
    }
    let _layout = codec::DecodeFlagsGuard::enter(codec::default_encode_flags());
    let (decoded, used) = codec::decode_field_canonical::<Option<CommitCertificate>>(certificate)?;
    if used != certificate.len() {
        return Err("trailing certificate data".into());
    }
    Ok((original, decoded.ok_or("missing certificate")?))
}

fn split(wire: &[u8]) -> Result<(&[u8], CommitCertificate)> {
    let fields = split_fields(wire);
    codec::reset_decode_state();
    fields
}

fn current_commit(bytes: &[u8], height: u64, result: Hash32) -> Result<Vec<u8>> {
    let old: OldCommit =
        norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))?;
    if old.kind != VoteKind::Commit || old.height != height || old.result != result {
        return Err("the stored certificate is for another height, phase or result".into());
    }
    Ok(norito::encode_canonical(&Qc {
        kind: old.kind,
        instance: old.instance,
        epoch: old.epoch,
        height: old.height,
        view: old.view,
        block_hash: old.block_hash,
        result: old.result,
        signers: old.signers,
        agg_sig: AggregateSignature(old.agg_sig.0),
    })?)
}

/// Build the current proof of one stored frame of the old release.
fn current_proof(wire: &[u8], height: u64) -> Result<SumeragiFinalityProof> {
    let head = parse_proposal_prefix(
        &wire[..wire.len().min(MAX_PROPOSAL_PREFIX_BYTES)],
        wire.len(),
    )?
    .ok_or("incomplete block prefix")?;
    let block_header = *head.header();
    let (original, certificate) = split(wire)?;
    let result = CertifiedResultV1::decode(
        certificate.result_preimage(),
        CertifiedResultScope::TairaGlobal,
    )?;
    if block_header.height().get() != height || result.header().height() != height {
        return Err("the stored block has another height".into());
    }
    // The walk compares this list with the committee that the parent elected.
    let committee = result
        .commitment()
        .schedule
        .current
        .committee
        .iter()
        .map(|seat| FinalityValidator {
            public_key: seat.validator.public_key().clone(),
            proof_of_possession: seat.proof_of_possession.clone(),
        })
        .collect();
    let block_wire = if height == 1 {
        // Genesis has no votes. Its signed frame is used as it stands.
        wire.to_vec()
    } else {
        let commit = current_commit(certificate.commit_qc(), height, result.result()?)?;
        norito::encode_canonical_with_prefix(
            &Frame {
                original,
                certificate: Some(CommitCertificate::from_untrusted_parts(
                    certificate.consensus_header().to_vec(),
                    commit,
                    certificate.result_preimage().to_vec(),
                    certificate.availability().to_vec(),
                )),
            },
            &wire[..1],
        )?
    };
    Ok(SumeragiFinalityProof {
        block_header,
        block_wire,
        committee,
    })
}

/// Everything that one contiguous walk from genesis to A authenticates.
pub(super) struct Walked {
    /// Every transaction input and output of the old blocks.
    pub(super) inventory: RetainedHistory,
    /// Schedule, elections and beacon pulses at A.
    pub(super) consensus: TransitionConsensus,
    /// The decision for the block before A.
    pub(super) previous: TairaSourceAnchorV1,
    /// The decision for A.
    pub(super) anchor: TairaSourceAnchorV1,
}

/// Walk the archive from the pinned genesis to A. The caller names A independently.
pub(super) fn walk(
    archive: &Archive,
    height: u64,
    block: [u8; 32],
    result: [u8; 32],
) -> Result<Walked> {
    use super::super::super::FOUNDATION_HEIGHT;
    use iroha_core::{state::AllocationBudget, sumeragi::certified_chain::ArchivedTairaParent};

    if height <= FOUNDATION_HEIGHT || height.checked_add(2).is_none() {
        return Err("invalid predecessor height".into());
    }
    let mut unread = None;
    let inventory = RetainedHistory::from_archive(height, block, result, |at| {
        archive.proof(at).map_err(|error| {
            unread = Some(error);
            HistoryError::Source
        })
    });
    if let Some(error) = unread {
        return Err(error);
    }
    let inventory = inventory?;
    let mut audit = inventory.audit(&archive.proof(1)?)?;
    for at in 2..=height {
        audit
            .advance(&archive.proof(at)?)
            .map_err(|error| format!("height {at}: {error}"))?;
    }
    let (previous, anchor, consensus) = audit.finish_with_archive_parent()?;
    let named: HashOf<BlockHeader> = HashOf::from_untyped_unchecked(Hash::prehashed(block));
    if anchor.height() != height || anchor.block_hash() != named || anchor.result() != result {
        return Err("the archive ends at another block".into());
    }
    ArchivedTairaParent::check(
        &previous,
        &anchor,
        (height, named, result),
        &AllocationBudget::new(32 << 20),
    )
    .map_err(|_| "native Taira archive parent admission refused")?;
    Ok(Walked {
        inventory,
        consensus,
        previous,
        anchor,
    })
}

#[cfg(test)]
#[path = "archive/tests.rs"]
mod tests;
