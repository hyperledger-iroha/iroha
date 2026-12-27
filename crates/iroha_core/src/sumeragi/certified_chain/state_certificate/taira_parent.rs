//! Read-only admission of an authenticated pair of historical decisions.
//! The predecessor supplies the voting authority. Neither snapshot signatures
//! nor local key configuration can supply votes, ancestry or a native body.
use super::*;
use iroha_allocation::{AllocationBudget, ChargedBuffer};
use iroha_data_model::sumeragi_finality::taira_history::TairaSourceAnchorV1;
use iroha_sumeragi::qc_custody::{NativeQc, PreparedQc};
use norito::core::SequenceSpan;

impl ParentServiceBlock for TairaSourceAnchorV1 {
    fn height(&self) -> u64 {
        TairaSourceAnchorV1::height(self)
    }
    fn block_hash(&self) -> HashOf<IrohaHeader> {
        TairaSourceAnchorV1::block_hash(self)
    }
    fn core_hash(&self) -> Hash32 {
        Hash32(TairaSourceAnchorV1::core_hash(self))
    }
    fn result(&self) -> Hash32 {
        Hash32(TairaSourceAnchorV1::result(self))
    }
    fn header(&self) -> Option<&BlockHeader> {
        Some(self.core_header())
    }
    fn iroha_header(&self) -> IrohaHeader {
        TairaSourceAnchorV1::header(self)
    }
    fn root_scope(&self) -> SumeragiRootScope {
        // Only a contiguous Taira global archive walk issues this type.
        SumeragiRootScope::Global
    }
    fn active_result(&self) -> bool {
        TairaSourceAnchorV1::active_result(self)
    }
    fn commitment(&self) -> &ExecutionResultCommitment {
        TairaSourceAnchorV1::commitment(self)
    }
}

/// The two original archive decisions and their checked, pool-funded parent QC.
/// Read-only evidence. This type cannot construct a block, a State execution tip,
/// a proposal-bound participation decision or a migration certificate.
pub struct ArchivedTairaParent<'a> {
    predecessor: &'a TairaSourceAnchorV1,
    parent: &'a TairaSourceAnchorV1,
    qc: NativeQc<'a>,
}

impl ArchivedTairaParent<'_> {
    /// Check an offline stop and return only its verified signer count.
    /// The temporary original QC copy and all native admission charges
    /// are released before returning to the archive auditor.
    ///
    /// # Errors
    /// Refuses an oversized QC, insufficient resources or any failed
    /// [`Self::admit`] relation.
    pub fn check(
        predecessor: &TairaSourceAnchorV1,
        parent: &TairaSourceAnchorV1,
        expected: (u64, HashOf<IrohaHeader>, [u8; 32]),
        pool: &AllocationBudget,
    ) -> Result<usize, ParentServiceError> {
        use iroha_allocation::{AllocatorRefusal, ChargedBufferError};
        let bytes = parent.archive_certificate().commit_qc();
        if bytes.is_empty()
            || bytes.len() > iroha_data_model::consensus::PARENT_SERVICE_COMMIT_QC_MAX_BYTES
        {
            return Err(parent_source_failure("invalid archived parent QC size"));
        }
        let mut source = ChargedBuffer::new(bytes.len(), pool).map_err(|error| match error {
            ChargedBufferError::Admission(original) => {
                ParentServiceError::Deferred(original.into())
            }
            original @ ChargedBufferError::Allocator { .. } => ParentServiceError::Deferred(
                AllocatorRefusal::try_from(original)
                    .expect("matched original QC allocator refusal")
                    .into(),
            ),
        })?;
        source
            .append(bytes)
            .expect("original QC fits its exact admitted capacity");
        let admitted = ArchivedTairaParent::admit(predecessor, parent, expected, &source, pool)?;
        Ok(admitted.commit_qc().signers.count_ones())
    }
}

impl<'a> ArchivedTairaParent<'a> {
    /// Recheck a selected archived tip under the prior authenticated election.
    /// The caller independently pins (height, ledger hash, result) and retains
    /// an exact charged copy of the exported outer QC for the entire loan.
    ///
    /// # Errors
    /// Rejects a changed stop, nonadjacent pair, changed QC, foreign pool or
    /// invalid native quorum. Local admission refusals retain their typed cause.
    pub fn admit(
        predecessor: &'a TairaSourceAnchorV1,
        parent: &'a TairaSourceAnchorV1,
        expected: (u64, HashOf<IrohaHeader>, [u8; 32]),
        source: &'a ChargedBuffer<u8>,
        pool: &AllocationBudget,
    ) -> Result<Self, ParentServiceError> {
        let bytes = parent.archive_certificate().commit_qc();
        if expected != (parent.height(), parent.block_hash(), parent.result())
            || predecessor.genesis_hash() != parent.genesis_hash()
            || predecessor.network_id() != parent.network_id()
            || predecessor.core_header().instance != parent.core_header().instance
            || predecessor.header().creation_time() >= parent.header().creation_time()
            || bytes.is_empty()
            || bytes.len() > iroha_data_model::consensus::PARENT_SERVICE_COMMIT_QC_MAX_BYTES
            || !source.belongs_to(pool)
            || source.as_slice() != bytes
        {
            return Err(parent_source_failure("Taira archive parent source differs"));
        }
        let authority = parent_service_authority(predecessor, parent, pool)
            .map_err(parent_verification_source)?;
        let span = SequenceSpan {
            start: 0,
            end: bytes.len(),
        };
        let mut prepared =
            PreparedQc::new(source, span, pool).map_err(parent_service_qc::custody_error)?;
        prepared
            .prepare(source, span, norito::canonical_decode_limits(bytes.len()))
            .map_err(parent_service_qc::custody_error)?;
        let qc = prepared
            .finish()
            .map_err(|(_, e)| parent_service_qc::custody_error(e))?;
        if !qc.belongs_to(pool) || qc.source_bytes() != bytes {
            return Err(parent_source_failure("Taira parent lost QC custody"));
        }
        verify_parent_service_relation(
            predecessor,
            parent,
            qc.get(),
            authority.projection(),
            PrefixVerifierContext {
                instance: predecessor.core_header().instance,
                root_scope: SumeragiRootScope::Global,
            },
        )?;
        Ok(Self {
            predecessor,
            parent,
            qc,
        })
    }

    /// The authenticated election and decision immediately before the parent.
    #[must_use]
    pub fn predecessor(&self) -> &TairaSourceAnchorV1 {
        self.predecessor
    }

    /// The selected original tip, including its ledger clock and consensus identity.
    #[must_use]
    pub fn parent(&self) -> &TairaSourceAnchorV1 {
        self.parent
    }

    /// Read the exact commit vote container under the admitted source lifetime.
    #[must_use]
    pub fn commit_qc(&self) -> &Qc {
        self.qc.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::sumeragi_finality::{
        SumeragiFinalityProof, taira_history::TairaOriginV1,
    };

    #[test]
    fn taira_parent_admission_rechecks_the_actual_quorum_and_finite_pool() {
        let proof = |bytes: &[u8]| -> SumeragiFinalityProof {
            norito::decode_canonical_with_limits(
                bytes,
                norito::canonical_decode_limits(bytes.len()),
            )
            .unwrap()
        };
        let one = proof(include_bytes!(
            "../../../../../../fixtures/sumeragi/taira-adoption/1.norito"
        ));
        let two = proof(include_bytes!(
            "../../../../../../fixtures/sumeragi/taira-adoption/2.norito"
        ));
        let three = proof(include_bytes!(
            "../../../../../../fixtures/sumeragi/taira-adoption/3.norito"
        ));
        let mut walk = TairaOriginV1::authenticate(&one).unwrap().into_history();
        assert!(walk.advance_with_source_anchor(&three).is_err());
        let previous = walk.advance_with_source_anchor(&two).unwrap();
        let mut bad = three.clone();
        bad.committee.swap(0, 1);
        assert!(walk.advance_with_source_anchor(&bad).is_err());
        let current = walk.advance_with_source_anchor(&three).unwrap();
        let pin = (3, current.block_hash(), current.result());
        let pool = AllocationBudget::new(32 << 20);
        assert_eq!(
            ArchivedTairaParent::check(&previous, &current, pin, &pool).unwrap(),
            3
        );
        assert_eq!(pool.reserved_bytes(), 0);
        assert!(matches!(
            ArchivedTairaParent::check(&previous, &current, pin, &AllocationBudget::new(1)),
            Err(ParentServiceError::Deferred(_))
        ));
        let bytes = current.archive_certificate().commit_qc();
        let copy = |source: &[u8], pool: &AllocationBudget| {
            let mut buffer = ChargedBuffer::new(source.len(), pool).unwrap();
            buffer.append(source).unwrap();
            buffer
        };
        let original = copy(bytes, &pool);
        let baseline = pool.reserved_bytes();
        {
            let admitted =
                ArchivedTairaParent::admit(&previous, &current, pin, &original, &pool).unwrap();
            assert!(pool.reserved_bytes() > baseline);
            assert_eq!(admitted.predecessor().height(), 2);
            assert_eq!(admitted.parent().height(), 3);
            assert_eq!(admitted.commit_qc().result.0, current.result());
            assert_eq!(
                norito::encode_canonical(admitted.commit_qc()).unwrap(),
                bytes
            );
        }
        assert_eq!(pool.reserved_bytes(), baseline);
        let mut altered = bytes.to_vec();
        *altered.last_mut().unwrap() ^= 1;
        assert!(
            ArchivedTairaParent::admit(&previous, &current, pin, &copy(&altered, &pool), &pool)
                .is_err()
        );
        assert!(ArchivedTairaParent::admit(&current, &current, pin, &original, &pool).is_err());
        assert!(
            ArchivedTairaParent::admit(
                &previous,
                &current,
                (3, current.block_hash(), previous.result()),
                &original,
                &pool
            )
            .is_err()
        );
        assert!(
            ArchivedTairaParent::admit(
                &previous,
                &current,
                pin,
                &original,
                &AllocationBudget::new(32 << 20)
            )
            .is_err()
        );
        let tight = AllocationBudget::new(bytes.len());
        let retained = copy(bytes, &tight);
        assert!(matches!(
            ArchivedTairaParent::admit(&previous, &current, pin, &retained, &tight),
            Err(ParentServiceError::Deferred(_))
        ));
        assert_eq!(tight.reserved_bytes(), bytes.len());
        assert_eq!(pool.reserved_bytes(), baseline);
    }
}
