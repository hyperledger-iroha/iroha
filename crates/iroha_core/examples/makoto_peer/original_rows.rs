//! Reopen the original certificate and build the exact stock RS16 rows from its resultless proposal.
use crate::transport::Result;
use iroha_data_model::block::SignedBlock;
use iroha_sumeragi::{
    availability::{RowBytes, content_digest, recommended_data_availability_layout, row_digest},
    message::{PayloadChunk, PayloadManifest, SyncEntry},
};
/// Original certified sync entry and each canonical reconstructed serving row.
pub(super) struct Block {
    /// Original manifest and CommitQC from the signed block.
    pub(super) entry: SyncEntry,
    /// Actual encoded payload rows carrying that same block identity.
    pub(super) rows: Vec<PayloadChunk>,
}
/// Build the same systematic codeword that the production availability server uses.
pub(super) fn captured(block: &SignedBlock) -> Result<Block> {
    let cert = block
        .commit_certificate()
        .ok_or("missing capture certificate")?;
    let entry = SyncEntry {
        manifest: PayloadManifest {
            header: norito::decode_canonical(cert.consensus_header())?,
            availability: norito::decode_canonical(cert.availability())?,
        },
        commit_qc: norito::decode_canonical(cert.commit_qc())?,
    };
    let mut body = Vec::new();
    block.write_resultless_proposal_wire(&mut body)?;
    let header = &entry.manifest.header;
    if header.payload_len as usize != body.len() {
        return Err("wrong captured proposal size".into());
    }
    let shape = recommended_data_availability_layout().shape(u64::from(header.payload_len))?;
    let mut codeword = vec![0; shape.encoded_bytes()];
    let mut scratch = vec![0; shape.workspace_words()];
    shape
        .encode_into(&body, &mut codeword, &mut scratch)
        .map_err(|_| "RS16 fixture encoding failed")?;
    let crypto = iroha_core::sumeragi::crypto::BlsCrypto::new();
    let table = &entry.manifest.availability;
    let end = 4 + 32 * shape.chunk_count();
    let committed = table
        .as_slice()
        .get(..end)
        .ok_or("incomplete signed content")?;
    if !table.has_valid_structure()
        || usize::try_from(u32::from_be_bytes(committed[..4].try_into()?))? != shape.chunk_count()
        || content_digest(&crypto, committed) != header.availability_digest
    {
        return Err("archived manifest differs from the supported default geometry".into());
    }
    let mut rows = Vec::new();
    for index in 0..shape.chunk_count() {
        let offset = shape.chunk_range(index).ok_or("bad row index")?;
        let digest = row_digest(&crypto, &codeword[offset.clone()]);
        if digest.as_bytes().as_slice() != &committed[4 + 32 * index..4 + 32 * (index + 1)] {
            return Err("canonical codeword differs from signed row commitment".into());
        }
        rows.push(PayloadChunk {
            instance: header.instance,
            height: header.height,
            block_hash: entry.commit_qc.block_hash,
            index: u32::try_from(index)?,
            bytes: RowBytes::from_untrusted(codeword[offset].to_vec())
                .map_err(|_| "bad captured row")?,
        });
    }
    Ok(Block { entry, rows })
}
