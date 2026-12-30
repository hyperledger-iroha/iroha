//! Original-pool signed Global G1 and the genuine H2 execution anchor.
//!
//! This short-lived reader cannot publish its decoded prefix or lend a receipt to another
//! consumer. Only the native parent registration owner copies the authenticated epoch. Its
//! one attempt owns all stages, including both schedule generations, until authentication
//! completes or unwinds. The Worker retains its rollback credits on local capacity refusal.

use iroha_allocation::{AllocationBudget, AllocationRefusal, AllocationReservation, ChargedBuffer};
use iroha_data_model::{
    block::{PreparedSignatureBlockError, PreparedSignedBlockSignaturesDecode, SharedSignedBlock},
    sumeragi_finality::OriginalGenesisRead,
};

use super::{
    AdmittedFrameRead, AdmittedPrefixPush, CertifiedPrefix, ChainId, ChainReadError,
    ExecutionAttemptError, GENESIS_HEIGHT, NetworkId, PrefixArtifacts, PrefixArtifactsError,
    PrefixArtifactsRead, SumeragiRootScope, ValidatorEpochContextV1, admit_verification_slot,
    amx_initialization::original_authentication_error, query_reader, read_decode_error,
    retained_query_authority, schedule_custody, state_certificate,
};
use crate::{
    execution_attempt::{canonical_decode_attempt_error, prepared_signature_block_attempt_error},
    sumeragi::{
        block_store::certificate_read::CertificateReadError,
        driver::payload_build::PayloadBuildError,
    },
};

type Attempt<T> = Result<T, ExecutionAttemptError<ChainReadError>>;

/// The two fixed schedule inventories cover the old and new tips and their two returned
/// receipts (including the G1 anchor). The authenticated authority graph, decoded carriers,
/// signature and availability graphs, projected payload and scratch have separate owners.
pub(in crate::sumeragi) struct AmxParentPrefix {
    prefix: ChargedBuffer<CertifiedPrefix>,
    // Retire all owned schedule data before refunding its upper bound.
    schedules: AllocationReservation,
}

impl AmxParentPrefix {
    /// Decode and authenticate the original Global parent, without conferring G1 finality.
    pub(in crate::sumeragi) fn start(
        chain: &ChainId,
        parent: NetworkId,
        wire: &[u8],
        budget: &AllocationBudget,
    ) -> Attempt<Self> {
        check_bound(wire, GENESIS_HEIGHT)?;
        // This must outlive the partial frame and prefix on every early return.
        let schedules;
        // Preserve the original four independent slot refusals. No decoded child can
        // spend their backing or hide its exact local refusal behind a wire error.
        let shell = SharedSignedBlock::reserve(budget)
            .map_err(|error| ExecutionAttemptError::Deferred(error.into()))?;
        let mut prefix = admit_verification_slot::<CertifiedPrefix>(budget)?;
        let mut frame = AdmittedFrameRead {
            committed: Some(admit_verification_slot(budget)?),
            result: Some(admit_verification_slot(budget)?),
            ..AdmittedFrameRead::default()
        };
        let genesis = decode(wire, GENESIS_HEIGHT, shell, budget)?;
        let bytes = schedule_custody::retained_schedule_bytes()
            .and_then(|bytes| bytes.checked_mul(2))
            .ok_or_else(|| {
                ExecutionAttemptError::Deferred(AllocationRefusal::DemandOverflow.into())
            })?;
        schedules = budget
            .try_reserve_bytes(bytes)
            .map_err(|cause| ExecutionAttemptError::Deferred(cause.into()))?;
        let mut policy = OriginalGenesisRead::new(genesis.clone(), budget)
            .map_err(original_authentication_error)?;
        CertifiedPrefix::initialize_admitted(
            &mut prefix,
            &mut frame,
            chain,
            parent,
            genesis,
            budget,
            Some(&mut policy),
        )?;
        let original = &prefix.as_slice()[0];
        if original.root_scope() != SumeragiRootScope::Global {
            return Err(ChainReadError::ForeignGenesis.into());
        }
        schedule_custody::check_prefix(&original.prefix.schedule)?;
        schedule_custody::check_outcome(&original.prefix.tip.commitment().schedule)?;
        Ok(Self { prefix, schedules })
    }

    /// Borrow the signed G1 context for a provisional copy before H2.
    pub(in crate::sumeragi) fn instance_and_epoch(&self) -> ([u8; 32], &ValidatorEpochContextV1) {
        let prefix = &self.prefix.as_slice()[0];
        (prefix.instance().0, prefix.current_epoch_context())
    }

    /// Consume the original G1 owner. The sole native advance kernel still authenticates
    /// every parent/result relation, the exact quorum, signatures and signed RS16 data.
    #[inline(never)]
    pub(in crate::sumeragi) fn authenticate_successor(
        mut self,
        wire: &[u8],
        budget: &AllocationBudget,
    ) -> Attempt<()> {
        let height = GENESIS_HEIGHT + 1;
        if !self.prefix.belongs_to(budget) || !self.schedules.belongs_to(budget) {
            return Err(ExecutionAttemptError::Deferred(
                retained_query_authority::invariant(),
            ));
        }
        check_bound(wire, height)?;
        let shell = SharedSignedBlock::reserve(budget)
            .map_err(|error| ExecutionAttemptError::Deferred(error.into()))?;
        let block = decode(wire, height, shell, budget)?;
        let actual = block.header().height().get();
        if actual != height {
            return Err(ChainReadError::Discontinuous { height: actual }.into());
        }
        let mut read = AmxArtifactsRead::default();
        let artifacts = read.complete(&block, budget)?;
        let mut advance = AdmittedPrefixPush {
            frame: AdmittedFrameRead::admit_slots(budget)?,
            ..AdmittedPrefixPush::default()
        };
        let prefix = &mut self.prefix.as_mut_slice()[0];
        let anchored =
            advance.complete_prepared_with_finish(prefix, artifacts, budget, |step| {
                step.has_genesis_anchor()
            })?;
        if !anchored {
            return Err(ChainReadError::ForeignGenesis.into());
        }
        schedule_custody::check_prefix(&prefix.prefix.schedule)?;
        schedule_custody::check_outcome(&prefix.prefix.tip.commitment().schedule)
    }
}

/// One exact carrier's original header, CommitQC, signed row table and proposal.
/// Keep the large unfinished reader in its own prepaid slot. The terminal reader
/// can suspend at any admission and must resume this very destination.
#[derive(Default)]
pub(super) struct AmxArtifactsRead {
    completed: Option<PrefixArtifacts>,
    pending: Option<ChargedBuffer<PrefixArtifactsRead>>,
    source: Option<SharedSignedBlock>,
    table_charged: bool,
}

impl AmxArtifactsRead {
    #[inline(never)]
    pub(super) fn complete(
        &mut self,
        block: &SharedSignedBlock,
        budget: &AllocationBudget,
    ) -> Attempt<&PrefixArtifacts> {
        let height = block.header().height().get();
        if !block.belongs_to(budget)
            || self
                .source
                .as_ref()
                .is_some_and(|original| !SharedSignedBlock::ptr_eq(original, block))
        {
            return Err(ExecutionAttemptError::Deferred(
                retained_query_authority::invariant(),
            ));
        }
        if self.completed.is_none() {
            if self.source.is_none() {
                self.source = Some(block.clone());
            }
            if self.pending.is_none() {
                self.pending = Some(admit_verification_slot(budget)?);
            }
            let slot = self.pending.as_mut().expect("original artifact slot");
            if slot.as_slice().is_empty() {
                // The funded table reader borrows the frame's range for its
                // shape check. Preserve the original ByteSequence cumulative
                // charge before copying it, exactly once across physical retries.
                if !self.table_charged {
                    let certificate = block
                        .commit_certificate()
                        .ok_or(ChainReadError::MissingCertificate { height })?;
                    admit_table(certificate.availability(), height)?;
                    self.table_charged = true;
                }
                let length = block
                    .resultless_proposal_wire_len()
                    .map_err(|cause| read_decode_error(height, cause))?;
                if length > super::MAX_PROPOSAL_BYTES {
                    return Err(artifact_error(
                        height,
                        PrefixArtifactsError::Projection(PayloadBuildError::TooLarge),
                    ));
                }
                state_certificate::query_scratch_admission(length)
                    .map_err(ExecutionAttemptError::Deferred)?;
                slot.push_reserved(PrefixArtifactsRead::new(block.clone(), budget.clone()));
            }
            let read = slot.pop().expect("original unfinished artifact reader");
            match read.complete(budget) {
                Ok(artifacts) => {
                    self.completed = Some(artifacts);
                    self.pending = None;
                }
                Err((original, cause)) => {
                    slot.push_reserved(original);
                    return Err(artifact_error(height, cause));
                }
            }
        }
        let original = self
            .completed
            .as_ref()
            .expect("completed original artifacts");
        if !original.belongs_to(budget) || !SharedSignedBlock::ptr_eq(original.source(), block) {
            return Err(ExecutionAttemptError::Deferred(
                retained_query_authority::invariant(),
            ));
        }
        Ok(original)
    }
}

// Mirror the semantic ByteSequence debit without allocating an untrusted table.
// CertificateRead remains the only canonical metadata and table shape validator.
fn admit_table(wire: &[u8], height: u64) -> Attempt<()> {
    use norito::core as ncore;
    ncore::classify_decode_attempt(|| {
        let view = ncore::from_bytes_view(wire)?;
        if view.schema()
            != norito::schema::identity::frame_hash::<iroha_sumeragi::availability::AvailabilityFrame>()
        {
            return Err(norito::Error::SchemaMismatch);
        }
        let bytes = view.as_bytes();
        ncore::with_payload_ctx_schema_and_flags(bytes, view.schema(), view.flags(), || {
            let (length, width) = ncore::inspect_raw_seq_len_slice(bytes)?;
            if width.checked_add(length) != Some(bytes.len())
                || length == 0
                || length > iroha_sumeragi::availability::MAX_AVAILABILITY_FRAME_BYTES
            {
                return Err(norito::Error::LengthMismatch);
            }
            ncore::read_seq_len_slice(bytes).map(|_| ())
        })
    })
    .map_err(|original| {
        canonical_decode_attempt_error(original, |error| ChainReadError::Malformed {
            height,
            reason: error.to_string(),
        })
    })
}

fn check_bound(wire: &[u8], height: u64) -> Attempt<()> {
    if wire.is_empty()
        || !u64::try_from(wire.len()).is_ok_and(|length| {
            length <= iroha_data_model::block::consensus::MAX_EXECUTED_BLOCK_WIRE_BYTES
        })
    {
        return Err(ChainReadError::Malformed {
            height,
            reason: "native AMX global source exceeds the canonical block format bound".into(),
        }
        .into());
    }
    Ok(())
}

// The immutable prepared reader requires one complete charged SignedBlockWire
// and the original shell. It funds the entrypoint, output and AXT envelope
// tables, output Merkle cache, signatures, certificate leaves, DA and native
// evidence destinations.
// TODO(S6): cover nested transaction bodies, receipt graphs, maps and diagnostics
// in the model decoder as well. The table backing does not fund these children.
#[inline(never)]
fn decode(
    wire: &[u8],
    height: u64,
    shell: iroha_data_model::block::ReservedSharedSignedBlock,
    budget: &AllocationBudget,
) -> Attempt<SharedSignedBlock> {
    let failure = |original: PreparedSignatureBlockError| match original {
        PreparedSignatureBlockError::SourceChanged | PreparedSignatureBlockError::Source => {
            ExecutionAttemptError::Deferred(retained_query_authority::invariant())
        }
        original => prepared_signature_block_attempt_error(original, |reason| {
            ChainReadError::Malformed { height, reason }
        }),
    };
    let mut input = ChargedBuffer::new(wire.len(), budget)
        .map_err(|error| failure(PreparedSignatureBlockError::Storage(error)))?;
    input
        .append(wire)
        .map_err(|_| ExecutionAttemptError::Deferred(retained_query_authority::invariant()))?;
    let mut decoder = PreparedSignedBlockSignaturesDecode::new(budget).map_err(failure)?;
    let block = decoder.decode_shared_wire(&input, shell).map_err(failure)?;
    let identity = block
        .canonical_wire_identity()
        .map_err(|error| read_decode_error(height, error))?;
    if identity != (wire.len() as u64, iroha_crypto::Hash::new(wire)) {
        return Err(ChainReadError::Malformed {
            height,
            reason: "native AMX global source is not the exact canonical SignedBlockWire".into(),
        }
        .into());
    }
    Ok(block)
}

fn artifact_error(
    height: u64,
    error: PrefixArtifactsError,
) -> ExecutionAttemptError<ChainReadError> {
    use iroha_sumeragi::message::ByteAdmissionError;
    let malformed = |reason: String| ChainReadError::Malformed { height, reason };
    match error {
        PrefixArtifactsError::Certificate(CertificateReadError::Canonical(original)) => {
            canonical_decode_attempt_error(original, |error| malformed(error.to_string()))
        }
        PrefixArtifactsError::Certificate(CertificateReadError::Decode(original))
        | PrefixArtifactsError::Projection(PayloadBuildError::Encoding(original)) => {
            read_decode_error(height, original)
        }
        PrefixArtifactsError::Certificate(CertificateReadError::Admission(original))
        | PrefixArtifactsError::Projection(PayloadBuildError::Admission(original)) => {
            match original {
                ByteAdmissionError::Length { .. } => malformed(original.to_string()).into(),
                _ => query_reader::byte_refusal(original),
            }
        }
        PrefixArtifactsError::ForeignPool
        | PrefixArtifactsError::Consumed
        | PrefixArtifactsError::Projection(PayloadBuildError::Poisoned)
        | PrefixArtifactsError::Certificate(CertificateReadError::ForeignBudget) => {
            ExecutionAttemptError::Deferred(retained_query_authority::invariant())
        }
        PrefixArtifactsError::Certificate(CertificateReadError::MissingCertificate) => {
            ChainReadError::MissingCertificate { height }.into()
        }
        original @ PrefixArtifactsError::Projection(PayloadBuildError::TooLarge) => {
            malformed(original.to_string()).into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        state::World,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };
    use iroha_allocation::ChargedBufferError;
    use iroha_sumeragi::message::ByteAdmissionError;
    use ivm::error::ExecutionDeferral;

    #[test]
    fn native_amx_parent_funds_the_original_signed_graph_and_h2_reader() {
        let config = TestChainConfig::new(World::new(), 1_000);
        let chain_id = config.chain_id.clone();
        let key = config.genesis_key.clone();
        let mut chain = CertifiedTestChain::start(config).unwrap();
        let transaction = chain.sign(
            &key,
            [
                iroha_data_model::isi::Log::new(iroha_logger::Level::INFO, "funded H2".into())
                    .into(),
            ],
            1_499,
        );
        assert_eq!(chain.commit_at(1_500, vec![transaction]), vec![true]);
        let genesis = chain.committed(1).block().encode_wire().unwrap();
        let successor = chain.committed(2).block().encode_wire().unwrap();
        let pool = AllocationBudget::new(64 << 20);
        let start =
            || AmxParentPrefix::start(&chain_id, chain.network_id(), &genesis, &pool).unwrap();
        let original = start();
        let block = original.prefix.as_slice()[0].prefix.tip.block();
        assert!(block.belongs_to(&pool));
        assert!(block.signatures_admitted_to(&pool));
        assert!(block.commit_certificate().unwrap().admitted_to(&pool));
        assert_eq!(original.instance_and_epoch().0, chain.instance().0);
        assert!(original.schedules.belongs_to(&pool));
        assert_eq!(
            original.schedules.remaining_bytes(),
            2 * schedule_custody::retained_schedule_bytes().unwrap()
        );
        let foreign = AllocationBudget::new(pool.limit_bytes());
        assert!(matches!(
            original.authenticate_successor(&successor, &foreign),
            Err(ExecutionAttemptError::Deferred(local))
            if local.reason() == ExecutionDeferral::LocalInvariantViolation
        ));
        assert_eq!(foreign.reserved_bytes(), 0);
        assert_eq!(pool.reserved_bytes(), 0);

        let original = start();
        let limit = pool.limit_bytes();
        let occupied = pool.reserved_bytes() + SharedSignedBlock::allocation_layout().size();
        pool.set_limit_bytes(occupied);
        let error = original
            .authenticate_successor(&successor, &pool)
            .unwrap_err();
        assert!(
            matches!(
                error,
                ExecutionAttemptError::Deferred(ref local) if matches!(
                    local.allocation_refusal(),
                    Some(AllocationRefusal::Capacity { requested_bytes, reserved_bytes, .. })
                    if *requested_bytes == successor.len() && *reserved_bytes == occupied
                )
            ),
            "H2 wire needs its own exact funded backing: {error:?}"
        );
        assert_eq!(pool.reserved_bytes(), 0);
        pool.set_limit_bytes(limit);
        start().authenticate_successor(&successor, &pool).unwrap();
        assert_eq!(pool.reserved_bytes(), 0);
    }

    #[test]
    fn native_amx_parent_retries_at_the_measured_peak_with_both_restored_cuts_live() {
        use crate::state::deserialize::global_amx_tests::restore_pair;
        let config = TestChainConfig::new(World::new(), 1_000);
        let chain_id = config.chain_id.clone();
        let key = config.genesis_key.clone();
        let mut chain = CertifiedTestChain::start(config).unwrap();
        let tx = chain.sign(
            &key,
            [
                iroha_data_model::isi::Log::new(iroha_logger::Level::INFO, "cold parent".into())
                    .into(),
            ],
            1_499,
        );
        assert_eq!(chain.commit_at(1_500, vec![tx]), vec![true]);
        let genesis = chain.committed(1).block().encode_wire().unwrap();
        let successor = chain.committed(2).block().encode_wire().unwrap();
        let pool = AllocationBudget::new(64 << 20);
        let cell = restore_pair(&pool);
        let baseline = pool.reserved_bytes();
        let restore_peak = pool.peak_reserved_bytes();
        let canonical = norito::json::to_json(&cell).unwrap();
        let read = || {
            AmxParentPrefix::start(&chain_id, chain.network_id(), &genesis, &pool)?
                .authenticate_successor(&successor, &pool)
        };
        read().unwrap();
        let peak = pool.peak_reserved_bytes();
        assert!(baseline > 0 && peak > restore_peak);
        assert_eq!(pool.reserved_bytes(), baseline);
        pool.set_limit_bytes(peak - 1);
        let err = read().unwrap_err();
        assert!(matches!(err, ExecutionAttemptError::Deferred(_)), "{err:?}");
        assert_eq!(pool.reserved_bytes(), baseline);
        assert_eq!(norito::json::to_json(&cell).unwrap(), canonical);
        pool.set_limit_bytes(peak);
        read().unwrap();
        assert_eq!(pool.peak_reserved_bytes(), peak);
        assert_eq!(pool.reserved_bytes(), baseline);
        assert_eq!(norito::json::to_json(&cell).unwrap(), canonical);
        eprintln!(
            "AMX parent pool retained={baseline} restore_peak={restore_peak} combined_peak={peak}"
        );
    }

    #[test]
    fn native_amx_parent_retries_original_metadata_and_preserves_table_limits() {
        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
        chain.commit_at(2_000, Vec::new());
        let wire = chain.committed(2).block().encode_wire().unwrap();
        let pool = AllocationBudget::new(64 << 20);
        let source =
            || decode(&wire, 2, SharedSignedBlock::reserve(&pool).unwrap(), &pool).unwrap();
        let block = source();
        let other = source();
        let table = block.commit_certificate().unwrap().availability();
        let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, 0, usize::MAX, 128);
        let foreign = norito::encode_canonical(&vec![7_u8; 8]).unwrap();
        assert!(matches!(
            norito::with_decode_limits_scope(limits, || admit_table(&foreign, 2)),
            Err(ExecutionAttemptError::Rejected(ChainReadError::Malformed {
                height: 2,
                ..
            }))
        ));
        let refused = norito::with_decode_limits_scope(limits, || admit_table(table, 2));
        assert!(
            matches!(refused, Err(ExecutionAttemptError::Deferred(local))
            if local.reason() == ExecutionDeferral::ActiveMemoryCapacity)
        );
        let original_limit = pool.limit_bytes();
        let occupied = pool.reserved_bytes() + std::mem::size_of::<PrefixArtifactsRead>();
        pool.set_limit_bytes(occupied);
        let mut read = AmxArtifactsRead::default();
        assert!(matches!(read.complete(&block, &pool),
            Err(ExecutionAttemptError::Deferred(local)) if local.allocation_refusal().is_some()));
        assert!(read.table_charged);
        assert_eq!(pool.reserved_bytes(), occupied);
        let pending = read.pending.as_ref().unwrap().as_slice().as_ptr();
        assert!(matches!(read.complete(&other, &pool),
            Err(ExecutionAttemptError::Deferred(local))
            if local.reason() == ExecutionDeferral::LocalInvariantViolation));
        assert!(matches!(read.complete(&block, &pool),
            Err(ExecutionAttemptError::Deferred(local)) if local.allocation_refusal().is_some()));
        assert_eq!(read.pending.as_ref().unwrap().as_slice().as_ptr(), pending);
        pool.set_limit_bytes(original_limit);
        let metadata = read.complete(&block, &pool).unwrap().header().clone();
        assert!(metadata.belongs_to(&pool));
        // A completed acquisition has no decoder work left even with no new credit.
        let zero = norito::DecodeLimits::new(0, 0, 0, 0, 1);
        norito::with_decode_limits_scope(zero, || {
            let retained = read.complete(&block, &pool).unwrap();
            assert!(retained.header().same_owner(&metadata));
            assert!(retained.belongs_to(&pool));
        });
        drop(metadata);
        drop(read);
        drop(block);
        drop(other);
        assert_eq!(pool.reserved_bytes(), 0);
    }

    #[test]
    fn native_amx_parent_keeps_artifact_refusals_distinct_from_bad_sources() {
        let physical = PrefixArtifactsError::Certificate(CertificateReadError::Admission(
            ByteAdmissionError::Buffer(ChargedBufferError::Allocator {
                requested_bytes: 73,
            }),
        ));
        assert!(matches!(
            artifact_error(2, physical),
            ExecutionAttemptError::Deferred(local)
            if matches!(local.allocator_refusal().and_then(|cause| cause.buffer_error()),
                Some(ChargedBufferError::Allocator { requested_bytes: 73 }))
        ));
        let pool = AllocationBudget::new(8);
        let occupied = pool.try_reserve_bytes(8).unwrap();
        let refused = pool.try_reserve_bytes(1).unwrap_err();
        let admission = PrefixArtifactsError::Projection(PayloadBuildError::Admission(
            ByteAdmissionError::ControlAdmission(refused.clone()),
        ));
        assert!(
            matches!(artifact_error(2, admission), ExecutionAttemptError::Deferred(local)
            if local.allocation_refusal() == Some(&refused))
        );
        drop(occupied);
        let invalid = PrefixArtifactsError::Projection(PayloadBuildError::Admission(
            ByteAdmissionError::Length { length: 0 },
        ));
        assert!(matches!(
            artifact_error(2, invalid),
            ExecutionAttemptError::Rejected(ChainReadError::Malformed { height: 2, .. })
        ));
        assert!(matches!(
            artifact_error(
                2,
                PrefixArtifactsError::Certificate(CertificateReadError::MissingCertificate)
            ),
            ExecutionAttemptError::Rejected(ChainReadError::MissingCertificate { height: 2 })
        ));
        assert!(matches!(
            check_bound(&[], 1),
            Err(ExecutionAttemptError::Rejected(ChainReadError::Malformed {
                height: 1,
                ..
            }))
        ));
    }
}
