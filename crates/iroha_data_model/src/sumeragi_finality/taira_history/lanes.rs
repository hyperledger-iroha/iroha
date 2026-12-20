//! Project a certified lane expansion back to the signed proposal. Only
//! routing contexts and entrypoint hashes are needed, never old account IDs.
//! As in block::proposal, remove the executed suffix, clear merged_count
//! and recompute both header roots. Quorum and availability checks must
//! authenticate the projected image before the enclosing decision is used.

use super::field;
use crate::block::{
    BlockExecutionContextBundle, BlockHeader, BlockResult, CommitCertificate, SignedBlock,
};
use iroha_crypto::{HashOf, MerkleTree};
use norito::{Error, core as codec};

struct Inputs<'a> {
    count: usize,
    bytes: &'a [u8],
}

impl codec::SerializePayload for Inputs<'_> {
    fn serialize(&self, writer: &mut codec::Encoder<'_>) -> Result<(), Error> {
        codec::write_seq_len(
            writer,
            u64::try_from(self.count).map_err(|_| Error::LengthMismatch)?,
        )?;
        writer.write_all(self.bytes)?;
        Ok(())
    }
}

struct Payload<'a> {
    header: BlockHeader,
    inputs: Inputs<'a>,
    unchanged: &'a [u8],
    context: Option<BlockExecutionContextBundle>,
}

impl codec::SerializePayload for Payload<'_> {
    fn serialize(&self, writer: &mut codec::Encoder<'_>) -> Result<(), Error> {
        codec::write_len_prefixed(writer, &self.header)?;
        codec::write_len_prefixed(writer, &self.inputs)?;
        writer.write_all(self.unchanged)?;
        codec::write_len_prefixed(writer, &self.context)
    }
}

pub(super) struct Merged<'a> {
    signatures: &'a [u8],
    payload: Payload<'a>,
}

impl norito::NoritoSchema for Merged<'_> {
    fn nominal_name() -> String {
        <SignedBlock as norito::NoritoSchema>::nominal_name()
    }
    fn frame_name() -> String {
        <SignedBlock as norito::NoritoSchema>::frame_name()
    }
}

impl codec::SerializePayload for Merged<'_> {
    fn serialize(&self, writer: &mut codec::Encoder<'_>) -> Result<(), Error> {
        writer.write_all(self.signatures)?;
        codec::write_len_prefixed(writer, &self.payload)?;
        codec::write_len_prefixed(writer, &None::<Box<BlockResult>>)?;
        codec::write_len_prefixed(writer, &None::<Box<CommitCertificate>>)
    }
}

pub(super) fn original(
    prefix: &[u8],
    mut header: BlockHeader,
) -> Result<Option<Merged<'_>>, Error> {
    let mut bytes = prefix;
    field(&mut bytes)?;
    let signatures = &prefix[..prefix.len() - bytes.len()];
    let mut payload = field(&mut bytes)?;
    if !bytes.is_empty() {
        return Err(Error::LengthMismatch);
    }
    field(&mut payload)?;
    let entries = field(&mut payload)?;
    let other = payload;
    for _ in 0..5 {
        field(&mut payload)?;
    }
    let unchanged = &other[..other.len() - payload.len()];
    let tail = field(&mut payload)?;
    let (context, used) =
        codec::decode_field_canonical::<Option<BlockExecutionContextBundle>>(tail)?;
    if !payload.is_empty() || used != tail.len() {
        return Err(Error::LengthMismatch);
    }
    let Some(mut context) = context else {
        return Ok(None);
    };
    let Some(merge) = context.lane_merge.as_mut() else {
        return Ok(None);
    };
    let merged = usize::try_from(merge.merged_count).map_err(|_| Error::LengthMismatch)?;
    if merged == 0 {
        return Ok(None);
    }
    let (count, start) = codec::inspect_seq_len_slice(entries)?;
    if count != context.external.len() {
        return Err(Error::LengthMismatch);
    }
    let keep = count.checked_sub(merged).ok_or(Error::LengthMismatch)?;
    let inputs = entries.get(start..).ok_or(Error::LengthMismatch)?;
    let mut rest = inputs;
    for _ in 0..keep {
        field(&mut rest)?;
    }
    let retained = &inputs[..inputs.len() - rest.len()];
    for _ in 0..merged {
        field(&mut rest)?;
    }
    if !rest.is_empty() {
        return Err(Error::LengthMismatch);
    }
    merge.merged_count = 0;
    context.external.truncate(keep);
    header.merkle_root = MerkleTree::root_from_typed_leaves(
        context.external.iter().map(|route| route.entrypoint_hash),
    );
    header.set_execution_context_hash(Some(HashOf::new(&context)));
    Ok(Some(Merged {
        signatures,
        payload: Payload {
            header,
            inputs: Inputs {
                count: keep,
                bytes: retained,
            },
            unchanged,
            context: Some(context),
        },
    }))
}
