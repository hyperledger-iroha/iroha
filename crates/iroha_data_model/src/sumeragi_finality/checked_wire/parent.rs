//! A native parent commonly recurs as the next height's predecessor. Keep
//! its strict decoder's input, never a receipt, a storage handle or State
//! credit. Reuse also requires a live graph that exactly encodes that input.

use super::*;
use crate::{
    asset::instructions::TransferAsset,
    block::payload::simple_network_success,
    isi::{InstructionRegistry, installed_instruction_registry, transfer::TransferBox},
    transaction::{Executable, TransactionEntrypoint},
};
use iroha_allocation::AllocationBudget;
use std::sync::{Arc, Mutex, OnceLock, Weak};

/// Optional exact-frame witnesses for two consecutive native parent heights.
///
/// Each access still requires a complete fresh source read, the original
/// allocation pool and independent receipt and finality verification. Neither
/// a header hash nor a successful decode in another mode authorizes reuse.
#[derive(Default)]
pub struct ParentWireCache([Mutex<Option<Witness>>; 2]);

impl std::fmt::Debug for ParentWireCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParentWireCache").finish_non_exhaustive()
    }
}

struct Witness {
    wire: ChargedBuffer<u8>,
    registry: Registry,
    identities: Identities,
    ordinary: bool,
    prepared: bool,
}

// Each registry installation publishes a fresh Arc. A weak reference prevents
// address recycling while allowing the old registry itself to retire.
pub(super) struct Registry(Option<Weak<InstructionRegistry>>);

impl Registry {
    pub(super) fn capture() -> Self {
        Self(
            installed_instruction_registry()
                .as_ref()
                .map(Arc::downgrade),
        )
    }

    fn same_installation(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(previous), Some(current)) => previous.ptr_eq(current),
            (None, None) => true,
            _ => false,
        }
    }

    fn current(&self) -> bool {
        self.same_installation(&Self::capture())
    }
}

fn eligible(block: &SignedBlock, len: usize) -> bool {
    core::unmetered_encode_root()
        && core::effective_decode_flags().is_none()
        && len as u64 <= core::max_archive_len()
        && MeasuredBlockWire::projectable(block)
        && block.network_entrypoint_count() != 0
        && block.network_entrypoint_count() == block.execution_outputs().len()
        && block.execution_outputs().iter().all(simple_network_success)
        && block.network_entrypoints().all(|entry| {
            let TransactionEntrypoint::External(tx) = entry else {
                return false;
            };
            let Executable::Instructions(instructions) = tx.instructions() else {
                return false;
            };
            let [instruction] = instructions.as_ref() else {
                return false;
            };
            let value = instruction.as_any();
            value.is::<TransferAsset>()
                || matches!(
                    value.downcast_ref::<TransferBox>(),
                    Some(TransferBox::Asset(_))
                )
        })
}

// The prepared reader owns more than its shell. Untrusted children never
// acquire custody from matching bytes, even under a paid enclosing shell.
fn prepared_children(block: &SignedBlock, pool: &AllocationBudget) -> bool {
    block.signatures_admitted_to(pool)
        && block
            .commit_certificate()
            .is_some_and(|c| c.admitted_to(pool))
        && block.da_commitments().is_none_or(|c| c.admitted_to(pool))
        && block
            .da_proof_policies()
            .is_none_or(|p| p.admitted_to(pool))
        && block.da_pin_intents().is_none_or(|p| p.admitted_to(pool))
        && block.npos_consensus_effects().is_none_or(|effects| {
            effects.penalty_actions.admitted_to(pool)
                && effects
                    .parent_service_commit_qc
                    .as_ref()
                    .is_none_or(|qc| qc.admitted_to(pool))
        })
}

impl ParentWireCache {
    fn slot(&self, block: &SignedBlock) -> &Mutex<Option<Witness>> {
        &self.0[(block.header().height().get() & 1) as usize]
    }

    fn observe(
        &self,
        measured: &MeasuredBlockWire,
        wire: &[u8],
        registry: Registry,
        prepared: bool,
    ) {
        let Some(ids) = measured.reusable() else {
            return;
        };
        if !eligible(measured.block(), wire.len()) || !registry.current() {
            return;
        }
        let Ok(mut slot) = self.slot(measured.block()).try_lock() else {
            return;
        };
        // Compare the two actual snapshots. An installation may have
        // raced between checking the decoder and acquiring the slot.
        if let Some(old) = slot.as_mut()
            && old.registry.same_installation(&registry)
            && old.wire.as_slice() == wire
        {
            old.ordinary |= !prepared;
            old.prepared |= prepared;
            return;
        }

        // All stores in this process share one optional ceiling. A busy
        // slot, oversized source or allocation failure simply loses a hint.
        // No State or request credit is held past the active read.
        static BUDGET: OnceLock<AllocationBudget> = OnceLock::new();
        let pool = BUDGET.get_or_init(|| AllocationBudget::new(64 * 1024 * 1024));
        *slot = None;
        let Ok(mut saved) = ChargedBuffer::new(wire.len(), pool) else {
            return;
        };
        if saved.append(wire).is_err() {
            return;
        }
        *slot = Some(Witness {
            wire: saved,
            registry,
            identities: ids.clone(),
            ordinary: !prepared,
            prepared,
        });
    }

    fn reuse(
        &self,
        resident: SharedSignedBlock,
        wire: &[u8],
        pool: &AllocationBudget,
        prepared: bool,
    ) -> Option<MeasuredBlockWire> {
        if !resident.belongs_to(pool)
            || !eligible(&resident, wire.len())
            || (prepared && !prepared_children(&resident, pool))
        {
            return None;
        }
        let registry = Registry::capture();
        let identities = {
            let slot = self.slot(&resident).try_lock().ok()?;
            let old = slot.as_ref()?;
            let accepted = if prepared { old.prepared } else { old.ordinary };
            if !accepted
                || !old.registry.same_installation(&registry)
                || old.wire.as_slice() != wire
            {
                return None;
            }
            old.identities.clone()
        };
        // Never run the codec holding either Kura's data lock or a slot.
        // This second equality binds the actual resident graph, including
        // signatures, results and the entire certificate, to the fresh source.
        let frame = wire.strip_prefix(&[SignedBlock::WIRE_VERSION])?;
        norito::verify_exact_canonical_frame(resident.as_ref(), frame).ok()?;
        registry.current().then_some(MeasuredBlockWire {
            block: resident,
            identities: Some(identities),
        })
    }

    /// Decode an ordinary parent read, sharing a resident body only when
    /// its complete current source has already passed this same decoder.
    ///
    /// # Errors
    /// Preserves the strict ordinary decoder's original errors.
    pub fn decode(
        &self,
        shell: ReservedSharedSignedBlock,
        wire: &[u8],
        pool: &AllocationBudget,
        resident: Option<SharedSignedBlock>,
    ) -> Result<MeasuredBlockWire, core::DecodeAttemptError> {
        if let Some(resident) = resident
            && let Some(hit) = self.reuse(resident, wire, pool, false)
        {
            return Ok(hit);
        }
        let registry = Registry::capture();
        let measured = MeasuredBlockWire::decode(shell, wire)?;
        self.observe(&measured, wire, registry, false);
        Ok(measured)
    }

    /// Attempt a fresh prepared parent read using an already admitted body.
    /// A miss must enter the original prepared decoder with the same input.
    pub fn reuse_prepared(
        &self,
        resident: SharedSignedBlock,
        source: &ChargedBuffer<u8>,
        pool: &AllocationBudget,
    ) -> Option<MeasuredBlockWire> {
        if !source.belongs_to(pool) {
            return None;
        }
        self.reuse(resident, source.as_slice(), pool, true)
    }
}

impl CheckedWire<'_> {
    /// Publish a prepared decoder's exact source as an optional witness
    /// before retiring the borrow. The shell and children retain their owners.
    pub fn into_measured_parent(
        mut self,
        shell: ReservedSharedSignedBlock,
        cache: &ParentWireCache,
    ) -> MeasuredBlockWire {
        let wire = self.wire;
        let registry = self.prepared_registry.take();
        let measured = self.into_measured(shell);
        if let Some(registry) = registry {
            cache.observe(&measured, wire, registry, true);
        }
        measured
    }
}

#[cfg(all(test, feature = "transparent_api"))]
mod tests {
    use super::*;
    use crate::{
        NetworkId,
        account::AccountId,
        asset::{AssetDefinitionId, AssetId},
        block::{builder::BlockBuilder, output_test_support as fixture},
        isi::{registry, set_instruction_registry, transfer::Transfer},
        transaction::{FeePaymentIntent, TransactionBuilder},
    };
    use iroha_crypto::{Algorithm, HashOf, KeyPair};

    fn parent() -> SignedBlock {
        let key = KeyPair::from_seed(vec![11; 32], Algorithm::Ed25519);
        let payer = AccountId::new(key.public_key().clone());
        let asset: AssetDefinitionId = "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap();
        let header = fixture::proposal(0).header();
        let mut builder = BlockBuilder::new(header);
        let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"parent fixture genesis",
        )));
        let mut tx = TransactionBuilder::new(
            network,
            payer.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        );
        tx.set_creation_time(std::time::Duration::from_millis(900));
        let transfer = Transfer::asset_quantity(AssetId::of(asset, payer.clone()), 1_u32, payer);
        builder.push_transaction(tx.with_instructions([transfer]).sign(key.private_key()));
        let mut block = builder.build_with_signature(0, key.private_key());
        fixture::install_network(&mut block, vec![Ok(Vec::new())]).unwrap();
        block.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
            vec![1],
            vec![2],
            vec![3],
            vec![4],
        )));
        block
    }

    #[test]
    fn parent_wire_reuse_requires_both_complete_equalities_and_the_same_registry() {
        std::thread::spawn(|| {
            set_instruction_registry(registry::default());
            let cache = ParentWireCache::default();
            let pool = AllocationBudget::new(1024 * 1024);
            let block = parent();
            let wire = block.encode_wire().unwrap();
            let resident = SharedSignedBlock::try_new(block.clone(), &pool).unwrap();
            let read = |bytes: &[u8], candidate: &SharedSignedBlock| {
                cache.decode(
                    SharedSignedBlock::reserve(&pool).unwrap(),
                    bytes,
                    &pool,
                    Some(candidate.clone()),
                )
            };
            let first = read(&wire, &resident).unwrap();
            assert!(!SharedSignedBlock::ptr_eq(first.block(), &resident));
            let next = read(&wire, &resident).unwrap();
            assert!(SharedSignedBlock::ptr_eq(next.block(), &resident));
            assert_eq!(next.proposal_identity(), first.proposal_identity());
            assert_eq!(
                next.executed_identity().unwrap(),
                first.executed_identity().unwrap()
            );

            let mut changed = block;
            changed.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
                vec![9],
                vec![2],
                vec![3],
                vec![4],
            )));
            assert_eq!(changed.hash(), resident.hash());
            let other = SharedSignedBlock::try_new(changed, &pool).unwrap();
            let decoded = read(&wire, &other).unwrap();
            assert_eq!(decoded.block(), &resident);
            assert!(!SharedSignedBlock::ptr_eq(decoded.block(), &other));
            let mut damaged = wire.clone();
            *damaged.last_mut().unwrap() ^= 1;
            assert!(read(&damaged, &resident).is_err());
            let refused = norito::with_decode_limits_scope(
                norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX),
                || {
                    read(&wire, &resident)
                        .err()
                        .expect("warm read must honor limits")
                },
            );
            assert_eq!(refused.kind(), core::DecodeAttemptErrorKind::EnclosingLimit);
            set_instruction_registry(registry::default());
            assert!(!SharedSignedBlock::ptr_eq(
                read(&wire, &resident).unwrap().block(),
                &resident
            ));
            let replacement = read(&other.encode_wire().unwrap(), &resident).unwrap();
            assert_eq!(replacement.block(), &other);
            assert!(!SharedSignedBlock::ptr_eq(replacement.block(), &resident));
        })
        .join()
        .unwrap();
    }

    #[test]
    fn parent_wire_prepared_reuse_needs_exact_mode_pool_and_funded_children() {
        let cache = ParentWireCache::default();
        let pool = AllocationBudget::new(1024 * 1024);
        let other = AllocationBudget::new(1024 * 1024);
        let wire = parent().encode_wire().unwrap();
        // A cold default registry can be installed by the first decode.
        // That transition must not create a reusable witness. Start both
        // decoder modes with the same stable installation as a live reader.
        drop(CheckedWire::decode(&wire).unwrap());
        let source = |pool: &AllocationBudget| {
            let mut input = ChargedBuffer::new(wire.len(), pool).unwrap();
            input.append(&wire).unwrap();
            input
        };
        let input = source(&pool);
        let mut decoder = PreparedSignedBlockSignaturesDecode::new(&pool).unwrap();
        let checked = CheckedWire::decode_prepared(&mut decoder, &input).unwrap();
        let ordinary = cache
            .decode(
                SharedSignedBlock::reserve(&pool).unwrap(),
                &wire,
                &pool,
                None,
            )
            .unwrap();
        let candidate = SharedSignedBlock::try_new(checked.block().clone(), &pool).unwrap();
        assert!(
            cache
                .reuse_prepared(candidate.clone(), &input, &pool)
                .is_none()
        );
        let paid = checked.into_measured_parent(SharedSignedBlock::reserve(&pool).unwrap(), &cache);
        let hit = cache
            .reuse_prepared(candidate.clone(), &input, &pool)
            .unwrap();
        assert!(SharedSignedBlock::ptr_eq(hit.block(), &candidate));
        assert_eq!(hit.proposal_identity(), paid.proposal_identity());
        assert_eq!(
            hit.executed_identity().unwrap(),
            paid.executed_identity().unwrap()
        );
        assert!(
            cache
                .reuse_prepared(ordinary.block().clone(), &input, &pool)
                .is_none()
        );
        let foreign = source(&other);
        assert!(
            cache
                .reuse_prepared(candidate.clone(), &foreign, &pool)
                .is_none()
        );
        assert!(
            cache
                .reuse_prepared(candidate.clone(), &foreign, &other)
                .is_none()
        );
        norito::with_decode_limits_scope(norito::canonical_decode_limits(wire.len()), || {
            assert!(
                cache
                    .reuse_prepared(candidate.clone(), &input, &pool)
                    .is_none()
            );
        });
        drop((input, decoder, candidate, paid, hit, ordinary));
        assert_eq!(pool.reserved_bytes(), 0);
    }
}
