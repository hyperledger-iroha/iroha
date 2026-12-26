//! Reuse the exact bytes hashed by the output tree while installing a paid block.
//! The output vector and transcript map have independent canonical orders.

use super::*;
use norito::core::{self as ncore, SerializePayload};
use std::sync::OnceLock;

type Transcripts = BTreeMap<Hash, Vec<TransferTranscript>>;

// The references, lengths and once flag also come out of the 1 KiB allowance.
// Workers own distinct indices, but the tree's leaf callback is shared.
struct Slot<'a> {
    entry: (&'a Hash, &'a Vec<TransferTranscript>),
    encoded: OnceLock<Pair>,
}

struct Pair {
    bytes: [u8; RESULT_CHUNK_BYTES - 32],
    output_end: u16,
    entry_end: u16,
}

const _: () = assert!(size_of::<Slot<'static>>() <= RESULT_CHUNK_BYTES);

/// Only the original caller can supply the two immutable collections.
/// A declined scheduler acquires no storage.
pub(super) struct Rows<'a> {
    outputs: &'a [ExecutionOutputV1],
    transcripts: &'a Transcripts,
    budget: &'a AllocationBudget,
    slots: Option<ChargedBuffer<Slot<'a>>>,
}

impl<'a> Rows<'a> {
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
        })
    }

    /// Allocate only inside a scheduled attempt. A retry owns fresh slots.
    pub(super) fn start(&mut self, outputs: &[ExecutionOutputV1]) -> Option<&Self> {
        self.slots = None;
        if !eligible() || !std::ptr::eq(self.outputs, outputs) {
            return None;
        }
        let mut slots = ChargedBuffer::new(outputs.len(), self.budget).ok()?;
        for entry in self.transcripts {
            slots.push_reserved(Slot {
                entry,
                encoded: OnceLock::new(),
            });
        }
        self.slots = Some(slots);
        Some(self)
    }

    /// Only the bare output contributes to the Merkle leaf. Its scratch bound
    /// is the same as the ordinary simple-success encoder's.
    pub(super) fn capture(&self, index: usize) -> Option<HashOf<ExecutionOutputV1>> {
        if !eligible() {
            return None;
        }
        let slot = self.slots.as_ref()?.as_slice().get(index)?;
        let mut bytes = [0; RESULT_CHUNK_BYTES - 32];
        let end = norito::codec::encode_adaptive_into_scratch(
            self.outputs.get(index)?,
            &mut bytes[..512],
        )
        .ok()??;
        let leaf = HashOf::from_untyped_unchecked(Hash::new(&bytes[..end]));
        // An oversized transcript cannot undo a complete output leaf. Leave
        // the slot empty so installation uses the typed result traversal.
        if let Ok(Some(len)) = norito::codec::encode_adaptive_into_scratch(
            &MapEntry(slot.entry.0, slot.entry.1),
            &mut bytes[end..],
        ) {
            let _ = slot.encoded.set(Pair {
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
            return None;
        }
        let slots = self.slots.as_ref()?.as_slice();
        if slots.iter().any(|slot| slot.encoded.get().is_none()) {
            return None;
        }
        Some(Fields {
            outputs: Column::<false> { slots },
            // The checksum and final wire hash traverse the same immutable
            // tree. Validate its cache once before either pass borrows it.
            output_merkle: output_merkle.checked_wire_payload().ok()?,
            committed_fragment_count: *committed_fragment_count,
            fastpq_transcripts: Column::<true> { slots },
            axt_envelopes: OutputFieldRef(axt_envelopes),
            axt_policy_snapshot: OutputFieldRef(axt_policy_snapshot),
            axt_transitioned_dataspaces: OutputFieldRef(axt_transitioned_dataspaces),
        })
    }
}

fn eligible() -> bool {
    ncore::unmetered_encode_root()
        && ncore::effective_decode_flags().is_none()
        && !ncore::prepaid_validation_active()
        && default_encode_flags() == ncore::header_flags::COMPACT_LEN
}

// One map entry is the two ordinary framed fields. The map count belongs
// to the column below, and the slots were filled in BTreeMap iteration order.
struct MapEntry<'a>(&'a Hash, &'a Vec<TransferTranscript>);

impl SerializePayload for MapEntry<'_> {
    fn serialize(&self, writer: &mut ncore::Encoder<'_>) -> Result<(), ncore::Error> {
        ncore::write_len_prefixed(writer, self.0)?;
        ncore::write_len_prefixed(writer, self.1)
    }
}

struct Column<'a, const MAP: bool> {
    slots: &'a [Slot<'a>],
}

impl<const MAP: bool> SerializePayload for Column<'_, MAP> {
    fn serialize(&self, writer: &mut ncore::Encoder<'_>) -> Result<(), ncore::Error> {
        ncore::write_seq_len(writer, self.slots.len() as u64)?;
        for slot in self.slots {
            let pair = slot.encoded.get().ok_or(ncore::Error::LengthMismatch)?;
            let end = usize::from(pair.output_end);
            if MAP {
                writer.write_all(&pair.bytes[end..usize::from(pair.entry_end)])?;
            } else {
                ncore::write_len(writer, u64::from(pair.output_end))?;
                writer.write_all(&pair.bytes[..end])?;
            }
        }
        Ok(())
    }
}

/// Same seven wire fields as BlockResult. Local lifecycle custody stays on the result.
#[derive(Encode)]
struct Fields<'a, M: SerializePayload> {
    outputs: Column<'a, false>,
    output_merkle: M,
    committed_fragment_count: u64,
    fastpq_transcripts: Column<'a, true>,
    axt_envelopes: OutputFieldRef<'a, Vec<crate::nexus::AxtEnvelopeRecord>>,
    axt_policy_snapshot: OutputFieldRef<'a, crate::nexus::AxtPolicySnapshot>,
    axt_transitioned_dataspaces:
        OutputFieldRef<'a, BTreeSet<iroha_model_base::topology::DataSpaceId>>,
}
