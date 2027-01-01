//! Measured transfer ranges for the canonical resultless proposal writer.
//! Only a private scratch projection may leave space for the independent writers.

use std::{
    io::{self, Write},
    sync::{Arc, Mutex},
};

use super::{Proposal, SignedBlock, TransactionEntrypoint};
use crate::{
    account::address::{ChainDiscriminantGuard, chain_discriminant},
    block::{enforce_payload_len_limit, prepared_signatures::payload_comparison::closed_transfer},
    isi::{InstructionRegistry, installed_instruction_registry},
    transaction::fee_metered_bytes,
};
use norito::core::{self, EncodeValueDepthGuard, Encoder, Error, SerializePayload};

/// Keep scheduling and stack storage independent of the block's transaction count.
const PARTS: usize = 4;
/// Smaller proposals use the ordinary single-pass scratch writer.
const MIN_ENTRIES: usize = 256;
/// The only layout for which the field walk and length reuse below apply.
const FLAGS: u8 = core::header_flags::COMPACT_LEN;

/// Synchronous access to the application's existing bounded workers.
pub trait ProposalWorkers {
    /// Visit each index in `0..count` and join before returning.
    fn for_each(&self, count: usize, visit: &(dyn Fn(usize) + Sync));
}

/// Storage geometry for one freshly counted proposal. No encoded bytes, authorization
/// or allocation credit are carried. The writer checks every extent against the source.
pub struct ProposalWirePlan {
    /// Complete versioned frame length.
    wire_len: usize,
    /// Original element count.
    entries: usize,
    /// Bytes occupied by each consecutive group, including element prefixes.
    widths: [usize; PARTS],
    /// Instruction and address bindings used for the count.
    context: Bindings,
}

/// Ordinary projections always have a real sequence. The private range writer
/// reserves its measured extent through the same generated enclosing fields.
#[derive(PartialEq, Eq)]
pub(super) struct Entrypoints<'a>(
    /// The complete original ordered input prefix.
    pub(super) &'a [TransactionEntrypoint],
    /// Space for the measured elements, excluding their sequence count.
    pub(super) Option<usize>,
);

impl SerializePayload for Entrypoints<'_> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        let Some(mut remaining) = self.1 else {
            return core::write_element_sequence::<TransactionEntrypoint, _>(writer, self.0.iter());
        };
        core::write_seq_len(
            writer,
            u64::try_from(self.0.len()).map_err(|_| Error::LengthMismatch)?,
        )?;
        // Count or initialize a gap in the original allocation. No entrypoint
        // staging or secondary frame. Every byte must be replaced before CRC.
        const ZEROES: &[u8] = &[0; 16 * 1024];
        while remaining != 0 {
            let n = remaining.min(ZEROES.len());
            writer.write_all(&ZEROES[..n])?;
            remaining -= n;
        }
        Ok(())
    }
}

/// Compact external entries with no bundle have exactly three variable fields.
/// The fee basis measures payload frame + bare witness. Holding the witness
/// length equal separately fixes the payload length too. Equal field lengths
/// fix every enclosing prefix, including the variant and sequence element.
/// Always count the actual framed entry on first use of a shape in a range.
fn measured_range(entries: &[TransactionEntrypoint]) -> Option<usize> {
    // Collisions evict one measurement. Every hit checks all three widths.
    let mut lengths = [None; 16];
    let mut total = 0_usize;
    for entry in entries {
        let TransactionEntrypoint::External(tx) = entry else {
            return None;
        };
        let basis = fee_metered_bytes(tx).ok()?;
        let witness = tx.carried_authority_witness().encoded_len().ok()?;
        // TransactionSignature wraps a single byte string. Its content
        // cannot affect any length, including the nested signature prefix.
        let signature = tx.signature().payload().payload().len();
        let key = (basis, witness, signature);
        let index = basis % lengths.len();
        let slot = &mut lengths[index];
        let width = match *slot {
            Some((seen, width)) if seen == key => width,
            _ => {
                let width = core::encoded_payload_len(&Range(std::slice::from_ref(entry))).ok()?;
                *slot = Some((key, width));
                width
            }
        };
        total = total.checked_add(width)?;
    }
    Some(total)
}

/// The generated proposal and payload enclose the element sequence at depth two.
struct Range<'a>(&'a [TransactionEntrypoint]);

impl SerializePayload for Range<'_> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        let _wire = EncodeValueDepthGuard::enter()?;
        let _payload = EncodeValueDepthGuard::enter()?;
        for entry in self.0 {
            core::write_len_prefixed(writer, entry)?;
        }
        Ok(())
    }
}

/// Neither caller nor worker may inherit a layout, nested value or accounting scope.
fn eligible_context() -> bool {
    core::unmetered_encode_root()
        && !core::prepaid_validation_active()
        && core::effective_decode_flags().is_none()
        && core::default_encode_flags() == FLAGS
}

/// The original typed instruction registry and address domain must cover the
/// whole measurement and write, including workers with thread-local overrides.
struct Bindings {
    /// Keep the original registry alive to rule out address reuse.
    registry: Option<Arc<InstructionRegistry>>,
    /// Address domain inherited by each worker.
    chain: u16,
}

impl Bindings {
    /// Check both bindings after installing the original chain on a worker.
    fn current(&self) -> bool {
        self.chain == chain_discriminant()
            && match (&self.registry, installed_instruction_registry()) {
                (None, None) => true,
                (Some(original), Some(current)) => Arc::ptr_eq(original, &current),
                _ => false,
            }
    }
}

/// Borrow only immutable plain transfers. Do this again on write so a plan
/// passed with another block can never authorize an unsupported traversal.
fn eligible(block: &SignedBlock) -> Option<&[TransactionEntrypoint]> {
    let entries = &block.payload.external_entrypoints;
    if entries.len() < MIN_ENTRIES
        || !eligible_context()
        || block.lane_merge().is_some()
        || block.result.is_some()
        || block.commit_certificate.is_some()
        || !entries.iter().all(|entry| {
            closed_transfer(entry)
                && matches!(entry, TransactionEntrypoint::External(tx) if tx.multisig_signatures().is_none())
        })
    {
        return None;
    }
    Some(entries)
}

/// Give each job exactly one source and one destination. The scheduler never
/// sees either. Missing, failed or repeated visits cannot publish partial bytes.
fn visit<T: Send>(
    workers: &dyn ProposalWorkers,
    context: &Bindings,
    entries: &[TransactionEntrypoint],
    inputs: [T; PARTS],
    run: impl Fn(&[TransactionEntrypoint], T) -> Option<usize> + Sync,
) -> Option<[usize; PARTS]> {
    let jobs = inputs.map(|input| Mutex::new((Some(input), None)));
    let share = entries.len().div_ceil(PARTS);
    workers.for_each(PARTS, &|index| {
        let Some(job) = jobs.get(index) else {
            return;
        };
        let Ok(mut job) = job.lock() else {
            return;
        };
        let Some(input) = job.0.take() else {
            job.1 = None;
            return;
        };
        let _chain = ChainDiscriminantGuard::enter(context.chain);
        if eligible_context() && context.current() {
            let start = index * share;
            let end = (start + share).min(entries.len());
            job.1 = run(&entries[start..end], input).filter(|_| context.current());
        }
    });
    let mut widths = [0; PARTS];
    for (width, job) in widths.iter_mut().zip(jobs) {
        *width = job.into_inner().ok()?.1?;
    }
    context.current().then_some(widths)
}

/// A checked sum of the measured ranges excluding the sequence count.
fn extent(widths: &[usize; PARTS]) -> Option<usize> {
    widths.iter().copied().try_fold(0_usize, usize::checked_add)
}

impl SignedBlock {
    /// Count a fresh compact transfer proposal on the supplied workers.
    /// On any miss run [`Self::resultless_proposal_wire_len`] for the original
    /// traversal and first error before admitting a destination.
    #[must_use]
    pub fn transfer_proposal_wire_plan(
        &self,
        workers: &dyn ProposalWorkers,
    ) -> Option<ProposalWirePlan> {
        let entries = eligible(self)?;
        let context = Bindings {
            registry: installed_instruction_registry(),
            chain: chain_discriminant(),
        };
        let widths = visit(workers, &context, entries, [(); PARTS], |range, ()| {
            measured_range(range)
        })?;
        let mut projected = Proposal::new(self).ok()?;
        projected.payload.external_entrypoints.1 = Some(extent(&widths)?);
        let wire_len = projected
            .checked_payload_len()
            .ok()?
            .checked_add(1 + core::Header::SIZE)?;
        context.current().then_some(ProposalWirePlan {
            context,
            wire_len,
            entries: entries.len(),
            widths,
        })
    }
}

impl ProposalWirePlan {
    /// Exact version, header and payload extent for the original fresh source.
    #[must_use]
    pub const fn wire_len(&self) -> usize {
        self.wire_len
    }

    /// Whether the original codec bindings still apply before admission.
    #[must_use]
    pub fn is_current(&self) -> bool {
        eligible_context() && self.context.current()
    }

    /// Fill the caller's admitted scratch with the complete canonical frame.
    /// Only success makes any bytes usable. Discard a miss and run the ordinary
    /// writer on the same backing for canonical errors and fallback shapes.
    #[must_use]
    pub fn try_write(
        &self,
        block: &SignedBlock,
        bytes: &mut [u8],
        workers: &dyn ProposalWorkers,
    ) -> bool {
        self.write_frame(block, bytes, workers).is_some()
    }

    /// The generated writer owns the entire enclosing layout. Locate only its
    /// second field's second field and replace exactly the reserved elements.
    fn write_frame(
        &self,
        block: &SignedBlock,
        bytes: &mut [u8],
        workers: &dyn ProposalWorkers,
    ) -> Option<()> {
        if bytes.len() != self.wire_len || !self.is_current() {
            return None;
        }
        let entries = eligible(block)?;
        if entries.len() != self.entries {
            return None;
        }
        let (version, frame) = bytes.split_first_mut()?;
        let (header, body) = frame.split_at_mut_checked(core::Header::SIZE)?;
        enforce_payload_len_limit(body.len()).ok()?;
        let mut projected = Proposal::new(block).ok()?;
        projected.payload.external_entrypoints.1 = Some(extent(&self.widths)?);
        if norito::codec::encode_adaptive_into_scratch(&projected, body).ok()?? != body.len() {
            return None;
        }
        let sequence = second_field(second_field(body)?)?;
        let (count, prefix) = core::inspect_raw_seq_len_slice(sequence).ok()?;
        if count != entries.len() {
            return None;
        }
        let mut rest = sequence.get_mut(prefix..)?;
        let mut slices: [&mut [u8]; PARTS] = Default::default();
        for (slice, width) in slices.iter_mut().zip(self.widths) {
            (*slice, rest) = std::mem::take(&mut rest).split_at_mut_checked(width)?;
        }
        if !rest.is_empty() {
            return None;
        }
        let written = visit(workers, &self.context, entries, slices, |range, slice| {
            norito::codec::encode_adaptive_into_scratch(&Range(range), slice).ok()?
        })?;
        if written != self.widths {
            return None;
        }
        let mut destination = Frame {
            header,
            body,
            complete: false,
        };
        core::write_bare_frame_with_header_flags::<SignedBlock, _>(&mut destination, body, FLAGS)
            .ok()?;
        if !destination.complete {
            return None;
        }
        *version = SignedBlock::WIRE_VERSION;
        Some(())
    }
}

/// Borrow a compact second field from the just-written local envelope.
fn second_field(bytes: &mut [u8]) -> Option<&mut [u8]> {
    let (first, prefix) = core::inspect_raw_len_from_slice_with_flags(bytes, FLAGS).ok()?;
    let rest = bytes.get_mut(prefix.checked_add(first)?..)?;
    let (len, prefix) = core::inspect_raw_len_from_slice_with_flags(rest, FLAGS).ok()?;
    rest.get_mut(prefix..)?.get_mut(..len)
}

/// Norito supplies the canonical schema, padding check and CRC. Accept the
/// body write only when it is exactly the slice already in its final place.
struct Frame<'a> {
    /// Unfilled portion of the fixed header.
    header: &'a mut [u8],
    /// Fully written bare payload, borrowed in place.
    body: &'a [u8],
    /// Whether the codec emitted the complete body after the header.
    complete: bool,
}

impl Write for Frame<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if !self.header.is_empty() {
            return self.header.write(bytes);
        }
        if !self.complete && std::ptr::eq(bytes, self.body) {
            self.complete = true;
            return Ok(bytes.len());
        }
        Err(io::ErrorKind::InvalidData.into())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
