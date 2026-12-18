//! Reframe fields of the exact immutable V1 image checked by the portable reader.

use super::{FinalityReadError, collect_proposal, malformed, proposal_wire};
use crate::block::{BlockResult, CommitCertificate, SignedBlock, decode_framed_signed_block};
use iroha_crypto::Hash;
use norito::{
    Error, NoritoSchema,
    core::{self, Encoder, SerializePayload},
};

/// Keep the decoded value and its exact source inseparable until all projections finish.
pub(super) struct CheckedWire<'a> {
    block: SignedBlock,
    wire: &'a [u8],
}

impl<'a> CheckedWire<'a> {
    pub(super) fn decode(wire: &'a [u8]) -> Result<Self, core::DecodeAttemptError> {
        let block = decode_framed_signed_block(wire)?;
        Ok(Self { block, wire })
    }

    pub(super) fn block(&self) -> &SignedBlock {
        &self.block
    }

    pub(super) fn into_block(self) -> SignedBlock {
        self.block
    }

    pub(super) fn preserve_charges(&self) -> bool {
        core::decode_limits_active() || core::encode_work_accounting_active()
    }

    // The strict decoder has checked the fixed V1 layout, including the complete original
    // header and every payload byte. Keep whole length-prefixed fields in their original order.
    fn projection(&self, keep_result: bool) -> Result<Projection<'_>, Error> {
        let payload = self
            .wire
            .get(1 + core::Header::SIZE..)
            .ok_or(Error::LengthMismatch)?;
        let mut end = 0;
        let fields = if keep_result { 3 } else { 2 };
        for _ in 0..fields {
            let (len, prefix) = core::inspect_raw_len_from_slice_with_flags(
                payload.get(end..).ok_or(Error::LengthMismatch)?,
                core::default_encode_flags(),
            )?;
            end = end
                .checked_add(prefix)
                .and_then(|start| start.checked_add(len))
                .ok_or(Error::LengthMismatch)?;
        }
        Ok(Projection {
            prefix: payload.get(..end).ok_or(Error::LengthMismatch)?,
            keep_result,
        })
    }

    pub(super) fn executed_identity(&self) -> Result<(u64, Hash), Error> {
        if self.preserve_charges() {
            return self.block.executed_block_wire_identity();
        }
        SignedBlock::hash_executed_projection(&self.projection(true)?)
    }

    pub(super) fn proposal(&self) -> Result<Vec<u8>, FinalityReadError> {
        // A lane merge can rewrite the proposal header, input prefix and execution context.
        if self.preserve_charges() || self.block.lane_merge().is_some() {
            return proposal_wire(&self.block);
        }
        encode_proposal(&self.projection(false).map_err(malformed)?)
    }
}

pub(super) fn encode_proposal(
    proposal: &impl norito::NoritoSerialize,
) -> Result<Vec<u8>, FinalityReadError> {
    let payload_len = {
        let _layout = core::DecodeFlagsGuard::enter(core::default_encode_flags());
        core::encoded_payload_len(proposal).map_err(malformed)?
    };
    // The process archive ceiling can change after decoding. Check it before reservation.
    crate::block::enforce_payload_len_limit(payload_len).map_err(malformed)?;
    let length = payload_len
        .checked_add(1 + core::Header::SIZE)
        .ok_or_else(|| malformed(Error::LengthMismatch))?;
    collect_proposal(length, |bytes| {
        core::write_canonical_with_checked_prefix(
            proposal,
            bytes,
            &[SignedBlock::WIRE_VERSION],
            core::max_archive_len(),
        )
        .map(|_| ())
    })
}

// Norito supplies both absent fields and regenerates the length, checksum and frame header.
// The result and certificate values are never allocated.
pub(super) struct Projection<'a> {
    pub(super) prefix: &'a [u8],
    pub(super) keep_result: bool,
}

impl NoritoSchema for Projection<'_> {
    fn nominal_name() -> String {
        SignedBlock::nominal_name()
    }

    fn frame_name() -> String {
        SignedBlock::frame_name()
    }
}

impl SerializePayload for Projection<'_> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        writer.write_all(self.prefix)?;
        if !self.keep_result {
            core::write_len_prefixed(writer, &None::<Box<BlockResult>>)?;
        }
        core::write_len_prefixed(writer, &None::<Box<CommitCertificate>>)
    }
}

#[cfg(all(test, feature = "transparent_api"))]
mod tests {
    use super::*;
    use crate::block::output_test_support as fixture;

    #[test]
    fn projections_match_owned_frames_and_refuse_changed_sources() {
        for count in [0, 1, 3, 32] {
            let mut block = fixture::proposal(count);
            let proposal = block.encode_wire().unwrap();
            fixture::install_network(&mut block, vec![Ok(Vec::new()); count]).unwrap();
            let executed = block.encode_wire().unwrap();
            block.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
                vec![1; 127],
                vec![2; 128],
                vec![3; 16383],
                vec![4; 16384],
            )));
            let mut certified = block.encode_wire().unwrap();
            for source in [&proposal, &executed, &certified] {
                let checked = CheckedWire::decode(source).unwrap();
                assert_eq!(checked.proposal().unwrap(), proposal);
                assert_eq!(
                    checked.executed_identity().unwrap(),
                    checked.block().executed_block_wire_identity().unwrap()
                );
                assert_eq!(checked.into_block().encode_wire().unwrap(), *source);
            }
            assert!(CheckedWire::decode(&certified[..certified.len() - 1]).is_err());
            *certified.last_mut().unwrap() ^= 1;
            assert!(CheckedWire::decode(&certified).is_err());
        }
    }

    #[test]
    fn merged_proposal_restores_original_inputs_and_context() {
        use crate::block::{BlockExecutionContextBundle, ExternalExecutionContext};
        use crate::sumeragi_lanes::SumeragiLaneMergeSection;
        use iroha_model_base::topology::{DataSpaceId, LaneId};

        let mut original = fixture::proposal(0);
        let mut context = BlockExecutionContextBundle::new(Vec::new());
        context.lane_merge = Some(SumeragiLaneMergeSection {
            merges: Vec::new(),
            time_floor_ms: 0,
            merged_count: 0,
        });
        original.set_execution_context(Some(context));
        let expected = original.encode_wire().unwrap();
        let input = fixture::proposal(1)
            .network_entrypoint_at(0)
            .unwrap()
            .clone();
        let route =
            ExternalExecutionContext::new(input.hash(), LaneId::new(7), DataSpaceId::new(2));
        let expanded = original
            .with_merged_entrypoints(vec![input], vec![route])
            .unwrap();
        let wire = expanded.encode_wire().unwrap();
        assert_ne!(expected, wire);
        let checked = CheckedWire::decode(&wire).unwrap();
        assert_eq!(checked.proposal().unwrap(), expected);
        assert_eq!(
            checked.executed_identity().unwrap(),
            expanded.executed_block_wire_identity().unwrap()
        );
    }

    #[test]
    fn enclosing_budgets_retain_original_projection_charges() {
        let mut block = fixture::proposal(3);
        fixture::install_network(&mut block, vec![Ok(Vec::new()); 3]).unwrap();
        let source = block.encode_wire().unwrap();
        let checked = CheckedWire::decode(&source).unwrap();
        norito::with_decode_limits_scope(norito::canonical_decode_limits(source.len()), || {
            assert!(checked.preserve_charges());
            assert_eq!(checked.proposal().unwrap(), proposal_wire(&block).unwrap());
        });
        let limits = core::EncodeWorkLimits {
            max_frame_bytes: usize::MAX,
            max_byte_visits: 0,
            max_operations: usize::MAX,
            max_depth: usize::MAX,
        };
        let attempt = |project| {
            core::with_bounded_encode_work(limits, || {
                assert!(checked.preserve_charges());
                if project {
                    checked.executed_identity()
                } else {
                    block.executed_block_wire_identity()
                }
            })
        };
        let original = attempt(false).unwrap_err();
        assert!(matches!(
            original,
            core::BoundedEncodeWorkError::Refused(core::EncodeWorkRefusal::ByteVisits)
        ));
        assert!(matches!(
            attempt(true),
            Err(core::BoundedEncodeWorkError::Refused(
                core::EncodeWorkRefusal::ByteVisits
            ))
        ));
        assert!(!checked.preserve_charges());
        assert_eq!(
            checked.executed_identity().unwrap(),
            block.executed_block_wire_identity().unwrap()
        );
    }
}
