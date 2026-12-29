//! Reframe fields of the exact immutable V1 image checked by portable and native readers.

mod parent;
mod publication;
mod query;
pub use parent::ParentWireCache;
pub use publication::ComparedProposal;
pub use query::{QueryBlockWire, QueryWireScope};

use super::{FinalityReadError, collect_proposal, malformed, proposal_wire};
use crate::block::{
    BlockResult, CommitCertificate, PreparedSignatureBlockError,
    PreparedSignedBlockSignaturesDecode, ReservedSharedSignedBlock, ResultOverlap,
    SharedSignedBlock, SignedBlock, decode_framed_signed_block,
};
use iroha_allocation::ChargedBuffer;
use iroha_crypto::Hash;
use iroha_sumeragi::preimage::TAG_PAY;
use norito::{
    Error, NoritoSchema,
    core::{self, Encoder, SerializePayload},
};

/// A canonically decoded block bound to its complete immutable source until projection.
///
/// Only a strict decoder can construct this pair. Canonical encoding alone grants no
/// authority over the source, signatures, certificate or execution result.
pub struct CheckedWire<'a> {
    block: SignedBlock,
    wire: &'a [u8],
    prepared_registry: Option<parent::Registry>,
    provisional: Option<parent::ParentProjection<'a>>,
}

impl<'a> CheckedWire<'a> {
    pub(super) fn decode(wire: &'a [u8]) -> Result<Self, core::DecodeAttemptError> {
        let block = decode_framed_signed_block(wire)?;
        Ok(Self {
            block,
            wire,
            prepared_registry: None,
            provisional: None,
        })
    }

    /// Decode the full charged frame through the original prepared signature workspace.
    /// Its final canonical comparison covers the versioned body's four fields, including
    /// the certificate. The same borrow supplies any later wire projections.
    ///
    /// # Errors
    /// Preserves the decoder's original source, custody, resource and canonical errors.
    pub fn decode_prepared(
        decoder: &mut PreparedSignedBlockSignaturesDecode,
        input: &'a ChargedBuffer<u8>,
    ) -> Result<Self, PreparedSignatureBlockError> {
        Self::decode_prepared_inner(decoder, input, ResultOverlap::Serial)
    }

    fn decode_prepared_inner(
        decoder: &mut PreparedSignedBlockSignaturesDecode,
        input: &'a ChargedBuffer<u8>,
        overlap_result: ResultOverlap<'_>,
    ) -> Result<Self, PreparedSignatureBlockError> {
        let wire = input.as_slice();
        let prepared_registry = core::unmetered_encode_root().then(parent::Registry::capture);
        let block = decoder.decode_with_parent_result(
            input,
            core::SequenceSpan {
                start: 0,
                end: wire.len(),
            },
            norito::canonical_decode_limits(wire.len()),
            overlap_result,
        )?;
        Ok(Self {
            block,
            wire,
            prepared_registry,
            provisional: None,
        })
    }

    /// Borrow the original graph to check the selected header and height before delivery.
    pub fn block(&self) -> &SignedBlock {
        &self.block
    }

    /// Release the source borrow and transfer the unchanged graph without projections.
    pub fn into_block(self) -> SignedBlock {
        self.block
    }

    /// Move the original graph into its prepaid shell and project that same frame where
    /// permitted. No second comparison or independent input can intervene.
    pub fn into_measured(self, shell: ReservedSharedSignedBlock) -> MeasuredBlockWire {
        let identities = MeasuredBlockWire::projectable(&self.block)
            .then(|| MeasuredBlockWire::identities(self.wire))
            .flatten();
        MeasuredBlockWire {
            block: shell.initialize(self.block),
            identities,
            parent_image: None,
        }
    }

    pub(super) fn preserve_charges(&self) -> bool {
        !core::unmetered_encode_root() || core::effective_decode_flags().is_some()
    }

    // Borrow whole length-prefixed fields in their original order. This can
    // run concurrently with the strict decoder, so bounds are checked here
    // and the caller must discard the projection if that decoder fails.
    fn projection(wire: &[u8], keep_result: bool) -> Result<Projection<'_>, Error> {
        let payload = wire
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
        SignedBlock::hash_executed_projection(&Self::projection(self.wire, true)?)
    }

    pub(super) fn proposal(&self) -> Result<Vec<u8>, FinalityReadError> {
        // A lane merge can rewrite the proposal header, input prefix and execution context.
        if self.preserve_charges() || self.block.lane_merge().is_some() {
            return proposal_wire(&self.block);
        }
        encode_proposal(&Self::projection(self.wire, false).map_err(malformed)?)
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

/// A native receipt reader's immutable block and optional canonical wire measurements.
///
/// Both identities belong to this exact graph. Neither proves certificate validity or
/// finality. The reader must still authenticate the original source and check both digests.
#[derive(Clone)]
pub struct MeasuredBlockWire {
    block: SharedSignedBlock,
    identities: Option<Identities>,
    // Available only for an exact parent-service read in this decoder mode.
    parent_image: Option<parent::Image>,
}

#[derive(Clone)]
struct Identities {
    proposal: (usize, Hash),
    executed: (u64, Hash),
}

impl From<SharedSignedBlock> for MeasuredBlockWire {
    fn from(block: SharedSignedBlock) -> Self {
        Self {
            block,
            identities: None,
            parent_image: None,
        }
    }
}

impl MeasuredBlockWire {
    /// Strictly decode into the reader's prepaid shell and measure the same original
    /// frame before releasing its backing. The decoder already checked every byte.
    ///
    /// # Errors
    /// Preserves the original canonical decoder refusal or malformed input error.
    pub fn decode(
        shell: ReservedSharedSignedBlock,
        wire: &[u8],
    ) -> Result<Self, core::DecodeAttemptError> {
        if wire.len() < parent::MIN_OVERLAP_BYTES
            || !parent::eligible_context(wire.len())
            || wire.first() != Some(&SignedBlock::WIRE_VERSION)
        {
            return Ok(CheckedWire::decode(wire)?.into_measured(shell));
        }
        // A history walk always owns a fresh decode and never borrows a
        // resident graph or cached frame. Share only the nonblocking parent
        // projection slot while that decoder checks this exact source.
        let registry = parent::Registry::capture();
        let (checked, projections) =
            parent::project_during(wire, false, || CheckedWire::decode(wire));
        let checked = checked?;
        if let Some((identities, _)) = projections
            && registry.current()
            && parent::eligible_context(wire.len())
            && Self::projectable(&checked.block)
        {
            return Ok(Self {
                block: shell.initialize(checked.block),
                identities: Some(identities),
                parent_image: None,
            });
        }
        Ok(checked.into_measured(shell))
    }

    /// Measure a separately acquired immutable block only if the complete frame,
    /// including its certificate, matches. Otherwise use the ordinary graph path.
    pub fn measure(block: SharedSignedBlock, wire: &[u8]) -> Self {
        if !Self::projectable(&block)
            || !wire
                .strip_prefix(&[SignedBlock::WIRE_VERSION])
                .is_some_and(|frame| crate::block::verify_ordinary_frame(&block, frame).is_ok())
        {
            return block.into();
        }
        Self {
            block,
            identities: Self::identities(wire),
            parent_image: None,
        }
    }

    fn projectable(block: &SignedBlock) -> bool {
        block.lane_merge().is_none()
            && block.commit_certificate().is_some()
            && core::unmetered_encode_root()
            && core::effective_decode_flags().is_none()
    }

    fn identities(wire: &[u8]) -> Option<Identities> {
        let proposal = CheckedWire::projection(wire, false).ok()?;
        let executed = CheckedWire::projection(wire, true).ok()?;
        let (len, hash) =
            SignedBlock::hash_block_projection(&proposal, core::max_archive_len(), TAG_PAY).ok()?;
        Some(Identities {
            proposal: (usize::try_from(len).ok()?, hash),
            executed: SignedBlock::hash_executed_projection(&executed).ok()?,
        })
    }

    /// Borrow the original allocation, retaining its exact custody and charges.
    pub fn block(&self) -> &SharedSignedBlock {
        &self.block
    }

    /// Return the original handle without retaining any wire measurement.
    pub fn into_block(self) -> SharedSignedBlock {
        self.block
    }

    // Scopes and the process archive ceiling can change between measurement and
    // either use. Near the limit let the ordinary encoder check its exact payload.
    fn reusable(&self) -> Option<&Identities> {
        let ids = self.identities.as_ref()?;
        if !core::unmetered_encode_root()
            || core::effective_decode_flags().is_some()
            || ids.executed.0 > core::max_archive_len()
        {
            return None;
        }
        Some(ids)
    }

    /// Original proposal length and Sumeragi domain-separated payload hash, if measured.
    pub fn proposal_identity(&self) -> Option<(usize, Hash)> {
        self.reusable().map(|ids| ids.proposal)
    }

    /// Length and hash of the canonical certificate-free execution.
    ///
    /// # Errors
    /// Preserves the ordinary encoder refusal under active limits or accounting.
    pub fn executed_identity(&self) -> Result<(u64, Hash), Error> {
        match self.reusable() {
            Some(ids) => Ok(ids.executed),
            None => self.block.executed_block_wire_identity(),
        }
    }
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

    fn static_frame_name() -> Option<&'static str> {
        SignedBlock::static_frame_name()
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

    fn shared(block: SignedBlock) -> SharedSignedBlock {
        let budget =
            iroha_allocation::AllocationBudget::new(SharedSignedBlock::allocation_layout().size());
        SharedSignedBlock::try_new(block, &budget).unwrap()
    }

    #[test]
    fn large_receipt_projections_require_strict_decode_even_when_the_worker_is_busy() {
        let mut block = parent::tests::parent();
        block.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
            vec![1; parent::MIN_OVERLAP_BYTES],
            vec![2],
            vec![3],
            vec![4],
        )));
        let wire = block.encode_wire().unwrap();
        let pool =
            iroha_allocation::AllocationBudget::new(SharedSignedBlock::allocation_layout().size());
        let read = |input: &[u8]| {
            MeasuredBlockWire::decode(SharedSignedBlock::reserve(&pool).unwrap(), input)
        };
        let expected = MeasuredBlockWire::identities(&wire).unwrap();
        let verify = || {
            let measured = read(&wire).unwrap();
            assert_eq!(measured.block().as_ref(), &block);
            assert_eq!(measured.proposal_identity(), Some(expected.proposal));
            assert_eq!(measured.executed_identity().unwrap(), expected.executed);
            assert!(measured.parent_image.is_none());
            drop(measured);
            // Both projections omit the certificate. A corruption there
            // must still fail the complete frame check.
            let mut damaged = wire.clone();
            *damaged.last_mut().unwrap() ^= 1;
            assert!(read(&damaged).is_err());
            assert_eq!(pool.reserved_bytes(), 0);
        };
        verify();
        // Nested work must make progress while this process's only
        // projection slot is occupied.
        let _ = parent::project_during(&wire, false, verify);
        let refused = norito::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX),
            || read(&wire).err().expect("caller limit"),
        );
        assert_eq!(refused.kind(), core::DecodeAttemptErrorKind::EnclosingLimit);
        assert_eq!(pool.reserved_bytes(), 0);
    }

    #[test]
    fn native_measurements_bind_both_identities_to_the_original_allocation() {
        for count in [0, 1, 3, 32] {
            let mut block = fixture::proposal(count);
            let proposal = block.encode_wire().unwrap();
            fixture::install_network(&mut block, vec![Ok(Vec::new()); count]).unwrap();
            block.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
                vec![1; 127],
                vec![2; 128],
                vec![3; 16383],
                vec![4; 16384],
            )));
            let wire = block.encode_wire().unwrap();
            let original = shared(block);
            let measured = MeasuredBlockWire::measure(original.clone(), &wire);
            let pool = iroha_allocation::AllocationBudget::new(
                SharedSignedBlock::allocation_layout().size(),
            );
            let decode = |bytes: &[u8]| {
                MeasuredBlockWire::decode(SharedSignedBlock::reserve(&pool).unwrap(), bytes)
            };
            let refusal = norito::with_decode_limits_scope(
                norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX),
                || decode(&wire).err().expect("allocation limit"),
            );
            assert_eq!(refusal.kind(), core::DecodeAttemptErrorKind::EnclosingLimit);
            assert_eq!(pool.reserved_bytes(), 0);
            let uncertified = decode(&proposal).unwrap();
            assert!(uncertified.proposal_identity().is_none());
            drop(uncertified);
            let decoded = decode(&wire).unwrap();
            assert_eq!(decoded.block(), &original);
            assert_eq!(decoded.proposal_identity(), measured.proposal_identity());
            assert_eq!(
                decoded.executed_identity().unwrap(),
                measured.executed_identity().unwrap()
            );
            drop(decoded);
            assert!(decode(&wire[..wire.len() - 1]).is_err());
            assert_eq!(pool.reserved_bytes(), 0);
            let expected = Hash::new([TAG_PAY, &proposal].concat());
            assert_eq!(
                measured.proposal_identity(),
                Some((proposal.len(), expected))
            );
            assert_eq!(
                measured.executed_identity().unwrap(),
                original.executed_block_wire_identity().unwrap()
            );
            assert!(SharedSignedBlock::ptr_eq(measured.block(), &original));
            assert!(SharedSignedBlock::ptr_eq(&measured.into_block(), &original));

            let mut changed = (*original).clone();
            changed.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
                vec![9; 127],
                vec![2; 128],
                vec![3; 16383],
                vec![4; 16384],
            )));
            assert_eq!(changed.hash(), original.hash());
            let other = changed.encode_wire().unwrap();
            let mut wrong_version = wire.clone();
            wrong_version[0] ^= 1;
            for mismatch in [&other[..], &wrong_version, &wire[..wire.len() - 1]] {
                let ordinary = MeasuredBlockWire::measure(original.clone(), mismatch);
                assert!(ordinary.identities.is_none());
                assert_eq!(
                    ordinary.executed_identity().unwrap(),
                    original.executed_block_wire_identity().unwrap()
                );
            }
        }
    }

    #[test]
    fn prepared_measurements_require_the_same_complete_charged_frame() {
        let mut block = fixture::proposal(3);
        let proposal = block.encode_wire().unwrap();
        fixture::install_network(&mut block, vec![Ok(Vec::new()); 3]).unwrap();
        block.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
            vec![1],
            vec![2],
            vec![3],
            vec![4],
        )));
        let wire = block.encode_wire().unwrap();
        let pool = iroha_allocation::AllocationBudget::new(1024 * 1024);
        let mut source = ChargedBuffer::new(wire.len(), &pool).unwrap();
        source.append(&wire).unwrap();
        let mut decoder = PreparedSignedBlockSignaturesDecode::new(&pool).unwrap();
        let shell = SharedSignedBlock::reserve(&pool).unwrap();
        let checked = CheckedWire::decode_prepared(&mut decoder, &source).unwrap();
        assert_eq!(checked.block(), &block);
        let measured = checked.into_measured(shell);
        assert!(measured.block().belongs_to(&pool));
        assert!(
            decoder
                .retains_signature_custody(&source, measured.block())
                .unwrap()
        );
        assert!(CommitCertificate::ptr_eq(
            decoder.retained_certificate(&source).unwrap().unwrap(),
            measured.block().commit_certificate().unwrap(),
        ));
        assert_eq!(
            measured.proposal_identity(),
            Some((proposal.len(), Hash::new([TAG_PAY, &proposal].concat())))
        );
        assert_eq!(
            measured.executed_identity().unwrap(),
            block.executed_block_wire_identity().unwrap()
        );

        // Projection may not bypass an enclosing scope, even if decode was unrestricted.
        let checked = CheckedWire::decode_prepared(&mut decoder, &source).unwrap();
        let scoped =
            norito::with_decode_limits_scope(norito::canonical_decode_limits(wire.len()), || {
                checked.into_measured(SharedSignedBlock::reserve(&pool).unwrap())
            });
        assert!(scoped.identities.is_none());
        assert_eq!(scoped.block(), measured.block());

        let mut other = ChargedBuffer::new(wire.len(), &pool).unwrap();
        other.append(&wire).unwrap();
        assert!(matches!(
            CheckedWire::decode_prepared(&mut decoder, &other),
            Err(PreparedSignatureBlockError::SourceChanged)
        ));
        source.as_mut_slice()[wire.len() - 1] ^= 1;
        assert!(matches!(
            CheckedWire::decode_prepared(&mut decoder, &source),
            Err(PreparedSignatureBlockError::SourceChanged)
        ));
        let mut fresh = PreparedSignedBlockSignaturesDecode::new(&pool).unwrap();
        assert!(CheckedWire::decode_prepared(&mut fresh, &source).is_err());
        assert_eq!(measured.block().encode_wire().unwrap(), wire);
    }

    #[test]
    fn native_measurements_respect_scopes_at_both_measurement_and_use() {
        let mut block = fixture::proposal(3);
        fixture::install_network(&mut block, vec![Ok(Vec::new()); 3]).unwrap();
        block.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
            vec![1],
            vec![2],
            vec![3],
            vec![4],
        )));
        let wire = block.encode_wire().unwrap();
        let block = shared(block);
        let measured = MeasuredBlockWire::measure(block.clone(), &wire);
        assert!(measured.proposal_identity().is_some());
        {
            let _nested = core::EncodeValueDepthGuard::enter().unwrap();
            assert!(measured.proposal_identity().is_none());
            assert!(!MeasuredBlockWire::projectable(&block));
            assert!(CheckedWire::decode(&wire).unwrap().preserve_charges());
        }
        {
            let _layout = core::DecodeFlagsGuard::enter(core::default_encode_flags());
            assert!(measured.proposal_identity().is_none());
            assert!(!MeasuredBlockWire::projectable(&block));
        }
        norito::with_decode_limits_scope(norito::canonical_decode_limits(wire.len()), || {
            assert!(
                MeasuredBlockWire::measure(block.clone(), &wire)
                    .identities
                    .is_none()
            );
            assert!(measured.proposal_identity().is_none());
        });
        let limits = core::EncodeWorkLimits {
            max_frame_bytes: usize::MAX,
            max_byte_visits: 0,
            max_operations: usize::MAX,
            max_depth: usize::MAX,
        };
        let attempt = core::with_bounded_encode_work(limits, || {
            assert!(
                MeasuredBlockWire::measure(block.clone(), &wire)
                    .identities
                    .is_none()
            );
            assert!(measured.proposal_identity().is_none());
            measured.executed_identity()
        });
        assert!(matches!(
            attempt,
            Err(core::BoundedEncodeWorkError::Refused(
                core::EncodeWorkRefusal::ByteVisits
            ))
        ));
        assert!(measured.proposal_identity().is_some());
    }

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
        let mut merged = expanded;
        merged.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
            vec![1],
            vec![2],
            vec![3],
            vec![4],
        )));
        let wire = merged.encode_wire().unwrap();
        assert!(
            MeasuredBlockWire::measure(shared(merged), &wire)
                .identities
                .is_none()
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
