//! One exclusive borrow from proposal validation through result installation.
use super::*;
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
    prepared: Option<PreparedProposal<'block>>,
    #[cfg(test)]
    traversals: Cell<usize>,
}

impl<'block> OutputProposal<'block> {
    /// Begin an exclusive borrow, without moving the first validation point.
    pub fn new(block: &'block mut SignedBlock) -> Self {
        Self {
            block,
            verified: Cell::new(false),
            prepared: None,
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
}

pub(super) fn output_tree(
    outputs: &[ExecutionOutputV1],
    mut staging: Option<&mut output_staging::Rows<'_>>,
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
                let rows = staging
                    .as_deref_mut()
                    .and_then(|staging| staging.start(outputs));
                built = MerkleTree::try_from_indexed_leaves(outputs.len(), |index| {
                    eligible().then(|| {
                        rows.and_then(|rows| rows.capture(index))
                            .unwrap_or_else(|| payload::output_leaf_hash(&outputs[index]))
                    })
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

    fn signed_transfer(amount: u64) -> TransactionEntrypoint {
        use crate::{
            AccountId, AssetId,
            asset::AssetDefinitionId,
            isi::Transfer,
            transaction::{FeePaymentIntent, TransactionBuilder},
        };
        use iroha_crypto::{Algorithm, HashOf, KeyPair};
        use iroha_model_base::domain::DomainId;

        let key = KeyPair::from_seed(vec![47; 32], Algorithm::Ed25519);
        let authority = AccountId::new(key.public_key().clone());
        let recipient = KeyPair::from_seed(vec![22; 32], Algorithm::Ed25519);
        let network = crate::NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
            Hash::new(b"ordered digest proposal"),
        ));
        let asset = AssetDefinitionId::derive_from_components(
            DomainId::try_new("axt", "universal").unwrap(),
            "rose".parse().unwrap(),
        );
        let transfer = Transfer::asset_quantity(
            AssetId::of(asset, authority.clone()),
            amount,
            AccountId::new(recipient.public_key().clone()),
        );
        let signed = TransactionBuilder::new(
            network,
            authority,
            FeePaymentIntent::authority(Vec::new(), None),
        )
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
