//! Reuse the exact bytes hashed by the output tree while installing a paid block.
//! The output vector and transcript map have independent canonical orders.

use super::*;
use crate::{
    account::address::chain_discriminant,
    isi::{InstructionRegistry, installed_instruction_registry},
};
use iroha_allocation::{AllocationCharge, ChargedShared, shared::Shared};
use iroha_sumeragi::availability::PayloadBytes;
use norito::core::{self as ncore, SerializePayload};
use std::sync::{Arc, OnceLock, Weak};

/// Map order is independent of the corresponding Network output order.
type Transcripts = BTreeMap<Hash, Vec<TransferTranscript>>;

/// Only the tree job needs the original map references. Separate their
/// backing so the exact encoded rows can move without retaining any borrow.
type Entry<'a> = (&'a Hash, &'a Vec<TransferTranscript>);
/// Workers own distinct indices, but the tree's leaf callback is shared.
type Slot = OnceLock<Pair>;

/// Reserve 56 bytes of each chunk for row bookkeeping and shared framing.
const PAIR_BYTES: usize = RESULT_CHUNK_BYTES - 56;

/// A bare output followed by a key and value with their field lengths.
struct Pair {
    /// Leave room for both offsets, once padding, the temporary map
    /// index and, after its release, the checked metadata and shared control.
    bytes: [u8; PAIR_BYTES],
    /// Exclusive end of the bare output.
    output_end: u16,
    /// Exclusive end of the two framed map fields.
    entry_end: u16,
}

impl Pair {
    /// The two length-prefixed fields of one map entry are exactly the
    /// bare payload of an ordinary TransferTranscriptBundle.
    fn entry(&self) -> &[u8] {
        &self.bytes[usize::from(self.output_end)..usize::from(self.entry_end)]
    }
}

/// Combined per-row cost, including the temporary map index and once padding.
pub(super) const ROW_BYTES: usize = size_of::<Slot>() + size_of::<Entry<'static>>();
const _: () = assert!(ROW_BYTES <= RESULT_CHUNK_BYTES);

/// Check the temporary index and retained layouts separately on this
/// target, including padding in both shared controls.
#[cfg(test)]
#[test]
fn twenty_thousand_result_slots_charge_their_exact_layout() {
    // The pin must not change the exact result allocation on this target.
    type UnpinnedLayout = (
        (u64, Hash),
        Option<Weak<InstructionRegistry>>,
        u16,
        u64,
        ChargedBuffer<Slot>,
        Metadata,
    );
    assert_eq!(PAIR_BYTES, 968);
    assert_eq!(
        StagedResult::layout(),
        ChargedShared::<UnpinnedLayout>::allocation_layout()
    );
    let budget = AllocationBudget::new(32 * 1024 * 1024);
    let slots = ChargedBuffer::<Slot>::new(20_000, &budget).unwrap();
    let entries = ChargedBuffer::<Entry<'static>>::new(20_000, &budget).unwrap();
    assert_eq!(budget.reserved_bytes(), 20_000 * ROW_BYTES);
    drop(entries);
    let destination: Option<ChargedShared<StagedResult>> = None;
    let bytes = destination.control_bytes().unwrap();
    let metadata = Metadata::reserve(20_000, &budget, bytes).unwrap();
    let control = budget.try_reserve_bytes(bytes).unwrap();
    assert!(budget.reserved_bytes() <= 20_480_000);
    assert_eq!(budget.peak_reserved_bytes(), budget.reserved_bytes());
    assert!(ChargedBuffer::<Slot>::new(20_000, &budget).is_err());
    assert!(budget.peak_reserved_bytes() <= budget.limit_bytes());
    drop((slots, metadata, control));
    assert_eq!(budget.reserved_bytes(), 0);
    assert_eq!(20_000 * RESULT_CHUNK_BYTES, 20_480_000);
}

/// Only the original caller can supply the two immutable collections.
/// A declined scheduler acquires no storage.
pub(super) struct Rows<'a> {
    /// Original dense output vector.
    outputs: &'a [ExecutionOutputV1],
    /// Original ordered transcript map.
    transcripts: &'a Transcripts,
    /// One process-wide allowance shared by all columns and heights.
    budget: &'a AllocationBudget,
    /// The encoded outputs and map entries survive only on a complete hit.
    slots: Option<ChargedBuffer<Slot>>,
    /// Temporary map references consumed only by the scheduled tree.
    entries: Option<ChargedBuffer<Entry<'a>>>,
}

/// Only missing transcript storage permits retrying just the result writer.
pub(super) enum ProjectionMiss {
    /// The slot allocation was refused or at least one entry did not fit.
    MissingEntries,
    /// The source, codec profile or tree cache cannot support this projection.
    Ineligible,
}

impl<'a> Rows<'a> {
    /// Check the original row count and policy room before scheduling.
    pub(super) fn new(
        outputs: &'a [ExecutionOutputV1],
        transcripts: &'a Transcripts,
        room: u64,
        budget: &'a AllocationBudget,
    ) -> Option<Self> {
        if outputs.len() != transcripts.len()
            || outputs.len() < 256
            || u64::try_from(outputs.len()).ok()? > room / RESULT_CHUNK_BYTES as u64
            || !eligible()
        {
            return None;
        }
        Some(Self {
            outputs,
            transcripts,
            budget,
            slots: None,
            entries: None,
        })
    }

    /// Allocate only inside a scheduled attempt. Without credit the same
    /// checked borrow can still supply leaves, but never a result projection.
    pub(super) fn start(&mut self, outputs: &[ExecutionOutputV1]) -> Option<&Self> {
        self.slots = None;
        self.entries = None;
        if !eligible() || !std::ptr::eq(self.outputs, outputs) {
            return None;
        }
        let Ok(mut slots) = ChargedBuffer::new(outputs.len(), self.budget) else {
            return Some(self);
        };
        let Ok(mut entries) = ChargedBuffer::new(outputs.len(), self.budget) else {
            return Some(self);
        };
        for entry in self.transcripts {
            entries.push_reserved(entry);
            slots.push_reserved(OnceLock::new());
        }
        self.entries = Some(entries);
        self.slots = Some(slots);
        Some(self)
    }

    /// The exclusive borrow requires all tree jobs to have joined. Reuse
    /// the map index's share of the row allowance for the remaining fields.
    pub(super) fn release_index(&mut self) {
        self.entries = None;
    }

    /// Only the bare output contributes to the Merkle leaf. Its scratch bound
    /// is the same as the ordinary simple-success encoder's.
    pub(super) fn capture(&self, index: usize) -> Option<HashOf<ExecutionOutputV1>> {
        if !eligible() {
            return None;
        }
        let mut bytes = [0; PAIR_BYTES];
        let end = norito::codec::encode_adaptive_into_scratch(
            self.outputs.get(index)?,
            &mut bytes[..512],
        )
        .ok()??;
        let leaf = HashOf::from_untyped_unchecked(Hash::new(&bytes[..end]));
        let Some(slots) = &self.slots else {
            return Some(leaf);
        };
        let slot = slots.as_slice().get(index)?;
        let (key, value) = *self.entries.as_ref()?.as_slice().get(index)?;
        // An oversized transcript cannot undo a complete output leaf. Leave
        // the slot empty so installation uses the typed result traversal.
        if let Ok(Some(len)) =
            norito::codec::encode_adaptive_into_scratch(&MapEntry(key, value), &mut bytes[end..])
        {
            let _ = slot.set(Pair {
                bytes,
                output_end: u16::try_from(end).ok()?,
                entry_end: u16::try_from(end + len).ok()?,
            });
        }
        Some(leaf)
    }

    /// No result bytes are replayable unless every original position completed.
    pub(super) fn project<'r>(
        &'r self,
        result: &'r BlockResult,
    ) -> Option<impl SerializePayload + 'r> {
        self.project_with_entries(result)
            .ok()
            .map(|(fields, _)| fields)
    }

    /// Check the source and slots once, then lend the same immutable fields
    /// to both writers. The witness adds its own vector element lengths.
    pub(super) fn project_with_entries<'r>(
        &'r self,
        result: &'r BlockResult,
    ) -> Result<
        (
            impl RetainFields + Sync + 'r,
            impl ExactSizeIterator<Item = &'r [u8]> + 'r,
        ),
        ProjectionMiss,
    > {
        let BlockResult {
            outputs,
            output_merkle,
            committed_fragment_count,
            fastpq_transcripts,
            axt_envelopes,
            axt_policy_snapshot,
            axt_transitioned_dataspaces,
            lifecycle_custody: _,
        } = result;
        if !eligible()
            || !std::ptr::eq(outputs.as_slice(), self.outputs)
            || !std::ptr::eq(fastpq_transcripts, self.transcripts)
        {
            return Err(ProjectionMiss::Ineligible);
        }
        let slots = self
            .slots
            .as_ref()
            .ok_or(ProjectionMiss::MissingEntries)?
            .as_slice();
        if slots.iter().any(|slot| slot.get().is_none()) {
            return Err(ProjectionMiss::MissingEntries);
        }
        let fields = Fields {
            outputs: Column::<false> { slots },
            // The checksum and final wire hash traverse the same immutable
            // tree. Validate its cache once before either pass borrows it.
            output_merkle: output_merkle
                .checked_wire_payload()
                .map_err(|_| ProjectionMiss::Ineligible)?,
            committed_fragment_count: *committed_fragment_count,
            fastpq_transcripts: Column::<true> { slots },
            axt_envelopes: OutputFieldRef(axt_envelopes),
            axt_policy_snapshot: OutputFieldRef(axt_policy_snapshot),
            axt_transitioned_dataspaces: OutputFieldRef(axt_transitioned_dataspaces),
        };
        let entries = slots
            .iter()
            .map(|slot| slot.get().expect("checked immutable slot").entry());
        Ok((fields, entries))
    }
}

/// Replay only the canonical compact layout outside every scoped codec meter.
pub(super) fn eligible() -> bool {
    ncore::unmetered_encode_root()
        && ncore::effective_decode_flags().is_none()
        && !ncore::prepaid_validation_active()
        && default_encode_flags() == ncore::header_flags::COMPACT_LEN
}

/// One map entry holds two framed fields. The map count belongs to the
/// column below, and the slots were filled in BTreeMap iteration order.
struct MapEntry<'a>(&'a Hash, &'a Vec<TransferTranscript>);

impl SerializePayload for MapEntry<'_> {
    fn serialize(&self, writer: &mut ncore::Encoder<'_>) -> Result<(), ncore::Error> {
        ncore::write_len_prefixed(writer, self.0)?;
        ncore::write_len_prefixed(writer, self.1)
    }
}

/// Select either the output sequence or the sorted transcript map.
struct Column<'a, const MAP: bool> {
    /// Complete slots in their original positions.
    slots: &'a [Slot],
}

impl<const MAP: bool> SerializePayload for Column<'_, MAP> {
    fn serialize(&self, writer: &mut ncore::Encoder<'_>) -> Result<(), ncore::Error> {
        ncore::write_seq_len(writer, self.slots.len() as u64)?;
        for slot in self.slots {
            let pair = slot.get().ok_or(ncore::Error::LengthMismatch)?;
            let end = usize::from(pair.output_end);
            if MAP {
                writer.write_all(pair.entry())?;
            } else {
                ncore::write_len(writer, u64::from(pair.output_end))?;
                writer.write_all(&pair.bytes[..end])?;
            }
        }
        Ok(())
    }
}

/// The seven encoded fields in declaration order. Unretained measurements
/// continue to use the ordinary derived framing.
#[derive(Encode)]
struct Fields<'a, M: SerializePayload> {
    /// Original Network positions.
    outputs: Column<'a, false>,
    /// Validated tree serialization.
    output_merkle: M,
    /// Actual committed fragments, independent of Network count.
    committed_fragment_count: u64,
    /// Original map order.
    fastpq_transcripts: Column<'a, true>,
    /// Completed envelopes.
    axt_envelopes: OutputFieldRef<'a, Vec<crate::nexus::AxtEnvelopeRecord>>,
    /// Frozen AXT policy.
    axt_policy_snapshot: OutputFieldRef<'a, crate::nexus::AxtPolicySnapshot>,
    /// Original policy transitions.
    axt_transitioned_dataspaces:
        OutputFieldRef<'a, BTreeSet<iroha_model_base::topology::DataSpaceId>>,
}

/// A run of adjacent fields with ordinary compact lengths and no outer frame.
struct FramedFields<'a>(&'a [&'a dyn SerializePayload]);

impl SerializePayload for FramedFields<'_> {
    fn serialize(&self, writer: &mut ncore::Encoder<'_>) -> Result<(), ncore::Error> {
        // Scratch starts at the root. Restore the two derived record
        // depths enclosing these fields in the ordinary SignedBlock writer.
        let _block = ncore::EncodeValueDepthGuard::enter()?;
        let _result = ncore::EncodeValueDepthGuard::enter()?;
        for field in self.0 {
            ncore::write_len_prefixed(writer, *field)?;
        }
        Ok(())
    }
}

/// The remaining five framed fields, including the checked Merkle leaves.
/// Scratch exhaustion is a miss, never an output limit or a length prediction.
pub(super) struct Metadata {
    /// Exact charged slab, including any unused suffix.
    storage: ChargedBuffer<[u8; RESULT_CHUNK_BYTES]>,
    /// End of the tree and committed fragment count.
    middle_end: usize,
    /// End of the three AXT fields.
    used: usize,
}

impl Metadata {
    /// Stay inside the original one-chunk-per-output bound even with
    /// target-specific padding. The map index has already been released.
    fn reserve(count: usize, budget: &AllocationBudget, control: usize) -> Option<Self> {
        let room = count
            .checked_mul(RESULT_CHUNK_BYTES.checked_sub(size_of::<Slot>())?)?
            .checked_sub(control)?;
        let chunks = room / RESULT_CHUNK_BYTES;
        if chunks == 0 {
            return None;
        }
        let mut storage = ChargedBuffer::new(chunks, budget).ok()?;
        for _ in 0..chunks {
            storage.push_reserved([0; RESULT_CHUNK_BYTES]);
        }
        Some(Self {
            storage,
            middle_end: 0,
            used: 0,
        })
    }
}

/// The same seven fields for both the seal hash and the certified writer.
/// The two spans already include their field prefixes.
struct RetainedFields<'a> {
    /// Complete rows, in both canonical orders.
    slots: &'a [Slot],
    /// Tree and committed fragment count, including field prefixes.
    middle: &'a [u8],
    /// The three framed AXT fields, excluding the unused slab suffix.
    tail: &'a [u8],
}

impl SerializePayload for RetainedFields<'_> {
    fn serialize(&self, writer: &mut ncore::Encoder<'_>) -> Result<(), ncore::Error> {
        let _result = ncore::EncodeValueDepthGuard::enter()?;
        ncore::write_len_prefixed(writer, &Column::<false> { slots: self.slots })?;
        writer.write_all(self.middle)?;
        ncore::write_len_prefixed(writer, &Column::<true> { slots: self.slots })?;
        writer.write_all(self.tail)?;
        Ok(())
    }
}

/// Only the checked, opaque projection can supply a retained measurement.
pub(super) trait RetainFields: SerializePayload {
    /// Hash from the exact staged bytes. A miss leaves the original borrowed
    /// hash path available without rebuilding the tree.
    fn capture_for_append(
        &self,
        budget: &AllocationBudget,
        control: usize,
        hash: impl FnOnce(&dyn SerializePayload) -> Option<(u64, Hash)>,
    ) -> Option<((u64, Hash), Metadata)>;
}

impl<M: SerializePayload> RetainFields for Fields<'_, M> {
    fn capture_for_append(
        &self,
        budget: &AllocationBudget,
        control: usize,
        hash: impl FnOnce(&dyn SerializePayload) -> Option<(u64, Hash)>,
    ) -> Option<((u64, Hash), Metadata)> {
        let slots = self.outputs.slots;
        let mut metadata = Metadata::reserve(slots.len(), budget, control)?;
        let bytes = metadata.storage.as_mut_slice().as_flattened_mut();
        let middle = norito::codec::encode_adaptive_into_scratch(
            &FramedFields(&[&self.output_merkle, &self.committed_fragment_count]),
            bytes,
        )
        .ok()??;
        let tail = norito::codec::encode_adaptive_into_scratch(
            &FramedFields(&[
                &self.axt_envelopes,
                &self.axt_policy_snapshot,
                &self.axt_transitioned_dataspaces,
            ]),
            &mut bytes[middle..],
        )
        .ok()??;
        metadata.middle_end = middle;
        metadata.used = middle + tail;
        let measured = hash(&RetainedFields {
            slots,
            middle: &bytes[..middle],
            tail: &bytes[middle..metadata.used],
        })?;
        Some((measured, metadata))
    }
}

/// The slot owner supplies its concrete inline control type before sealing.
/// Only this module can calculate and debit both exact shared layouts.
pub(super) trait Retention: Send {
    /// Total allowance to withhold from the metadata slab.
    fn control_bytes(&self) -> Option<usize>;
    /// Transfer custody after validation, immediately before attachment.
    fn install(&mut self, result: SealedResult, budget: &AllocationBudget);
}

impl<T> Retention for Option<ChargedShared<T>>
where
    T: From<StagedResult> + Send + Sync,
{
    fn control_bytes(&self) -> Option<usize> {
        StagedResult::layout()
            .size()
            .checked_add(ChargedShared::<T>::allocation_layout().size())
    }

    fn install(&mut self, result: SealedResult, budget: &AllocationBudget) {
        // Failure of either physical allocation drops the entire image.
        *self = self
            .control_bytes()
            .and_then(|bytes| attach(result, bytes, budget));
    }
}

/// Fund and allocate both controls of one image, or drop it.
fn attach<T: From<StagedResult>>(
    result: SealedResult,
    control_bytes: usize,
    budget: &AllocationBudget,
) -> Option<ChargedShared<T>> {
    let mut credit = budget.try_reserve_bytes(control_bytes).ok()?;
    // The same prepaid layout as ChargedShared, with exclusive
    // access after the only handle has left the staging slot.
    let charge = credit.try_split(StagedResult::layout()).ok()?;
    let image = StagedResult::try_new(result, charge)
        .map_err(|(result, charge, _)| {
            // As in ChargedShared, refund the refused control first.
            drop(charge);
            result
        })
        .ok()?;
    ChargedShared::from_reservation(T::from(image), &mut credit).ok()
}

/// A retained proposal and its installed result must use this same scope.
fn current_scope(
    registry: &Option<Weak<InstructionRegistry>>,
    chain: u16,
    archive_limit: u64,
) -> bool {
    archive_limit == ncore::max_archive_len()
        && eligible()
        && chain == chain_discriminant()
        && match (registry, installed_instruction_registry()) {
            (None, None) => true,
            (Some(original), Some(current)) => original.ptr_eq(&Arc::downgrade(&current)),
            _ => false,
        }
}

/// The second field of an already compared proposal. This has no constructor
/// accepting a candidate graph. Core separately proves the original move into
/// the certified allocation before using the field.
pub struct SealedProposal<'a> {
    /// Borrow the exact admitted body until append returns.
    payload: ComparedBlockPayload<'a>,
    /// Guard the writer and index independently of the retired result.
    registry: Option<Weak<InstructionRegistry>>,
    /// Address encoding profile of the original comparison.
    chain: u16,
    /// Archive cap of the original comparison.
    archive_limit: u64,
}

impl SealedProposal<'_> {
    /// Recheck at each point of use, including after journal I/O.
    #[must_use]
    pub fn current(&self) -> bool {
        current_scope(&self.registry, self.chain, self.archive_limit)
    }
}

impl SerializePayload for SealedProposal<'_> {
    fn serialize(&self, writer: &mut ncore::Encoder<'_>) -> Result<(), ncore::Error> {
        self.payload.serialize(writer)
    }
}

/// Original scalar bookkeeping. The two offsets bound only initialized,
/// framed fields. Neither the release of the pin nor its absence changes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ImageInfo {
    /// Certificate-free measurement of this exact installation.
    identity: (u64, Hash),
    /// Maximum archive size at installation.
    archive_limit: u64,
    /// End of the framed tree and committed fragment count.
    middle_end: usize,
    /// End of the last framed AXT field.
    used: usize,
}

/// The original control holds either the scalar bookkeeping or an admitted
/// owner. The discriminant fits alongside the chain ID in the original padding.
/// Both keep the registry identity unique even after its replacement.
#[repr(u8)]
enum Binding<const N: usize> {
    /// The complete result remains available without a proposal pin.
    Inline(u16, Option<Weak<InstructionRegistry>>, ImageInfo),
    /// Strong ownership prevents address recycling through certification.
    Pinned(u16, Option<Weak<InstructionRegistry>>, [PayloadBytes; N]),
}

/// As for the payload owner's own digest slot, never increase the control
/// layout on a target whose admitted owner would require extra space.
const PINS: usize = (size_of::<Binding<1>>() == size_of::<Binding<0>>()
    && align_of::<Binding<1>>() == align_of::<Binding<0>>()) as usize;

/// Private workspace for the measured hash and four native counters.
/// Never read from input, persisted or included in a Norito field.
const INFO_BYTES: usize = Hash::LENGTH + 4 * size_of::<u64>();

impl Binding<PINS> {
    /// Use only spare bytes left after the original writer and hash completed.
    /// A full metadata slab keeps its original result and ordinary comparison.
    fn new(
        chain: u16,
        registry: Option<Weak<InstructionRegistry>>,
        info: ImageInfo,
        slab: &mut [u8],
        source: Option<&PayloadBytes>,
    ) -> Self {
        if PINS == 1
            && let Some(pin) = source
            && let Some(suffix) = slab[info.used..].last_chunk_mut::<INFO_BYTES>()
        {
            let (hash, counters) = suffix.split_at_mut(Hash::LENGTH);
            hash.copy_from_slice(info.identity.1.as_ref());
            let words = [
                info.identity.0,
                info.archive_limit,
                info.middle_end as u64,
                info.used as u64,
            ];
            counters.copy_from_slice(words.map(u64::to_ne_bytes).as_flattened());
            return Self::Pinned(chain, registry, std::array::from_fn(|_| pin.clone()));
        }
        Self::Inline(chain, registry, info)
    }

    /// Only the pinned variant initialized a suffix. The checked field
    /// boundaries always exclude it, including when the spare room was exact.
    fn info(&self, slab: &[u8]) -> ImageInfo {
        match self {
            Self::Inline(_, _, info) => *info,
            Self::Pinned(..) => {
                let suffix = slab
                    .last_chunk::<INFO_BYTES>()
                    .expect("pinned metadata suffix");
                let (hash, counters) = suffix
                    .split_first_chunk::<{ Hash::LENGTH }>()
                    .expect("saved hash");
                let words: &[[u8; 8]; 4] = counters
                    .as_chunks::<8>()
                    .0
                    .try_into()
                    .expect("four counters");
                let [length, archive_limit, middle_end, used] = words.map(u64::from_ne_bytes);
                ImageInfo {
                    identity: (
                        length,
                        Hash::from_marked_bytes(*hash).expect("original measured hash"),
                    ),
                    archive_limit,
                    middle_end: middle_end as usize,
                    used: used as usize,
                }
            }
        }
    }

    /// Both cases retain the same registry and chain, independent of the pin.
    fn scope(&self) -> (u16, &Option<Weak<InstructionRegistry>>) {
        match self {
            Self::Inline(chain, registry, _) | Self::Pinned(chain, registry, _) => {
                (*chain, registry)
            }
        }
    }
}

/// Test both sides of the exact spare-space boundary. Losing the pin
/// must never displace a framed field or discard the original measurement.
#[cfg(test)]
#[test]
fn proposal_pin_uses_only_unused_metadata_and_preserves_the_image() {
    let budget = AllocationBudget::new(4096);
    let mut pin = PayloadBytes::from_untrusted(vec![3; 128]).unwrap();
    pin.admit(&budget).unwrap();
    let charge = budget.reserved_bytes();
    let info = ImageInfo {
        identity: (0x0102_0304, Hash::new(b"measured")),
        archive_limit: u64::MAX - 1,
        middle_end: 17,
        used: 41,
    };
    for spare in [0, INFO_BYTES - 1, INFO_BYTES, INFO_BYTES + 1] {
        let mut bytes = [0xab; 42 + INFO_BYTES];
        let slab = &mut bytes[..info.used + spare];
        let binding = Binding::new(37, None, info, slab, Some(&pin));
        assert_eq!(binding.scope().0, 37);
        assert_eq!(binding.info(slab), info);
        assert!(slab[..info.used].iter().all(|byte| *byte == 0xab));
        assert_eq!(
            matches!(binding, Binding::Pinned(..)),
            spare >= INFO_BYTES && PINS == 1
        );
        assert_eq!(budget.reserved_bytes(), charge);
    }
    drop(pin);
    assert_eq!(budget.reserved_bytes(), 0);
}

/// The single original handle inside the shared withdrawal control.
pub type StagedResult = Shared<SealedResult, AllocationCharge>;

/// An image whose admitted proposal owner has been moved to the append caller.
/// Its private constructor accepts only the original, exclusively owned image.
#[derive(Debug)]
#[cfg_attr(feature = "test-fixtures", derive(Clone))]
pub struct WriterImage(StagedResult);

impl std::ops::Deref for WriterImage {
    type Target = SealedResult;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// The bare result of one successful local installation. It has no constructor
/// for a certified frame, accepts no candidate graph or detached credential,
/// and grants no publication authority. Core owns the certificate-only move.
pub struct SealedResult {
    /// One immutable installation, with or without the compared source.
    binding: Binding<PINS>,
    /// Once-filled output and transcript bytes.
    slots: ChargedBuffer<Slot>,
    /// Original metadata allocation including its unused suffix.
    storage: ChargedBuffer<[u8; RESULT_CHUNK_BYTES]>,
}

impl fmt::Debug for SealedResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SealedResult").finish_non_exhaustive()
    }
}

impl Rows<'_> {
    /// Consume the original slots after every borrowed witness entry has
    /// expired. The temporary map index has already retired.
    pub(super) fn retain(
        self,
        identity: (u64, Hash),
        registry: Option<&Arc<InstructionRegistry>>,
        chain: u16,
        archive_limit: u64,
        metadata: Metadata,
        source: Option<&PayloadBytes>,
    ) -> Option<SealedResult> {
        let Metadata {
            mut storage,
            middle_end,
            used,
        } = metadata;
        let info = ImageInfo {
            identity,
            archive_limit,
            middle_end,
            used,
        };
        Some(SealedResult {
            binding: Binding::new(
                chain,
                registry.map(Arc::downgrade),
                info,
                storage.as_mut_slice().as_flattened_mut(),
                source,
            ),
            slots: self.slots?,
            storage,
        })
    }
}

impl SealedResult {
    /// Recover the original measurement, codec scope and framed spans.
    fn info(&self) -> ImageInfo {
        self.binding.info(self.storage.as_slice().as_flattened())
    }

    /// Certificate-free identity measured at installation. This is only a
    /// consistency check within an already authenticated chain of custody.
    #[must_use]
    pub fn identity(&self) -> (u64, Hash) {
        self.info().identity
    }

    /// Separate the proposal pin from the charged result without allocating.
    /// An unexpected second owner declines reuse before any storage operation.
    /// Restore the inline offsets, so even the stored representation cannot
    /// look up the proposal after this handoff.
    #[must_use]
    pub fn into_writer(mut image: StagedResult) -> Option<(WriterImage, Option<PayloadBytes>)> {
        let result = image.get_mut()?;
        let pin = match &result.binding {
            Binding::Inline(..) => None,
            Binding::Pinned(chain, registry, _) => {
                let inline = Binding::Inline(*chain, registry.clone(), result.info());
                let Binding::Pinned(_, _, pins) = std::mem::replace(&mut result.binding, inline)
                else {
                    unreachable!("exclusive pinned binding")
                };
                pins.into_iter().next()
            }
        };
        Some((WriterImage(image), pin))
    }

    /// Whether the original control and remaining slab have room for a pin.
    /// Independent of whether a source was supplied or a comparison succeeded.
    #[cfg(any(test, feature = "test-fixtures"))]
    #[must_use]
    pub fn proposal_pin_fits_for_test(&self) -> bool {
        PINS == 1 && self.storage.as_slice().as_flattened().len() - self.info().used >= INFO_BYTES
    }

    /// Inspect real backing capacities, including row padding and metadata slack.
    #[cfg(all(test, feature = "transparent_api"))]
    pub(super) fn backing_bytes(&self) -> usize {
        self.slots.capacity() * size_of::<Slot>() + self.storage.capacity() * RESULT_CHUNK_BYTES
    }

    /// Recheck the worker's archive cap, chain profile and exact registry.
    #[must_use]
    pub fn current(&self) -> bool {
        let (chain, registry) = self.binding.scope();
        current_scope(registry, chain, self.info().archive_limit)
    }

    /// Match only the exact, still-pinned slice. The initial comparison checked
    /// version, canonical header, checksum, all fields, absent tags and EOF.
    /// The returned borrow needs no reference to the much larger result slab.
    #[must_use]
    pub fn matched_proposal<'a>(&self, wire: &'a [u8]) -> Option<SealedProposal<'a>> {
        let Binding::Pinned(chain, registry, pins) = &self.binding else {
            return None;
        };
        let info = self.info();
        if !std::ptr::eq(wire, pins.first()?.as_slice())
            || !current_scope(registry, *chain, info.archive_limit)
        {
            return None;
        }
        let frame = wire.get(1..)?;
        let mut at = ncore::Header::SIZE;
        let flags = default_encode_flags();
        crate::isi::read_aos_field(frame, &mut at, flags).ok()?;
        let bare = crate::isi::read_aos_field(frame, &mut at, flags).ok()?;
        Some(SealedProposal {
            payload: ComparedBlockPayload(bare),
            registry: registry.clone(),
            chain: *chain,
            archive_limit: info.archive_limit,
        })
    }
}

impl SerializePayload for SealedResult {
    fn serialize(&self, writer: &mut ncore::Encoder<'_>) -> Result<(), ncore::Error> {
        let info = self.info();
        let bytes = self.storage.as_slice().as_flattened();
        RetainedFields {
            slots: self.slots.as_slice(),
            middle: &bytes[..info.middle_end],
            tail: &bytes[info.middle_end..info.used],
        }
        .serialize(writer)
    }
}

impl SignedBlock {
    /// Lend the live signature field alone. The caller supplies no proposal
    /// credential and gains no authority to bind one to this graph.
    pub fn storage_signatures(&self) -> impl SerializePayload + '_ {
        OutputFieldRef(&self.signatures)
    }

    /// Lend the two canonical proposal fields of this exact compared block.
    /// A different allocation or a changed encoding scope returns no fields.
    /// The execution result and certificate are deliberately absent.
    pub fn compared_storage_fields<'a>(
        &'a self,
        compared: &'a crate::sumeragi_finality::ComparedProposal<'_>,
    ) -> Option<(impl SerializePayload + 'a, impl SerializePayload + 'a)> {
        Some((
            OutputFieldRef(&self.signatures),
            ComparedBlockPayload(compared.payload_for(self)?),
        ))
    }
}
