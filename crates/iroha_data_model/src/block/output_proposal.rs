//! One exclusive borrow from proposal validation through result installation.
use super::*;
use std::cell::Cell;

/// Holds a single block across the ordinary execution phases. There is no
/// mutable projection, detached validation flag, clone or public way to swap
/// the payload. Consuming the owner ends reuse before any mutation is exposed.
/// This checks only payload commitments. It conveys no execution, signature,
/// finality, or publication authority.
pub struct OutputProposal<'block> {
    block: &'block mut SignedBlock,
    verified: Cell<bool>,
    #[cfg(test)]
    traversals: Cell<usize>,
}

impl<'block> OutputProposal<'block> {
    /// Begin an exclusive borrow, without moving the first validation point.
    pub fn new(block: &'block mut SignedBlock) -> Self {
        Self {
            block,
            verified: Cell::new(false),
            #[cfg(test)]
            traversals: Cell::new(0),
        }
    }

    /// Read the header for the State source check before validating the body.
    pub fn header(&self) -> BlockHeader {
        self.block.header()
    }

    /// Borrow the exact payload bound by this header. Resource scopes can
    /// change between phases. Replay every nested or accounted traversal at
    /// its original position and never use it to prime the root path.
    ///
    /// # Errors
    /// Returns any failure of [`SignedBlock::validate_proposal_commitments`].
    pub fn checked(&self) -> Result<&SignedBlock, String> {
        let reusable = norito::core::unmetered_encode_root()
            && norito::core::effective_decode_flags().is_none();
        if !reusable || !self.verified.get() {
            #[cfg(test)]
            self.traversals.set(self.traversals.get() + 1);
            self.block.validate_proposal_commitments()?;
            // Only External has a memoized intent hash. In particular a sealed
            // reveal hashes its entire signed transaction again, consulting
            // the instruction registry, which this borrow does not freeze.
            if reusable
                && self
                    .block
                    .external_entrypoints_slice()
                    .iter()
                    .all(|entry| matches!(entry, TransactionEntrypoint::External(_)))
            {
                self.verified.set(true);
            }
        }
        Ok(self.block)
    }

    /// Complete [`SignedBlock::set_execution_outputs_measured`] on this
    /// proposal, returning the block and its optional measured wire identity.
    /// The scheduler may run an opaque tree-building job on existing workers.
    /// It cannot supply a hash or change the rows. Declining the job keeps the
    /// ordinary iterator path.
    ///
    /// # Errors
    /// The same checks, in the same order, as the measured setter.
    #[allow(clippy::too_many_arguments)]
    pub fn install(
        self,
        outputs: Vec<ExecutionOutputV1>,
        committed_fragment_count: u64,
        fastpq_transcripts: BTreeMap<Hash, Vec<TransferTranscript>>,
        axt_envelopes: Vec<crate::nexus::AxtEnvelopeRecord>,
        axt_policy_snapshot: crate::nexus::AxtPolicySnapshot,
        axt_transitioned_dataspaces: BTreeSet<iroha_model_base::topology::DataSpaceId>,
        limits: &output_budget::ExecutionOutputLimits,
        proposal_wire: Option<&[u8]>,
        schedule: impl FnOnce(&mut (dyn FnMut() + Send)),
    ) -> Result<(&'block mut SignedBlock, Option<(u64, Hash)>), SetExecutionOutputsError> {
        self.checked()
            .map_err(SetExecutionOutputsError::InvalidProposal)?;
        let measured = self.block.install_checked_outputs(
            outputs,
            committed_fragment_count,
            fastpq_transcripts,
            axt_envelopes,
            axt_policy_snapshot,
            axt_transitioned_dataspaces,
            limits,
            proposal_wire,
            schedule,
        )?;
        Ok((self.block, measured))
    }
}

pub(super) fn output_tree(
    outputs: &[ExecutionOutputV1],
    schedule: impl FnOnce(&mut (dyn FnMut() + Send)),
) -> MerkleTree<ExecutionOutputV1> {
    let mut built = None;
    let eligible = || {
        norito::core::unmetered_encode_root() && norito::core::effective_decode_flags().is_none()
    };
    if outputs.len() >= 256 && eligible() && outputs.iter().all(payload::simple_network_success) {
        // A worker can have its own active codec scope. Refusal discards the
        // incomplete cache and replays the ordinary serial order on this thread.
        schedule(&mut || {
            if built.is_none() {
                built = MerkleTree::try_from_indexed_leaves(outputs.len(), |index| {
                    eligible().then(|| payload::output_leaf_hash(&outputs[index]))
                });
            }
        });
    }
    built.unwrap_or_else(|| outputs.iter().map(payload::output_leaf_hash).collect())
}

#[cfg(all(test, feature = "transparent_api"))]
mod tests {
    use super::*;
    use norito::core::{EncodeWorkLimits, with_bounded_encode_work};

    #[test]
    fn scheduled_rows_keep_canonical_nodes_and_respect_ambient_work() {
        let mut rows: Vec<_> = (0..513)
            .map(|i| output_test_support::network(i, Ok(Vec::new())))
            .collect();
        let serial = output_tree(&rows, |_| {});
        let mut scheduled = false;
        let built = output_tree(&rows, |job| {
            scheduled = true;
            job();
        });
        assert!(scheduled);
        assert_eq!(built, serial);
        let mut invoked = false;
        let refused = output_tree(&rows, |job| {
            let _scope =
                norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
            invoked = true;
            job();
        });
        assert!(invoked);
        assert_eq!(refused, serial);
        with_bounded_encode_work(
            EncodeWorkLimits {
                max_frame_bytes: usize::MAX,
                max_byte_visits: usize::MAX,
                max_operations: usize::MAX,
                max_depth: 256,
            },
            || {
                assert_eq!(output_tree(&rows, |_| panic!("metered caller")), serial);
                Ok::<_, norito::Error>(())
            },
        )
        .unwrap();
        rows[5] = ExecutionOutputV1::network_output_limit_rejection(5);
        let tree = output_tree(&rows, |_| panic!("mixed rows"));
        assert_eq!(
            tree,
            rows.iter()
                .map(payload::output_leaf_hash)
                .collect::<MerkleTree<_>>()
        );
    }

    #[test]
    fn sealed_reveal_rechecks_the_registry_dependent_outer_hash() {
        use crate::transaction::signed::SealedTransactionReveal;
        let mut block = output_test_support::proposal(2);
        let TransactionEntrypoint::External(signed) =
            block.payload.external_entrypoints.pop().unwrap()
        else {
            unreachable!()
        };
        block
            .payload
            .external_entrypoints
            .push(TransactionEntrypoint::SealedReveal(
                SealedTransactionReveal::new(Hash::new(b"sealed outer hash"), signed, [7; 32]),
            ));
        SignedBlock::refresh_entrypoint_roots(&mut block.payload);
        let proposal = OutputProposal::new(&mut block);
        proposal.checked().unwrap();
        proposal.checked().unwrap();
        assert_eq!(proposal.traversals.get(), 2);
    }

    #[test]
    fn proposal_reuse_is_exclusive_and_meter_sensitive() {
        let mut block = output_test_support::proposal(2);
        let mut reference = block.clone();
        let rows = || {
            (0..2)
                .map(|i| output_test_support::network(i, Ok(Vec::new())))
                .collect()
        };
        output_test_support::install(&mut reference, rows(), 2).unwrap();
        let proposal = OutputProposal::new(&mut block);
        assert_eq!(proposal.header(), proposal.checked().unwrap().header());
        proposal.checked().unwrap();
        assert_eq!(proposal.traversals.get(), 1);
        with_bounded_encode_work(
            EncodeWorkLimits {
                max_frame_bytes: usize::MAX,
                max_byte_visits: usize::MAX,
                max_operations: usize::MAX,
                max_depth: 256,
            },
            || {
                proposal.checked().unwrap();
                proposal.checked().unwrap();
                Ok::<_, norito::Error>(())
            },
        )
        .unwrap();
        proposal.checked().unwrap();
        assert_eq!(proposal.traversals.get(), 3);
        {
            let _scope =
                norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
            proposal.checked().unwrap();
        }
        assert_eq!(proposal.traversals.get(), 4);
        let (block, measured) = proposal
            .install(
                rows(),
                2,
                BTreeMap::new(),
                vec![],
                Default::default(),
                BTreeSet::new(),
                &output_test_support::limits(),
                None,
                |_| {},
            )
            .unwrap();
        assert_eq!(
            block.encode_wire().unwrap(),
            reference.encode_wire().unwrap()
        );
        assert_eq!(
            measured,
            Some(reference.executed_block_wire_identity().unwrap())
        );

        block.payload.external_entrypoints.clear();
        let stale = OutputProposal::new(block);
        assert!(stale.checked().is_err());
        assert!(stale.checked().is_err());
        assert_eq!(stale.traversals.get(), 2);
        assert!(matches!(
            stale.install(
                rows(),
                2,
                BTreeMap::new(),
                vec![],
                Default::default(),
                BTreeSet::new(),
                &output_test_support::limits(),
                None,
                |_| {},
            ),
            Err(SetExecutionOutputsError::InvalidProposal(_))
        ));
    }
}
