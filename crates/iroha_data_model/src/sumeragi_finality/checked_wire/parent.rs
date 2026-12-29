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
use iroha_allocation::{AllocationBudget, ChargedShared};
use std::sync::{Arc, Mutex, OnceLock, Weak};

// Small frames stay on the caller to avoid thread startup and scheduling
// costs. This is a work threshold, never an admission limit.
pub(super) const MIN_OVERLAP_BYTES: usize = 1024 * 1024;

/// Optional exact-frame witnesses for two consecutive native parent heights.
///
/// Each access still requires a complete fresh source read, the original
/// allocation pool and independent receipt and finality verification. Neither
/// a header hash nor a successful decode in another mode authorizes graph
/// reuse. Once both decoders have checked the whole frame, the two wire
/// projections depend only on those identical bytes.
#[derive(Default)]
pub struct ParentWireCache([Mutex<Option<Witness>>; 2]);

impl std::fmt::Debug for ParentWireCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParentWireCache").finish_non_exhaustive()
    }
}

// The same immutable comparison bytes can outlive replacement of a cache
// slot while an active reader writes its proposal. The shared control and
// bytes stay charged to the optional process ceiling until the last use.
pub(super) type Image = ChargedShared<ParentImage>;

pub(super) struct ParentImage {
    wire: ChargedBuffer<u8>,
    registry: Registry,
}

// Either the worker computed both projections or the complete original
// source already compared equal to this exact, immutable ordinary image.
// Keep the allocation alive so a replacement cannot reuse its address.
#[expect(
    variant_size_differences,
    reason = "keep the two computed identities inline without allocating on the decode path"
)]
pub(super) enum ParentProjection<'a> {
    Computed(Identities),
    Compared { source: &'a [u8], image: Image },
}

struct Witness {
    image: Image,
    identities: Identities,
    source_digest: Option<Hash>,
    ordinary: bool,
    prepared: bool,
}

impl Witness {
    // Called only after this mode's strict decoder has accepted the complete
    // original frame. Its graph and all its charges stay with that reader.
    fn merge(
        &mut self,
        wire: &[u8],
        registry: &Registry,
        prepared: bool,
        prior: Option<&ParentProjection<'_>>,
    ) -> bool {
        if !self.image.registry.same_installation(registry) {
            return false;
        }
        // The prepared decoder borrowed the very same source throughout.
        // Another cache, an intervening replacement or a different borrow
        // must compare its complete bytes again, including the certificate.
        let compared = prepared
            && self.ordinary
            && matches!(
                prior,
                Some(ParentProjection::Compared { source, image })
                    if std::ptr::eq(*source, wire) && Image::ptr_eq(image, &self.image)
            );
        if !compared && self.image.wire.as_slice() != wire {
            return false;
        }
        #[cfg(all(test, feature = "transparent_api"))]
        if compared {
            tests::IMAGE_HITS.set(tests::IMAGE_HITS.get() + 1);
        }
        self.ordinary |= !prepared;
        self.prepared |= prepared;
        true
    }
}

// Each registry installation publishes a fresh Arc. A weak reference prevents
// address recycling while allowing the old registry itself to retire.
#[derive(Clone)]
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

    pub(super) fn current(&self) -> bool {
        self.same_installation(&Self::capture())
    }
}

pub(super) fn eligible_context(len: usize) -> bool {
    core::unmetered_encode_root()
        && core::effective_decode_flags().is_none()
        && len as u64 <= core::max_archive_len()
}

/// Compute independent byte projections while the calling thread runs the
/// original strict decoder. A cold ordinary read also computes the complete
/// input digest required by a subsequent prepared reader. No registry callback,
/// receipt or reader-pool operation runs on this worker.
pub(super) fn project_during<R>(
    wire: &[u8],
    digest: bool,
    strict: impl FnOnce() -> R,
) -> (R, Option<(Identities, Option<Hash>)>) {
    static HASHER: Mutex<()> = Mutex::new(());
    let Ok(_worker) = HASHER.try_lock() else {
        return (strict(), None);
    };
    std::thread::scope(|scope| {
        let job = std::thread::Builder::new().spawn_scoped(scope, || {
            let ids = MeasuredBlockWire::identities(wire)?;
            Some((ids, digest.then(|| Hash::new(wire))))
        });
        let result = strict();
        let projections = job.ok().and_then(|job| job.join().ok()).flatten();
        (result, projections)
    })
}

fn eligible(block: &SignedBlock) -> bool {
    MeasuredBlockWire::projectable(block) && closed_transfer_body(block)
}

pub(super) fn closed_transfer_body(block: &SignedBlock) -> bool {
    block.network_entrypoint_count() != 0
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

    // A comparison permits scheduling and, when available, the digest of
    // these very bytes. No custody follows from that independent digest.
    fn checked_for_overlap<'a>(
        &self,
        height: u64,
        wire: &'a [u8],
        registry: &Registry,
    ) -> Option<(ResultOverlap<'a>, Image)> {
        if !eligible_context(wire.len()) {
            return None;
        }
        let slot = self.0[(height & 1) as usize].try_lock().ok()?;
        let old = slot.as_ref()?;
        if !old.ordinary || !old.image.registry.same_installation(registry) {
            return None;
        }
        let image = old.image.clone();
        let digest = old.source_digest;
        drop(slot);
        (image.wire.as_slice() == wire).then_some((ResultOverlap::Checked(wire, digest), image))
    }

    /// Decode an original prepared parent. A matching ordinary comparison
    /// or a separate exact simple-result comparison can allow read-ahead.
    /// A supplied resident is only a comparison candidate. The reader still
    /// checks height and header on the independently decoded source.
    ///
    /// # Errors
    /// Preserves the original prepared decoder's refusals and ordering.
    pub fn decode_prepared<'a>(
        &self,
        height: u64,
        decoder: &mut PreparedSignedBlockSignaturesDecode,
        input: &'a ChargedBuffer<u8>,
        resident: Option<&SharedSignedBlock>,
    ) -> Result<CheckedWire<'a>, PreparedSignatureBlockError> {
        let wire = input.as_slice();
        if wire.len() < MIN_OVERLAP_BYTES
            || !eligible_context(wire.len())
            || wire.first() != Some(&SignedBlock::WIRE_VERSION)
        {
            return CheckedWire::decode_prepared(decoder, input);
        }
        let registry = Registry::capture();
        if let Some((overlap, image)) = self.checked_for_overlap(height, wire, &registry) {
            let mut checked = CheckedWire::decode_prepared_inner(decoder, input, overlap)?;
            checked.provisional = Some(ParentProjection::Compared {
                source: wire,
                image,
            });
            return Ok(checked);
        }
        let overlap = resident
            .filter(|body| body.header().height().get() == height && eligible(body))
            .map_or(ResultOverlap::Serial, ResultOverlap::Compare);
        // Followers may first encounter this frame during preparation.
        // Only the original decoder can make its provisional hashes usable.
        let (checked, projections) = project_during(wire, false, || {
            CheckedWire::decode_prepared_inner(decoder, input, overlap)
        });
        let mut checked = checked?;
        if registry.current() {
            checked.provisional = projections.map(|(ids, _)| ParentProjection::Computed(ids));
        }
        Ok(checked)
    }

    /// Only the strict decoder can bind this graph to the source. On an
    /// equal second read the proposal and certificate-free executed hashes
    /// have identical domains, headers and field bytes in both modes.
    fn measure_checked(
        &self,
        mut checked: CheckedWire<'_>,
        shell: ReservedSharedSignedBlock,
        registry: Registry,
        prepared: bool,
        provisional: Option<(Identities, Option<Hash>)>,
    ) -> MeasuredBlockWire {
        let wire = checked.wire;
        if !eligible_context(wire.len()) || !eligible(&checked.block) || !registry.current() {
            return checked.into_measured(shell);
        }
        if let Ok(mut slot) = self.slot(&checked.block).try_lock()
            && let Some(old) = slot.as_mut()
            && old.merge(wire, &registry, prepared, checked.provisional.as_ref())
        {
            let identities = old.identities.clone();
            let image = old.image.clone();
            drop(slot);
            #[cfg(all(test, feature = "transparent_api"))]
            tests::PROJECTION_HITS.set(tests::PROJECTION_HITS.get() + 1);
            return MeasuredBlockWire {
                block: shell.initialize(checked.block),
                identities: Some(identities),
                parent_image: Some(image),
            };
        }
        // Never hold a slot while hashing. Another reader can populate it
        // during the two projections, so merge again before replacing it.
        let provisional = match checked.provisional.take() {
            Some(ParentProjection::Computed(ids)) => Some((ids, None)),
            _ => provisional,
        };
        let (mut measured, digest) = match provisional {
            Some((identities, digest)) => (
                MeasuredBlockWire {
                    block: shell.initialize(checked.block),
                    identities: Some(identities),
                    parent_image: None,
                },
                digest,
            ),
            None => (checked.into_measured(shell), None),
        };
        measured.parent_image = self.observe(&measured, wire, registry, prepared, digest);
        measured
    }

    fn observe(
        &self,
        measured: &MeasuredBlockWire,
        wire: &[u8],
        registry: Registry,
        prepared: bool,
        source_digest: Option<Hash>,
    ) -> Option<Image> {
        let ids = measured.reusable()?;
        if !eligible_context(wire.len()) || !registry.current() {
            return None;
        }
        let mut slot = self.slot(measured.block()).try_lock().ok()?;
        if let Some(old) = slot.as_mut()
            && old.merge(wire, &registry, prepared, None)
        {
            return Some(old.image.clone());
        }

        // All stores in this process share one optional ceiling. A busy
        // slot, oversized source or allocation failure simply loses a hint.
        // No State or request credit is held past the active read.
        static BUDGET: OnceLock<AllocationBudget> = OnceLock::new();
        let pool = BUDGET.get_or_init(|| AllocationBudget::new(64 * 1024 * 1024));
        *slot = None;
        let mut control = pool.try_reserve(Image::allocation_layout()).ok()?;
        let mut saved = ChargedBuffer::new(wire.len(), pool).ok()?;
        saved.append(wire).ok()?;
        let image = Image::from_reservation(
            ParentImage {
                wire: saved,
                registry,
            },
            &mut control,
        )
        .ok()?;
        *slot = Some(Witness {
            image: image.clone(),
            identities: ids.clone(),
            source_digest,
            ordinary: !prepared,
            prepared,
        });
        Some(image)
    }

    fn reuse(
        &self,
        resident: SharedSignedBlock,
        wire: &[u8],
        pool: &AllocationBudget,
        prepared: bool,
    ) -> Option<MeasuredBlockWire> {
        if !resident.belongs_to(pool)
            || !eligible_context(wire.len())
            || (prepared && !prepared_children(&resident, pool))
        {
            return None;
        }
        let registry = Registry::capture();
        let (identities, image) = {
            let slot = self.slot(&resident).try_lock().ok()?;
            let old = slot.as_ref()?;
            let accepted = if prepared { old.prepared } else { old.ordinary };
            if !accepted || !old.image.registry.same_installation(&registry) {
                return None;
            }
            (old.identities.clone(), old.image.clone())
        };
        // A cold slot or another decoder mode cannot lend the graph. Only
        // traverse its entries when the whole input has a matching witness.
        if image.wire.as_slice() != wire || !eligible(&resident) {
            return None;
        }
        // Never run the codec holding either Kura's data lock or a slot.
        // This second equality binds the actual resident graph, including
        // signatures, results and the entire certificate, to the fresh source.
        let frame = wire.strip_prefix(&[SignedBlock::WIRE_VERSION])?;
        crate::block::verify_ordinary_frame(resident.as_ref(), frame).ok()?;
        registry.current().then_some(MeasuredBlockWire {
            block: resident,
            identities: Some(identities),
            parent_image: Some(image),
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
        let candidate_slot = resident
            .as_ref()
            .filter(|candidate| candidate.belongs_to(pool))
            .map(|candidate| self.slot(candidate));
        if let Some(resident) = resident.as_ref()
            && let Some(hit) = self.reuse(resident.clone(), wire, pool, false)
        {
            return Ok(hit);
        }
        let registry = Registry::capture();
        let overlap = wire.len() >= MIN_OVERLAP_BYTES
            && eligible_context(wire.len())
            && wire.first() == Some(&SignedBlock::WIRE_VERSION)
            && candidate_slot.is_some_and(|slot| {
                slot.try_lock().is_ok_and(|slot| {
                    slot.as_ref()
                        .is_none_or(|old| old.image.wire.as_slice() != wire)
                })
            });
        let (checked, provisional) = if overlap {
            let candidate = resident.as_ref().filter(|body| eligible(body));
            let (block, projections) = project_during(wire, true, || {
                crate::block::decode_parent_candidate(wire, candidate)
            });
            (
                CheckedWire {
                    block: block?,
                    wire,
                    prepared_registry: None,
                    provisional: None,
                },
                projections,
            )
        } else {
            (CheckedWire::decode(wire)?, None)
        };
        Ok(self.measure_checked(checked, shell, registry, false, provisional))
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

impl MeasuredBlockWire {
    /// Reframe a strictly checked parent's exact signatures and payload into
    /// the availability verifier's own fully admitted proposal destination.
    ///
    /// Only a successful return makes the scratch contents valid. A miss
    /// must use the ordinary writer. Neither the graph nor its input can be
    /// substituted by a caller with an equal header or proposal hash.
    #[must_use]
    pub fn try_write_parent_proposal_into(
        &self,
        block: &SharedSignedBlock,
        bytes: &mut [u8],
    ) -> bool {
        let Some(image) = &self.parent_image else {
            return false;
        };
        let wire = image.wire.as_slice();
        if !SharedSignedBlock::ptr_eq(&self.block, block)
            || !eligible_context(wire.len())
            || !image.registry.current()
            || self
                .proposal_identity()
                .is_none_or(|(len, _)| len != bytes.len())
        {
            return false;
        }
        let Ok(proposal) = CheckedWire::projection(wire, false) else {
            return false;
        };
        let Some((version, frame)) = bytes.split_first_mut() else {
            return false;
        };
        // Only whole canonical fields are copied. Norito still emits the
        // two absent options, header, length and checksum in the destination.
        if !matches!(
            core::try_canonical_frame_into_scratch(&proposal, frame),
            Ok(Some(used)) if used == frame.len()
        ) {
            return false;
        }
        *version = SignedBlock::WIRE_VERSION;
        true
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
        match self.prepared_registry.take() {
            Some(registry) => cache.measure_checked(self, shell, registry, true, None),
            None => self.into_measured(shell),
        }
    }
}

#[cfg(all(test, feature = "transparent_api"))]
pub(super) mod tests {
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

    thread_local! {
        pub(super) static PROJECTION_HITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        pub(super) static IMAGE_HITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    pub(in crate::sumeragi_finality::checked_wire) fn parent() -> SignedBlock {
        transfer_parent(1)
    }

    pub(in crate::sumeragi_finality::checked_wire) fn transfer_parent(count: usize) -> SignedBlock {
        let key = KeyPair::from_seed(vec![11; 32], Algorithm::Ed25519);
        let payer = AccountId::new(key.public_key().clone());
        let asset: AssetDefinitionId = "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap();
        let header = fixture::proposal(0).header();
        let mut builder = BlockBuilder::new(header);
        let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"parent fixture genesis",
        )));
        for index in 0..count {
            let mut tx = TransactionBuilder::new(
                network,
                payer.clone(),
                FeePaymentIntent::authority(Vec::new(), None),
            );
            tx.set_creation_time(std::time::Duration::from_millis(900));
            let transfer = Transfer::asset_quantity(
                AssetId::of(asset.clone(), payer.clone()),
                u32::try_from(index + 1).unwrap(),
                payer.clone(),
            );
            builder.push_transaction(tx.with_instructions([transfer]).sign(key.private_key()));
        }
        let mut block = builder.build_with_signature(0, key.private_key());
        fixture::install_network(&mut block, vec![Ok(Vec::new()); count]).unwrap();
        block.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
            vec![1],
            vec![2],
            vec![3],
            vec![4],
        )));
        block
    }

    #[test]
    fn parent_wire_overlap_requires_ordinary_original_and_preserves_prepared_custody() {
        set_instruction_registry(registry::default());
        let cache = ParentWireCache::default();
        let pool = AllocationBudget::new(8 * 1024 * 1024);
        let mut block = parent();
        // Pad a certificate leaf to exercise the large-frame scheduling
        // boundary without constructing thousands of unrelated signatures.
        block.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
            vec![1],
            vec![2],
            vec![3],
            vec![4; 1024 * 1024],
        )));
        let height = block.header().height().get();
        let bytes = block.encode_wire().unwrap();
        let mut input = ChargedBuffer::new(bytes.len(), &pool).unwrap();
        input.append(&bytes).unwrap();
        let registry = Registry::capture();
        assert!(
            cache
                .checked_for_overlap(height, &bytes, &registry)
                .is_none()
        );
        let resident = SharedSignedBlock::try_new(block, &pool).unwrap();
        let ordinary = cache
            .decode(
                SharedSignedBlock::reserve(&pool).unwrap(),
                &bytes,
                &pool,
                Some(resident.clone()),
            )
            .unwrap();
        assert!(!SharedSignedBlock::ptr_eq(ordinary.block(), &resident));
        assert_eq!(
            ordinary.executed_identity().unwrap(),
            resident.executed_block_wire_identity().unwrap()
        );
        assert!(
            cache
                .checked_for_overlap(height, &bytes, &registry)
                .is_some()
        );
        assert!(
            cache
                .checked_for_overlap(height + 1, &bytes, &registry)
                .is_none()
        );
        let mut changed = bytes.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert!(
            cache
                .checked_for_overlap(height, &changed, &registry)
                .is_none()
        );
        // An altered certificate leaves both byte projections intact. A
        // failed canonical check must discard both provisional identities.
        assert_eq!(
            MeasuredBlockWire::identities(&changed).unwrap().proposal,
            ordinary.proposal_identity().unwrap()
        );
        let refusal = crate::block::decode_parent_candidate(&changed, Some(&resident))
            .err()
            .unwrap();
        assert_eq!(
            refusal.kind(),
            CheckedWire::decode(&changed).err().unwrap().kind()
        );
        norito::with_decode_limits_scope(norito::canonical_decode_limits(bytes.len()), || {
            assert!(
                cache
                    .checked_for_overlap(height, &bytes, &registry)
                    .is_none()
            );
        });
        let mut decoder = PreparedSignedBlockSignaturesDecode::new(&pool).unwrap();
        let checked = cache
            .decode_prepared(height, &mut decoder, &input, Some(&resident))
            .unwrap();
        assert!(prepared_children(checked.block(), &pool));
        assert_eq!(checked.block().encode_wire().unwrap(), bytes);
        IMAGE_HITS.set(0);
        let paid = checked.into_measured_parent(SharedSignedBlock::reserve(&pool).unwrap(), &cache);
        assert_eq!(IMAGE_HITS.get(), 1);
        assert!(!SharedSignedBlock::ptr_eq(ordinary.block(), paid.block()));
        assert_eq!(paid.proposal_identity(), ordinary.proposal_identity());
        assert_eq!(
            paid.executed_identity().unwrap(),
            ordinary.executed_identity().unwrap()
        );
        set_instruction_registry(registry::default());
        assert!(
            cache
                .checked_for_overlap(height, &bytes, &Registry::capture())
                .is_none()
        );
        drop((resident, ordinary, input, decoder, paid));
        assert_eq!(pool.reserved_bytes(), 0);
    }

    #[test]
    fn parent_wire_prepared_measurement_rechecks_a_replaced_image() {
        set_instruction_registry(registry::default());
        let cache = ParentWireCache::default();
        let pool = AllocationBudget::new(8 * 1024 * 1024);
        let mut block = parent();
        let certificate = |tail| {
            CommitCertificate::from_untrusted_parts(
                vec![1],
                vec![2],
                vec![3],
                vec![tail; MIN_OVERLAP_BYTES],
            )
        };
        block.set_commit_certificate(Some(certificate(4)));
        let height = block.header().height().get();
        let wire = block.encode_wire().unwrap();
        let mut input = ChargedBuffer::new(wire.len(), &pool).unwrap();
        input.append(&wire).unwrap();
        let ordinary = |bytes| {
            cache
                .decode(
                    SharedSignedBlock::reserve(&pool).unwrap(),
                    bytes,
                    &pool,
                    None,
                )
                .unwrap()
        };
        drop(ordinary(&wire));
        let mut decoder = PreparedSignedBlockSignaturesDecode::new(&pool).unwrap();
        let checked = cache
            .decode_prepared(height, &mut decoder, &input, None)
            .unwrap();
        assert!(matches!(
            &checked.provisional,
            Some(ParentProjection::Compared { .. })
        ));

        // Replace the slot between decode and handoff. The two blocks
        // share a header, length and both projected hashes.
        block.set_commit_certificate(Some(certificate(5)));
        let replacement = block.encode_wire().unwrap();
        assert_eq!(wire.len(), replacement.len());
        assert_ne!(wire, replacement);
        let other = ordinary(&replacement);
        assert_eq!(other.block().hash(), checked.block().hash());
        IMAGE_HITS.set(0);
        let paid = checked.into_measured_parent(SharedSignedBlock::reserve(&pool).unwrap(), &cache);
        assert_eq!(IMAGE_HITS.get(), 0);
        assert_eq!(other.proposal_identity(), paid.proposal_identity());
        assert_eq!(
            other.executed_identity().unwrap(),
            paid.executed_identity().unwrap()
        );
        assert_eq!(paid.parent_image.as_ref().unwrap().wire.as_slice(), wire);
        assert_eq!(
            other.parent_image.as_ref().unwrap().wire.as_slice(),
            replacement
        );
        assert!(
            cache
                .reuse_prepared(paid.block().clone(), &input, &pool)
                .is_some()
        );
        drop((other, paid, input, decoder));
        assert_eq!(pool.reserved_bytes(), 0);
    }

    #[test]
    fn parent_wire_first_prepared_read_decodes_and_admits_its_own_original() {
        set_instruction_registry(registry::default());
        let cache = ParentWireCache::default();
        let pool = AllocationBudget::new(8 * 1024 * 1024);
        let mut block = parent();
        block.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
            vec![1],
            vec![2],
            vec![3],
            vec![4; MIN_OVERLAP_BYTES],
        )));
        let wire = block.encode_wire().unwrap();
        let height = block.header().height().get();
        let resident = SharedSignedBlock::try_new(block, &pool).unwrap();
        let mut original = ChargedBuffer::new(wire.len(), &pool).unwrap();
        original.append(&wire).unwrap();
        let mut decoder = PreparedSignedBlockSignaturesDecode::new(&pool).unwrap();
        let checked = cache
            .decode_prepared(height, &mut decoder, &original, Some(&resident))
            .unwrap();
        assert!(prepared_children(checked.block(), &pool));
        let own = checked.into_measured_parent(SharedSignedBlock::reserve(&pool).unwrap(), &cache);
        assert!(!SharedSignedBlock::ptr_eq(own.block(), &resident));
        assert_eq!(own.block().encode_wire().unwrap(), wire);
        assert_eq!(
            own.proposal_identity(),
            Some(MeasuredBlockWire::identities(&wire).unwrap().proposal)
        );
        assert_eq!(
            own.executed_identity().unwrap(),
            resident.executed_block_wire_identity().unwrap()
        );
        let registry = Registry::capture();
        assert!(
            cache
                .checked_for_overlap(height, &wire, &registry)
                .is_none()
        );
        // A prepared success cannot mark an ordinary decoder hit.
        let plain = cache
            .decode(
                SharedSignedBlock::reserve(&pool).unwrap(),
                &wire,
                &pool,
                Some(resident.clone()),
            )
            .unwrap();
        assert!(!SharedSignedBlock::ptr_eq(plain.block(), &resident));
        assert_eq!(plain.block(), own.block());
        drop((plain, own, original, resident, decoder));
        assert_eq!(pool.reserved_bytes(), 0);
    }

    #[test]
    fn parent_wire_cold_ordinary_checks_current_bytes_and_preserves_failure_kind() {
        set_instruction_registry(registry::default());
        let pool = AllocationBudget::new(1024 * 1024);
        let resident = SharedSignedBlock::try_new(parent(), &pool).unwrap();
        let mut changed = resident.as_ref().clone();
        changed.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
            vec![9],
            vec![2],
            vec![3],
            vec![4],
        )));
        let wire = changed.encode_wire().unwrap();
        let decode = |bytes: &[u8]| crate::block::decode_parent_candidate(bytes, Some(&resident));
        assert_eq!(decode(&wire).unwrap(), changed);
        // A stale resident cannot override a different matching-height body.
        let proposal = changed.canonical_resultless_proposal().unwrap();
        assert_eq!(decode(&proposal.encode_wire().unwrap()).unwrap(), proposal);
        let mut corrupt = wire.clone();
        *corrupt.last_mut().unwrap() ^= 1;
        for bytes in [&wire[..wire.len() - 1], &corrupt, &[]] {
            let actual = decode(bytes).unwrap_err();
            let expected = decode_framed_signed_block(bytes).unwrap_err();
            assert_eq!(actual.kind(), expected.kind());
            assert_eq!(actual.to_string(), expected.to_string());
        }
        let under_limit = |resident| {
            norito::with_decode_limits_scope(
                norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX),
                || crate::block::decode_parent_candidate(&wire, resident).unwrap_err(),
            )
        };
        let refusal = under_limit(Some(&resident));
        assert_eq!(refusal.kind(), core::DecodeAttemptErrorKind::EnclosingLimit);
        assert_eq!(refusal.to_string(), under_limit(None).to_string());
        drop(resident);
        assert_eq!(pool.reserved_bytes(), 0);
    }

    #[test]
    fn parent_wire_projections_cross_modes_only_after_independent_strict_decodes() {
        set_instruction_registry(registry::default());
        let pool = AllocationBudget::new(1024 * 1024);
        let block = parent();
        let wire = block.encode_wire().unwrap();
        let ordinary = |cache: &ParentWireCache, bytes: &[u8]| {
            cache.decode(
                SharedSignedBlock::reserve(&pool).unwrap(),
                bytes,
                &pool,
                None,
            )
        };
        let prepared = |cache: &ParentWireCache, bytes: &[u8]| {
            let mut input = ChargedBuffer::new(bytes.len(), &pool).unwrap();
            input.append(bytes).unwrap();
            let mut decoder = PreparedSignedBlockSignaturesDecode::new(&pool).unwrap();
            CheckedWire::decode_prepared(&mut decoder, &input)
                .unwrap()
                .into_measured_parent(SharedSignedBlock::reserve(&pool).unwrap(), cache)
        };
        for prepared_first in [false, true] {
            let cache = ParentWireCache::default();
            PROJECTION_HITS.set(0);
            let (paid, normal) = if prepared_first {
                let paid = prepared(&cache, &wire);
                (paid, ordinary(&cache, &wire).unwrap())
            } else {
                let normal = ordinary(&cache, &wire).unwrap();
                (prepared(&cache, &wire), normal)
            };
            assert_eq!(PROJECTION_HITS.get(), 1);
            assert!(!SharedSignedBlock::ptr_eq(paid.block(), normal.block()));
            assert!(prepared_children(paid.block(), &pool));
            assert!(!prepared_children(normal.block(), &pool));
            assert_eq!(paid.block().encode_wire().unwrap(), wire);
            assert_eq!(normal.block().encode_wire().unwrap(), wire);
            assert!(normal.proposal_identity().is_some());
            assert_eq!(paid.proposal_identity(), normal.proposal_identity());
            for measured in [&paid, &normal] {
                assert_eq!(
                    measured.executed_identity().unwrap(),
                    block.executed_block_wire_identity().unwrap()
                );
            }
            let bad = &wire[..wire.len() - 1];
            assert!(ordinary(&cache, bad).is_err());
            norito::with_decode_limits_scope(
                norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX),
                || {
                    let refusal = ordinary(&cache, &wire).err().expect("allocation limit");
                    assert_eq!(refusal.kind(), core::DecodeAttemptErrorKind::EnclosingLimit);
                },
            );
            // A changed certificate leaves both projections unchanged. The
            // full frame must still match, even at the same hash and length.
            let mut changed = block.clone();
            changed.set_commit_certificate(Some(CommitCertificate::from_untrusted_parts(
                vec![9],
                vec![2],
                vec![3],
                vec![4],
            )));
            let other = changed.encode_wire().unwrap();
            assert_eq!(other.len(), wire.len());
            assert_ne!(other, wire);
            assert_eq!(ordinary(&cache, &other).unwrap().block().as_ref(), &changed);
            set_instruction_registry(registry::default());
            drop(prepared(&cache, &other));
            assert_eq!(PROJECTION_HITS.get(), 1);
        }
        assert_eq!(pool.reserved_bytes(), 0);
    }

    #[test]
    fn parent_wire_reframes_only_its_exact_graph_and_live_codec_context() {
        std::thread::spawn(|| {
            set_instruction_registry(registry::default());
            let cache = ParentWireCache::default();
            let pool = AllocationBudget::new(4 * 1024 * 1024);
            let block = transfer_parent(3);
            let expected = proposal_wire(&block).unwrap();
            let wire = block.encode_wire().unwrap();
            let resident = SharedSignedBlock::try_new(block, &pool).unwrap();
            let read = || {
                cache
                    .decode(
                        SharedSignedBlock::reserve(&pool).unwrap(),
                        &wire,
                        &pool,
                        Some(resident.clone()),
                    )
                    .unwrap()
            };
            let first = read();
            let next = read();
            let mut bytes = vec![0x55; expected.len()];
            for original in [&first, &next] {
                bytes.fill(0x55);
                assert!(original.try_write_parent_proposal_into(original.block(), &mut bytes));
                assert_eq!(bytes, expected);
                assert!(
                    !original.try_write_parent_proposal_into(original.block(), &mut bytes[1..])
                );
            }
            assert!(!first.try_write_parent_proposal_into(next.block(), &mut bytes));
            let plain = MeasuredBlockWire::from(resident.clone());
            assert!(!plain.try_write_parent_proposal_into(&resident, &mut bytes));
            {
                let _flags = core::DecodeFlagsGuard::enter(core::default_encode_flags());
                assert!(!next.try_write_parent_proposal_into(&resident, &mut bytes));
            }
            norito::with_decode_limits_scope(norito::canonical_decode_limits(wire.len()), || {
                assert!(!next.try_write_parent_proposal_into(&resident, &mut bytes));
            });
            drop(cache);
            assert!(next.try_write_parent_proposal_into(&resident, &mut bytes));
            assert_eq!(bytes, expected);
            set_instruction_registry(registry::default());
            assert!(!next.try_write_parent_proposal_into(&resident, &mut bytes));
        })
        .join()
        .unwrap();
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
        // The context may change after strict decode but before measuring.
        // A metered reader cannot consume or promote a cached projection.
        let mut metered_decoder = PreparedSignedBlockSignaturesDecode::new(&pool).unwrap();
        let metered = CheckedWire::decode_prepared(&mut metered_decoder, &input).unwrap();
        norito::with_decode_limits_scope(norito::canonical_decode_limits(wire.len()), || {
            let measured =
                metered.into_measured_parent(SharedSignedBlock::reserve(&pool).unwrap(), &cache);
            assert!(measured.identities.is_none());
        });
        drop(metered_decoder);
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
