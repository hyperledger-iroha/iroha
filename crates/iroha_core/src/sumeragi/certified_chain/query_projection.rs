//! Private structural projections for the original native query verifier.
//!
//! These values are data, not finality capabilities. The complete source frame has already
//! passed the existing native frame/result checks before it can be consumed here. Its quorum,
//! signed availability, parent authority and fresh source join still have to pass the shared
//! verifier. No projection can be decoded, imported, or publicly constructed.
//!

use super::*;
use iroha_allocation::AllocationBudget;
use iroha_data_model::{
    consensus::FinalizedGlobalThresholdBeaconPulseV1,
    sumeragi_finality::{ExecutionResultCommitment, ScheduleOutcome},
};

/// A boundary uses the one source selected by the certified predecessor.
/// Keep both PQ seed roles together even after retiring the signed header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(
    clippy::large_enum_variant,
    reason = "Inline projection keeps the original fixed-size pulse without another allocation."
)]
#[allow(
    variant_size_differences,
    reason = "Fixed-size copy of the signed header pulse"
)]
pub(super) enum ParentBeacon {
    None,
    Threshold(FinalizedGlobalThresholdBeaconPulseV1),
    Pq([[u8; 32]; 2]),
}

impl ParentBeacon {
    pub(super) fn from_checked(
        result: &ExecutionResultCommitment,
        header: Option<&BlockHeader>,
    ) -> Self {
        if result.schedule.current.authorization.beacon == BeaconEpochBindingV1::PqV1 {
            pq_beacon::control_seeds(result, header).map_or(Self::None, Self::Pq)
        } else {
            result.beacon.map_or(Self::None, Self::Threshold)
        }
    }
}

/// The exact already checked predecessor fields needed by the shared successor relation.
/// Keeping this value does not retain its transaction/output graph or authenticate a new cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ParentProjection {
    pub(super) height: u64,
    pub(super) iroha_hash: HashOf<IrohaHeader>,
    pub(super) core_hash: Hash32,
    pub(super) result: Hash32,
    pub(super) root_scope: SumeragiRootScope,
    pub(super) beacon: ParentBeacon,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        state::World,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };

    fn original(chain: &CertifiedTestChain, pool: &AllocationBudget) -> CommittedBlock {
        let block = read_durable_pinned_block_bounded(
            chain.kura(),
            NonZeroUsize::new(2).unwrap(),
            chain.committed(2).block_hash(),
            pool,
            iroha_data_model::sumeragi_finality::MAX_FINALITY_BLOCK_BYTES,
        )
        .unwrap();
        read_frame(block, 2, SumeragiRootScope::Global).unwrap()
    }

    #[test]
    fn native_pq_boundary_uses_both_signed_seeds_after_header_retirement() {
        use iroha_data_model::{
            block::decode_framed_signed_block,
            sumeragi_finality::{
                SumeragiFinalityProof, pq_beacon::fixture, test_fixtures::NativeFinalityFixture,
            },
        };

        let carrier = |proof: &SumeragiFinalityProof| {
            crate::block::reserve_block_for_tests()
                .initialize(decode_framed_signed_block(&proof.block_wire).unwrap())
        };
        let mut chain = NativeFinalityFixture::start_pq_beacon("certified-pq-boundary");
        let mut native = CertifiedPrefix::new(
            &chain.chain_id().parse().unwrap(),
            chain.network_id(),
            carrier(chain.genesis_proof()),
        )
        .unwrap();
        let round = chain.pq_beacon_round();
        let proposal = norito::encode_canonical(&fixture::proposal(&round)).unwrap();
        let mut reader = chain.verifier();
        let block = chain.block_with_submitted_work(chain.next_header());
        let freeze = chain.certify_beacon_freeze(block, &round.freeze_marker(&proposal).unwrap());
        native.push(carrier(&freeze)).unwrap();
        let frozen = round
            .freeze(&reader.verify(&freeze).unwrap(), &proposal)
            .unwrap();
        let opening = fixture::opening(&round, *frozen.parent(), &[0, 2]);
        let draw = frozen
            .verify_opening(&norito::encode_canonical(&opening).unwrap())
            .unwrap();
        let pulse = chain.certify_pq_draw(&draw.control());
        native.push(carrier(&pulse)).unwrap();
        let original = native.prefix.tip.clone();
        let mut missing = original.header().unwrap().clone();
        missing.control_witness = iroha_sumeragi::types::ControlWitness::empty();
        assert!(matches!(
            validate_frame_result(
                FrameRef::Receipt(&original.block().clone().into()),
                original.height(),
                Some(&missing),
                original.certified_result(),
                &mut EpochValidationScope::new(),
            ),
            Err(ExecutionAttemptError::Rejected(ChainReadError::Malformed {
                height: 3,
                ..
            }))
        ));

        let parent = ParentProjection::from_original(&original);
        let seeds = [draw.leader_seed(), draw.election_seed()];
        assert_eq!(parent.beacon, ParentBeacon::Pq(seeds));
        let certificate = original.block().commit_certificate().unwrap().clone();
        let (projected, header) =
            CheckedFrameProjection::from_original_certificate(original, certificate).unwrap();
        drop(header);
        assert_eq!(projected.borrowed(None).parent, parent);
        let [boundary, successor] = chain.certify_pq_boundary(&draw, Some(4));
        let current = read_frame(carrier(&boundary), 4, SumeragiRootScope::Global).unwrap();
        let check = |beacon| {
            verify_projected_boundary_source(
                &CheckedFrameRef::from_original(&current),
                &ParentProjection {
                    beacon,
                    ..projected.parent()
                },
                native.prefix.authority.projection(),
            )
        };
        check(parent.beacon).unwrap();
        assert!(check(ParentBeacon::None).is_err());
        for role in [0, 1] {
            let mut changed = seeds;
            changed[role][0] ^= 1;
            assert!(check(ParentBeacon::Pq(changed)).is_err());
        }
        native.push(carrier(&boundary)).unwrap();
        native.push(carrier(&successor)).unwrap();
        assert_eq!(native.prefix.tip.height(), 5);
    }

    #[test]
    fn query_projection_moves_checked_fields_and_retains_only_original_certificate_custody() {
        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(World::new(), 10_000)).unwrap();
        chain.commit(Vec::new());
        let pool = AllocationBudget::new(32 * 1024 * 1024);
        let original = original(&chain, &pool);
        let expected_parent = ParentProjection::from_original(&original);
        let expected_header = original.block.header();
        let certificate = original.block.commit_certificate().unwrap().clone();
        let before = pool.reserved_bytes();
        assert!(certificate.admitted_to(&pool));
        let projection = CheckedFrameProjection::from_original(original, &pool).unwrap();
        assert_eq!(projection.source_header(), expected_header);
        assert_eq!(projection.parent(), expected_parent);
        assert!(CommitCertificate::ptr_eq(
            &projection.certificate,
            &certificate,
        ));
        assert!(
            pool.reserved_bytes() < before,
            "the original block shell and its other funded fields must retire"
        );
        assert!(
            pool.reserved_bytes() > 0,
            "certificate custody remains live"
        );
        drop(certificate);
        assert!(pool.reserved_bytes() > 0);
        drop(projection);
        assert_eq!(pool.reserved_bytes(), 0);
    }

    #[test]
    fn certificate_sources_borrow_the_same_frame_and_wire_identity() {
        assert!(
            std::mem::size_of::<CertificateSource<'_>>() <= 2 * std::mem::size_of::<usize>(),
            "source dispatch must stay a tag and one borrowed pointer"
        );
        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(World::new(), 10_000)).unwrap();
        chain.commit(Vec::new());
        let pool = AllocationBudget::new(32 * 1024 * 1024);
        let original = original(&chain, &pool);
        let source = CertificateSource::Original(&original);
        let parent = source.frame().parent;
        let previous = source.frame().previous_iroha_hash;
        let active = source.frame().active_result;
        let wire = source.wire_identity().unwrap();
        let measured = MeasuredBlockWire::from(original.block().clone());
        let descriptor = ParentCertificateSource {
            original: &original,
            measured: &measured,
        };
        let borrowed = CertificateSource::Parent(&descriptor);
        assert_eq!(borrowed.wire_identity(), Some(wire));
        assert_eq!(borrowed.frame().parent, parent);
        assert_eq!(borrowed.frame().previous_iroha_hash, previous);
        assert_eq!(borrowed.frame().active_result, active);
        assert!(CommitCertificate::ptr_eq(
            borrowed.frame().certificate.unwrap(),
            source.frame().certificate.unwrap(),
        ));
        let projection = CheckedFrameProjection::from_original(original, &pool).unwrap();
        let header = projection.reconstruct_header().unwrap();
        let descriptor = ProjectedCertificateSource {
            frame: &projection,
            header: header.as_ref(),
            payload: None,
            wire,
            admit_payload: false,
        };
        let reserved = pool.reserved_bytes();
        let projected = CertificateSource::Projected(&descriptor);
        assert_eq!(projected.wire_identity(), Some(wire));
        assert_eq!(projected.frame().parent, parent);
        assert_eq!(projected.frame().previous_iroha_hash, previous);
        assert_eq!(projected.frame().active_result, active);
        assert!(CommitCertificate::ptr_eq(
            projected.frame().certificate.unwrap(),
            &projection.certificate,
        ));
        assert_eq!(pool.reserved_bytes(), reserved);
    }

    #[test]
    fn query_payload_capture_matches_original_stream_and_enclosing_frame() {
        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(World::new(), 10_000)).unwrap();
        chain.commit(Vec::new());
        let pool = AllocationBudget::new(32 * 1024 * 1024);
        for height in [1, 2] {
            let block = chain.committed(height);
            let block = block.block();
            let maximum = block.encode_wire().unwrap().len();
            let length = block.resultless_proposal_wire_len().unwrap();
            assert!(
                length <= maximum,
                "certificate/result removal cannot grow canonical framing"
            );
            let mut reference = Vec::new();
            block
                .write_resultless_proposal_wire(&mut reference)
                .unwrap();
            let captured =
                query_reader::capture_payload(block, length, maximum, &pool, height).unwrap();
            assert_eq!(captured.as_slice(), reference);
            drop(captured);
            assert_eq!(pool.reserved_bytes(), 0);
            assert!(
                query_reader::capture_payload(block, length, length - 1, &pool, height).is_err()
            );
            assert_eq!(pool.reserved_bytes(), 0);
        }
    }

    #[test]
    fn query_header_reconstruction_rechecks_exact_original_hash_and_scalars() {
        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(World::new(), 10_000)).unwrap();
        chain.commit(Vec::new());
        let pool = AllocationBudget::new(32 * 1024 * 1024);
        let mut projection =
            CheckedFrameProjection::from_original(original(&chain, &pool), &pool).unwrap();
        assert!(projection.reconstruct_header().unwrap().is_some());
        projection.header.as_mut().unwrap().origin_view += 1;
        assert!(matches!(
            projection.reconstruct_header(),
            Err(ExecutionAttemptError::Rejected(
                ChainReadError::HeaderMismatch { height: 2 }
            ))
        ));
        projection.header.as_mut().unwrap().origin_view -= 1;
        projection.core_hash = Hash32([0x91; 32]);
        assert!(matches!(
            projection.reconstruct_header(),
            Err(ExecutionAttemptError::Rejected(
                ChainReadError::HeaderMismatch { height: 2 }
            ))
        ));
        drop(projection);
        assert_eq!(pool.reserved_bytes(), 0);
    }

    #[test]
    fn query_projection_refuses_an_equal_sized_foreign_pool_without_recharging() {
        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(World::new(), 10_000)).unwrap();
        chain.commit(Vec::new());
        let pool = AllocationBudget::new(32 * 1024 * 1024);
        let foreign = AllocationBudget::new(pool.limit_bytes());
        let original = original(&chain, &pool);
        assert!(matches!(
            CheckedFrameProjection::from_original(original, &foreign),
            Err(ExecutionAttemptError::Deferred(_))
        ));
        assert_eq!(foreign.reserved_bytes(), 0);
        assert_eq!(pool.reserved_bytes(), 0);
    }
}

impl ParentProjection {
    pub(super) fn from_original(original: &CommittedBlock) -> Self {
        Self {
            height: original.height,
            iroha_hash: original.block_hash(),
            core_hash: original.core_hash,
            result: original.result,
            root_scope: original.root_scope,
            beacon: ParentBeacon::from_checked(original.commitment(), original.header()),
        }
    }
}

/// Borrowed inputs to the same native signature, scope and boundary predicates.
/// Both ordinary retained bodies and a query's private projection lend this exact shape.
#[derive(Clone, Copy)]
pub(super) struct CheckedFrameRef<'a> {
    pub(super) parent: ParentProjection,
    pub(super) previous_iroha_hash: Option<HashOf<IrohaHeader>>,
    pub(super) header: Option<&'a PrefixHeader>,
    pub(super) active_result: bool,
    pub(super) schedule: &'a ScheduleOutcome,
    pub(super) certificate: Option<&'a CommitCertificate>,
}

/// The exact source data lent to the existing certificate relation.
#[derive(Clone, Copy)]
pub(super) enum CertificateSource<'a> {
    Original(&'a CommittedBlock),
    Parent(&'a ParentCertificateSource<'a>),
    Projected(&'a ProjectedCertificateSource<'a>),
    Witness(&'a WitnessCertificateSource<'a>),
}

/// Submitted finality evidence for an independently authenticated execution.
/// Only the native signature and availability predicates consume this certificate.
pub(super) struct WitnessCertificateSource<'a> {
    pub(super) original: &'a CommittedBlock,
    pub(super) certificate: &'a CommitCertificate,
}

/// An assembly parent retains the exact comparison made by its strict reader.
/// Only the availability writer can reuse its bytes after checking graph identity.
pub(super) struct ParentCertificateSource<'a> {
    pub(super) original: &'a CommittedBlock,
    pub(super) measured: &'a MeasuredBlockWire,
}

/// Stack-owned descriptor borrowed for the duration of certificate verification.
/// Borrowing each variant keeps dispatch to a tag and a single pointer.
#[derive(Clone, Copy)]
pub(super) struct ProjectedCertificateSource<'a> {
    pub(super) frame: &'a CheckedFrameProjection,
    pub(super) header: Option<&'a PrefixHeader>,
    pub(super) payload: Option<&'a iroha_sumeragi::availability::PayloadBytes>,
    pub(super) wire: (u64, Hash),
    pub(super) admit_payload: bool,
}

impl<'a> CertificateSource<'a> {
    pub(super) fn frame(self) -> CheckedFrameRef<'a> {
        match self {
            Self::Original(original) => CheckedFrameRef::from_original(original),
            Self::Parent(source) => CheckedFrameRef::from_original(source.original),
            Self::Projected(source) => source.frame.borrowed(source.header),
            Self::Witness(source) => CheckedFrameRef {
                certificate: Some(source.certificate),
                ..CheckedFrameRef::from_original(source.original)
            },
        }
    }

    pub(super) fn wire_identity(self) -> Option<(u64, Hash)> {
        match self {
            Self::Original(original) => original.block.canonical_wire_identity().ok(),
            Self::Parent(source) => source.original.block.canonical_wire_identity().ok(),
            Self::Projected(source) => Some(source.wire),
            Self::Witness(source) => source.original.block.canonical_wire_identity().ok(),
        }
    }
}

/// Borrowed original prefix fields; both lifetime owners enter one successor kernel.
pub(super) struct PrefixRef<'a> {
    pub(super) tip: ParentProjection,
    pub(super) schedule: &'a schedule::ConsensusSchedule,
    pub(super) authority: &'a PrefixAuthority,
    pub(super) validation: &'a mut EpochValidationScope,
    pub(super) proof_source: Option<Hash>,
}

impl<'a> PrefixRef<'a> {
    pub(super) fn from_original(prefix: &'a mut VerifiedPrefix) -> Self {
        Self {
            tip: ParentProjection::from_original(&prefix.tip),
            schedule: &prefix.schedule,
            authority: &prefix.authority,
            validation: &mut prefix.validation,
            proof_source: prefix.proof_source,
        }
    }
}

impl<'a> CheckedFrameRef<'a> {
    pub(super) fn extends(self, parent: &ParentProjection) -> bool {
        parent.height.checked_add(1) == Some(self.parent.height)
            && self.previous_iroha_hash == Some(parent.iroha_hash)
            && self.header.is_some_and(|header| {
                header.parent_hash == parent.core_hash && header.parent_result == parent.result
            })
    }

    pub(super) fn from_original(original: &'a CommittedBlock) -> Self {
        Self {
            parent: ParentProjection::from_original(original),
            previous_iroha_hash: original.block.header().prev_block_hash(),
            header: original.header.as_ref(),
            active_result: original.certified_result.header().is_active(),
            schedule: &original.commitment().schedule,
            certificate: original.block.commit_certificate(),
        }
    }
}

/// The bounded structural fields of one native body, retained after that body is destroyed.
/// The certificate shares its original four charged immutable leaves without copying them.
/// Its QC and availability bytes remain undecoded until their original verifier positions.
pub(super) struct CheckedFrameProjection {
    source_header: IrohaHeader,
    iroha_hash: HashOf<IrohaHeader>,
    header: Option<HeaderIdentity>,
    core_hash: Hash32,
    result: Hash32,
    root_scope: SumeragiRootScope,
    active_result: bool,
    schedule: ScheduleOutcome,
    beacon: ParentBeacon,
    certificate: CommitCertificate,
}

impl CheckedFrameProjection {
    /// Consume only an original native read whose body and certificate share the supplied pool.
    /// This moves the already checked header/schedule and shares certificate custody. It does
    /// not encode, decode, validate a quorum, create a cache entry or issue a receipt.
    pub(super) fn from_original(
        original: CommittedBlock,
        budget: &AllocationBudget,
    ) -> Result<Self, ExecutionAttemptError<ChainReadError>> {
        let certificate =
            original
                .block
                .commit_certificate()
                .ok_or(ChainReadError::MissingCertificate {
                    height: original.height,
                })?;
        if !original.block.belongs_to(budget) || !certificate.admitted_to(budget) {
            return Err(ExecutionAttemptError::Deferred(
                retained_query_authority::invariant(),
            ));
        }
        let certificate = certificate.clone();
        Self::from_original_certificate(original, certificate).map(|(frame, _)| frame)
    }

    /// Move a State-authenticated original into the same closed query projection.
    /// Its ordinary decoded certificate gains exact request-pool custody before
    /// the full body retires. Keep the original header, avoiding a second decode.
    pub(super) fn from_current_original(
        original: CommittedBlock,
        budget: &AllocationBudget,
    ) -> Result<(Self, Option<PrefixHeader>), ExecutionAttemptError<ChainReadError>> {
        use iroha_data_model::block::CertificateAdmissionError;
        if !original.block.belongs_to(budget) {
            return Err(ExecutionAttemptError::Deferred(
                retained_query_authority::invariant(),
            ));
        }
        let certificate = original
            .block
            .commit_certificate()
            .ok_or(ChainReadError::MissingCertificate {
                height: original.height,
            })?
            .admit(budget)
            .map_err(|error| {
                ExecutionAttemptError::Deferred(match error {
                    CertificateAdmissionError::ForeignBudget => {
                        retained_query_authority::invariant()
                    }
                    CertificateAdmissionError::Buffer(error) => {
                        retained_query_authority::buffer_refusal(error)
                    }
                    CertificateAdmissionError::ControlAdmission(error) => error.into(),
                    CertificateAdmissionError::ControlAllocation(error) => {
                        retained_query_authority::shared_refusal(error)
                    }
                })
            })?;
        Self::from_original_certificate(original, certificate)
    }

    fn from_original_certificate(
        original: CommittedBlock,
        certificate: CommitCertificate,
    ) -> Result<(Self, Option<PrefixHeader>), ExecutionAttemptError<ChainReadError>> {
        let source_header = original.block.header();
        let iroha_hash = original.block_hash();
        // Both readers must project the exact control before moving the header.
        // The current-cut reader retains the original header, the interval reader
        // reconstructs it from the same charged certificate.
        let beacon = ParentBeacon::from_checked(original.commitment(), original.header());
        let CommittedBlock {
            height: _,
            block,
            header,
            core_hash,
            result,
            certified_result,
            root_scope,
        } = original;
        let (result_header, commitment) = certified_result.into_parts();
        let ExecutionResultCommitment {
            height: _,
            execution,
            schedule,
            beacon: _,
            native_lanes,
        } = commitment;
        // The common successor/signature predicates need none of these full-body fields.
        // Their source-bound C1-C5 relations already ran before this private conversion.
        drop((block, execution, native_lanes));
        schedule_custody::check_outcome(&schedule)?;
        let frame = Self {
            source_header,
            iroha_hash,
            header: header
                .as_ref()
                .map(|header| HeaderIdentity::capture(header)),
            core_hash,
            result,
            root_scope,
            active_result: result_header.is_active(),
            schedule,
            beacon,
            certificate,
        };
        Ok((frame, header))
    }

    pub(super) fn borrowed<'a>(&'a self, header: Option<&'a PrefixHeader>) -> CheckedFrameRef<'a> {
        CheckedFrameRef {
            parent: self.parent(),
            previous_iroha_hash: self.source_header.prev_block_hash(),
            header,
            active_result: self.active_result,
            schedule: &self.schedule,
            certificate: Some(&self.certificate),
        }
    }

    pub(super) fn parent(&self) -> ParentProjection {
        ParentProjection {
            height: self.source_header.height().get(),
            iroha_hash: self.iroha_hash,
            core_hash: self.core_hash,
            result: self.result,
            root_scope: self.root_scope,
            beacon: self.beacon,
        }
    }

    pub(super) fn schedule(&self) -> &ScheduleOutcome {
        &self.schedule
    }

    /// Reconstruct only within the heavy verification stage from the exact charged
    /// original leaf. This is the same canonical header decoder used by C1, followed
    /// by its original hash/scalar join; it supplies no new authority.
    pub(super) fn reconstruct_header(
        &self,
    ) -> Result<Option<PrefixHeader>, ExecutionAttemptError<ChainReadError>> {
        let Some(expected) = self.header else {
            return Ok(None);
        };
        let height = self.source_header.height().get();
        let header = decode_original_header(&self.certificate, height)?;
        if HeaderIdentity::capture(&header) != expected
            || header.hash(&BlsCrypto::new()) != self.core_hash
        {
            return Err(ChainReadError::HeaderMismatch { height }.into());
        }
        Ok(Some(header))
    }

    pub(super) fn source_header(&self) -> IrohaHeader {
        self.source_header
    }
}

/// Constant-size identity of the exact earlier C1-checked header. Variable header
/// children are discarded with the decoded native body, even for malformed input.
#[derive(Clone, Copy, PartialEq, Eq)]
struct HeaderIdentity {
    instance: Hash32,
    epoch: iroha_sumeragi::types::EpochId,
    height: u64,
    origin_view: u64,
    parent_hash: Hash32,
    parent_result: Hash32,
    payload_hash: Hash32,
    availability_digest: Hash32,
    payload_len: u32,
    proposer: iroha_sumeragi::types::ValidatorIndex,
    skipped_leaders: usize,
    control_bytes: usize,
}
impl HeaderIdentity {
    fn capture(header: &BlockHeader) -> Self {
        Self {
            instance: header.instance,
            epoch: header.epoch,
            height: header.height,
            origin_view: header.origin_view,
            parent_hash: header.parent_hash,
            parent_result: header.parent_result,
            payload_hash: header.payload_hash,
            availability_digest: header.availability_digest,
            payload_len: header.payload_len,
            proposer: header.proposer,
            skipped_leaders: header.skipped_leaders.len(),
            control_bytes: header.control_witness.as_slice().len(),
        }
    }
}
