//! Local commitment to the exact ordered public facts in a finalized transcript archive.
//!
//! This private commitment is not a network wire type or a finality attestation. It is the hash
//! of one root stream over the hashes of consecutive ranges of `RANGE_KEYS` keys in `BTreeMap`
//! order; only the last range can be shorter. Workers can hash ranges in any order. The split
//! depends on the map length alone, so any number of threads returns the same commitment.
//!
//! A range stream is the raw `PUBLIC_TRANSCRIPT_RANGE_DOMAIN` followed by complete canonical
//! Norito frames: range length (`u64`); then, in key order, key (`Hash`) and bundle length
//! (`u64`); then, in original bundle order, batch hash, authority digest, exact `Option<Hash>`
//! Poseidon digest and delta length (`u64`); then, in original delta order, source account,
//! destination account, asset definition, amount, source-before, source-after,
//! destination-before and destination-after. Finally, two `u64` frames commit the range's
//! transcript and delta counts. The root stream is the raw `PUBLIC_TRANSCRIPT_SEAL_DOMAIN`, the
//! map length, every range hash in order and the two total counts, in the same frames.
//! Only the two private SMT witnesses of each delta are excluded. Empty bundles and transcripts
//! are committed exactly; semantic validation and resource preflight belong to the caller.
//!
//! Outside a codec meter, complete canonical field frames share a fixed stack buffer
//! before entering the hasher. A few frequently repeated public fields can reuse their
//! exact frames within one range only. Each occurrence still contributes all its bytes.
//! Metered fields and scratch misses stream directly with the normal count/checksum
//! and checked write passes. No private paths are inspected or copied. A serializer
//! may still use internal scratch, for instance for a wide quantity mantissa.

use std::{
    collections::BTreeMap,
    io::{self, Write},
};

use iroha_crypto::Hash;
use iroha_data_model::fastpq::{TransferTranscript, TransferTranscriptBundle};
use norito::NoritoSerialize;

/// Fixed identity for this local public-content commitment grammar.
const PUBLIC_TRANSCRIPT_SEAL_DOMAIN: &[u8] =
    b"iroha:fastpq:source-inventory:public-transcripts:v1\0";
/// Separates one range's stream from the root stream over all ranges.
const PUBLIC_TRANSCRIPT_RANGE_DOMAIN: &[u8] =
    b"iroha:fastpq:source-inventory:public-transcript-range:v1\0";
/// Consecutive keys in one range, for every caller and thread count.
const RANGE_KEYS: usize = 256;

/// Exact local public-content digest and checked archive counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SourceTranscriptSeal {
    /// Domain-separated commitment to all public facts and occurrence boundaries.
    pub(super) digest: Hash,
    /// Complete number of transcript occurrences across every bundle.
    pub(super) transcript_count: u64,
    /// Complete number of deltas across every original transcript.
    pub(super) delta_count: u64,
}

/// Seal borrowed public facts without constructing a projection or copying private paths.
///
/// Canonical layout is independent of ambient flags. Serializer and writer errors discard the
/// entire in-progress hash; no partial seal is returned. This helper does not normalize quantities,
/// add missing digests, validate transfer arithmetic or authenticate the supplied archive.
pub(super) fn seal_public_transcripts(
    transcripts: &BTreeMap<Hash, Vec<TransferTranscript>>,
) -> Result<SourceTranscriptSeal, String> {
    seal_public_transcript_entries(
        transcripts
            .iter()
            .map(|(key, bundle)| (key, bundle.as_slice())),
    )
}

/// Check the original calls and remeasure their quotas on the owner while
/// workers hash ranges of the immutable transcript map. No worker sees a ledger.
/// Report failures in census, public seal, quota order on both paths.
pub(super) fn seal_during_census<T, Q>(
    transcripts: &BTreeMap<Hash, Vec<TransferTranscript>>,
    pool: Option<&rayon::ThreadPool>,
    census: impl FnOnce() -> Result<T, String>,
    reconcile: impl FnOnce(&T) -> Result<Q, String>,
) -> Result<(T, SourceTranscriptSeal, Q), String> {
    use iroha_data_model::account::address::{ChainDiscriminantGuard, chain_discriminant};

    if let Some(pool) = pool
        && transcripts.len() >= 128
        && pool.current_num_threads() > 1
        && norito::core::unmetered_encode_root()
    {
        let profile = chain_discriminant();
        let mut ranges = Vec::new();
        ranges.resize_with(transcripts.len().div_ceil(RANGE_KEYS), || None);
        let output = &mut ranges;
        let (checked, quota) = pool.in_place_scope(|scope| {
            // One worker walks the map and hands out each range as it finds it.
            scope.spawn(move |scope| {
                let mut rest = transcripts.iter();
                for range in output {
                    let entries = rest.clone().take(RANGE_KEYS);
                    scope.spawn(move |_| {
                        let _profile = ChainDiscriminantGuard::enter(profile);
                        if norito::core::unmetered_encode_root() {
                            *range = Some(seal_range(
                                entries.map(|(key, bundle)| (key, bundle.as_slice())),
                            ));
                        }
                    });
                    rest.by_ref().take(RANGE_KEYS).for_each(drop);
                }
            });
            let checked = census()?;
            // Reconciliation only reads the fixed journals and archive. Keep
            // even a refusal private until the earlier seal has succeeded.
            let quota = reconcile(&checked);
            Ok::<_, String>((checked, quota))
        })?;
        // A range without a result is a miss, not a verdict: hash the whole map
        // here. Otherwise the first failed range in key order is the error.
        let seal = match ranges.into_iter().collect::<Option<Vec<_>>>() {
            Some(ranges) => {
                let ranges = ranges.into_iter().collect::<Result<Vec<_>, _>>()?;
                join_ranges(transcripts.len(), &ranges)?
            }
            None => seal_public_transcripts(transcripts)?,
        };
        return Ok((checked, seal, quota?));
    }
    let checked = census()?;
    let seal = seal_public_transcripts(transcripts)?;
    let quota = reconcile(&checked)?;
    Ok((checked, seal, quota))
}

#[cfg(test)]
thread_local! {
    pub(super) static BUNDLE_SEAL_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Seal an already canonical ordinary bundle sequence through the identical borrowed stream.
///
/// This adapter does not sort, merge, or repair bundles. The owning inventory verifier must
/// check exact sorted keys, ordinary outer/inner identities, shapes and counts before calling it.
pub(super) fn seal_public_transcript_bundles(
    bundles: &[TransferTranscriptBundle],
) -> Result<SourceTranscriptSeal, String> {
    #[cfg(test)]
    BUNDLE_SEAL_PASSES.with(|passes| passes.set(passes.get() + 1));
    seal_public_transcript_entries(
        bundles
            .iter()
            .map(|bundle| (&bundle.entry_hash, bundle.transcripts.as_slice())),
    )
}

fn seal_public_transcript_entries<'a>(
    mut entries: impl ExactSizeIterator<Item = (&'a Hash, &'a [TransferTranscript])>,
) -> Result<SourceTranscriptSeal, String> {
    let keys = entries.len();
    let mut ranges = Vec::with_capacity(keys.div_ceil(RANGE_KEYS));
    while entries.len() != 0 {
        ranges.push(seal_range(entries.by_ref().take(RANGE_KEYS))?);
    }
    join_ranges(keys, &ranges)
}

/// Hash one complete range stream.
fn seal_range<'a>(
    entries: impl ExactSizeIterator<Item = (&'a Hash, &'a [TransferTranscript])>,
) -> Result<SourceTranscriptSeal, String> {
    hash_counted(|writer| write_public_transcript_entries(entries, writer))
}

/// Hash the root stream over every range of a map with `keys` keys, in order.
fn join_ranges(
    keys: usize,
    ranges: &[SourceTranscriptSeal],
) -> Result<SourceTranscriptSeal, String> {
    hash_counted(|writer| {
        writer.write_all(PUBLIC_TRANSCRIPT_SEAL_DOMAIN)?;
        let mut fields = FieldFrames::new(writer);
        fields.write(&add_count(0, keys)?)?;
        let mut transcript_count = 0;
        let mut delta_count = 0;
        for range in ranges {
            fields.write(&range.digest)?;
            transcript_count = add_count(transcript_count, range.transcript_count)?;
            delta_count = add_count(delta_count, range.delta_count)?;
        }
        fields.write(&transcript_count)?;
        fields.write(&delta_count)?;
        fields.flush()?;
        Ok((transcript_count, delta_count))
    })
}

/// Hash one stream and keep the counts that it committed.
fn hash_counted(
    write: impl FnOnce(&mut dyn Write) -> io::Result<(u64, u64)>,
) -> Result<SourceTranscriptSeal, String> {
    let mut counts = (0, 0);
    let digest = Hash::new_from_writer(|writer| {
        counts = write(writer)?;
        Ok(())
    })
    .map_err(|error| format!("FASTPQ source public transcript sealing failed: {error}"))?;
    Ok(SourceTranscriptSeal {
        digest,
        transcript_count: counts.0,
        delta_count: counts.1,
    })
}

/// Retain the original map-stream test seam while sharing production grammar with bundles.
#[cfg(test)]
fn write_public_transcript_stream(
    transcripts: &BTreeMap<Hash, Vec<TransferTranscript>>,
    writer: &mut dyn Write,
) -> io::Result<(u64, u64)> {
    write_public_transcript_entries(
        transcripts
            .iter()
            .map(|(key, bundle)| (key, bundle.as_slice())),
        writer,
    )
}

/// Write one range's grammar from a borrowed, exact-length entry sequence.
fn write_public_transcript_entries<'a>(
    entries: impl ExactSizeIterator<Item = (&'a Hash, &'a [TransferTranscript])>,
    writer: &mut dyn Write,
) -> io::Result<(u64, u64)> {
    writer.write_all(PUBLIC_TRANSCRIPT_RANGE_DOMAIN)?;
    let mut fields = FieldFrames::new(writer);
    fields.write(&add_count(0, entries.len())?)?;
    let mut transcript_count = 0;
    let mut delta_count = 0;
    // The common case has one transcript per key, one delta per transcript, and
    // matching batch and entry hashes. None of those equalities is required here.
    let mut singleton = LastFrame::new();
    let mut write_count = |fields: &mut FieldFrames<'_>, count: u64| {
        if count == 1 {
            singleton.write(fields, &1_u64)
        } else {
            fields.write(&count)
        }
    };
    let mut batch = LastFrame::new();
    let mut asset = LastFrame::new();
    let mut amount = LastFrame::new();
    // Adjacent calls can share starting balances or exact successors.
    // Each position is independent. Never derive a balance from an
    // earlier call, even when the accounts and amounts match.
    let mut from_before = LastFrame::new();
    let mut from_after = LastFrame::new();
    let mut to_before = LastFrame::new();
    let mut to_after = LastFrame::new();
    let mut recipient = LastFrame::new();
    for (key, bundle) in entries {
        batch.write(&mut fields, key)?;
        let bundle_count = add_count(0, bundle.len())?;
        transcript_count = add_count(transcript_count, bundle.len())?;
        write_count(&mut fields, bundle_count)?;
        for transcript in bundle {
            batch.write(&mut fields, &transcript.batch_hash)?;
            fields.write(&transcript.authority_digest)?;
            fields.write(&transcript.poseidon_preimage_digest)?;
            let deltas = add_count(0, transcript.deltas.len())?;
            delta_count = add_count(delta_count, transcript.deltas.len())?;
            write_count(&mut fields, deltas)?;
            for delta in &transcript.deltas {
                fields.write(&delta.from_account)?;
                recipient.write(&mut fields, &delta.to_account)?;
                asset.write(&mut fields, &delta.asset_definition)?;
                amount.write(&mut fields, &delta.amount)?;
                from_before.write(&mut fields, &delta.from_balance_before)?;
                from_after.write(&mut fields, &delta.from_balance_after)?;
                to_before.write(&mut fields, &delta.to_balance_before)?;
                to_after.write(&mut fields, &delta.to_balance_after)?;
            }
        }
    }
    fields.write(&transcript_count)?;
    fields.write(&delta_count)?;
    fields.flush()?;
    Ok((transcript_count, delta_count))
}

/// Scratch thresholds only. A larger field still uses the ordinary stream.
const FIELD_BYTES: usize = 128;
const CHUNK_BYTES: usize = 2048;

/// Pending complete frames, in grammar order. The writer never sees a partial
/// scratch encoding, even when the last field needed more than the free space.
struct FieldFrames<'writer> {
    writer: &'writer mut dyn Write,
    bytes: [u8; CHUNK_BYTES],
    used: usize,
    buffered: bool,
}

impl<'writer> FieldFrames<'writer> {
    fn new(writer: &'writer mut dyn Write) -> Self {
        Self {
            writer,
            bytes: [0; CHUNK_BYTES],
            used: 0,
            buffered: !norito::core::decode_limits_active()
                && !norito::core::encode_work_accounting_active(),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.used != 0 {
            self.writer.write_all(&self.bytes[..self.used])?;
            self.used = 0;
        }
        Ok(())
    }

    fn write<T: NoritoSerialize>(&mut self, value: &T) -> io::Result<()> {
        if self.buffered {
            if self.bytes.len() - self.used < FIELD_BYTES {
                self.flush()?;
            }
            if let Ok(Some(len)) =
                norito::core::try_canonical_frame_into_scratch(value, &mut self.bytes[self.used..])
            {
                self.used += len;
                return Ok(());
            }
            self.flush()?;
        }
        write_canonical_field(self.writer, value)
    }
}

/// A single borrowed value and its canonical frame. Used only for public types
/// whose equality compares the complete encoded value, including quantity scale.
struct LastFrame<'a, T> {
    bytes: [u8; FIELD_BYTES],
    last: Option<(&'a T, usize)>,
}
impl<'a, T: Eq + NoritoSerialize> LastFrame<'a, T> {
    fn new() -> Self {
        Self {
            bytes: [0; FIELD_BYTES],
            last: None,
        }
    }

    fn write(&mut self, out: &mut FieldFrames<'_>, value: &'a T) -> io::Result<()> {
        if !out.buffered {
            return out.write(value);
        }
        let len = if let Some((last, len)) = self.last
            && last == value
        {
            len
        } else {
            // A miss can overwrite part of the prior frame. Invalidate before encoding.
            self.last = None;
            let Ok(Some(len)) =
                norito::core::try_canonical_frame_into_scratch(value, &mut self.bytes)
            else {
                return out.write(value);
            };
            self.last = Some((value, len));
            len
        };
        if out.bytes.len() - out.used < len {
            out.flush()?;
        }
        out.bytes[out.used..out.used + len].copy_from_slice(&self.bytes[..len]);
        out.used += len;
        Ok(())
    }
}

/// Preserve count overflow as a fallible producer error before publishing a seal.
fn add_count(total: u64, more: impl TryInto<u64>) -> io::Result<u64> {
    more.try_into()
        .ok()
        .and_then(|more| total.checked_add(more))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "FASTPQ source public transcript count exceeds u64",
            )
        })
}

/// Retain nominal framing and serializer errors through the incremental hash writer.
fn write_canonical_field<T: NoritoSerialize>(writer: &mut dyn Write, value: &T) -> io::Result<()> {
    norito::core::write_canonical_to_writer(value, writer).map_err(io::Error::other)
}

#[cfg(test)]
mod tests;
