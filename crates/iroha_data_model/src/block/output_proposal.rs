//! One exclusive borrow from proposal validation through result installation.
use super::{output_staging::RetainFields, *};
use crate::{
    account::address::{ChainDiscriminantGuard, chain_discriminant},
    isi::{InstructionRegistry, installed_instruction_registry},
};
use std::{cell::Cell, sync::Arc};

// A successful traversal belongs only to the original exclusive borrow.
// Holding the actual registry also detects replacement with an equal wire ID.
struct OrderedDigest {
    registry: Option<Arc<InstructionRegistry>>,
    chain: u16,
    hash: Hash,
}

impl OrderedDigest {
    fn at_root() -> bool {
        norito::core::unmetered_encode_root() && norito::core::effective_decode_flags().is_none()
    }

    fn current(&self) -> bool {
        Self::at_root()
            && self.chain == chain_discriminant()
            && match (&self.registry, installed_instruction_registry()) {
                (None, None) => true,
                (Some(original), Some(current)) => Arc::ptr_eq(original, &current),
                _ => false,
            }
    }
}

// Both results belong to one immutable view of the exclusive proposal.
// Keeping the original slice alive rules out address recycling. A scheduler
// can decline or run the job, but cannot supply either result.
pub(super) struct PreparedProposal<'wire> {
    digest: OrderedDigest,
    /// Only a comparison wholly within this archive cap can cross certification.
    comparison_limit: Option<u64>,
    compared: Option<(&'wire [u8], ComparedBlockPayload<'wire>)>,
    #[cfg(all(test, feature = "transparent_api"))]
    hashed_compared_entries: bool,
}

impl<'wire> PreparedProposal<'wire> {
    pub(super) fn compared_payload(&self, wire: &[u8]) -> Option<ComparedBlockPayload<'wire>> {
        let (original, payload) = self.compared.as_ref()?;
        (std::ptr::eq(*original, wire)
            && self.digest.current()
            && !norito::core::prepaid_validation_active()
            && norito::core::default_encode_flags() == norito::core::header_flags::COMPACT_LEN)
            .then_some(ComparedBlockPayload(payload.0))
    }
}

impl ComparedBlockPayload<'_> {
    // The full proposal comparison already checked every field against the
    // immutable block. The second BlockPayload field is Vec<TransactionEntrypoint>.
    // Its compact element prefixes surround the same bare V1 bytes as the
    // typed AXT writer. Replace each prefix with the versioned wire length
    // and version byte, retaining every signed byte in its original order.
    fn ordered_transfer_digest(&self, expected_count: usize, mut remaining: u64) -> Option<Hash> {
        use crate::isi::read_aos_field;
        use std::io::ErrorKind::InvalidData;

        let flags = norito::core::header_flags::COMPACT_LEN;
        if !OrderedDigest::at_root()
            || norito::core::prepaid_validation_active()
            || norito::core::default_encode_flags() != flags
        {
            return None;
        }
        let mut offset = 0;
        read_aos_field(self.0, &mut offset, flags).ok()?;
        let entries = read_aos_field(self.0, &mut offset, flags).ok()?;
        let (count, mut at) = norito::core::read_seq_len_slice(entries).ok()?;
        let count_wire = u64::try_from(count).ok()?;
        if count != expected_count || count_wire > remaining {
            return None;
        }
        Hash::new_from_writer(|writer| {
            writer.write_all(crate::nexus::AXT_ORDERED_TRANSACTION_SET_DOMAIN_V1)?;
            writer.write_all(&count_wire.to_le_bytes())?;
            for _ in 0..count {
                let entry = read_aos_field(entries, &mut at, flags).map_err(|_| InvalidData)?;
                if entry.is_empty() {
                    return Err(InvalidData.into());
                }
                let len = u64::try_from(entry.len())
                    .ok()
                    .and_then(|bytes| bytes.checked_add(1))
                    .ok_or(InvalidData)?;
                remaining = remaining.checked_sub(len).ok_or(InvalidData)?;
                writer.write_all(&len.to_le_bytes())?;
                writer.write_all(&[1])?;
                writer.write_all(entry)?;
            }
            if at != entries.len() {
                return Err(InvalidData.into());
            }
            Ok(())
        })
        .ok()
    }
}

/// Holds a single block across the ordinary execution phases. There is no
/// mutable projection, detached validation flag, clone or public way to swap
/// the payload. Consuming the owner ends reuse before any mutation is exposed.
/// This checks only payload commitments. It conveys no execution, signature,
/// finality, or publication authority.
pub struct OutputProposal<'block> {
    block: &'block mut SignedBlock,
    verified: Cell<bool>,
    /// Owner-local static computations, absent on ordinary output paths.
    computed: Option<native_results::Computed>,
    prepared: Option<PreparedProposal<'block>>,
    /// Only a local executor that owns the original attachment requests custody.
    /// The static bound keeps this owner covariant, so phases can borrow it briefly.
    retain: Option<&'block mut (dyn output_staging::Retention + 'static)>,
    /// The bank's already admitted owner. Only the compared slice may use it.
    source: Option<iroha_sumeragi::availability::PayloadBytes>,
    #[cfg(test)]
    traversals: Cell<usize>,
}

impl<'block> OutputProposal<'block> {
    /// Begin an exclusive borrow, without moving the first validation point.
    pub fn new(block: &'block mut SignedBlock) -> Self {
        Self {
            block,
            verified: Cell::new(false),
            computed: None,
            prepared: None,
            retain: None,
            source: None,
            #[cfg(test)]
            traversals: Cell::new(0),
        }
    }

    /// Begin the immutable, post-expansion static checks on a pooled validator.
    pub fn for_validation(block: &'block mut SignedBlock, pooled: bool) -> Self {
        let mut owner = Self::new(block);
        let input = &*owner.block;
        if pooled
            && !input.header().is_genesis()
            && input.lane_merge().is_none()
            && input.network_entrypoint_count() >= 256
            && input
                .network_entrypoints()
                .all(|e| matches!(e, TransactionEntrypoint::External(_)))
        {
            owner.computed = Some(native_results::Computed::default());
        }
        owner
    }

    /// Lend the immutable input and its computations until installation.
    pub fn commitments(&self) -> ProposalCommitments<'_> {
        ProposalCommitments::bound(self)
    }

    /// Project only shared references to the original input and its cells.
    pub(super) fn inputs(&self) -> (&SignedBlock, Option<&native_results::Computed>) {
        (self.block, self.computed.as_ref())
    }

    /// Request the charged result bytes of this installation for a later
    /// certificate-only move. A declined optimization leaves the slot empty.
    #[must_use]
    pub fn retain_result<T>(
        mut self,
        slot: &'block mut Option<iroha_allocation::ChargedShared<T>>,
    ) -> Self
    where
        T: From<output_staging::StagedResult> + Send + Sync + 'static,
    {
        *slot = None;
        self.retain = Some(slot);
        self
    }

    /// Pin an already charged proposal without cloning its buffer. This alone
    /// establishes no match, even for an identical frame in another allocation.
    #[must_use]
    pub fn retain_proposal_source(
        mut self,
        source: Option<&iroha_sumeragi::availability::PayloadBytes>,
        budget: &AllocationBudget,
    ) -> Self {
        self.source = source
            .filter(|bytes| self.retain.is_some() && bytes.admitted_to(budget))
            .cloned();
        self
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
            self.block
                .validate_proposal_commitments_with(self.commitments())?;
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

    /// Offer a bounded, immutable transfer encoding job beside ordered execution.
    /// The scheduler can decline it. It cannot provide the digest or change the
    /// payload. No general instruction writer or retry is run on a worker.
    /// When the original wire is available, the same job may compare its
    /// complete frame. Installation rechecks the source and codec profile.
    pub fn prepare_ordered_digest_during<T>(
        &mut self,
        proposal_wire: Option<&'block [u8]>,
        run: impl FnOnce(&Self, Option<&mut (dyn FnMut() + Send)>) -> T,
    ) -> T {
        let block = &*self.block;
        let entries = block.external_entrypoints_slice();
        if entries.len() < 256 || !self.verified.get() || !OrderedDigest::at_root() {
            return run(self, None);
        }
        let chain = chain_discriminant();
        let mut prepared = None;
        let result = run(
            self,
            Some(&mut || {
                if prepared.is_some()
                    || !OrderedDigest::at_root()
                    || !entries.iter().all(|entry| {
                        matches!(entry, TransactionEntrypoint::External(tx)
                            if tx.attachments().is_none() && tx.metadata().is_empty())
                    })
                {
                    return;
                }
                let _profile = ChainDiscriminantGuard::enter(chain);
                let registry = installed_instruction_registry();
                let cap = norito::core::max_archive_len();
                let compared = proposal_wire
                    .filter(|_| {
                        !norito::core::prepaid_validation_active()
                            && norito::core::default_encode_flags()
                                == norito::core::header_flags::COMPACT_LEN
                            && entries
                                .iter()
                                .all(prepared_signatures::payload_comparison::closed_transfer)
                    })
                    .and_then(|wire| {
                        block
                            .compared_proposal_payload(wire)
                            .map(|payload| (wire, payload))
                    });
                let limit = crate::nexus::MAX_AXT_FINALIZED_TRANSACTION_WIRE_BYTES_V1;
                let compared_hash = compared
                    .as_ref()
                    .and_then(|(_, payload)| payload.ordered_transfer_digest(entries.len(), limit));
                if let Some(hash) =
                    compared_hash.or_else(|| crate::nexus::try_axt_transfer_digest(entries, limit))
                {
                    let candidate = OrderedDigest {
                        registry,
                        chain,
                        hash,
                    };
                    if candidate.current() {
                        prepared = Some(PreparedProposal {
                            digest: candidate,
                            comparison_limit: (norito::core::max_archive_len() == cap)
                                .then_some(cap),
                            compared,
                            #[cfg(all(test, feature = "transparent_api"))]
                            hashed_compared_entries: compared_hash.is_some(),
                        });
                    }
                }
            }),
        );
        self.prepared = prepared;
        result
    }

    /// Compute the canonical ordered transaction set at the seal point.
    /// A changed registry, nested codec, or incomplete job uses the full writer.
    ///
    /// # Errors
    /// Returns the original ordered count, encoding or wire limit failure.
    pub fn ordered_transaction_digest(
        &self,
    ) -> Result<Hash, crate::nexus::AxtOrderedTransactionSetErrorV1> {
        if let Some(PreparedProposal { digest, .. }) = &self.prepared
            && digest.current()
        {
            return Ok(digest.hash);
        }
        crate::nexus::axt_ordered_transaction_slice_digest_v1(
            self.block.external_entrypoints_slice(),
        )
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
            self.prepared.as_ref(),
            schedule,
        )?;
        Ok((self.block, measured))
    }

    /// Install an ordinary output collection, lending completed map entries to
    /// independent local witness preparation while the wire identity is computed.
    ///
    /// The first scheduler may run the indexed tree job while its caller
    /// validates the original inputs. Only the tree job can cross threads.
    /// The second may run the opaque hash job once or decline it. Neither can
    /// supply a digest or change the candidate. Each borrowed slice is one bare
    /// bundle, including its key and both field lengths. The slices cannot
    /// outlive the result scratch. Only successful installation returns the
    /// optional preparation, which conveys no witness or publication authority.
    ///
    /// # Errors
    /// Preserves the checks and first error of [`Self::install`]. Missing
    /// transcript slots can still use the complete validated tree. Any failure
    /// to validate or measure returns to the ordinary setter before attachment.
    #[allow(clippy::too_many_arguments)]
    pub fn install_with_transcript_frames<T>(
        self,
        outputs: Vec<ExecutionOutputV1>,
        committed_fragment_count: u64,
        fastpq_transcripts: BTreeMap<Hash, Vec<TransferTranscript>>,
        axt_envelopes: Vec<crate::nexus::AxtEnvelopeRecord>,
        axt_policy_snapshot: crate::nexus::AxtPolicySnapshot,
        axt_transitioned_dataspaces: BTreeSet<iroha_model_base::topology::DataSpaceId>,
        limits: &output_budget::ExecutionOutputLimits,
        proposal_wire: Option<&[u8]>,
        schedule: impl FnOnce(&mut (dyn FnMut() + Send), Option<&mut dyn FnMut()>),
        prepare: impl for<'entry> FnOnce(
            &mut (dyn FnMut() + Send),
            &mut dyn ExactSizeIterator<Item = &'entry [u8]>,
        ) -> T,
    ) -> Result<(&'block mut SignedBlock, Option<(u64, Hash)>, Option<T>), SetExecutionOutputsError>
    {
        let result = BlockResult {
            outputs,
            output_merkle: MerkleTree::default(),
            committed_fragment_count,
            fastpq_transcripts,
            axt_envelopes,
            axt_policy_snapshot,
            axt_transitioned_dataspaces,
            lifecycle_custody: LifecycleOutputCustody::default(),
        };
        self.install_staged_result(
            result,
            limits,
            proposal_wire,
            &RESULT_ENCODING_BUDGET,
            schedule,
            prepare,
        )
    }

    /// The optional slot reservation comes only from the result pool. The
    /// general setter regains the full pool on a miss before it can retry.
    fn install_staged_result<T>(
        self,
        mut result: BlockResult,
        limits: &output_budget::ExecutionOutputLimits,
        proposal_wire: Option<&[u8]>,
        budget: &AllocationBudget,
        schedule: impl FnOnce(&mut (dyn FnMut() + Send), Option<&mut dyn FnMut()>),
        prepare: impl for<'entry> FnOnce(
            &mut (dyn FnMut() + Send),
            &mut dyn ExactSizeIterator<Item = &'entry [u8]>,
        ) -> T,
    ) -> Result<(&'block mut SignedBlock, Option<(u64, Hash)>, Option<T>), SetExecutionOutputsError>
    {
        self.checked()
            .map_err(SetExecutionOutputsError::InvalidProposal)?;
        let mut schedule = Some(schedule);
        let prepared = self.prepared.as_ref();
        let control = self
            .retain
            .as_deref()
            .filter(|_| self.block.commit_certificate().is_none())
            .and_then(output_staging::Retention::control_bytes);
        let attempt = || {
            let wire = proposal_wire?;
            let prepared = prepared?;
            prepared.compared_payload(wire)?;
            let limit = limits
                .max_executed_wire_bytes
                .min(consensus::MAX_EXECUTED_BLOCK_WIRE_BYTES);
            let mut rows = output_staging::Rows::new(
                &result.outputs,
                &result.fastpq_transcripts,
                limit.saturating_sub(wire.len() as u64),
                budget,
            )?;
            // Only closed successes and the immutable map reach this job. Run
            // the three checks on the caller, in setter order, while the pool
            // computes the tentative indexed leaves. No bytes are lent until
            // all checks pass. Any miss lets the setter select the first error.
            let schedule_tree = schedule.take()?;
            let mut validated = None;
            let tree = scheduled_output_tree(&result.outputs, Some(&mut rows), true, |job| {
                schedule_tree(
                    job,
                    Some(&mut || {
                        if validated.is_none() && prepared.compared_payload(wire).is_some() {
                            validated = Some(
                                self.block
                                    .validate_output_rows(
                                        &result.outputs,
                                        &result.fastpq_transcripts,
                                    )
                                    .is_ok()
                                    && result.axt_policy_snapshot.validate().is_ok()
                                    && limits.validate_outputs(&result.outputs).is_ok(),
                            );
                        }
                    }),
                );
            })?;
            if validated != Some(true) {
                return None;
            }
            rows.release_index();
            result.output_merkle = tree;
            let compared = prepared.compared_payload(wire)?;
            let archive_limit = norito::core::max_archive_len();
            let signatures = &self.block.signatures;
            let chain = chain_discriminant();
            let mut metadata = None;
            let projection = rows
                .project_with_entries(&result)
                .map(|(fields, mut entries)| {
                    let mut measured = None;
                    let extra = prepare(
                        &mut || {
                            if measured.is_some() || !output_staging::eligible() {
                                return;
                            }
                            let _profile = ChainDiscriminantGuard::enter(chain);
                            if !prepared.digest.current()
                                || norito::core::max_archive_len() != archive_limit
                            {
                                return;
                            }
                            if let Some(control) = control
                                && let Some((identity, captured)) =
                                    fields.capture_for_append(budget, control, |image| {
                                        hash_checked_result(
                                            signatures,
                                            &compared,
                                            &OutputFieldRef(image),
                                        )
                                    })
                            {
                                measured = Some(identity);
                                metadata = Some(captured);
                            } else {
                                measured = hash_checked_result(signatures, &compared, &fields);
                            }
                        },
                        &mut entries,
                    );
                    (measured, extra)
                });
            // All borrowed entries have expired. Move the original backing
            // only if the worker actually hashed its complete contents.
            let ((length, hash), extra, retained) = match projection {
                Ok((measured, extra)) => {
                    let identity = measured?;
                    let retained = metadata.and_then(|bytes| {
                        // Pin only the admitted slice compared under this exclusive
                        // borrow and unchanged archive cap. No extra input pass.
                        let source = self.source.as_ref().filter(|pin| {
                            prepared.comparison_limit == Some(archive_limit)
                                && std::ptr::eq(pin.as_slice(), wire)
                                && self.block.external_entrypoints_slice().len()
                                    == result.outputs.len()
                                && wire.len() as u64 <= archive_limit
                        });
                        rows.retain(
                            identity,
                            prepared.digest.registry.as_ref(),
                            prepared.digest.chain,
                            archive_limit,
                            bytes,
                            source,
                        )
                    });
                    (identity, Some(extra), retained)
                }
                Err(output_staging::ProjectionMiss::Ineligible) => return None,
                Err(output_staging::ProjectionMiss::MissingEntries) => {
                    drop(rows);
                    // A transcript can overflow its slot after the output
                    // leaf succeeded. The original result owns every checked
                    // node. Retry only its encoding, just as the setter does.
                    let identity = if let Some(bytes) =
                        StagedBlockResult::prepare(&result, compared.0.len(), limit, budget)
                    {
                        hash_checked_result(signatures, &compared, &bytes)
                    } else {
                        hash_checked_result(signatures, &compared, &result)
                    };
                    (identity?, None, None)
                }
            };
            prepared.compared_payload(wire)?;
            if length > limit || norito::core::max_archive_len() != archive_limit {
                return None;
            }
            // The checked writer includes the version byte before the frame.
            let frame = usize::try_from(length.checked_sub(1)?).ok()?;
            enforce_payload_len_limit(frame.saturating_sub(norito::core::Header::SIZE)).ok()?;
            Some(((length, hash), extra, retained))
        };
        if let Some((identity, extra, retained)) = attempt() {
            // Finish both physical allocations before mutating the graph.
            if let (Some(slot), Some(image)) = (self.retain, retained) {
                slot.install(image, budget);
            }
            self.block.result = Some(result);
            return Ok((self.block, Some(identity), extra));
        }
        // Return all speculative storage before the general setter can allocate.
        drop(result.output_merkle);
        let measured = self.block.install_checked_outputs(
            result.outputs,
            result.committed_fragment_count,
            result.fastpq_transcripts,
            result.axt_envelopes,
            result.axt_policy_snapshot,
            result.axt_transitioned_dataspaces,
            limits,
            proposal_wire,
            prepared,
            |job| {
                if let Some(schedule) = schedule {
                    schedule(job, None);
                }
            },
        )?;
        Ok((self.block, measured, None))
    }
}

/// Hash the same certificate-free frame for the borrowed columns, a complete
/// staged result or the typed result. Construct the erased borrow on the
/// hashing thread. Only the original setter reports an encoding failure.
fn hash_checked_result<R: norito::core::SerializePayload>(
    signatures: &BlockSignatures,
    compared: &ComparedBlockPayload<'_>,
    result: &R,
) -> Option<(u64, Hash)> {
    let payload: &dyn norito::core::SerializePayload = compared;
    let projected = SignedBlockOutputProjection {
        signatures: OutputFieldRef(signatures),
        payload: OutputFieldRef(payload),
        result: Some(OutputFieldRef(result)),
        commit_certificate: None,
    };
    SignedBlock::hash_immutable_block(&projected, u64::MAX).ok()
}

#[cfg(all(test, feature = "transparent_api"))]
std::thread_local! {
    /// Complete indexed trees returned to this caller after the worker joins.
    static INDEXED_TREES: Cell<usize> = const { Cell::new(0) };
    /// Complete iterator builds requested by this caller on an indexed miss.
    static SERIAL_TREES: Cell<usize> = const { Cell::new(0) };
}

/// Compute every output leaf in order, using the typed iterator on a scheduling miss.
pub(super) fn output_tree(
    outputs: &[ExecutionOutputV1],
    staging: Option<&mut output_staging::Rows<'_>>,
    schedule: impl FnOnce(&mut (dyn FnMut() + Send)),
) -> MerkleTree<ExecutionOutputV1> {
    scheduled_output_tree(outputs, staging, false, schedule).unwrap_or_else(|| {
        #[cfg(all(test, feature = "transparent_api"))]
        SERIAL_TREES.set(SERIAL_TREES.get() + 1);
        outputs.iter().map(payload::output_leaf_hash).collect()
    })
}

/// The same eligibility pass guards both ordinary and shared result staging.
/// A caller preparing two projections can drop a miss before the serial pass.
fn scheduled_output_tree(
    outputs: &[ExecutionOutputV1],
    mut staging: Option<&mut output_staging::Rows<'_>>,
    tentative: bool,
    schedule: impl FnOnce(&mut (dyn FnMut() + Send)),
) -> Option<MerkleTree<ExecutionOutputV1>> {
    let mut built = None;
    let eligible = || {
        norito::core::unmetered_encode_root() && norito::core::effective_decode_flags().is_none()
    };
    if outputs.len() >= 256 && eligible() && outputs.iter().all(payload::simple_network_success) {
        // A worker can have its own active codec scope. Refusal discards the
        // incomplete cache and replays the ordinary serial order on this thread.
        schedule(&mut || {
            if built.is_none() {
                let rows = staging
                    .as_deref_mut()
                    .and_then(|staging| staging.start(outputs));
                if tentative && rows.is_none() {
                    return;
                }
                built = MerkleTree::try_from_indexed_leaves(outputs.len(), |index| {
                    if !eligible() {
                        return None;
                    }
                    // A tentative tree can run ahead of validation. Never run
                    // the infallible general writer on an unchecked row.
                    rows.and_then(|rows| rows.capture(index)).or_else(|| {
                        (!tentative).then(|| payload::output_leaf_hash(&outputs[index]))
                    })
                });
            }
        });
    }
    #[cfg(all(test, feature = "transparent_api"))]
    if built.is_some() {
        INDEXED_TREES.set(INDEXED_TREES.get() + 1);
    }
    built
}

#[cfg(all(test, feature = "transparent_api"))]
mod tests {
    use super::*;
    use iroha_allocation::ChargedShared;
    use norito::core::{EncodeWorkLimits, with_bounded_encode_work};

    /// The model tests retain the immutable owner directly. Core supplies
    /// the actual inline withdrawal control in its append tests.
    type TestSlot = Option<ChargedShared<output_staging::StagedResult>>;

    /// Snapshot caller-side validation passes, indexed trees and serial builds.
    fn install_counts() -> (usize, usize, usize) {
        (
            output_budget::OUTPUT_VALIDATIONS.get(),
            INDEXED_TREES.get(),
            SERIAL_TREES.get(),
        )
    }

    /// Identical bytes alone cannot detect a discarded tree or repeated checks.
    fn assert_single_indexed_install((checks, indexed, serial): (usize, usize, usize)) {
        assert_eq!(install_counts(), (checks + 1, indexed + 1, serial));
    }

    /// Transfer without a fee limit for the isolated proposal checks.
    fn signed_transfer(amount: u64) -> TransactionEntrypoint {
        use iroha_crypto::{Algorithm, KeyPair};
        let payer = KeyPair::from_seed(vec![47; 32], Algorithm::Ed25519);
        let recipient = KeyPair::from_seed(vec![22; 32], Algorithm::Ed25519);
        transfer_with_limits(
            &payer,
            crate::AccountId::new(recipient.public_key().clone()),
            amount,
            None,
            vec![],
        )
    }

    /// Sign a single closed transfer with the original fee intent.
    fn transfer_with_limits(
        key: &iroha_crypto::KeyPair,
        recipient: crate::AccountId,
        amount: u64,
        nonce: Option<std::num::NonZeroU32>,
        limits: Vec<crate::transaction::FeeChargeLimit>,
    ) -> TransactionEntrypoint {
        use crate::{
            AccountId, AssetId,
            asset::AssetDefinitionId,
            isi::Transfer,
            transaction::{FeePaymentIntent, TransactionBuilder},
        };
        use iroha_crypto::HashOf;
        use iroha_model_base::domain::DomainId;

        let authority = AccountId::new(key.public_key().clone());
        let network = crate::NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
            Hash::new(b"ordered digest proposal"),
        ));
        let asset = AssetDefinitionId::derive_from_components(
            DomainId::try_new("axt", "universal").unwrap(),
            "rose".parse().unwrap(),
        );
        let transfer =
            Transfer::asset_quantity(AssetId::of(asset, authority.clone()), amount, recipient);
        let mut builder = TransactionBuilder::new(
            network,
            authority,
            FeePaymentIntent::authority(limits, None),
        );
        builder.set_creation_time(std::time::Duration::from_millis(900));
        if let Some(nonce) = nonce {
            builder.set_nonce(nonce);
        }
        let signed = builder
            .with_instructions([transfer])
            .sign(key.private_key());
        TransactionEntrypoint::External(signed)
    }

    #[test]
    fn compared_transfer_digest_checks_exact_wire_budget_count_and_exhaustion() {
        let mut block = output_test_support::proposal(1);
        let first = signed_transfer(127);
        block.payload.external_entrypoints = vec![
            first.clone(),
            signed_transfer(128),
            signed_transfer(u64::MAX),
            first,
        ];
        SignedBlock::refresh_entrypoint_roots(&mut block.payload);
        let wire = block.encode_wire().unwrap();
        let payload = block.compared_proposal_payload(&wire).unwrap();
        let entries = block.external_entrypoints_slice();
        let budget = entries
            .iter()
            .map(|entry| entry.encode_wire_v1().unwrap().len() as u64)
            .sum::<u64>();
        let expected = crate::nexus::axt_ordered_transaction_set_digest_v1(entries).unwrap();
        let count = entries.len();
        assert_eq!(
            payload.ordered_transfer_digest(count, budget),
            Some(expected)
        );
        assert!(payload.ordered_transfer_digest(count, budget - 1).is_none());
        assert!(payload.ordered_transfer_digest(count + 1, budget).is_none());
        let flags = norito::core::header_flags::COMPACT_LEN;
        let mut at = 0;
        crate::isi::read_aos_field(payload.0, &mut at, flags).unwrap();
        let sequence = crate::isi::read_aos_field(payload.0, &mut at, flags).unwrap();
        let start = at - sequence.len();
        assert!(
            ComparedBlockPayload(&payload.0[..at - 1])
                .ordered_transfer_digest(count, budget)
                .is_none()
        );
        // Even a matching count cannot make a missing or trailing element valid.
        for wrong in [count - 1, count + 1] {
            let mut bytes = payload.0.to_vec();
            bytes[start..start + 8].copy_from_slice(&(wrong as u64).to_le_bytes());
            assert!(
                ComparedBlockPayload(&bytes)
                    .ordered_transfer_digest(wrong, budget)
                    .is_none()
            );
        }
        for layout in [
            norito::core::WireLayout::Dense,
            norito::core::WireLayout::Fixed,
        ] {
            let _layout = norito::core::WireLayoutGuard::enter(layout);
            assert!(payload.ordered_transfer_digest(count, budget).is_none());
        }
    }

    #[test]
    fn ordered_digest_stays_bound_to_the_checked_transfer_slice() {
        let mut block = output_test_support::proposal(1);
        let log = block.payload.external_entrypoints.pop().unwrap();
        block.payload.external_entrypoints = vec![signed_transfer(7); 256];
        block.payload.external_entrypoints[31] = signed_transfer(128);
        SignedBlock::refresh_entrypoint_roots(&mut block.payload);
        let expected =
            crate::nexus::axt_ordered_transaction_set_digest_v1(block.external_entrypoints_slice())
                .unwrap();
        let wire = block.encode_wire().unwrap();
        let copy = wire.clone();
        let mut changed = wire.clone();
        *changed.last_mut().unwrap() ^= 1;
        {
            let mut owner = OutputProposal::new(&mut block);
            owner.prepare_ordered_digest_during(Some(&wire), |_, job| assert!(job.is_none()));
            owner.checked().unwrap();
            let result = owner.prepare_ordered_digest_during(Some(&wire), |proposal, job| {
                std::thread::scope(|scope| {
                    scope.spawn(job.unwrap());
                    assert_eq!(
                        proposal
                            .checked()
                            .unwrap()
                            .external_entrypoints_slice()
                            .len(),
                        256
                    );
                    Err::<(), _>("caller refused")
                })
            });
            assert_eq!(result, Err("caller refused"));
            let ready = owner.prepared.as_ref().unwrap();
            assert!(ready.hashed_compared_entries);
            assert_eq!(ready.digest.hash, expected);
            let original = ready.compared_payload(&wire).unwrap();
            assert_eq!(
                original.0,
                owner.block.compared_proposal_payload(&wire).unwrap().0
            );
            assert!(ready.compared_payload(&copy).is_none());
            assert!(ready.compared_payload(&wire[..wire.len() - 1]).is_none());
            norito::core::with_decode_limits_scope(norito::canonical_decode_limits(65536), || {
                assert!(ready.compared_payload(&wire).is_none());
            });
            owner.prepare_ordered_digest_during(Some(&changed), |_, job| job.unwrap()());
            let ordinary = owner.prepared.as_ref().unwrap();
            assert!(!ordinary.hashed_compared_entries);
            assert!(ordinary.compared.is_none());
            assert_eq!(ordinary.digest.hash, expected);
            owner.prepare_ordered_digest_during(None, |_, job| job.unwrap()());
            let ordinary = owner.prepared.as_ref().unwrap();
            assert!(!ordinary.hashed_compared_entries);
            assert_eq!(ordinary.digest.hash, expected);
            owner.prepare_ordered_digest_during(Some(&wire), |_, job| job.unwrap()());
            assert_eq!(owner.ordered_transaction_digest().unwrap(), expected);
            let mut stale = OrderedDigest {
                registry: Some(Arc::new(InstructionRegistry::new())),
                hash: Hash::new(b"stale"),
                chain: chain_discriminant(),
            };
            assert!(!stale.current());
            stale.registry = installed_instruction_registry();
            stale.chain ^= 1;
            assert!(!stale.current());
            owner.prepared.as_mut().unwrap().digest = stale;
            assert!(
                owner
                    .prepared
                    .as_ref()
                    .unwrap()
                    .compared_payload(&wire)
                    .is_none()
            );
            assert_eq!(owner.ordered_transaction_digest().unwrap(), expected);
            owner.prepare_ordered_digest_during(None, |_, job| {
                norito::core::with_decode_limits_scope(
                    norito::canonical_decode_limits(65536),
                    job.unwrap(),
                );
            });
            assert!(owner.prepared.is_none());
            norito::core::with_decode_limits_scope(norito::canonical_decode_limits(65536), || {
                owner.prepare_ordered_digest_during(None, |_, job| assert!(job.is_none()));
            });
        }
        block.payload.external_entrypoints[255] = log;
        SignedBlock::refresh_entrypoint_roots(&mut block.payload);
        let expected =
            crate::nexus::axt_ordered_transaction_set_digest_v1(block.external_entrypoints_slice())
                .unwrap();
        let mut owner = OutputProposal::new(&mut block);
        owner.checked().unwrap();
        owner.prepare_ordered_digest_during(None, |_, job| job.unwrap()());
        assert!(owner.prepared.is_none());
        assert_eq!(owner.ordered_transaction_digest().unwrap(), expected);
    }

    /// Distinct signed calls with compact bundles, including original private paths.
    fn transfer_outputs() -> (
        SignedBlock,
        Vec<ExecutionOutputV1>,
        BTreeMap<Hash, Vec<TransferTranscript>>,
    ) {
        transfer_output_rows(257, false)
    }

    /// Distinct signed transfers with a fee receipt and a nonempty, ordered
    /// FASTPQ transcript for every Network row. Quantities vary in width.
    fn transfer_output_rows(
        count: u32,
        unit_payments: bool,
    ) -> (
        SignedBlock,
        Vec<ExecutionOutputV1>,
        BTreeMap<Hash, Vec<TransferTranscript>>,
    ) {
        use crate::{
            AccountId,
            asset::AssetDefinitionId,
            block::consensus::{NexusFeeReceipt, NexusFeeScheduleInputs, NexusFeeSettlementV1},
            fastpq::TransferDeltaTranscript,
            nexus::FeeDebitSource,
            transaction::{FeeChargeKind, FeeChargeLimit, TransactionResult, fee_metered_bytes},
        };
        use iroha_crypto::{Algorithm, KeyPair};
        use iroha_model_base::{
            domain::DomainId,
            topology::{DataSpaceId, LaneId},
        };
        use iroha_primitives::numeric::Quantity;

        let asset = AssetDefinitionId::derive_from_components(
            DomainId::try_new("axt", "universal").unwrap(),
            "rose".parse().unwrap(),
        );
        let mut builder = builder::BlockBuilder::new(output_test_support::proposal(0).header());
        let signer = KeyPair::from_seed(vec![47; 32], Algorithm::Ed25519);
        let recipient = KeyPair::from_seed(vec![22; 32], Algorithm::Ed25519);
        let recipient = AccountId::new(recipient.public_key().clone());
        let fee = if unit_payments { 1_u32 } else { 2 };
        for i in 1..=count {
            let limit = FeeChargeLimit::new(FeeChargeKind::Nexus, asset.clone(), 10_u32.into());
            let (amount, nonce) = if unit_payments {
                (1, std::num::NonZeroU32::new(i))
            } else {
                (u64::from(i), None)
            };
            let TransactionEntrypoint::External(signed) =
                transfer_with_limits(&signer, recipient.clone(), amount, nonce, vec![limit])
            else {
                unreachable!()
            };
            builder.push_transaction(signed);
        }
        let block = builder.build_with_signature(0, signer.private_key());
        let mut delta = TransferDeltaTranscript {
            from_account: AccountId::new(signer.public_key().clone()),
            to_account: recipient,
            asset_definition: asset.clone(),
            amount: 1_u32.into(),
            from_balance_before: count.max(1000).into(),
            from_balance_after: 999_u32.into(),
            to_balance_before: 0_u32.into(),
            to_balance_after: 1_u32.into(),
            from_smt_witness: Default::default(),
            to_smt_witness: Default::default(),
        };
        let mut map = BTreeMap::new();
        let mut outputs = Vec::new();
        for (i, input) in block.external_entrypoints_slice().iter().enumerate() {
            let index = u32::try_from(i).unwrap();
            let hash = Hash::from(input.execution_call_hash());
            if unit_payments {
                let balance = 2 * (count - index);
                delta.from_balance_before = balance.into();
                delta.from_balance_after = (balance - 1).into();
                delta.to_balance_before = index.into();
            } else {
                delta.amount = (index + 1).into();
                delta.from_balance_after = (count.max(1000) - index - 1).into();
            }
            delta.to_balance_after = (index + 1).into();
            delta.from_smt_witness.siblings = if index == 128 { vec![[7; 32]] } else { vec![] };
            map.insert(
                hash,
                vec![TransferTranscript {
                    batch_hash: hash,
                    deltas: vec![delta.clone()],
                    authority_digest: Hash::new(b"authority"),
                    poseidon_preimage_digest: Some(Hash::new(index.to_le_bytes())),
                }],
            );
            let TransactionEntrypoint::External(signed) = input else {
                unreachable!()
            };
            let mut result = TransactionResult::new(Ok(Vec::new()));
            result.set_nexus_fee_receipt(Some(NexusFeeReceipt {
                version: NexusFeeReceipt::VERSION,
                source_id: *Hash::from(input.hash()).as_ref(),
                dataspace_id: DataSpaceId::new(7),
                lane_id: LaneId::new(1),
                block_height: block.header().height().get(),
                debit_source: FeeDebitSource::Account(signed.authority().clone()),
                fee_asset_id: asset.clone(),
                program_revision: None,
                lease_id: None,
                fee_amount: Quantity::from(fee),
                settlement: NexusFeeSettlementV1::Burn,
                schedule: NexusFeeScheduleInputs {
                    tx_bytes_len: u64::try_from(fee_metered_bytes(signed).unwrap()).unwrap(),
                    instruction_count: 1,
                    gas_used: 0,
                    base_fee: Quantity::from(fee),
                    per_byte_fee: Quantity::zero(),
                    per_instruction_fee: Quantity::zero(),
                    per_gas_unit_fee: Quantity::zero(),
                },
            }));
            outputs.push(output_test_support::network(index, result));
        }
        (block, outputs, map)
    }

    /// Empty blocks must follow the typed setter without scheduling either job.
    #[test]
    fn empty_output_installation_has_no_borrowed_frames() {
        let mut block = output_test_support::proposal(0);
        let wire = block.encode_wire().unwrap();
        let mut reference = block.clone();
        let limits = output_test_support::limits();
        let expected = OutputProposal::new(&mut reference)
            .install(
                vec![],
                0,
                BTreeMap::new(),
                vec![],
                Default::default(),
                BTreeSet::new(),
                &limits,
                Some(&wire),
                |_| {},
            )
            .map(|(_, identity)| identity);
        let actual = OutputProposal::new(&mut block)
            .install_with_transcript_frames(
                vec![],
                0,
                BTreeMap::new(),
                vec![],
                Default::default(),
                BTreeSet::new(),
                &limits,
                Some(&wire),
                |_, _| panic!("empty tree"),
                |_, _| panic!("empty map"),
            )
            .map(|(_, identity, _)| identity);
        assert_eq!(actual, expected);
        assert_eq!(
            block.encode_wire().unwrap(),
            reference.encode_wire().unwrap()
        );
    }

    /// A live allocation owner cannot be displaced by result staging.
    #[test]
    fn refused_result_credit_preserves_the_original_owner_and_typed_tree() {
        let (mut candidate, outputs, fastpq_transcripts) = transfer_outputs();
        let wire = candidate.encode_wire().unwrap();
        let mut reference = candidate.clone();
        let limits = output_test_support::limits();
        let expected = OutputProposal::new(&mut reference)
            .install(
                outputs.clone(),
                0,
                fastpq_transcripts.clone(),
                vec![],
                Default::default(),
                BTreeSet::new(),
                &limits,
                Some(&wire),
                |_| {},
            )
            .map(|(_, identity)| identity);
        let result = BlockResult {
            outputs,
            fastpq_transcripts,
            ..Default::default()
        };
        let budget = AllocationBudget::new(result.outputs.len() * RESULT_CHUNK_BYTES);
        let held = budget.try_reserve_bytes(budget.limit_bytes()).unwrap();
        let mut owner = OutputProposal::new(&mut candidate);
        owner.checked().unwrap();
        owner.prepare_ordered_digest_during(Some(&wire), |_, job| job.unwrap()());
        assert!(
            owner
                .prepared
                .as_ref()
                .unwrap()
                .compared_payload(&wire)
                .is_some()
        );
        let mut scheduled = false;
        let before = install_counts();
        let actual = owner
            .install_staged_result(
                result,
                &limits,
                Some(&wire),
                &budget,
                |job, validate| {
                    scheduled = true;
                    std::thread::scope(|scope| {
                        scope.spawn(job);
                        validate.unwrap()();
                    });
                },
                |_, _| panic!("refused slots must not escape"),
            )
            .map(|(_, identity, _)| identity);
        assert!(scheduled);
        assert_single_indexed_install(before);
        assert!(actual.is_ok());
        assert_eq!(actual, expected);
        assert_eq!(budget.reserved_bytes(), budget.limit_bytes());
        assert_eq!(
            candidate.encode_wire().unwrap(),
            reference.encode_wire().unwrap()
        );
        drop(held);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    /// Keep the identity and both canonical wire images identical when either
    /// column, the remaining fields, or the shared control cannot be funded.
    #[test]
    fn retained_result_matches_typed_writer_and_refunds_on_every_miss() {
        use crate::sumeragi_finality::ComparedProposal;
        let (proposal, outputs, transcripts) = transfer_outputs();
        let wire = proposal.encode_wire().unwrap();
        let limits = output_test_support::limits();
        let mut reference = proposal.clone();
        let (_, expected) = OutputProposal::new(&mut reference)
            .install(
                outputs.clone(),
                257,
                transcripts.clone(),
                vec![],
                Default::default(),
                BTreeSet::new(),
                &limits,
                None,
                |_| {},
            )
            .unwrap();
        let expected = expected.unwrap();
        let certificate = CommitCertificate::from_untrusted_parts(
            vec![1; 128],
            vec![2; 4096],
            vec![3; 127],
            vec![4; 16384],
        );
        let certified = reference.with_commit_certificate(Some(certificate.clone()));
        let expected_wire = certified.encode_wire().unwrap();
        let install = |budget: &AllocationBudget| {
            let mut candidate = proposal.clone();
            let mut retained: TestSlot = None;
            let mut owner = OutputProposal::new(&mut candidate).retain_result(&mut retained);
            owner.checked().unwrap();
            owner.prepare_ordered_digest_during(Some(&wire), |_, job| job.unwrap()());
            let result = BlockResult {
                outputs: outputs.clone(),
                committed_fragment_count: 257,
                fastpq_transcripts: transcripts.clone(),
                ..Default::default()
            };
            let (_, identity, _) = owner
                .install_staged_result(
                    result,
                    &limits,
                    Some(&wire),
                    budget,
                    |tree, validate| {
                        validate.unwrap()();
                        tree();
                    },
                    |hash, _| hash(),
                )
                .unwrap();
            assert_eq!(identity, Some(expected));
            assert_eq!(candidate.executed_block_wire_identity().unwrap(), expected);
            let candidate = candidate.with_commit_certificate(Some(certificate.clone()));
            assert_eq!(candidate.encode_wire().unwrap(), expected_wire);
            (candidate, retained)
        };
        let budget = AllocationBudget::new(1 << 20);
        let (candidate, retained) = install(&budget);
        let retained = retained.expect("full result fits");
        let peak = budget.peak_reserved_bytes();
        let held = budget.reserved_bytes();
        assert_eq!(held, peak);
        assert!(peak <= outputs.len() * RESULT_CHUNK_BYTES);
        // Deny the initial slots, map index, metadata and control separately.
        for available in [
            0,
            outputs.len() * output_staging::ROW_BYTES - 1,
            peak - RESULT_CHUNK_BYTES,
            peak - 1,
        ] {
            let short = AllocationBudget::new(available);
            let (block, declined) = install(&short);
            assert!(declined.is_none());
            assert_eq!(short.reserved_bytes(), 0);
            let compared = ComparedProposal::compare(&block, &wire).unwrap().unwrap();
            assert_eq!(
                block
                    .canonical_wire_with_proposal(Some(&compared))
                    .unwrap()
                    .as_framed(),
                expected_wire
            );
        }
        let image = &**retained;
        assert_eq!(image.identity(), expected);
        assert!(image.current());
        assert_eq!(
            norito::codec::encode_adaptive(image),
            norito::codec::encode_adaptive(candidate.result.as_ref().unwrap())
        );
        let compared = ComparedProposal::compare(&candidate, &wire)
            .unwrap()
            .unwrap();
        assert!(candidate.compared_storage_fields(&compared).is_some());
        assert!(certified.compared_storage_fields(&compared).is_none());
        let decoded = decode_framed_signed_block(&expected_wire).unwrap();
        assert_eq!(decoded.encode_wire().unwrap(), expected_wire);
        assert!(decoded.compared_storage_fields(&compared).is_none());
        norito::with_decode_limits_scope(norito::canonical_decode_limits(1 << 20), || {
            assert!(!image.current());
        });
        {
            let _flags =
                norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
            assert!(!image.current());
        }
        {
            let _chain = ChainDiscriminantGuard::enter(chain_discriminant().wrapping_add(1));
            assert!(!image.current());
        }
        with_bounded_encode_work(
            EncodeWorkLimits {
                max_frame_bytes: usize::MAX,
                max_byte_visits: usize::MAX,
                max_operations: usize::MAX,
                max_depth: 256,
            },
            || {
                assert!(!image.current());
                Ok::<_, norito::Error>(())
            },
        )
        .unwrap();
        crate::isi::set_instruction_registry(crate::instruction_registry::default());
        assert!(!image.current());
        assert_eq!(budget.reserved_bytes(), held);
        drop(retained);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    /// Neither a foreign nor an untrusted payload may be pinned. Once
    /// admitted, equal bytes in a second backing cannot stand in for the
    /// comparison, even at the first use of the retained installation.
    #[test]
    fn proposal_pin_requires_the_exact_paid_comparison_and_releases_the_entire_image() {
        use iroha_sumeragi::availability::PayloadBytes;

        let (proposal, outputs, transcripts) = transfer_outputs();
        let bodies = AllocationBudget::new(4 << 20);
        let foreign = AllocationBudget::new(4 << 20);
        let mut pin = PayloadBytes::from_untrusted(proposal.encode_wire().unwrap()).unwrap();
        let mut copy = pin.clone();
        let untrusted = pin.clone();
        pin.admit(&bodies).unwrap();
        copy.admit(&bodies).unwrap();
        assert!(!std::ptr::eq(pin.as_slice(), copy.as_slice()));
        let scratch = AllocationBudget::new(1 << 20);
        for (offered, pool, hit) in [
            (&pin, &foreign, false),
            (&untrusted, &bodies, false),
            (&copy, &bodies, false),
            (&pin, &bodies, true),
        ] {
            let mut candidate = proposal.clone();
            let mut slot: TestSlot = None;
            let mut owner = OutputProposal::new(&mut candidate)
                .retain_result(&mut slot)
                .retain_proposal_source(Some(offered), pool);
            owner.checked().unwrap();
            let wire = pin.as_slice();
            owner.prepare_ordered_digest_during(Some(wire), |_, job| job.unwrap()());
            let (_, identity, _) = owner
                .install_staged_result(
                    BlockResult {
                        outputs: outputs.clone(),
                        fastpq_transcripts: transcripts.clone(),
                        ..Default::default()
                    },
                    &output_test_support::limits(),
                    Some(wire),
                    &scratch,
                    |job, validate| {
                        validate.unwrap()();
                        job();
                    },
                    |hash, _| hash(),
                )
                .unwrap();
            let image = slot.expect("result remains eligible independently");
            assert_eq!(
                identity,
                Some(candidate.executed_block_wire_identity().unwrap())
            );
            assert!(image.matched_proposal(copy.as_slice()).is_none());
            let proof = image.matched_proposal(wire);
            assert_eq!(proof.is_some(), hit && image.proposal_pin_fits_for_test());
            let staged = (*image).clone();
            assert!(output_staging::SealedResult::into_writer(staged.clone()).is_none());
            drop(image);
            let (writer, owner) = output_staging::SealedResult::into_writer(staged).unwrap();
            assert_eq!(writer.identity(), identity.unwrap());
            assert!(writer.matched_proposal(wire).is_none());
            assert_eq!(
                norito::codec::encode_adaptive(&*writer),
                norito::codec::encode_adaptive(candidate.result.as_ref().unwrap())
            );
            assert_eq!(owner.is_some(), proof.is_some());
            if let Some(source) = &owner {
                assert!(std::ptr::eq(source.as_slice(), wire));
            }
            // Even a live comparison and pin do not retain the result storage.
            drop(writer);
            assert_eq!(scratch.reserved_bytes(), 0);
            if let Some(proof) = proof {
                assert!(proof.current());
                crate::isi::set_instruction_registry(crate::instruction_registry::default());
                assert!(!proof.current());
            }
        }
        drop((pin, copy, untrusted));
        assert_eq!(bodies.reserved_bytes(), 0);
    }

    /// A full image must survive an overlapping seal and retire before the
    /// next pair of seals. Compare each result with its typed installation.
    #[test]
    fn twenty_thousand_paid_rows_retain_once_and_overlap_without_displacement() {
        let (proposal, rows, map) = transfer_output_rows(20_000, true);
        let budget = AllocationBudget::new(32 * 1024 * 1024);
        let bodies = AllocationBudget::new(40 * 1024 * 1024);
        let mut limits = output_test_support::limits();
        limits.max_outputs = 20_000;
        let certificate = CommitCertificate::from_untrusted_parts(
            vec![1; 128],
            vec![2; 4096],
            vec![3; 127],
            vec![4; 16384],
        );
        let install = |view| {
            let mut proposal = proposal.clone();
            proposal.payload.header.set_view_change_index(view);
            proposal.signatures = BlockSignatures::default();
            let signer =
                iroha_crypto::KeyPair::from_seed(vec![47; 32], iroha_crypto::Algorithm::Ed25519);
            proposal.sign(signer.private_key(), 0);
            let mut pin = iroha_sumeragi::availability::PayloadBytes::from_untrusted(
                proposal.encode_wire().unwrap(),
            )
            .unwrap();
            pin.admit(&bodies).unwrap();
            let wire = pin.as_slice();
            let fragments = 20_000;
            let mut reference = proposal.clone();
            let (_, typed) = OutputProposal::new(&mut reference)
                .install(
                    rows.clone(),
                    fragments,
                    map.clone(),
                    vec![],
                    Default::default(),
                    BTreeSet::new(),
                    &limits,
                    None,
                    |_| {},
                )
                .unwrap();
            let mut candidate = proposal;
            let mut retained: TestSlot = None;
            let mut owner = OutputProposal::new(&mut candidate)
                .retain_result(&mut retained)
                .retain_proposal_source(Some(&pin), &bodies);
            owner.checked().unwrap();
            owner.prepare_ordered_digest_during(Some(wire), |_, job| job.unwrap()());
            let result = BlockResult {
                outputs: rows.clone(),
                committed_fragment_count: fragments,
                fastpq_transcripts: map.clone(),
                ..Default::default()
            };
            let (_, measured, _) = owner
                .install_staged_result(
                    result,
                    &limits,
                    Some(wire),
                    &budget,
                    |tree, validate| {
                        validate.unwrap()();
                        tree();
                    },
                    |hash, _| hash(),
                )
                .unwrap();
            assert_eq!(measured, typed);
            assert_eq!(
                candidate.executed_block_wire_identity().unwrap(),
                typed.unwrap()
            );
            let expected = reference
                .with_commit_certificate(Some(certificate.clone()))
                .encode_wire()
                .unwrap();
            let stored = candidate.with_commit_certificate(Some(certificate.clone()));
            assert!(stored.encode_wire().unwrap() == expected);
            if let Some(image) = &retained {
                assert_eq!(image.identity(), measured.unwrap());
                assert!(image.current());
                let compared = crate::sumeragi_finality::ComparedProposal::compare(&stored, wire)
                    .unwrap()
                    .unwrap();
                assert!(compared.covers_stored_wire(&stored));
                // Equal bytes in another allocation are not the pinned proposal.
                let copy = wire.to_vec();
                assert!(image.matched_proposal(&copy).is_none());
                assert!(image.matched_proposal(&wire[..wire.len() - 1]).is_none());
                let fits = image.proposal_pin_fits_for_test();
                let sealed = image.matched_proposal(wire);
                // Exercise an explicit positive hit on the original 64-byte
                // owner layout, independent of the eligibility observation.
                #[cfg(target_pointer_width = "64")]
                if size_of::<iroha_sumeragi::availability::PayloadBytes>() == 64 {
                    assert!(sealed.is_some(), "the paid fixture must pin on this layout");
                }
                assert_eq!(sealed.is_some(), fits);
                let (_, ordinary) = stored.compared_storage_fields(&compared).unwrap();
                let payload: &dyn norito::core::SerializePayload = match &sealed {
                    Some(payload) => payload,
                    None => &ordinary,
                };
                {
                    let _chain =
                        ChainDiscriminantGuard::enter(chain_discriminant().wrapping_add(1));
                    assert!(image.matched_proposal(wire).is_none());
                    assert!(sealed.as_ref().is_none_or(|payload| !payload.current()));
                }
                let result: &output_staging::SealedResult = image;
                let projected = SignedBlockOutputProjection {
                    signatures: OutputFieldRef(&stored.signatures),
                    payload: OutputFieldRef(payload),
                    result: Some(OutputFieldRef(result)),
                    commit_certificate: stored.commit_certificate().map(OutputFieldRef),
                };
                let mut actual = Vec::new();
                let _flags =
                    norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
                norito::core::to_bytes_in_with_prefix(
                    &ImmutableBlockPayload(norito::core::RepeatedImmutablePayload::new(&projected)),
                    &mut actual,
                    &[SignedBlock::WIRE_VERSION],
                )
                .unwrap();
                assert!(actual == expected);
            }
            (measured.unwrap(), retained, pin)
        };
        let (first, held, body) = install(0);
        let held = held.expect("all paid rows, metadata and both controls must fit");
        let reserved = budget.reserved_bytes();
        let control = output_staging::StagedResult::layout().size()
            + ChargedShared::<output_staging::StagedResult>::allocation_layout().size();
        assert_eq!(reserved, held.backing_bytes() + control);
        assert!(reserved <= 20_000 * RESULT_CHUNK_BYTES);
        let (second, refused, other_body) = install(1);
        drop(other_body);
        assert_ne!(second, first);
        assert!(refused.is_none());
        assert_eq!(held.identity(), first);
        assert_eq!(budget.reserved_bytes(), reserved);
        assert_eq!(budget.peak_reserved_bytes(), reserved);
        assert!(budget.peak_reserved_bytes() <= budget.limit_bytes());
        // A has encoded but is still waiting for its journal. B holds the
        // entire allowance for 12,500 rows while C seals another 20,000.
        let comparison = held.matched_proposal(body.as_slice());
        assert_eq!(comparison.is_some(), held.proposal_pin_fits_for_test());
        let staged = (*held).clone();
        drop(held);
        let (writer, pin) = output_staging::SealedResult::into_writer(staged).unwrap();
        assert_eq!(pin.is_some(), comparison.is_some());
        assert_eq!(writer.identity(), first);
        drop(writer);
        assert_eq!(budget.reserved_bytes(), 0);
        let overlap = budget
            .try_reserve_bytes(12_500 * RESULT_CHUNK_BYTES)
            .unwrap();
        let (_, next, next_body) = install(2);
        drop(next_body);
        assert!(bodies.reserved_bytes() > 0);
        let next = next.expect("the earlier journal cannot displace another seal");
        assert_eq!(
            budget.reserved_bytes(),
            reserved + 12_500 * RESULT_CHUNK_BYTES
        );
        assert!(comparison.as_ref().is_none_or(|proof| proof.current()));
        drop(comparison);
        drop(pin);
        drop(body);
        assert_eq!(
            bodies.reserved_bytes() > 0,
            next.proposal_pin_fits_for_test()
        );
        drop((next, overlap));
        assert_eq!(bodies.reserved_bytes(), 0);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    /// Even a completed hash cannot authorize attachment until its worker
    /// joins. Fail inside the worker after writing the digest to test the gap.
    #[test]
    fn wire_worker_must_join_before_result_attachment() {
        let (mut candidate, rows, map) = transfer_outputs();
        let bodies = AllocationBudget::new(1 << 20);
        let mut pin = iroha_sumeragi::availability::PayloadBytes::from_untrusted(
            candidate.encode_wire().unwrap(),
        )
        .unwrap();
        pin.admit(&bodies).unwrap();
        let wire = pin.as_slice();
        let mut completed = false;
        let budget = AllocationBudget::new(1 << 20);
        let mut retained: TestSlot = None;
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut owner = OutputProposal::new(&mut candidate)
                .retain_result(&mut retained)
                .retain_proposal_source(Some(&pin), &bodies);
            owner.checked().unwrap();
            owner.prepare_ordered_digest_during(Some(wire), |_, job| job.unwrap()());
            let _ = owner.install_staged_result(
                BlockResult {
                    outputs: rows,
                    fastpq_transcripts: map,
                    ..Default::default()
                },
                &output_test_support::limits(),
                Some(wire),
                &budget,
                |job, validate| {
                    validate.unwrap()();
                    job();
                },
                |hash, _| {
                    let completed = &mut completed;
                    std::thread::scope(|scope| {
                        scope.spawn(move || {
                            hash();
                            *completed = true;
                            panic!("wire worker failed after hashing");
                        });
                    });
                },
            );
        }));
        assert!(completed && outcome.is_err());
        assert!(retained.is_none());
        assert!(budget.peak_reserved_bytes() > 257 * output_staging::ROW_BYTES);
        assert_eq!(budget.reserved_bytes(), 0);
        assert!(!candidate.has_results());
        assert_eq!(candidate.encode_wire().unwrap(), wire);
        drop(pin);
        assert_eq!(bodies.reserved_bytes(), 0);
    }

    /// Compare the checked setter and its complete wire with every overlap outcome.
    #[test]
    fn borrowed_transcript_frames_preserve_wire_identity_and_owner_on_refusal() {
        use crate::fastpq::TransferTranscriptBundle;
        let (proposal, outputs, map) = transfer_outputs();
        let proposal_wire = proposal.encode_wire().unwrap();
        for case in [
            "dense",
            "sparse",
            "empty",
            "rejected",
            "bad-key",
            "foreign-receipt",
            "oversize",
            "oversize-metadata",
            "oversize-invalid-limit",
            "declined",
            "validation-declined",
            "worker-meter",
            "wire-cap",
        ] {
            let mut transcripts = map.clone();
            let mut rows = outputs.clone();
            let mut transitions = BTreeSet::new();
            let mut limits = output_test_support::limits();
            match case {
                "sparse" => {
                    transcripts.pop_first();
                }
                "empty" => transcripts.clear(),
                "rejected" => rows[31] = ExecutionOutputV1::network_output_limit_rejection(31),
                "foreign-receipt" => {
                    let ExecutionOutputV1::Network(row) = &mut rows[31] else {
                        unreachable!()
                    };
                    let ExecutionOutputV1::Network(other) = &outputs[30] else {
                        unreachable!()
                    };
                    row.result
                        .set_nexus_fee_receipt(other.result.nexus_fee_receipt().cloned());
                    limits.max_outputs = 0;
                }
                "bad-key" => {
                    transcripts.values_mut().next().unwrap()[0].batch_hash =
                        Hash::new(b"wrong call")
                }
                "oversize" | "oversize-invalid-limit" => {
                    let last = transcripts.values_mut().next_back().unwrap();
                    last.resize(9, last[0].clone());
                    if case == "oversize-invalid-limit" {
                        // A complete tree and an empty slot cannot override
                        // the original setter's ordered validation failure.
                        limits.max_outputs = 0;
                    }
                }
                "oversize-metadata" => {
                    // Complete rows can still supply the witness even if the
                    // checked AXT tail cannot fit the remaining row credit.
                    transitions.extend((0..4096).map(iroha_model_base::topology::DataSpaceId::new));
                }
                "wire-cap" => {
                    let cap = u64::try_from(proposal_wire.len()).unwrap();
                    limits.max_output_bytes = cap;
                    limits.max_total_output_bytes = cap;
                    limits.max_executed_wire_bytes = cap;
                }
                _ => {}
            }
            let mut reference = proposal.clone();
            let expected = OutputProposal::new(&mut reference)
                .install(
                    rows.clone(),
                    0,
                    transcripts.clone(),
                    vec![],
                    Default::default(),
                    transitions.clone(),
                    &limits,
                    Some(&proposal_wire),
                    |_| {},
                )
                .map(|(_, identity)| identity);
            let mut candidate = proposal.clone();
            let mut retained: TestSlot = None;
            let mut owner = OutputProposal::new(&mut candidate).retain_result(&mut retained);
            owner.checked().unwrap();
            owner.prepare_ordered_digest_during(Some(&proposal_wire), |_, job| job.unwrap()());
            let before = install_counts();
            let actual = owner
                .install_with_transcript_frames(
                    rows,
                    0,
                    transcripts.clone(),
                    vec![],
                    Default::default(),
                    transitions,
                    &limits,
                    Some(&proposal_wire),
                    |job, validate| {
                        if let Some(validate) = validate {
                            std::thread::scope(|scope| {
                                scope.spawn(job);
                                if case != "validation-declined" {
                                    validate();
                                }
                            });
                        } else {
                            job();
                        }
                    },
                    |hash, frames| {
                        assert!(matches!(
                            case,
                            "dense" | "oversize-metadata" | "declined" | "worker-meter"
                        ));
                        if case == "declined" {
                            return;
                        }
                        std::thread::scope(|scope| {
                            scope.spawn(move || {
                                if case == "worker-meter" {
                                    let _guard =
                                        norito::core::EncodeValueDepthGuard::enter().unwrap();
                                    hash();
                                } else {
                                    hash();
                                }
                            });
                            assert_eq!(frames.len(), transcripts.len());
                            for ((entry_hash, bundle), frame) in transcripts.iter().zip(frames) {
                                let original = TransferTranscriptBundle {
                                    entry_hash: *entry_hash,
                                    transcripts: bundle.clone(),
                                };
                                assert_eq!(
                                    frame,
                                    norito::codec::encode_adaptive(&original).as_slice()
                                );
                            }
                        });
                    },
                )
                .map(|(_, identity, prepared)| {
                    assert_eq!(
                        prepared.is_some(),
                        matches!(case, "dense" | "oversize-metadata"),
                        "{case}"
                    );
                    identity
                });
            assert_eq!(actual, expected, "{case}");
            if case != "dense" {
                assert!(retained.is_none(), "{case}");
            }
            if matches!(case, "dense" | "oversize-metadata" | "oversize") {
                assert_single_indexed_install(before);
            }
            assert_eq!(
                candidate.encode_wire().unwrap(),
                reference.encode_wire().unwrap(),
                "{case}"
            );
            if case == "dense" {
                let bytes = candidate.encode_wire().unwrap();
                let decoded = decode_framed_signed_block(&bytes).unwrap();
                assert_eq!(decoded.encode_wire().unwrap(), bytes);
            }
            if matches!(
                case,
                "bad-key" | "foreign-receipt" | "oversize-invalid-limit" | "wire-cap"
            ) {
                assert!(actual.is_err());
                if case == "foreign-receipt" {
                    assert!(matches!(
                        actual,
                        Err(SetExecutionOutputsError::InvalidOutputs(_))
                    ));
                }
                if case == "oversize-invalid-limit" {
                    assert!(matches!(
                        actual,
                        Err(SetExecutionOutputsError::InvalidLimits(_))
                    ));
                }
                assert_eq!(candidate.encode_wire().unwrap(), proposal_wire);
                assert!(!candidate.has_results());
            } else {
                assert_eq!(
                    actual.unwrap(),
                    Some(candidate.executed_block_wire_identity().unwrap())
                );
            }
        }
    }

    #[test]
    fn scheduled_rows_keep_canonical_nodes_and_respect_ambient_work() {
        let mut rows: Vec<_> = (0..513)
            .map(|i| output_test_support::network(i, Ok(Vec::new())))
            .collect();
        let serial = output_tree(&rows, None, |_| {});
        let mut scheduled = false;
        let built = output_tree(&rows, None, |job| {
            scheduled = true;
            job();
        });
        assert!(scheduled);
        assert_eq!(built, serial);
        let mut invoked = false;
        let refused = output_tree(&rows, None, |job| {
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
                assert_eq!(
                    output_tree(&rows, None, |_| panic!("metered caller")),
                    serial
                );
                Ok::<_, norito::Error>(())
            },
        )
        .unwrap();
        rows[5] = ExecutionOutputV1::network_output_limit_rejection(5);
        let tree = output_tree(&rows, None, |_| panic!("mixed rows"));
        assert_eq!(
            tree,
            rows.iter()
                .map(payload::output_leaf_hash)
                .collect::<MerkleTree<_>>()
        );
    }

    /// Only pooled, non-genesis proposals of at least 256 signed transactions
    /// without a lane merge keep computations between the static checks.
    #[test]
    fn static_computations_exclude_every_other_proposal_shape() {
        use crate::transaction::signed::SealedTransactionReveal;
        let keeps = |block: &mut SignedBlock, pooled| {
            let owner = OutputProposal::for_validation(block, pooled);
            owner.commitments().reusable()
        };
        let mut block = output_test_support::proposal(256);
        assert!(keeps(&mut block, true));
        assert!(!keeps(&mut block, false));
        assert!(!OutputProposal::new(&mut block).commitments().reusable());

        let mut genesis = block.clone();
        genesis.payload.header = crate::block::BlockHeader::new(
            std::num::NonZeroU64::new(1).unwrap(),
            None,
            None,
            1_000,
            0,
        );
        assert!(!keeps(&mut genesis, true));

        let mut merged = block.clone();
        let mut context = crate::block::BlockExecutionContextBundle::new(Vec::new());
        context.lane_merge = Some(crate::sumeragi_lanes::SumeragiLaneMergeSection {
            merges: Vec::new(),
            time_floor_ms: 0,
            merged_count: 0,
        });
        merged.payload.execution_context = Some(context);
        assert!(!keeps(&mut merged, true));

        let mut revealed = block.clone();
        let last = revealed.payload.external_entrypoints.last_mut().unwrap();
        let TransactionEntrypoint::External(signed) = last.clone() else {
            unreachable!()
        };
        *last = TransactionEntrypoint::SealedReveal(SealedTransactionReveal::new(
            Hash::new(b"sealed tail"),
            signed,
            [7; 32],
        ));
        assert!(!keeps(&mut revealed, true));

        block.payload.external_entrypoints.pop();
        assert!(!keeps(&mut block, true));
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
