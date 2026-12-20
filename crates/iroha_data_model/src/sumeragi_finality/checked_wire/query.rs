//! Canonical measurements for a single native finality query read.
//!
//! A query owns a finite decode workspace even when no caller imposed codec
//! limits. The workspace still performs the complete strict decode and every
//! child admission. For a closed transfer body the subsequent canonical
//! writers only visit immutable fields. They do no decoding. An enclosing
//! caller limit or encode work meter always retains the original writers.

use super::*;

/// One top-level query read, captured before entering its own decode workspace.
/// The private installation witness prevents using a different instruction
/// registry to interpret the projection.
pub struct QueryWireScope(parent::Registry);

impl QueryWireScope {
    /// Inherited codec scopes keep all traversals and refusal points.
    pub fn begin() -> Option<Self> {
        (core::unmetered_encode_root() && core::effective_decode_flags().is_none())
            .then(|| Self(parent::Registry::capture()))
    }

    fn permits(&self, len: u64) -> bool {
        // The query owns the decode budget. An encode guard can still
        // have been entered since begin(), including after admission.
        core::decode_limits_active()
            && core::at_encode_value_root()
            && !core::encode_work_accounting_active()
            && core::effective_decode_flags().is_none()
            && len <= core::max_archive_len()
            && self.0.current()
    }
}

struct QueryMeasurement {
    scope: QueryWireScope,
    stored: (u64, Hash),
    identities: Identities,
}

/// Original query graph and measurements derived exclusively from the same
/// strict decode. No bytes, allocation credit or finality authority are cached.
pub struct QueryBlockWire {
    block: SharedSignedBlock,
    measurement: Option<QueryMeasurement>,
}

impl From<SharedSignedBlock> for QueryBlockWire {
    fn from(block: SharedSignedBlock) -> Self {
        Self {
            block,
            measurement: None,
        }
    }
}

impl CheckedWire<'_> {
    /// Install the original graph in its prepaid shell. Unsupported shapes
    /// and unsuccessful measurements use ordinary graph writers throughout.
    pub fn into_query(
        self,
        shell: ReservedSharedSignedBlock,
        scope: Option<QueryWireScope>,
    ) -> QueryBlockWire {
        let measurement = scope.and_then(|scope| {
            let len = u64::try_from(self.wire.len()).ok()?;
            if !scope.permits(len)
                || self.block.lane_merge().is_some()
                || self.block.commit_certificate().is_none()
                || !parent::closed_transfer_body(&self.block)
            {
                return None;
            }
            Some(QueryMeasurement {
                scope,
                stored: (len, Hash::new(self.wire)),
                identities: MeasuredBlockWire::identities(self.wire)?,
            })
        });
        QueryBlockWire {
            block: shell.initialize(self.block),
            measurement,
        }
    }
}

impl QueryBlockWire {
    /// Borrow the same charged native allocation.
    pub fn block(&self) -> &SharedSignedBlock {
        &self.block
    }

    /// Return the unchanged graph without any projection.
    pub fn into_block(self) -> SharedSignedBlock {
        self.block
    }

    fn reusable(&self) -> Option<&QueryMeasurement> {
        self.measurement
            .as_ref()
            .filter(|m| m.scope.permits(m.stored.0))
    }

    /// Stored length and digest, including the exact node-local certificate.
    ///
    /// # Errors
    /// Propagates the ordinary writer error if the projection is unavailable.
    pub fn stored_identity(&self) -> Result<(u64, Hash), Error> {
        match self.reusable() {
            Some(m) => Ok(m.stored),
            None => self.block.canonical_wire_identity(),
        }
    }

    /// Canonical proposal length and domain-separated hash, when measured.
    pub fn proposal_identity(&self) -> Option<(usize, Hash)> {
        self.reusable().map(|m| m.identities.proposal)
    }

    /// Length and digest of the original execution without its certificate.
    ///
    /// # Errors
    /// Propagates the ordinary writer error if the projection is unavailable.
    pub fn executed_identity(&self) -> Result<(u64, Hash), Error> {
        match self.reusable() {
            Some(m) => Ok(m.identities.executed),
            None => self.block.executed_block_wire_identity(),
        }
    }

    /// Stream the exact resultless proposal into a separately admitted destination.
    /// A retired gap source or different wire always uses the original graph.
    ///
    /// # Errors
    /// Preserves encoding and destination errors. A failed writer is never retried.
    pub fn write_proposal(
        &self,
        original: Option<&[u8]>,
        writer: &mut dyn std::io::Write,
    ) -> Result<(), Error> {
        if let (Some(m), Some(wire)) = (self.reusable(), original)
            && wire.len() as u64 == m.stored.0
            && Hash::new(wire) == m.stored.1
            && let Ok(proposal) = CheckedWire::projection(wire, false)
        {
            return core::write_canonical_with_checked_prefix(
                &proposal,
                writer,
                &[SignedBlock::WIRE_VERSION],
                core::max_archive_len(),
            )
            .map(|_| ());
        }
        self.block.write_resultless_proposal_wire(writer)
    }
}

#[cfg(all(test, feature = "transparent_api"))]
mod tests {
    use super::*;
    use crate::isi::{registry, set_instruction_registry};
    use iroha_allocation::AllocationBudget;

    #[test]
    fn query_wire_projects_only_the_paid_original_under_its_decode_workspace() {
        set_instruction_registry(registry::default());
        let block = parent::tests::parent();
        let wire = block.encode_wire().unwrap();
        let pool = AllocationBudget::new(1024 * 1024);
        let mut input = ChargedBuffer::new(wire.len(), &pool).unwrap();
        input.append(&wire).unwrap();
        let context = core::DecodeBudgetContext::new(norito::canonical_decode_limits(wire.len()));
        let scope = QueryWireScope::begin().unwrap();
        let query = context.with(|| {
            assert!(QueryWireScope::begin().is_none());
            let mut decoder = PreparedSignedBlockSignaturesDecode::new(&pool).unwrap();
            let checked = CheckedWire::decode_prepared(&mut decoder, &input).unwrap();
            let admitted = context.consumed_allocated_bytes();
            let query = checked.into_query(SharedSignedBlock::reserve(&pool).unwrap(), Some(scope));
            assert_eq!(query.block().hash(), block.hash());
            assert_eq!(
                query.stored_identity().unwrap(),
                block.canonical_wire_identity().unwrap()
            );
            assert_eq!(
                query.executed_identity().unwrap(),
                block.executed_block_wire_identity().unwrap()
            );
            let (len, hash) = query.proposal_identity().unwrap();
            let mut expected = Vec::new();
            block.write_resultless_proposal_wire(&mut expected).unwrap();
            assert_eq!(len, expected.len());
            assert_eq!(len, block.resultless_proposal_wire_len().unwrap());
            assert_eq!(hash, Hash::new([TAG_PAY, expected.as_slice()].concat()));
            let mut changed = wire.clone();
            changed[1 + core::Header::SIZE + 2] ^= 1;
            for original in [Some(&wire[..]), None, Some(&changed[..])] {
                let mut actual = Vec::new();
                query.write_proposal(original, &mut actual).unwrap();
                assert_eq!(actual, expected);
            }
            // Neither graph writers nor checked projections consume decoder credit.
            assert_eq!(context.consumed_allocated_bytes(), admitted);
            {
                // Both writers can refuse a previously measured frame.
                let mut depths: Vec<_> = (0..core::MAX_VALUE_NESTING_DEPTH)
                    .map(|_| core::EncodeValueDepthGuard::enter().unwrap())
                    .collect();
                assert!(query.proposal_identity().is_none());
                assert!(block.canonical_wire_identity().is_err());
                assert!(query.stored_identity().is_err());
                assert!(block.executed_block_wire_identity().is_err());
                assert!(query.executed_identity().is_err());
                while depths.pop().is_some() {}
            }
            assert_eq!(query.proposal_identity(), Some((len, hash)));
            let limits = core::EncodeWorkLimits {
                max_frame_bytes: usize::MAX,
                max_byte_visits: 0,
                max_operations: usize::MAX,
                max_depth: usize::MAX,
            };
            let attempt = core::with_bounded_encode_work(limits, || {
                assert!(query.proposal_identity().is_none());
                query.executed_identity()
            });
            assert!(matches!(
                attempt,
                Err(core::BoundedEncodeWorkError::Refused(
                    core::EncodeWorkRefusal::ByteVisits
                ))
            ));
            query
        });
        assert!(query.proposal_identity().is_none());
        context.with(|| {
            assert!(query.proposal_identity().is_some());
            set_instruction_registry(registry::default());
            assert!(query.proposal_identity().is_none());
        });
        assert_eq!(query.into_block().encode_wire().unwrap(), wire);
    }
}
