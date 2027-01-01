//! Mandatory original completed source and charged D7 material before result authentication.
//!
//! The sole caller owns the actual completed execution-source capsule. This local
//! owner supplies the mandatory ordinary-witness commitment; it grants no finality.

use super::*;
mod witness;
use crate::execution_attempt::ExecutionAttemptError;
use iroha_allocation::{AllocationBudget, ChargedShared, PrepaidBufferError, PrepaidSharedError};
use iroha_data_model::fastpq::{
    FastpqOrdinarySourceStatementLeafV1, FastpqOrdinarySourceStatementManifestV1,
    FastpqSourceEffectCoverageV1, FastpqSourceStatementContextV1,
    build_fastpq_ordinary_source_statement_manifest_scheduled_v1,
    build_fastpq_ordinary_source_statement_manifest_v1,
};
use std::{alloc::Layout, io, sync::Arc};
pub use witness::{AdmittedQuantityArchive, CapturedExecWitness, CapturedQuantityEntry};

type SourceResult<T> = Result<T, ExecutionAttemptError<String>>;
fn owner(message: &str) -> ExecutionAttemptError<String> {
    ExecutionAttemptError::Rejected(message.to_owned())
}
fn overflow() -> ExecutionAttemptError<String> {
    ExecutionAttemptError::Deferred(AllocationRefusal::DemandOverflow.into())
}
fn buffer(error: PrepaidBufferError) -> ExecutionAttemptError<String> {
    match error {
        PrepaidBufferError::Allocation(ChargedBufferError::Admission(refusal)) => {
            ExecutionAttemptError::Deferred(refusal.into())
        }
        PrepaidBufferError::Allocation(ChargedBufferError::Allocator { .. }) => {
            ExecutionAttemptError::Deferred(
                ivm::error::ExecutionDeferral::AllocationUnavailable.into(),
            )
        }
        PrepaidBufferError::Reservation(_) => {
            owner("mandatory source lost its exact prepaid backing")
        }
    }
}

/// Immutable original complete source, retaining every new allocation's original charge.
/// Sharing this owner never clones the tape, leaf backing or encoded manifest.
pub(super) struct FinalizedQuantitySource {
    inventory: Arc<FastpqSourceInventoryV1>,
    frozen: Arc<crate::fastpq::FastpqBlockStartSourceContext>,
    creation_time_ms: u64,
    applied_world_transactions: u64,
    balance_observation: (bool, u64),
    supply_observation: (bool, u64),
    leaves: ChargedBuffer<FastpqOrdinarySourceStatementLeafV1>,
    manifest: FastpqOrdinarySourceStatementManifestV1,
    manifest_bytes: ChargedBuffer<u8>,
    /// Preserve the exact shared allocation layout and refusal boundary formerly
    /// occupied by a duplicate root. Only the permission seal owns the root.
    _reserved: [u8; 32],
    permission_seal: crate::fastpq::permission_context::PermissionContextSeal,
    /// The original finite execution pool; sharing this handle creates no capacity.
    pool: AllocationBudget,
}

impl QuantityCommitmentJournal {
    /// Every context in this exact dense inventory was successfully encoded
    /// by `leaf` before its manifest was sealed. This says nothing about a
    /// tape or its chain. The census must independently rebuild both.
    pub(in crate::state::fastpq_quantity_capture) fn encoded_all_contexts(
        &self,
        source: FastpqSourceStatementContextV1,
        inputs: &[FastpqSourceExecutionEntryV1],
    ) -> bool {
        !self.invalid
            && self.unsupported.is_none()
            && self.sealed.as_ref().is_some_and(|sealed| {
                sealed.inventory.source() == source
                    && std::ptr::eq(sealed.inventory.entries(), inputs)
                    && sealed.leaves.as_slice().len() == inputs.len()
            })
    }
}

struct FixedWriter<'a>(&'a mut ChargedBuffer<u8>);
impl io::Write for FixedWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.0.capacity() - self.0.as_slice().len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        for byte in bytes {
            self.0.push_reserved(*byte);
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Only immutable, original source data crosses onto the pipeline pool.
struct StatementProjection<'a> {
    journal: &'a QuantityCommitmentJournal,
    source: FastpqSourceStatementContextV1,
    entries: &'a [FastpqSourceExecutionEntryV1],
    slot: u64,
    permission_root: [u8; 32],
    tx_set_hash: [u8; 32],
    /// Model a deterministic producer mistake, including on pool workers.
    #[cfg(test)]
    substitute_digest: Option<(u32, [u8; 32])>,
}

impl StatementProjection<'_> {
    // Both passes synchronously join the pool. Underfilled proposals can
    // finish a short serial pass before a busy worker is even scheduled.
    const PARALLEL_ROWS: usize = 16_384;

    fn leaf(
        &self,
        original: &FastpqExecutionEffectCommitmentV1,
        statement_index: u32,
        entry_index: u32,
    ) -> Result<FastpqOrdinarySourceStatementLeafV1, norito::Error> {
        let entry = original.context().entry;
        let effects_digest = original.digest()?.into();
        #[cfg(test)]
        let effects_digest = self
            .substitute_digest
            .filter(|(index, _)| *index == statement_index)
            .map_or(effects_digest, |(_, wrong)| wrong);
        Ok(FastpqOrdinarySourceStatementLeafV1 {
            source: self.source,
            statement_index,
            entry_index,
            effect_count: original.count(),
            entry_hash: entry.entry_hash,
            execution_kind: entry.execution_kind,
            route: entry.route,
            dataspace_id: entry.dataspace_id,
            effects_digest,
            slot: self.slot,
            perm_root: self.permission_root,
            tx_set_hash: self.tx_set_hash,
        })
    }

    /// A dense inventory has exactly one nonempty journal row at each source
    /// position. This makes the two indices equal without a parallel prefix sum.
    fn dense_original(&self, index: usize) -> Option<&FastpqExecutionEffectCommitmentV1> {
        let entry = self.entries[index];
        let original = self.journal.get(&entry.entry_hash)?;
        if original.count() == 0
            || original.context()
                != &(FastpqExecutionEffectContextV1 {
                    source: self.source,
                    entry,
                })
        {
            return None;
        }
        Some(original)
    }

    /// Produce one leaf after establishing its dense position and original context.
    fn dense_leaf(&self, index: usize) -> Option<FastpqOrdinarySourceStatementLeafV1> {
        let original = self.dense_original(index)?;
        let index = u32::try_from(index).ok()?;
        self.leaf(original, index, index).ok()
    }

    fn dense_pool<'a>(
        &self,
        count: usize,
        pool: Option<&'a rayon::ThreadPool>,
    ) -> Option<&'a rayon::ThreadPool> {
        pool.filter(|pool| {
            count >= Self::PARALLEL_ROWS
                && count == self.entries.len()
                && count == self.journal.entry_count()
                && pool.current_num_threads() > 1
                && norito::core::unmetered_encode_root()
        })
    }

    /// The caller already checked every source context and prepaid exactly
    /// the nonempty leaf count. A worker refusal leaves no partial projection.
    fn prepare_leaves(
        &self,
        leaves: &mut ChargedBuffer<FastpqOrdinarySourceStatementLeafV1>,
        pool: Option<&rayon::ThreadPool>,
    ) -> SourceResult<()> {
        use rayon::prelude::*;
        if let Some(pool) = self.dense_pool(leaves.capacity(), pool)
            && let Some(first) = self.dense_leaf(0)
        {
            // Populate the existing charged slots without a second result vector.
            for _ in self.entries {
                leaves.push_reserved(first);
            }
            let tail = &mut leaves.as_mut_slice()[1..];
            if pool.install(|| {
                tail.par_iter_mut()
                    .enumerate()
                    .with_min_len(64)
                    .all(|(offset, slot)| {
                        if !norito::core::unmetered_encode_root() {
                            return false;
                        }
                        let Some(leaf) = self.dense_leaf(offset + 1) else {
                            return false;
                        };
                        *slot = leaf;
                        true
                    })
            }) {
                return Ok(());
            }
            leaves.truncate(0);
        }
        for (entry_index, entry) in self.entries.iter().enumerate() {
            let Some(original) = self
                .journal
                .get(&entry.entry_hash)
                .filter(|value| value.count() != 0)
            else {
                continue;
            };
            let leaf = self
                .leaf(
                    original,
                    u32::try_from(leaves.as_slice().len()).map_err(|_| overflow())?,
                    u32::try_from(entry_index).map_err(|_| overflow())?,
                )
                .map_err(|_| {
                    owner("mandatory ordered quantity source digest failed canonical encoding")
                })?;
            leaves.push_reserved(leaf);
        }
        Ok(())
    }

    fn manifest(
        &self,
        leaves: &[FastpqOrdinarySourceStatementLeafV1],
        source_count: u32,
        workers: Option<&rayon::ThreadPool>,
    ) -> Option<FastpqOrdinarySourceStatementManifestV1> {
        let Some(pool) = workers.filter(|pool| pool.current_num_threads() > 1) else {
            return build_fastpq_ordinary_source_statement_manifest_v1(
                self.source,
                self.entries,
                leaves,
                source_count,
                source_count,
            );
        };
        build_fastpq_ordinary_source_statement_manifest_scheduled_v1(
            self.source,
            self.entries,
            leaves,
            source_count,
            source_count,
            |left, right| {
                if pool.current_thread_index().is_some() {
                    rayon::join(left, right);
                } else {
                    // Keep the ordered entry digest on State while a scoped
                    // worker builds the root. Every nested split stays in this pool.
                    pool.in_place_scope(|scope| {
                        scope.spawn(move |_| right());
                        left();
                    });
                }
            },
        )
    }

    /// Check the retained fields directly against the independently located journal
    /// row and source inputs. Never ask the leaf producer for an expected leaf.
    /// Digest encoding precedes even a missing-leaf error in the ordered pass.
    fn matches_original(
        &self,
        original: &FastpqExecutionEffectCommitmentV1,
        expected_statement: u32,
        expected_entry: u32,
        retained: Option<&FastpqOrdinarySourceStatementLeafV1>,
    ) -> Result<bool, norito::Error> {
        let digest = original.digest()?;
        let Some(FastpqOrdinarySourceStatementLeafV1 {
            source,
            statement_index,
            entry_index,
            effect_count,
            entry_hash,
            execution_kind,
            route,
            dataspace_id,
            effects_digest,
            slot,
            perm_root,
            tx_set_hash,
        }) = retained
        else {
            return Ok(false);
        };
        let context = original.context();
        Ok(effects_digest == digest.as_ref()
            && *source == context.source
            && *statement_index == expected_statement
            && *entry_index == expected_entry
            && *effect_count == original.count()
            && *entry_hash == context.entry.entry_hash
            && *execution_kind == context.entry.execution_kind
            && *route == context.entry.route
            && *dataspace_id == context.entry.dataspace_id
            && *slot == self.slot
            && *perm_root == self.permission_root
            && *tx_set_hash == self.tx_set_hash)
    }

    /// Verify dense or sparse coverage without reconstructing any retained leaf.
    fn verify_leaves(
        &self,
        leaves: &[FastpqOrdinarySourceStatementLeafV1],
        pool: Option<&rayon::ThreadPool>,
    ) -> Result<(), String> {
        use rayon::prelude::*;
        if let Some(pool) = self.dense_pool(leaves.len(), pool)
            && pool.install(|| {
                leaves
                    .par_iter()
                    .enumerate()
                    .with_min_len(64)
                    .all(|(index, leaf)| {
                        if !norito::core::unmetered_encode_root() {
                            return false;
                        }
                        let Some(original) = self.dense_original(index) else {
                            return false;
                        };
                        let Ok(index) = u32::try_from(index) else {
                            return false;
                        };
                        self.matches_original(original, index, index, Some(leaf))
                            .unwrap_or(false)
                    })
            })
        {
            return Ok(());
        }
        // Missing or explicit empty rows can separate entry and statement
        // indices. Replay any failed parallel check here for first-error order.
        let mut present = 0usize;
        let mut statement_index = 0usize;
        for (entry_index, entry) in self.entries.iter().enumerate() {
            let Some(original) = self.journal.get(&entry.entry_hash) else {
                continue;
            };
            present = present
                .checked_add(1)
                .ok_or("retained source count changed")?;
            if original.context()
                != &(FastpqExecutionEffectContextV1 {
                    source: self.source,
                    entry: *entry,
                })
            {
                return Err("mandatory finalized source context changed".into());
            }
            if original.count() == 0 {
                continue;
            }
            let matches = self
                .matches_original(
                    original,
                    u32::try_from(statement_index).map_err(|_| "retained source index changed")?,
                    u32::try_from(entry_index).map_err(|_| "retained source index changed")?,
                    leaves.get(statement_index),
                )
                .map_err(|_| "mandatory source digest encoding changed".to_owned())?;
            if !matches {
                return Err("mandatory finalized original effect commitment changed".into());
            }
            statement_index = statement_index
                .checked_add(1)
                .ok_or("retained source count changed")?;
        }
        if present != self.journal.entry_count() || statement_index != leaves.len() {
            return Err("mandatory finalized source census changed".into());
        }
        Ok(())
    }
}

impl FinalizedQuantitySource {
    fn prepare(block: &StateBlock<'_>) -> SourceResult<ChargedShared<Self>> {
        let journal = &block.fastpq_quantity_candidate.commitments;
        if journal.invalid || journal.sealed.is_some() {
            return Err(owner(
                "mandatory quantity source lost its original open journal",
            ));
        }
        let inventory = block
            .verified_fastpq_source_inventory_for_capture()
            .map_err(ExecutionAttemptError::Rejected)?;
        let frozen = block
            .fastpq_source_context
            .as_ref()
            .ok_or_else(|| owner("mandatory source has no original block-start custody"))?;
        // Mandatory consensus projection is bounded by the canonical source's u32
        // representability. Optional proof-profile limits cannot change these bytes.
        let source_count = u32::try_from(inventory.entries().len()).map_err(|_| overflow())?;
        let mut present = 0usize;
        let mut count = 0usize;
        for entry in inventory.entries() {
            if let Some(commitment) = journal.get(&entry.entry_hash) {
                present = present.checked_add(1).ok_or_else(overflow)?;
                if commitment.context()
                    != &(FastpqExecutionEffectContextV1 {
                        source: inventory.source(),
                        entry: *entry,
                    })
                {
                    return Err(owner(
                        "original quantity context differs from its complete executed entry",
                    ));
                }
                if commitment.count() != 0 {
                    count = count.checked_add(1).ok_or_else(overflow)?;
                }
            }
        }
        if present != journal.entry_count() {
            return Err(owner(
                "complete executed census omitted an original quantity source",
            ));
        }
        let leaf_layout =
            Layout::array::<FastpqOrdinarySourceStatementLeafV1>(count).map_err(|_| overflow())?;
        let role_layout = crate::fastpq::permission_context::permission_table_backing_layout(
            block.world.roles.iter(),
        )
        .map_err(|_| overflow())?;
        let value_capacity =
            iroha_data_model::fastpq::FASTPQ_SOURCE_STATEMENT_MANIFEST_MAX_BYTES_V1;
        let value_layout = Layout::array::<u8>(value_capacity).map_err(|_| overflow())?;
        let shared_layout = ChargedShared::<Self>::allocation_layout();
        let demand = leaf_layout
            .size()
            .checked_add(role_layout.size())
            .and_then(|v| v.checked_add(value_layout.size()))
            .and_then(|v| v.checked_add(shared_layout.size()))
            .ok_or_else(overflow)?;
        let pool = block.pipeline_ivm_prepared_cache.execution_budget();
        let mut reservation = pool
            .try_reserve_bytes(demand)
            .map_err(|refusal| ExecutionAttemptError::Deferred(refusal.into()))?;
        let shared =
            ChargedShared::reserve_from(&mut reservation).map_err(|error| match error {
                PrepaidSharedError::Reservation(_) => {
                    owner("mandatory source lost its exact shared-shell reservation")
                }
                PrepaidSharedError::Allocator { .. } => ExecutionAttemptError::Deferred(
                    ivm::error::ExecutionDeferral::AllocationUnavailable.into(),
                ),
            })?;
        let mut leaves =
            ChargedBuffer::from_reservation(count, &mut reservation).map_err(buffer)?;
        let mut manifest_bytes =
            ChargedBuffer::from_reservation(value_capacity, &mut reservation).map_err(buffer)?;
        let permission_seal = crate::fastpq::permission_context::prepaid_permission_table_seal(
            || block.world.roles.iter(),
            &mut reservation,
        )
        .map_err(|error| match error {
            crate::fastpq::permission_context::PermissionContextError::Capacity => {
                ExecutionAttemptError::Deferred(
                    ivm::error::ExecutionDeferral::AllocationUnavailable.into(),
                )
            }
            crate::fastpq::permission_context::PermissionContextError::Encoding => {
                owner("mandatory permission context failed canonical encoding")
            }
        })?;
        if reservation.remaining_bytes() != 0 {
            return Err(owner("mandatory source left unaccounted prepaid backing"));
        }
        let creation_time_ms = block._curr_block.creation_time_ms;
        let workers = block.state_ref.pipeline_parallelism().pool();
        let projection = StatementProjection {
            journal,
            source: inventory.source(),
            entries: inventory.entries(),
            slot: creation_time_ms.saturating_mul(1_000_000),
            permission_root: permission_seal.root(),
            tx_set_hash: inventory.tx_set_hash(),
            #[cfg(test)]
            substitute_digest: None,
        };
        #[cfg(test)]
        let projection = tests::apply_producer_fault(projection);
        projection.prepare_leaves(&mut leaves, workers.as_deref())?;
        let mut manifest = projection
            .manifest(leaves.as_slice(), source_count, workers.as_deref())
            .ok_or_else(|| {
                owner(
                    "mandatory quantity source manifest differs from the complete original census",
                )
            })?;
        manifest.coverage = if journal.unsupported.is_some() {
            FastpqSourceEffectCoverageV1::Unsupported
        } else {
            FastpqSourceEffectCoverageV1::Complete
        };
        norito::core::write_canonical_to_writer(&manifest, &mut FixedWriter(&mut manifest_bytes))
            .map_err(|_| owner("mandatory source manifest failed exact bounded canonical encoding"))?;
        Ok(shared.initialize(Self {
            inventory,
            frozen: Arc::clone(frozen),
            creation_time_ms,
            applied_world_transactions: block.fastpq_quantity_candidate.applied_world_transactions,
            balance_observation: block.world.assets.write_observation(),
            supply_observation: block.world.asset_definitions.write_observation(),
            leaves,
            manifest,
            manifest_bytes,
            _reserved: [0; 32],
            permission_seal,
            pool: pool.clone(),
        }))
    }

    fn verify_current(&self, block: &StateBlock<'_>) -> Result<(), String> {
        let current = block.verified_fastpq_source_inventory_for_capture()?;
        let journal = &block.fastpq_quantity_candidate.commitments;
        let pool = block.pipeline_ivm_prepared_cache.execution_budget();
        if !Arc::ptr_eq(&self.inventory, &current)
            || block
                .fastpq_source_context
                .as_ref()
                .is_none_or(|current| !Arc::ptr_eq(&self.frozen, current))
            || self.creation_time_ms != block._curr_block.creation_time_ms
            || self.applied_world_transactions
                != block.fastpq_quantity_candidate.applied_world_transactions
            || self.balance_observation != block.world.assets.write_observation()
            || self.supply_observation != block.world.asset_definitions.write_observation()
            || journal.invalid
            || journal.sealed.as_ref().is_none_or(|retained| {
                !std::ptr::eq(self, &raw const **retained)
                    || !retained.belongs_to(pool)
                    || !retained.belongs_to(&self.pool)
            })
            || !self.leaves.belongs_to(&self.pool)
            || !self.manifest_bytes.belongs_to(&self.pool)
            || !self.leaves.belongs_to(pool)
            || !self.manifest_bytes.belongs_to(pool)
            || self.manifest.coverage
                != if journal.unsupported.is_some() {
                    FastpqSourceEffectCoverageV1::Unsupported
                } else {
                    FastpqSourceEffectCoverageV1::Complete
                }
        {
            return Err(
                "mandatory finalized quantity source lost original custody or context".into(),
            );
        }
        if !self
            .permission_seal
            .matches(block.world.roles.iter())
            .map_err(|_| "mandatory source permission context encoding changed".to_owned())?
        {
            return Err("mandatory finalized permission table changed".into());
        }
        StatementProjection {
            journal,
            source: self.inventory.source(),
            entries: self.inventory.entries(),
            slot: self.creation_time_ms.saturating_mul(1_000_000),
            permission_root: self.permission_seal.root(),
            tx_set_hash: self.inventory.tx_set_hash(),
            #[cfg(test)]
            substitute_digest: None,
        }
        .verify_leaves(
            self.leaves.as_slice(),
            block.state_ref.pipeline_parallelism().pool().as_deref(),
        )
    }
}

impl StateBlock<'_> {
    /// Sole completed-source producer join, before optional archive capture or result sealing.
    pub(in crate::state) fn retain_finalized_quantity_source(&mut self) -> SourceResult<()> {
        self.observe_quantity_block_journals();
        let prepared = FinalizedQuantitySource::prepare(self)?;
        self.fastpq_quantity_candidate.commitments.sealed = Some(prepared);
        Ok(())
    }

    /// Test-only read of genuine completed source leaves; no raw source constructor.
    #[cfg(test)]
    pub(in crate::state) fn finalized_quantity_source_for_test(
        &self,
    ) -> SourceResult<(
        FastpqOrdinarySourceStatementManifestV1,
        &[FastpqOrdinarySourceStatementLeafV1],
        &[u8],
    )> {
        let retained = self
            .fastpq_quantity_candidate
            .commitments
            .sealed
            .as_ref()
            .ok_or_else(|| owner("original completed quantity source missing"))?;
        retained.verify_current(self)?;
        Ok((
            retained.manifest,
            retained.leaves.as_slice(),
            retained.manifest_bytes.as_slice(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::HashOf;
    use iroha_data_model::{
        NetworkId,
        fastpq::{
            FastpqExecutionAssetRefV1, FastpqExecutionEffectKindRefV1, FastpqSourceExecutionKindV1,
            FastpqSourceRouteV1,
        },
        nexus::AxtAssetIncarnationV1,
    };
    use iroha_model_base::{domain::DomainId, topology::DataSpaceId};

    /// A mistake in the original projection, before the manifest is encoded.
    #[derive(Clone, Copy)]
    enum ProducerFault {
        /// Supply a canonical but unrelated effect digest.
        Digest([u8; 32]),
        /// Change the root projected into the leaves, keeping the seal intact.
        Permission,
    }

    thread_local! {
        /// Consumed synchronously while constructing the next projection.
        static FAULT: std::cell::Cell<Option<ProducerFault>> = const { std::cell::Cell::new(None) };
    }

    /// Pass the substitution to the actual producer, including its workers.
    pub(super) fn apply_producer_fault(
        mut projection: StatementProjection<'_>,
    ) -> StatementProjection<'_> {
        match FAULT.take() {
            Some(ProducerFault::Digest(bytes)) => projection.substitute_digest = Some((0, bytes)),
            Some(ProducerFault::Permission) => projection.permission_root[0] ^= 1,
            None => {}
        }
        projection
    }

    /// The real witness join must verify a sealed leaf even when its manifest,
    /// canonical bytes and frozen archive all came through ordinary production.
    #[test]
    fn witness_join_rejects_a_fault_in_the_original_projection() {
        use crate::state::fastpq_source_inventory::native_capture_fixture::{
            seal_native_source, with_native_capture_source,
        };

        let other = Hash::new(b"unrelated effect digest").into();
        for fault in [
            None,
            Some(ProducerFault::Digest(other)),
            Some(ProducerFault::Permission),
        ] {
            with_native_capture_source(true, |_, mut block, _recording, mut proposal, _| {
                FAULT.set(fault);
                seal_native_source(&mut block, &mut proposal).unwrap();
                assert!(FAULT.get().is_none());
                let journal = &block.fastpq_quantity_candidate.commitments;
                let sealed = journal.sealed.as_ref().unwrap();
                let [leaf] = sealed.leaves.as_slice() else {
                    panic!("one transfer leaf expected")
                };
                let original = journal.get(&leaf.entry_hash).unwrap();
                let digest: [u8; 32] = original.digest().unwrap().into();
                assert_eq!(
                    leaf.effects_digest != digest,
                    matches!(fault, Some(ProducerFault::Digest(_)))
                );
                assert_eq!(
                    leaf.perm_root != sealed.permission_seal.root(),
                    matches!(fault, Some(ProducerFault::Permission))
                );
                let wire = crate::exec_witness::drain_exec_witness();
                let result = block.retain_quantity_source_witness(wire);
                if fault.is_some() {
                    assert!(matches!(
                        result,
                        Err(ExecutionAttemptError::Rejected(message))
                            if message == "mandatory finalized original effect commitment changed"
                    ));
                } else {
                    result.unwrap().verify_current(&block).unwrap();
                }
            });
        }
    }

    #[test]
    fn parallel_statement_projection_matches_serial_order_credit_and_refusals() {
        let source = FastpqSourceStatementContextV1 {
            network_id: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
                b"genesis",
            ))),
            height: 2,
        };
        let entries: Vec<_> = (0_u64..16_387)
            .map(|i| FastpqSourceExecutionEntryV1 {
                entry_hash: Hash::new(i.to_le_bytes()),
                execution_kind: FastpqSourceExecutionKindV1::ExecutionCall,
                route: FastpqSourceRouteV1::Unrouted,
                dataspace_id: DataSpaceId::new(i),
            })
            .collect();
        let definition = AssetDefinitionId::derive_from_components(
            DomainId::try_new("quantity-source", "universal").unwrap(),
            "units".parse().unwrap(),
        );
        let budget = AllocationBudget::new(
            entries.len()
                * (size_of::<(Hash, Entry)>() + size_of::<FastpqOrdinarySourceStatementLeafV1>()),
        );
        let mut journal = QuantityCommitmentJournal::default();
        journal
            .entries
            .grow(QuantityArchiveMap::reserve(entries.len(), &budget).unwrap());
        for &entry in &entries {
            let mut commitment =
                FastpqExecutionEffectCommitmentV1::new(FastpqExecutionEffectContextV1 {
                    source,
                    entry,
                });
            commitment
                .append(FastpqExecutionEffectRefV1 {
                    ordinal: 0,
                    authority_digest: Hash::new(b"authority"),
                    authorization_context: Hash::new(b"context"),
                    kind: FastpqExecutionEffectKindRefV1::Retire(FastpqExecutionAssetRefV1 {
                        definition: &definition,
                        incarnation: AxtAssetIncarnationV1::try_from_bytes(entry.entry_hash.into())
                            .unwrap(),
                    }),
                })
                .unwrap();
            journal.entries.insert_reserved(
                entry.entry_hash,
                Entry {
                    commitment,
                    baseline: None,
                },
            );
        }
        let projection = StatementProjection {
            source,
            journal: &journal,
            entries: &entries,
            slot: 7,
            permission_root: [3; 32],
            tx_set_hash: [5; 32],
            substitute_digest: None,
        };
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(3)
            .build()
            .unwrap();
        let mut leaves = ChargedBuffer::new(entries.len(), &budget).unwrap();
        let reserved = budget.reserved_bytes();
        assert!(projection.dense_pool(entries.len(), Some(&pool)).is_some());
        let narrowed = StatementProjection {
            entries: &entries[..StatementProjection::PARALLEL_ROWS - 1],
            ..projection
        };
        assert!(
            narrowed
                .dense_pool(narrowed.entries.len(), Some(&pool))
                .is_none()
        );
        assert!(
            projection
                .dense_pool(entries.len() - 1, Some(&pool))
                .is_none()
        );
        projection.prepare_leaves(&mut leaves, None).unwrap();
        let expected = leaves.as_slice().to_vec();
        leaves.truncate(0);
        projection.prepare_leaves(&mut leaves, Some(&pool)).unwrap();
        assert_eq!(leaves.as_slice(), expected);
        projection.verify_leaves(&expected, Some(&pool)).unwrap();
        for (index, leaf) in expected.iter().enumerate() {
            assert_eq!(leaf.entry_hash, entries[index].entry_hash);
            assert_eq!(leaf.entry_index, leaf.statement_index);
            assert_eq!(usize::try_from(leaf.statement_index).unwrap(), index);
            assert_eq!(
                leaf.effects_digest,
                <[u8; 32]>::from(journal.get(&leaf.entry_hash).unwrap().digest().unwrap())
            );
        }

        let count = u32::try_from(entries.len()).unwrap();
        let serial_manifest = projection.manifest(&expected, count, None).unwrap();
        assert_eq!(
            projection.manifest(leaves.as_slice(), count, Some(&pool)),
            Some(serial_manifest)
        );
        assert_eq!(budget.reserved_bytes(), reserved);

        // A conflicting context and a mismatching digest in different chunks
        // must report the earliest source error independent of worker scheduling.
        leaves.as_mut_slice()[129].effects_digest[0] ^= 1;
        let mut changed = entries.clone();
        changed[376].dataspace_id = DataSpaceId::new(0);
        let stale = StatementProjection {
            entries: &changed,
            ..projection
        };
        let serial = stale.verify_leaves(leaves.as_slice(), None).unwrap_err();
        assert_eq!(
            serial,
            "mandatory finalized original effect commitment changed"
        );
        assert_eq!(
            stale
                .verify_leaves(leaves.as_slice(), Some(&pool))
                .unwrap_err(),
            serial
        );
        assert_eq!(
            stale.verify_leaves(&expected, Some(&pool)).unwrap_err(),
            "mandatory finalized source context changed"
        );

        // Produce a wrong, canonically marked digest on a worker before building
        // the manifest. Keep the very same faulty producer for both verifiers.
        // Reconstructing the expected leaf through it would accept the mistake.
        let faulty = StatementProjection {
            substitute_digest: Some((129, expected[0].effects_digest)),
            ..projection
        };
        leaves.truncate(0);
        faulty.prepare_leaves(&mut leaves, Some(&pool)).unwrap();
        let wrong = &leaves.as_slice()[129];
        assert_eq!(wrong.effects_digest, expected[0].effects_digest);
        assert_ne!(wrong.effects_digest, expected[129].effects_digest);
        assert_eq!(faulty.dense_leaf(129).as_ref(), Some(wrong));
        let committed = faulty.manifest(leaves.as_slice(), count, None).unwrap();
        assert_ne!(committed.statement_root, serial_manifest.statement_root);
        for workers in [None, Some(&pool)] {
            assert_eq!(
                faulty
                    .verify_leaves(leaves.as_slice(), workers)
                    .unwrap_err(),
                "mandatory finalized original effect commitment changed"
            );
            faulty.verify_leaves(&expected, workers).unwrap();
        }
        assert_eq!(budget.reserved_bytes(), reserved);

        // Even a missing first leaf cannot preempt the original digest refusal.
        let limits = norito::core::EncodeWorkLimits {
            max_frame_bytes: usize::MAX,
            max_byte_visits: usize::MAX,
            max_operations: 0,
            max_depth: 256,
        };
        let refusal = norito::core::with_bounded_encode_work(limits, || {
            assert_eq!(
                projection.verify_leaves(&[], Some(&pool)).unwrap_err(),
                "mandatory source digest encoding changed"
            );
            Ok(())
        });
        assert!(matches!(
            refusal,
            Err(norito::core::BoundedEncodeWorkError::Refused(
                norito::core::EncodeWorkRefusal::Operations
            ))
        ));
        assert_eq!(budget.reserved_bytes(), reserved);

        let metered = || {
            assert!(projection.dense_pool(entries.len(), Some(&pool)).is_none());
            leaves.truncate(0);
            projection.prepare_leaves(&mut leaves, Some(&pool)).unwrap();
            assert_eq!(leaves.as_slice(), expected);
            projection.verify_leaves(&expected, Some(&pool)).unwrap();
        };
        norito::core::with_decode_limits_scope(norito::canonical_decode_limits(1 << 20), metered);
        {
            let _nested = norito::core::EncodeValueDepthGuard::enter().unwrap();
            assert!(projection.dense_pool(entries.len(), Some(&pool)).is_none());
        }
        assert_eq!(budget.reserved_bytes(), reserved);
        // An explicit empty row splits the two indices. It still counts toward
        // the journal census, even though it does not produce a statement.
        let entry = entries[75];
        journal.entries.insert_reserved(
            entry.entry_hash,
            Entry {
                commitment: FastpqExecutionEffectCommitmentV1::new(
                    FastpqExecutionEffectContextV1 { source, entry },
                ),
                baseline: None,
            },
        );
        let sparse = StatementProjection {
            source,
            journal: &journal,
            entries: &entries,
            slot: 7,
            permission_root: [3; 32],
            tx_set_hash: [5; 32],
            substitute_digest: None,
        };
        leaves.truncate(0);
        sparse.prepare_leaves(&mut leaves, Some(&pool)).unwrap();
        assert_eq!(leaves.as_slice().len(), entries.len() - 1);
        assert_eq!(leaves.as_slice()[75].entry_index, 76);
        assert_eq!(leaves.as_slice()[75].statement_index, 75);
        sparse
            .verify_leaves(leaves.as_slice(), Some(&pool))
            .unwrap();
        let serial_manifest = sparse.manifest(leaves.as_slice(), count, None).unwrap();
        assert_eq!(
            sparse.manifest(leaves.as_slice(), count, Some(&pool)),
            Some(serial_manifest)
        );
        assert_eq!(budget.reserved_bytes(), reserved);
        drop((leaves, journal));
        assert_eq!(budget.reserved_bytes(), 0);
    }
}
