//! Project a certified lane expansion back to the signed proposal. Only
//! routing contexts and entrypoint hashes are needed, never old account IDs.
//! As in block::proposal, remove the executed suffix, clear merged_count
//! and recompute both header roots. Quorum and availability checks must
//! authenticate the projected image before the enclosing decision is used.

use super::{
    FinalityReadError, Image, SumeragiFinalityProof, TairaHistoryV1, TairaOriginV1,
    TairaSourceAnchorV1, field,
};
use crate::block::{
    BlockExecutionContextBundle, BlockHeader, BlockResult, CommitCertificate, SignedBlock,
};
use crate::sumeragi_lanes::SumeragiLaneMergeSection;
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

struct Fields<'a> {
    signatures: &'a [u8],
    entries: &'a [u8],
    unchanged: &'a [u8],
    context: Option<BlockExecutionContextBundle>,
}

fn fields(prefix: &[u8]) -> Result<Fields<'_>, Error> {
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
    Ok(Fields {
        signatures,
        entries,
        unchanged,
        context,
    })
}

// Retired-lane selection needs the executed section even if the carrier only
// merged references and appended zero external inputs. Decode before advancing
// the walk, and publish the section only with the same fully authenticated proof.
fn section(
    proof: &SumeragiFinalityProof,
) -> Result<Option<SumeragiLaneMergeSection>, FinalityReadError> {
    let image = Image::read(proof)?;
    let section = codec::classify_decode_attempt(|| {
        codec::with_decode_limits_scope(
            norito::canonical_decode_limits(proof.block_wire.len()),
            || {
                let _flags = codec::DecodeFlagsGuard::enter(codec::default_encode_flags());
                Ok(fields(image.proposal_prefix)?
                    .context
                    .and_then(|context| context.lane_merge))
            },
        )
    });
    codec::reset_decode_state();
    Ok(section?)
}

impl TairaOriginV1 {
    /// Authenticate the pinned genesis and recover its original executed lane section.
    ///
    /// # Errors
    /// Rejects an invalid original proof or malformed section without granting a lane authority.
    pub fn authenticate_with_lane_merge(
        proof: &SumeragiFinalityProof,
    ) -> Result<(Self, Option<SumeragiLaneMergeSection>), FinalityReadError> {
        let merge = section(proof)?;
        Ok((Self::authenticate(proof)?, merge))
    }
}

impl TairaHistoryV1 {
    /// Advance one original archive decision and return its exact executed lane section.
    /// A caller still needs the complete committed lane state and the certified interval.
    ///
    /// # Errors
    /// An invalid section or decision leaves the previous authenticated tip unchanged.
    pub fn advance_with_lane_merge(
        &mut self,
        proof: &SumeragiFinalityProof,
    ) -> Result<(TairaSourceAnchorV1, Option<SumeragiLaneMergeSection>), FinalityReadError> {
        let merge = section(proof)?;
        Ok((self.advance_with_source_anchor(proof)?, merge))
    }
}

pub(super) fn original(
    prefix: &[u8],
    mut header: BlockHeader,
) -> Result<Option<Merged<'_>>, Error> {
    let Fields {
        signatures,
        entries,
        unchanged,
        context,
    } = fields(prefix)?;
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

#[cfg(test)]
mod tests {
    use super::{TairaOriginV1, section};
    use crate::sumeragi_finality::taira_history::tests::proof;

    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    #[test]
    fn executed_lane_sections_require_the_exact_authenticated_prefix() {
        let genesis = proof(1);
        let (origin, initial) = TairaOriginV1::authenticate_with_lane_merge(&genesis).unwrap();
        assert_eq!(initial, section(&genesis).unwrap());
        assert!(TairaOriginV1::authenticate_with_lane_merge(&proof(2)).is_err());
        let mut walk = origin.into_history();
        let (anchor, second) = walk.advance_with_lane_merge(&proof(2)).unwrap();
        assert_eq!(anchor.height(), 2);
        assert_eq!(second, section(&proof(2)).unwrap());

        // Height 31 contains actual merged entrypoints. Their executed count must
        // survive projection, but that section cannot be served across a gap.
        let expanded = proof(31);
        let executed = section(&expanded).unwrap().unwrap();
        assert!(executed.merged_count > 0 && !executed.merges.is_empty());
        let tip = walk.tip();
        assert!(walk.advance_with_lane_merge(&expanded).is_err());
        let mut damaged = proof(3);
        damaged.block_wire.pop();
        assert!(walk.advance_with_lane_merge(&damaged).is_err());
        assert_eq!(walk.tip(), tip);
        assert_eq!(
            walk.advance_with_lane_merge(&proof(3)).unwrap().0.height(),
            3
        );
    }
}
