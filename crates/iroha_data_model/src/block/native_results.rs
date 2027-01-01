//! Structural joins for the sole global output owner. No execution authority is minted.
use super::{
    BlockResult, SignedBlock,
    execution_output::{ExecutionOutputV1, validate_execution_outputs_v1},
};
use crate::{fastpq::TransferTranscript, transaction::signed::TransactionEntrypoint};
use iroha_crypto::{Hash, HashOf, MerkleTree};
use std::collections::BTreeMap;

/// Computations held only by the exclusive output owner, which needs `transparent_api`.
#[cfg_attr(not(any(test, feature = "transparent_api")), allow(dead_code))]
#[derive(Default)]
pub(super) struct Computed {
    /// Hash of the actual routing rows.
    context: std::cell::OnceCell<HashOf<super::BlockExecutionContextBundle>>,
    /// Ordered fold over the proposal's intent identities.
    root: std::cell::OnceCell<Option<HashOf<MerkleTree<TransactionEntrypoint>>>>,
}

/// An immutable proposal and, only on the owning validator, its private cells.
#[derive(Clone, Copy)]
pub struct ProposalCommitments<'a>(&'a SignedBlock, Option<&'a Computed>);

impl<'a> From<&'a SignedBlock> for ProposalCommitments<'a> {
    fn from(block: &'a SignedBlock) -> Self {
        Self(block, None)
    }
}

impl<'a> ProposalCommitments<'a> {
    /// Only the output owner can supply both borrows, never separate arguments.
    #[cfg(any(test, feature = "transparent_api"))]
    pub(super) fn bound(owner: &'a super::OutputProposal<'_>) -> Self {
        let (block, computed) = owner.inputs();
        Self(block, computed)
    }

    /// Original, still unverified proposal for the static checks.
    pub fn block(self) -> &'a SignedBlock {
        self.0
    }

    /// Nested and charged codec calls always retain their full traversals.
    pub fn reusable(self) -> bool {
        self.1.is_some()
            && norito::core::unmetered_encode_root()
            && norito::core::effective_decode_flags().is_none()
            && !norito::core::prepaid_validation_active()
            && norito::core::default_encode_flags() == norito::core::header_flags::COMPACT_LEN
    }

    /// Hash the live routing bundle independently of its header claim.
    pub fn context_hash(self) -> Option<HashOf<super::BlockExecutionContextBundle>> {
        let bundle = self.0.execution_context()?;
        let local = std::cell::OnceCell::new();
        let active = self.1.filter(|_| self.reusable());
        let cell = active.map_or(&local, |c| &c.context);
        #[cfg(any(test, feature = "identity-probe"))]
        note_commitment(usize::from(cell.get().is_some()));
        Some(*cell.get_or_init(|| HashOf::new(bundle)))
    }

    /// Force only after complete admission coverage, in the original lazy fold.
    pub fn input_root(self) -> Option<HashOf<MerkleTree<TransactionEntrypoint>>> {
        let local = std::cell::OnceCell::new();
        let active = self.1.filter(|_| self.reusable());
        let cell = active.map_or(&local, |c| &c.root);
        #[cfg(any(test, feature = "identity-probe"))]
        note_commitment(2 + usize::from(cell.get().is_some()));
        *cell.get_or_init(|| {
            #[cfg(any(test, feature = "identity-probe"))]
            INPUT_TRAVERSALS.set(INPUT_TRAVERSALS.get() + 1);
            let entries = self.0.network_entrypoints();
            MerkleTree::root_from_typed_leaves(entries.map(TransactionEntrypoint::hash))
        })
    }
}

#[cfg(any(test, feature = "identity-probe"))]
std::thread_local! {
    /// Per-validator context computations and hits, then folds and hits.
    static COUNTS: std::cell::Cell<[usize; 4]> = const { std::cell::Cell::new([0; 4]) };
    /// Completed input-root traversals by the calling validator thread.
    static INPUT_TRAVERSALS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Count the actual computation or reuse at the point of use.
#[cfg(any(test, feature = "identity-probe"))]
fn note_commitment(index: usize) {
    let mut counts = COUNTS.get();
    counts[index] += 1;
    COUNTS.set(counts);
}

impl SignedBlock {
    /// Context computations and hits, then input folds and hits, on this test thread.
    #[cfg(any(test, feature = "identity-probe"))]
    #[must_use]
    pub fn commitment_counts_for_tests() -> [usize; 4] {
        COUNTS.get()
    }

    /// Return and reset this thread's full proposal input traversal count.
    #[cfg(any(test, feature = "identity-probe"))]
    #[must_use]
    pub fn take_input_traversals_for_tests() -> usize {
        INPUT_TRAVERSALS.replace(0)
    }

    /// Check every payload commitment without changing the signed proposal header.
    /// # Errors
    /// Rejects any absent, foreign or stale payload commitment.
    pub fn validate_proposal_commitments(&self) -> Result<(), String> {
        self.validate_proposal_commitments_with(self.into())
    }

    /// Repeat the checks using only complete results from this exact borrow.
    /// # Errors
    /// Returns the original first proposal commitment error.
    pub fn validate_proposal_commitments_with(
        &self,
        inputs: ProposalCommitments<'_>,
    ) -> Result<(), String> {
        let complete = inputs
            .1
            .filter(|c| c.context.get().is_some() && c.root.get().is_some());
        let inputs = ProposalCommitments(self, complete.filter(|_| std::ptr::eq(self, inputs.0)));
        let header = self.header();
        if header.merkle_root() != inputs.input_root()
            || header.execution_context_hash() != inputs.context_hash()
        {
            return Err("proposal header commitments differ from their actual payload".into());
        }
        self.validate_auxiliary_commitments()
    }

    /// Check the remaining proposal fields in their original order, including
    /// every policy and consensus codec that can depend on the current scope.
    fn validate_auxiliary_commitments(&self) -> Result<(), String> {
        let header = self.header();
        if header.da_proof_policies_hash() != self.da_proof_policies().map(HashOf::new)
            || header.da_commitments_hash()
                != self
                    .da_commitments()
                    .and_then(crate::da::commitment::DaCommitmentBundle::merkle_commitment)
            || header.da_pin_intents_hash()
                != self
                    .da_pin_intents()
                    .and_then(crate::da::pin_intent::DaPinIntentBundle::merkle_commitment)
            || header.npos_effects_hash() != self.npos_consensus_effects().map(HashOf::new)
            || header.global_beacon_pulse_hash() != self.global_beacon_pulse().map(HashOf::new)
        {
            return Err("proposal header commitments differ from their actual payload".into());
        }
        Ok(())
    }
    /// Validate source/phase/cardinality and transcript-vector shape, not actual execution.
    /// # Errors
    /// Rejects missing results or any structural ownership disagreement.
    pub fn validate_execution_result_structure(&self) -> Result<(), String> {
        self.validate_proposal_commitments()?;
        self.validate_result_rows_and_policy()
    }

    /// Recheck the rest of a sealed execution after checking its inputs and routing.
    ///
    /// The caller must already have validated the entrypoint root and context
    /// hash on this exact immutable graph. This partial check cannot validate
    /// a received block. External intents have memoized hashes and the unmerged
    /// routing bundle contains only fixed protocol types. Repeat the full
    /// traversal for reveals, merged inputs and nested or accounted codecs.
    ///
    /// # Errors
    /// Returns any remaining proposal, policy or output structure error.
    #[cfg(feature = "transparent_api")]
    pub fn validate_execution_result_after_checked_inputs(&self) -> Result<(), String> {
        if !norito::core::unmetered_encode_root()
            || norito::core::effective_decode_flags().is_some()
            || norito::core::prepaid_validation_active()
            || self.lane_merge().is_some()
            || !self
                .external_entrypoints_slice()
                .iter()
                .all(|entry| matches!(entry, TransactionEntrypoint::External(_)))
        {
            return self.validate_execution_result_structure();
        }
        self.validate_auxiliary_commitments()?;
        self.validate_result_rows_and_policy()
    }

    /// Validate the mandatory attachment after the proposal checks succeed.
    fn validate_result_rows_and_policy(&self) -> Result<(), String> {
        let result = self
            .result
            .as_ref()
            .ok_or("block has no execution outputs")?;
        self.validate_attached_result_structure(result)
    }

    pub(super) fn validate_attached_result_structure(
        &self,
        result: &BlockResult,
    ) -> Result<(), String> {
        result
            .axt_policy_snapshot
            .validate()
            .map_err(|error| error.to_string())?;
        self.validate_output_rows(&result.outputs, &result.fastpq_transcripts)
    }

    pub(super) fn validate_output_rows(
        &self,
        outputs: &[ExecutionOutputV1],
        transcripts: &BTreeMap<Hash, Vec<TransferTranscript>>,
    ) -> Result<(), String> {
        validate_execution_outputs_v1(outputs, self.hash(), self.header().height().get(), self)?;
        if transcripts
            .iter()
            .any(|(owner, rows)| rows.is_empty() || rows.iter().any(|row| row.batch_hash != *owner))
        {
            return Err("FASTPQ vector is empty or differs from its actual call key".into());
        }
        // Extra protocol/nested keys remain structural, not authenticated, here.
        // Core's actual source inventory and exact global executed wire authenticate them.
        Ok(())
    }
}

/// Differential coverage for the partial check and its full fallback.
#[cfg(all(test, feature = "transparent_api"))]
mod tests {
    use super::*;
    use crate::block::output_test_support as fixture;

    /// A sealed input never exempts any later check, even on multiple faults.
    #[test]
    fn checked_inputs_preserve_proposal_then_result_error_order() {
        let mut block = fixture::proposal(2);
        let check = |block: &SignedBlock| {
            let reference = block.validate_execution_result_structure();
            assert_eq!(
                block.validate_execution_result_after_checked_inputs(),
                reference
            );
            reference
        };
        block.validate_proposal_commitments().unwrap();
        assert_eq!(check(&block).unwrap_err(), "block has no execution outputs");
        fixture::install_network(&mut block, vec![Ok(Vec::new()); 2]).unwrap();
        check(&block).unwrap();
        block
            .result
            .as_mut()
            .unwrap()
            .fastpq_transcripts
            .insert(Hash::new(b"empty"), vec![]);
        let transcript = check(&block).unwrap_err();
        block.result.as_mut().unwrap().outputs.swap(0, 1);
        assert_ne!(check(&block).unwrap_err(), transcript);
        block
            .payload
            .header
            .set_da_commitments_hash(Some(HashOf::from_untyped_unchecked(Hash::new(
                b"absent commitment bundle",
            ))));
        assert_eq!(check(&block), block.validate_proposal_commitments());
        assert!(check(&block).is_err());
    }

    /// Even a default-layout guard must force the original input traversal.
    #[test]
    fn scoped_validation_rechecks_the_context_hash() {
        let mut block = fixture::proposal(1);
        fixture::install_network(&mut block, vec![Ok(Vec::new())]).unwrap();
        block
            .payload
            .header
            .set_execution_context_hash(Some(HashOf::from_untyped_unchecked(Hash::new(
                b"missing context",
            ))));
        let expected = block.validate_execution_result_structure().unwrap_err();
        let check = || {
            assert_eq!(
                block
                    .validate_execution_result_after_checked_inputs()
                    .unwrap_err(),
                expected
            )
        };
        {
            let _flags =
                norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
            check();
        }
        norito::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 64),
            check,
        );
    }
}
