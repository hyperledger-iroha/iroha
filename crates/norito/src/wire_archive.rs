//! Indexed storage of exact wire records with a bounded shared zstd prefix.
//!
//! Write complete canonical wire bytes with [`write`]. Open the resulting file
//! once with [`WireArchive::open`] and request individual records by ordinal.
//! Records can be copied back to their original wire without deserializing a model.

use std::io::{self, Read, Seek, SeekFrom, Write};

use zstd::zstd_safe::{self, CCtx, CDict, CParameter, DCtx, DDict};

use crate::{
    Error, NoritoDeserialize, NoritoSchema, NoritoSerialize,
    core::{
        Header, WireLayout, payload_len_to_usize, reserve_decode_allocation, varint_len_prefix_len,
    },
    hardware_crc64,
};

// Each group has a prefix slot followed by up to GROUP_LEN record slots.
const GROUP_LEN: usize = 16;
const MAX_PREFIX: usize = 8192;
const GROUPS_PER_WINDOW: usize = 4;
const RECORDS_PER_WINDOW: usize = GROUP_LEN * GROUPS_PER_WINDOW;
const RANKED_PREFIX: usize = MAX_PREFIX * GROUPS_PER_WINDOW;
const BASE_WINDOW_PREFIX: usize = 56 * 1024;
const MAX_WINDOW_PREFIX: usize = 88 * 1024;
const CACHE_BYTES: usize = 2 * 1024 * 1024;
const TEMPORAL_SAMPLE_BYTES: usize = 16 * 1024;
// Midpoint, then the midpoints of successive halves, quarters and eighths.
const TEMPORAL_RANKS: [usize; 31] = [
    16, 8, 24, 4, 12, 20, 28, 2, 6, 10, 14, 18, 22, 26, 30, 1, 3, 5, 7, 9, 11, 13, 15, 17, 19, 21,
    23, 25, 27, 29, 31,
];
const TEMPORAL_MIN_REPEAT: usize = 80;
const FOOTER_SIZE: u64 = 8;
const SHARED_FRAME_LEVEL: i32 = 9;
const DONOR_LEVEL: i32 = 18;
const TRAINED_FRAME_LEVEL: i32 = 15;
const TRAINED_FRAME_CACHE_BYTES: usize = 512 * 1024;
// Use the two-byte, publicly assignable range from RFC 8878 §5.
const DICTIONARY_ID_BASE: u32 = 1 << 15;
// zstd 1.5.x uses less than 32 KiB of entropy tables in a prepared DDict.
// Charge the bound before allocation and check the actual size before caching.
const DICTIONARY_TABLE_BYTES: usize = 32 * 1024;

// Index eight-byte windows in the dictionary being built. An entry is the
// most recent offset plus one; zero denotes an empty slot.
const HASH_WINDOW: usize = 8;
const HASH_BITS: u32 = 15;
const MIN_REPEAT: usize = 48;
const MAX_SAMPLE: usize = 64 * 1024;

fn window_hash(bytes: &[u8]) -> usize {
    let word = u64::from_le_bytes(bytes[..HASH_WINDOW].try_into().unwrap());
    ((word ^ (word >> 33)).wrapping_mul(0xff51_afd7_ed55_8ccd) >> (64 - HASH_BITS)) as usize
}

// Carry the match table across exemplars so a span common to multiple records
// occupies the dictionary only once. Source records are never modified.
fn compact_prefix(samples: &[&[u8]], limit: usize, min_repeat: usize) -> Result<Vec<u8>, Error> {
    let samples = samples.iter().map(|s| &s[..s.len().min(MAX_SAMPLE)]);
    let capacity = samples.clone().map(<[u8]>::len).sum::<usize>().min(limit);
    let mut prefix = buffer(capacity)?;
    if capacity < 2 * min_repeat {
        for sample in samples {
            prefix.extend_from_slice(&sample[..sample.len().min(capacity - prefix.len())]);
        }
        return Ok(prefix);
    }
    let slots = 1_usize << HASH_BITS;
    let mut offsets = Vec::new();
    offsets
        .try_reserve_exact(slots)
        .map_err(|_| Error::AllocationFailed {
            bytes: (slots * size_of::<u32>()) as u64,
        })?;
    offsets.resize(slots, 0u32);
    for mut input in samples {
        while !input.is_empty() && prefix.len() < limit {
            if input.len() >= min_repeat {
                let offset = offsets[window_hash(input)];
                if offset != 0 {
                    let previous = &prefix[offset as usize - 1..];
                    if previous.starts_with(&input[..min_repeat]) {
                        let extra = previous[min_repeat..]
                            .iter()
                            .zip(&input[min_repeat..])
                            .take_while(|(left, right)| left == right)
                            .count();
                        input = &input[min_repeat + extra..];
                        continue;
                    }
                }
            }
            prefix.push(input[0]);
            input = &input[1..];
            if prefix.len() >= HASH_WINDOW {
                let start = prefix.len() - HASH_WINDOW;
                offsets[window_hash(&prefix[start..])] = (start + 1) as u32;
            }
        }
    }
    Ok(prefix)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, NoritoSerialize, NoritoDeserialize, NoritoSchema)]
#[norito_schema(name = "norito.wire_archive.CodingV1")]
enum Coding {
    Plain,
    Zstd,
    PrefixZstd,
    WindowPrefixZstd,
    // First donor in a window. Its stored length selects plain or zstd bytes.
    TrainedDictionary,
}

#[derive(Clone, Copy, Debug, NoritoSerialize, NoritoDeserialize, NoritoSchema)]
#[norito_schema(name = "norito.wire_archive.ExtentV1")]
struct Extent {
    end: u64,
    wire_len: u64,
    checksum: u64,
    coding: Coding,
}

#[derive(NoritoSerialize, NoritoDeserialize, NoritoSchema)]
#[norito_schema(name = "norito.wire_archive.DirectoryV1")]
struct Directory {
    entries: Vec<Extent>,
}

// One framed dense extent contains three eight-byte fields and a unit enum tag.
const EXTENT_STRIDE: usize = 1 + 3 * (1 + 8) + (1 + 1);

fn directory_len(slots: usize) -> Result<usize, Error> {
    let vector = slots
        .checked_mul(EXTENT_STRIDE)
        .and_then(|rows| rows.checked_add(varint_len_prefix_len(slots)))
        .ok_or(Error::LengthMismatch)?;
    vector
        .checked_add(varint_len_prefix_len(vector) + Header::SIZE)
        .ok_or(Error::LengthMismatch)
}

impl Directory {
    fn decode_index(bytes: &[u8]) -> Result<Self, Error> {
        // A caller's budget counts the generic field visits and canonical re-encoding.
        // Large directories can also reach the capped default allocation allowance.
        if crate::core::frame_accounting_active()
            || bytes.len()
                > crate::CANONICAL_DECODE_MAX_EXTRA_ALLOCATION_BYTES
                    / crate::CANONICAL_DECODE_ALLOCATION_EXTRA_MULTIPLIER
        {
            return crate::decode_canonical_with_layout(bytes, WireLayout::Dense);
        }
        let flags = WireLayout::Dense.code();
        let payload = crate::canonical_frame_payload::<Self>(bytes, flags)?;
        let (field_length, field_header) =
            crate::core::read_len_from_slice_with_flags(payload, flags)?;
        let field = &payload[field_header..];
        if field.len() != field_length {
            return Err(Error::LengthMismatch);
        }
        let (count, count_header) = crate::core::read_len_from_slice_with_flags(field, flags)?;
        let (rows, tail) = field[count_header..].as_chunks::<EXTENT_STRIDE>();
        if rows.len() != count || !tail.is_empty() {
            return Err(Error::LengthMismatch);
        }
        let mut entries = Vec::new();
        entries
            .try_reserve_exact(count)
            .map_err(|_| Error::AllocationFailed {
                bytes: count.saturating_mul(size_of::<Extent>()) as u64,
            })?;
        for row in rows {
            // All lengths and tags fit a single canonical varint. Every bit pattern
            // of the three little-endian u64 fields re-encodes to itself.
            if [row[0], row[1], row[10], row[19], row[28]] != [29, 8, 8, 8, 1] {
                return Err(Error::NonCanonicalEncoding);
            }
            let coding = match row[29] {
                0 => Coding::Plain,
                1 => Coding::Zstd,
                2 => Coding::PrefixZstd,
                3 => Coding::WindowPrefixZstd,
                4 => Coding::TrainedDictionary,
                _ => return Err(Error::NonCanonicalEncoding),
            };
            entries.push(Extent {
                end: u64::from_le_bytes(row[2..10].try_into().unwrap()),
                wire_len: u64::from_le_bytes(row[11..19].try_into().unwrap()),
                checksum: u64::from_le_bytes(row[20..28].try_into().unwrap()),
                coding,
            });
        }
        Ok(Self { entries })
    }
}

fn zstd_error(code: usize) -> Error {
    io::Error::other(zstd_safe::get_error_name(code)).into()
}

fn buffer(size: usize) -> Result<Vec<u8>, Error> {
    let mut buf = Vec::new();
    buf.try_reserve_exact(size)
        .map_err(|_| Error::AllocationFailed { bytes: size as u64 })?;
    Ok(buf)
}

// Each trial uses the same raw dictionary for several independent frames.
// Reuse its zstd match tables, encoder workspace and output capacity.
struct FrameEncoder<'p> {
    ctx: Option<CCtx<'p>>,
    prefix: &'p [u8],
    dictionary: Option<CDict<'static>>,
    output: Vec<u8>,
    level: i32,
    prepare_dictionary: bool,
}

impl<'p> FrameEncoder<'p> {
    fn new(prefix: &'p [u8]) -> Self {
        let level = if prefix.len() > MAX_PREFIX {
            SHARED_FRAME_LEVEL
        } else {
            6
        };
        Self::with_level(prefix, level)
    }

    fn for_plan(prefix: &'p [u8], trained: bool) -> Self {
        if trained {
            let mut encoder = Self::with_level(prefix, TRAINED_FRAME_LEVEL);
            encoder.prepare_dictionary = true;
            encoder
        } else {
            Self::new(prefix)
        }
    }

    fn with_level(prefix: &'p [u8], level: i32) -> Self {
        Self {
            ctx: None,
            prefix,
            dictionary: None,
            level,
            output: Vec::new(),
            // The prepared API interprets dictionary magic. Keep raw history
            // beginning with these bytes on the explicit prefix path.
            prepare_dictionary: prefix.len() > MAX_PREFIX
                && !prefix.starts_with(&zstd_safe::MAGIC_DICTIONARY.to_le_bytes()),
        }
    }

    fn pack<'a>(&'a mut self, wire: &'a [u8]) -> Result<&'a [u8], Error> {
        if wire.len() < 32 {
            return Ok(wire);
        }
        let ctx = match &mut self.ctx {
            Some(ctx) => ctx,
            empty => {
                let mut ctx = CCtx::try_create()
                    .ok_or_else(|| io::Error::other("zstd encoder allocation"))?;
                ctx.set_parameter(CParameter::CompressionLevel(self.level))
                    .map_err(zstd_error)?;
                if self.prepare_dictionary {
                    self.dictionary = Some(
                        CDict::try_create(self.prefix, self.level)
                            .ok_or_else(|| io::Error::other("zstd dictionary allocation"))?,
                    );
                }
                empty.insert(ctx)
            }
        };
        self.output.clear();
        let bound = zstd_safe::compress_bound(wire.len());
        self.output
            .try_reserve_exact(bound)
            .map_err(|_| Error::AllocationFailed {
                bytes: bound as u64,
            })?;
        if let Some(dictionary) = &self.dictionary {
            ctx.compress_using_cdict(&mut self.output, wire, dictionary)
        } else {
            ctx.ref_prefix(self.prefix).map_err(zstd_error)?;
            ctx.compress2(&mut self.output, wire)
        }
        .map_err(zstd_error)?;
        if self.output.len() < wire.len() {
            Ok(&self.output)
        } else {
            Ok(wire)
        }
    }
}

// The expensive trained trial already produces the final record frames. Keep
// those that fit, leaving larger records to be recompressed during emission.
#[derive(Default)]
struct MeasuredFrames {
    frames: Vec<Vec<u8>>,
    remaining: usize,
}

impl MeasuredFrames {
    fn new(count: usize, budget: usize) -> Result<Self, Error> {
        let mut frames = Vec::new();
        let index_bytes = count * size_of::<Vec<u8>>();
        if index_bytes > budget {
            return Ok(Self::default());
        }
        frames
            .try_reserve_exact(count)
            .map_err(|_| Error::AllocationFailed {
                bytes: index_bytes as u64,
            })?;
        let Some(remaining) = budget.checked_sub(frames.capacity() * size_of::<Vec<u8>>()) else {
            return Ok(Self::default());
        };
        frames.resize_with(count, Vec::new);
        Ok(Self { frames, remaining })
    }

    fn remember(&mut self, index: usize, packed: &[u8]) -> Result<(), Error> {
        if !packed.is_empty() && packed.len() <= self.remaining {
            let mut frame = buffer(packed.len())?;
            if frame.capacity() <= self.remaining {
                self.remaining -= frame.capacity();
                frame.extend_from_slice(packed);
                self.frames[index] = frame;
            }
        }
        Ok(())
    }

    fn pack<'a>(
        &'a self,
        index: usize,
        wire: &'a [u8],
        encoder: &'a mut FrameEncoder<'_>,
    ) -> Result<&'a [u8], Error> {
        match self.frames.get(index) {
            Some(bytes) if !bytes.is_empty() => Ok(bytes),
            _ => encoder.pack(wire),
        }
    }
}

#[derive(Default)]
struct PrefixPlan {
    prefix: Vec<u8>,
    // A window contains at most 64 records. A set bit chooses the prefix.
    relative: u64,
    savings: u64,
    stored_prefix_len: usize,
    refined_prefix: Option<Vec<u8>>,
    trained: bool,
    measured: MeasuredFrames,
}

impl PrefixPlan {
    // Spend the stronger compression pass only on the best shared candidate.
    // Charge its final stored size before comparing against the local groups.
    fn refine_shared_prefix(&mut self) -> Result<(), Error> {
        if self.prefix.len() <= MAX_PREFIX {
            return Ok(());
        }
        let mut encoder = FrameEncoder::with_level(&[], DONOR_LEVEL);
        let stored_len = encoder.pack(&self.prefix)?.len();
        if stored_len < self.stored_prefix_len {
            self.savings = self
                .savings
                .checked_add((self.stored_prefix_len - stored_len) as u64)
                .ok_or(Error::LengthMismatch)?;
            self.stored_prefix_len = stored_len;
            self.refined_prefix = Some(encoder.output);
        }
        Ok(())
    }

    fn consider(
        &mut self,
        records: &[&[u8]],
        independent: &[usize],
        candidate: Vec<u8>,
        trained: bool,
        independent_encoder: &mut FrameEncoder<'_>,
    ) -> Result<(), Error> {
        if candidate.is_empty() || candidate == self.prefix {
            return Ok(());
        }
        let mut gross = 0_u64;
        let mut relative = 0;
        let mut measured = if trained {
            MeasuredFrames::new(records.len(), TRAINED_FRAME_CACHE_BYTES)?
        } else {
            MeasuredFrames::default()
        };
        let mut encoder = FrameEncoder::for_plan(&candidate, trained);
        for (i, (wire, &size)) in records.iter().zip(independent).enumerate() {
            let packed = encoder.pack(wire)?;
            if packed.len() < size {
                measured.remember(i, packed)?;
                relative |= 1 << i;
                gross = gross
                    .checked_add((size - packed.len()) as u64)
                    .ok_or(Error::LengthMismatch)?;
            }
        }
        drop(encoder);
        let stored_prefix_len = independent_encoder.pack(&candidate)?.len();
        let savings = gross.saturating_sub(stored_prefix_len as u64);
        if savings > self.savings {
            *self = Self {
                prefix: candidate,
                relative,
                savings,
                stored_prefix_len,
                refined_prefix: None,
                trained,
                measured,
            };
        }
        Ok(())
    }
}

/// Rank by independent stored size, with input order breaking ties.
fn ranked(sizes: &[usize]) -> [usize; RECORDS_PER_WINDOW] {
    let mut order = std::array::from_fn(|i| i);
    order[..sizes.len()].sort_unstable_by_key(|&i| (sizes[i], i));
    order
}

// Larger shared prefixes are useful when the cache can hold them. For long
// archives, preserve the number of windows addressable at the base size.
fn window_prefix_limit(record_count: usize) -> usize {
    let windows = record_count.div_ceil(RECORDS_PER_WINDOW).max(1);
    (CACHE_BYTES / windows).clamp(BASE_WINDOW_PREFIX, MAX_WINDOW_PREFIX)
}

// Subsequent exemplars emphasize their interiors. The first keeps the edges
// available for matching recurring envelopes, while shorter samples can cover
// more records under the same decoded prefix limit.
fn temporal_sample(wire: &[u8], interior: bool) -> &[u8] {
    let sample = if interior {
        let start = (wire.len() / 32).min(512);
        let end = wire.len() - (wire.len() / 16).min(1536);
        &wire[start..end]
    } else {
        wire
    };
    &sample[..sample.len().min(TEMPORAL_SAMPLE_BYTES)]
}

// Train entropy tables against bounded wire samples while retaining the chosen
// dictionary's match history. zstd can decline poorly distributed samples.
fn trained_dictionary(prefix: &[u8], records: &[&[u8]]) -> Result<Option<Vec<u8>>, Error> {
    if prefix.len() <= MAX_PREFIX || records.is_empty() || records.len() > RECORDS_PER_WINDOW {
        return Ok(None);
    }
    let mut sizes = [0usize; RECORDS_PER_WINDOW];
    let mut samples_len = 0;
    for (size, wire) in sizes.iter_mut().zip(records) {
        *size = wire.len().min(TEMPORAL_SAMPLE_BYTES);
        samples_len += *size;
    }
    if samples_len == 0 {
        return Ok(None);
    }
    let mut samples = buffer(samples_len)?;
    for (wire, &size) in records.iter().zip(&sizes) {
        samples.extend_from_slice(&wire[..size]);
    }
    let mut dictionary = buffer(prefix.len())?;
    dictionary.resize(prefix.len(), 0);
    let params = zstd_safe::zstd_sys::ZDICT_params_t {
        compressionLevel: TRAINED_FRAME_LEVEL,
        notificationLevel: 0,
        dictID: DICTIONARY_ID_BASE | (hardware_crc64(prefix) as u32 & (DICTIONARY_ID_BASE - 1)),
    };
    // SAFETY: all buffers are distinct and live for the call. The first
    // records.len() sizes partition samples exactly. zstd may write at most
    // dictionary.len() bytes, including the entropy header.
    let len = unsafe {
        zstd_safe::zstd_sys::ZDICT_finalizeDictionary(
            dictionary.as_mut_ptr().cast(),
            dictionary.len(),
            prefix.as_ptr().cast(),
            prefix.len(),
            samples.as_ptr().cast(),
            sizes.as_ptr(),
            records.len() as u32,
            params,
        )
    };
    if len > dictionary.len() {
        return Ok(None);
    }
    dictionary.truncate(len);
    Ok(Some(dictionary))
}

fn write_window(
    writer: &mut impl Write,
    entries: &mut Vec<Extent>,
    records: &[&[u8]],
    prefix_limit: usize,
    train: bool,
) -> Result<(), Error> {
    let mut independent = FrameEncoder::new(&[]);
    let mut sizes = [0; RECORDS_PER_WINDOW];
    for (size, wire) in sizes.iter_mut().zip(records) {
        *size = independent.pack(wire)?.len();
    }
    let sizes = &sizes[..records.len()];
    let mut locals: [PrefixPlan; GROUPS_PER_WINDOW] = Default::default();
    let groups = records.chunks(GROUP_LEN).zip(sizes.chunks(GROUP_LEN));
    for ((group, sizes), plan) in groups.zip(&mut locals) {
        if let Some(second) = group.get(1) {
            // zstd drops prefix history that overlaps the source. Keep distinct copies.
            let raw = second[..MAX_PREFIX.min(second.len() / 2)].to_vec();
            plan.consider(group, sizes, raw, false, &mut independent)?;
            let exemplar = ranked(sizes)[(group.len() - 1) * 3 / 4];
            plan.consider(
                group,
                sizes,
                compact_prefix(&[group[exemplar]], MAX_PREFIX, MIN_REPEAT)?,
                false,
                &mut independent,
            )?;
        }
    }

    let mut shared = PrefixPlan::default();
    if records.len() > GROUP_LEN {
        let order = ranked(sizes);
        // Start with the upper quartile. The remaining ranks cover smaller,
        // median and extreme records if there is space left in the dictionary.
        let samples = [3, 1, 2, 4, 0].map(|q| records[order[(records.len() - 1) * q / 4]]);
        shared.consider(
            records,
            sizes,
            compact_prefix(&samples, RANKED_PREFIX, MIN_REPEAT)?,
            false,
            &mut independent,
        )?;
        // The first fifteen ranks bisect the window down to sixteenths.
        // Longer retained matches can be cheaper to encode in the stored donor.
        let count = if records.len() >= 32 && prefix_limit > BASE_WINDOW_PREFIX {
            TEMPORAL_RANKS.len()
        } else {
            15
        };
        for (limit, min_repeat, count, interior) in [
            (BASE_WINDOW_PREFIX, TEMPORAL_MIN_REPEAT, 15, false),
            (prefix_limit, 128, count, true),
        ] {
            let temporal = std::array::from_fn::<_, { TEMPORAL_RANKS.len() }, _>(|i| {
                let wire = records[(records.len() - 1) * TEMPORAL_RANKS[i] / 32];
                temporal_sample(wire, interior && i != 0)
            });
            shared.consider(
                records,
                sizes,
                compact_prefix(&temporal[..count], limit, min_repeat)?,
                false,
                &mut independent,
            )?;
        }
    }
    shared.refine_shared_prefix()?;
    let use_shared =
        u128::from(shared.savings) > locals.iter().map(|p| u128::from(p.savings)).sum();
    if use_shared
        && train
        && let Some(dictionary) = trained_dictionary(&shared.prefix, records)?
    {
        let mut trained = PrefixPlan::default();
        trained.consider(records, sizes, dictionary, true, &mut independent)?;
        trained.refine_shared_prefix()?;
        if trained.savings > shared.savings {
            shared = trained;
        }
    }
    let mut shared_encoder = FrameEncoder::for_plan(&shared.prefix, shared.trained);
    for (i, group) in records.chunks(GROUP_LEN).enumerate() {
        let (plan, mask, coding) = if use_shared {
            (
                &shared,
                shared.relative >> (i * GROUP_LEN),
                Coding::WindowPrefixZstd,
            )
        } else {
            (&locals[i], locals[i].relative, Coding::PrefixZstd)
        };
        let donor = if use_shared && i != 0 {
            &[][..]
        } else {
            &plan.prefix
        };
        let packed_donor = if donor.is_empty() {
            donor
        } else if let Some(packed) = plan.refined_prefix.as_deref() {
            packed
        } else {
            independent.pack(donor)?
        };
        let donor_coding = if use_shared && i == 0 && plan.trained {
            Coding::TrainedDictionary
        } else {
            Coding::Zstd
        };
        append(writer, entries, donor, packed_donor, donor_coding)?;
        let mut local_encoder;
        let relative = if use_shared {
            &mut shared_encoder
        } else {
            local_encoder = FrameEncoder::new(&plan.prefix);
            &mut local_encoder
        };
        for (j, &wire) in group.iter().enumerate() {
            let (packed, coding) = if mask & (1 << j) != 0 {
                (
                    plan.measured.pack(i * GROUP_LEN + j, wire, relative)?,
                    coding,
                )
            } else {
                (independent.pack(wire)?, Coding::Zstd)
            };
            append(writer, entries, wire, packed, coding)?;
        }
    }
    Ok(())
}

fn append(
    writer: &mut impl Write,
    entries: &mut Vec<Extent>,
    wire: &[u8],
    packed: &[u8],
    compressed_coding: Coding,
) -> Result<(), Error> {
    let coding = if packed.len() < wire.len() || compressed_coding == Coding::TrainedDictionary {
        compressed_coding
    } else {
        Coding::Plain
    };
    let start = entries.last().map_or(0, |last| last.end);
    let end = start
        .checked_add(packed.len() as u64)
        .ok_or(Error::LengthMismatch)?;
    writer.write_all(packed)?;
    entries.push(Extent {
        end,
        wire_len: wire.len() as u64,
        checksum: hardware_crc64(wire),
        coding,
    });
    Ok(())
}

/// Write an immutable archive starting at offset zero of an empty destination.
/// Each input is a complete wire record. Its ordinal is its position in `records`.
/// Discard a partial destination if writing fails.
///
/// Each window of up to 64 records uses the cheaper of group dictionaries and
/// a shared dictionary. The comparison includes dictionary storage. Each record
/// can still use independent compression or plain bytes.
pub fn write(mut writer: impl Write, records: &[&[u8]]) -> Result<(), Error> {
    let slots = records
        .len()
        .checked_add(records.len().div_ceil(GROUP_LEN))
        .ok_or(Error::LengthMismatch)?;
    let index_len = directory_len(slots)?;
    payload_len_to_usize(index_len as u64)?;
    for wire in records {
        payload_len_to_usize(wire.len() as u64)?;
    }
    let mut entries = Vec::new();
    entries
        .try_reserve_exact(slots)
        .map_err(|_| Error::AllocationFailed {
            bytes: (slots as u64).saturating_mul(size_of::<Extent>() as u64),
        })?;
    let prefix_limit = window_prefix_limit(records.len());
    // Larger archives keep raw dictionaries so the additional tables cannot
    // displace windows that were addressable in the same cache.
    let train = records.len().div_ceil(RECORDS_PER_WINDOW)
        <= CACHE_BYTES / (prefix_limit + DICTIONARY_TABLE_BYTES);
    for records in records.chunks(RECORDS_PER_WINDOW) {
        write_window(&mut writer, &mut entries, records, prefix_limit, train)?;
    }
    let index = crate::encode_canonical_with_layout(&Directory { entries }, WireLayout::Dense)?;
    if index.len() != index_len {
        return Err(Error::LengthMismatch);
    }
    writer.write_all(&index)?;
    writer.write_all(&(index.len() as u64).to_le_bytes())?;
    writer.flush()?;
    Ok(())
}

enum CachedPrefix {
    Raw(Vec<u8>),
    TrainedBytes {
        bytes: Vec<u8>,
        id: std::num::NonZeroU32,
    },
    Trained(DDict<'static>),
}

#[derive(Default)]
struct CachedWindow {
    index: Option<usize>,
    prefixes: [Option<CachedPrefix>; GROUPS_PER_WINDOW],
}

/// Seekable archive of byte-exact records. The reader retains the directory
/// and lazily caches at most 2 MiB of decoded prefixes.
pub struct WireArchive<R> {
    reader: R,
    entries: Vec<Extent>,
    cache: Vec<CachedWindow>,
    decoder: Option<DCtx<'static>>,
}

impl<R: Read + Seek> WireArchive<R> {
    /// Verify the directory, physical extents and exact file length. Record
    /// contents and prefixes are read and verified on demand.
    pub fn open(mut reader: R) -> Result<Self, Error> {
        let footer = reader.seek(SeekFrom::End(-(FOOTER_SIZE as i64)))?;
        let mut length = [0; 8];
        reader.read_exact(&mut length)?;
        let index_len = u64::from_le_bytes(length);
        let index_start = footer.checked_sub(index_len).ok_or(Error::LengthMismatch)?;
        let index_len = payload_len_to_usize(index_len)?;
        reader.seek(SeekFrom::Start(index_start))?;
        let bytes = read_exact_vec(&mut reader, index_len)?;
        let Directory { entries } = Directory::decode_index(&bytes)?;
        let mut start = 0;
        let mut prefix_len = 0;
        let mut window_prefix_len = 0;
        // Four local dictionaries together occupy at most RANKED_PREFIX.
        let mut largest_window = RANKED_PREFIX;
        for (i, e) in entries.iter().enumerate() {
            let stored = e.end.checked_sub(start).ok_or(Error::LengthMismatch)?;
            if e.end > index_start {
                return Err(Error::LengthMismatch);
            }
            if i % (GROUP_LEN + 1) == 0 {
                let first = (i / (GROUP_LEN + 1)).is_multiple_of(GROUPS_PER_WINDOW);
                if first {
                    window_prefix_len = e.wire_len;
                }
                let limit = if first {
                    MAX_WINDOW_PREFIX
                } else if window_prefix_len > MAX_PREFIX as u64 {
                    0
                } else {
                    MAX_PREFIX
                };
                let trained = first
                    && e.coding == Coding::TrainedDictionary
                    && e.wire_len > MAX_PREFIX as u64;
                if e.wire_len > limit as u64
                    || !(trained || matches!(e.coding, Coding::Plain | Coding::Zstd))
                {
                    return Err(Error::LengthMismatch);
                }
                let table_bytes = if trained { DICTIONARY_TABLE_BYTES } else { 0 };
                largest_window = largest_window.max(e.wire_len as usize + table_bytes);
                prefix_len = e.wire_len;
            }
            let valid = match e.coding {
                Coding::Plain => stored == e.wire_len,
                Coding::Zstd => stored > 0 && stored < e.wire_len,
                Coding::TrainedDictionary => {
                    i % (GROUP_LEN + 1) == 0 && stored > 0 && stored <= e.wire_len
                }
                Coding::PrefixZstd => {
                    (1..=MAX_PREFIX as u64).contains(&prefix_len)
                        && stored > 0
                        && stored < e.wire_len
                }
                Coding::WindowPrefixZstd => {
                    window_prefix_len > 0 && stored > 0 && stored < e.wire_len
                }
            };
            if !valid {
                return Err(Error::LengthMismatch);
            }
            start = e.end;
        }
        if entries.len() % (GROUP_LEN + 1) == 1 || start != index_start {
            return Err(Error::LengthMismatch);
        }
        let slots = entries
            .len()
            .div_ceil(GROUP_LEN + 1)
            .div_ceil(GROUPS_PER_WINDOW)
            .min(CACHE_BYTES / largest_window);
        let cache_bytes = slots * size_of::<CachedWindow>();
        reserve_decode_allocation(cache_bytes)?;
        let mut cache = Vec::new();
        cache
            .try_reserve_exact(slots)
            .map_err(|_| Error::AllocationFailed {
                bytes: cache_bytes as u64,
            })?;
        cache.resize_with(slots, CachedWindow::default);
        Ok(Self {
            reader,
            entries,
            cache,
            decoder: None,
        })
    }

    /// Number of addressable wire records.
    pub fn len(&self) -> usize {
        self.entries.len() - self.entries.len().div_ceil(GROUP_LEN + 1)
    }

    /// Whether the archive has zero records.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Restore a single original wire, enforcing the caller's uncompressed size
    /// ceiling and Norito's archive limit before reading or allocating its body.
    pub fn read(&mut self, index: usize, max_wire_len: usize) -> Result<Vec<u8>, Error> {
        if index >= self.len() {
            return Err(Error::LengthMismatch);
        }
        let group = index / GROUP_LEN;
        let slot = index + group + 1;
        let entry = self.entries[slot];
        let len = payload_len_to_usize(entry.wire_len)?;
        if len > max_wire_len {
            return Err(Error::ArchiveLengthExceeded {
                length: entry.wire_len,
                limit: max_wire_len as u64,
            });
        }
        let mut prefix = None;
        if matches!(entry.coding, Coding::PrefixZstd | Coding::WindowPrefixZstd) {
            let window = group / GROUPS_PER_WINDOW;
            let within = if entry.coding == Coding::WindowPrefixZstd {
                0
            } else {
                group % GROUPS_PER_WINDOW
            };
            let cache_slot = window % self.cache.len();
            let cached = &mut self.cache[cache_slot];
            if cached.index != Some(window) {
                *cached = CachedWindow {
                    index: Some(window),
                    ..Default::default()
                };
            }
            if cached.prefixes[within].is_none() {
                let owner = window * GROUPS_PER_WINDOW + within;
                let donor = owner * (GROUP_LEN + 1);
                let bytes = read_extent(
                    &mut self.reader,
                    &mut self.decoder,
                    &self.entries,
                    donor,
                    None,
                )?;
                if self.entries[donor].coding == Coding::TrainedDictionary {
                    let id = zstd_safe::get_dict_id_from_dict(&bytes)
                        .filter(|id| (DICTIONARY_ID_BASE..=u32::from(u16::MAX)).contains(&id.get()))
                        .ok_or(Error::LengthMismatch)?;
                    let pending = CachedPrefix::TrainedBytes { bytes, id };
                    // A one-off lookup can use the verified donor directly. Cache it
                    // only after its entropy tables and the selected frame both decode.
                    let wire = read_extent(
                        &mut self.reader,
                        &mut self.decoder,
                        &self.entries,
                        slot,
                        Some(&pending),
                    )?;
                    cached.prefixes[within] = Some(pending);
                    return Ok(wire);
                }
                cached.prefixes[within] = Some(CachedPrefix::Raw(bytes));
            } else if let Some(CachedPrefix::TrainedBytes { bytes, .. }) = &cached.prefixes[within]
            {
                // Prepare a private copy for repeated lookups, replacing the original
                // raw allocation only after the metered allocation succeeds.
                let budget = bytes.len() + DICTIONARY_TABLE_BYTES;
                reserve_decode_allocation(budget)?;
                let dictionary = DDict::try_create(bytes).ok_or(Error::LengthMismatch)?;
                if dictionary.sizeof() > budget {
                    return Err(Error::LengthMismatch);
                }
                cached.prefixes[within] = Some(CachedPrefix::Trained(dictionary));
            }
            prefix = cached.prefixes[within].as_ref();
        }
        read_extent(
            &mut self.reader,
            &mut self.decoder,
            &self.entries,
            slot,
            prefix,
        )
    }
}

fn read_exact_vec(reader: &mut impl Read, len: usize) -> Result<Vec<u8>, Error> {
    reserve_decode_allocation(len)?;
    let mut bytes = buffer(len)?;
    bytes.resize(len, 0);
    reader.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn read_extent(
    reader: &mut (impl Read + Seek),
    decoder: &mut Option<DCtx<'static>>,
    entries: &[Extent],
    slot: usize,
    prefix: Option<&CachedPrefix>,
) -> Result<Vec<u8>, Error> {
    let e = entries[slot];
    let raw_len = payload_len_to_usize(e.wire_len)?;
    let start = if slot == 0 { 0 } else { entries[slot - 1].end };
    reader.seek(SeekFrom::Start(start))?;
    let stored = read_exact_vec(reader, payload_len_to_usize(e.end - start)?)?;
    let wire = if e.coding == Coding::Plain
        || (e.coding == Coding::TrainedDictionary && stored.len() == raw_len)
    {
        stored
    } else {
        if zstd_safe::find_frame_compressed_size(&stored).ok() != Some(stored.len())
            || zstd_safe::get_frame_content_size(&stored).ok() != Some(Some(e.wire_len))
        {
            return Err(Error::LengthMismatch);
        }
        reserve_decode_allocation(raw_len)?;
        let mut wire = buffer(raw_len)?;
        if let Some(CachedPrefix::Raw(raw)) = prefix
            && raw.starts_with(&zstd_safe::MAGIC_DICTIONARY.to_le_bytes())
        {
            // Raw prefix history can start with formatted dictionary magic.
            let mut ctx =
                DCtx::try_create().ok_or_else(|| io::Error::other("zstd decoder allocation"))?;
            ctx.ref_prefix(raw).map_err(zstd_error)?;
            ctx.decompress(&mut wire, &stored).map_err(zstd_error)?;
        } else {
            let ctx = match decoder {
                Some(ctx) => ctx,
                empty => empty.insert(
                    DCtx::try_create()
                        .ok_or_else(|| io::Error::other("zstd decoder allocation"))?,
                ),
            };
            match prefix {
                Some(CachedPrefix::TrainedBytes { bytes, id }) => {
                    if zstd_safe::get_dict_id_from_frame(&stored) != Some(*id) {
                        return Err(Error::LengthMismatch);
                    }
                    let decoded = ctx.decompress_using_dict(&mut wire, &stored, bytes);
                    if let Err(code) = decoded {
                        // SAFETY: this pure classifier accepts every zstd result code.
                        let reason = unsafe { zstd_safe::zstd_sys::ZSTD_getErrorCode(code) };
                        if reason
                            == zstd_safe::zstd_sys::ZSTD_ErrorCode::ZSTD_error_dictionary_corrupted
                        {
                            return Err(Error::LengthMismatch);
                        }
                    }
                    decoded
                }
                Some(CachedPrefix::Trained(dictionary)) => {
                    if zstd_safe::get_dict_id_from_frame(&stored) != dictionary.get_dict_id() {
                        return Err(Error::LengthMismatch);
                    }
                    ctx.decompress_using_ddict(&mut wire, &stored, dictionary)
                }
                Some(CachedPrefix::Raw(raw)) => ctx.decompress_using_dict(&mut wire, &stored, raw),
                None => ctx.decompress_using_dict(&mut wire, &stored, &[]),
            }
            .map_err(zstd_error)?;
        }
        if wire.len() != raw_len {
            return Err(Error::LengthMismatch);
        }
        wire
    };
    if hardware_crc64(&wire) != e.checksum {
        return Err(Error::ChecksumMismatch);
    }
    Ok(wire)
}

#[cfg(test)]
mod tests;
