//! Indexed archive extent validation, point-read I/O and exact-wire fixtures.

use super::*;
use std::io::Cursor;

fn encode(records: &[&[u8]]) -> Vec<u8> {
    let mut data = Vec::new();
    write(&mut data, records).unwrap();
    data
}

const HISTORY: [&[u8]; 3] = [
    include_bytes!("../../../../fixtures/core/first_release_history/block-1.wire"),
    include_bytes!("../../../../fixtures/core/first_release_history/block-2.wire"),
    include_bytes!("../../../../fixtures/core/first_release_history/block-3.wire"),
];

#[test]
fn compact_dictionary_elides_verified_long_matches_and_bounds_sampling() {
    let head: Vec<u8> = (0..128).collect();
    let tail: Vec<u8> = (200..250).collect();
    let input = [head.as_slice(), &head, &tail].concat();
    assert_eq!(
        compact_prefix(&[&input], MAX_PREFIX, MIN_REPEAT).unwrap(),
        [head.as_slice(), &tail].concat()
    );

    // A matching leading word alone cannot remove a short or differing span.
    let short = [head.as_slice(), &head[..MIN_REPEAT - 1], &tail].concat();
    assert_eq!(
        compact_prefix(&[&short], MAX_PREFIX, MIN_REPEAT).unwrap(),
        short
    );
    let mut long = head.repeat(MAX_SAMPLE / head.len());
    let expected = compact_prefix(&[&long], MAX_PREFIX, MIN_REPEAT).unwrap();
    assert!(expected.len() <= MAX_PREFIX);
    long.extend(&tail);
    assert_eq!(
        compact_prefix(&[&long], MAX_PREFIX, MIN_REPEAT).unwrap(),
        expected
    );
    assert_eq!(
        compact_prefix(&[&head, &head, &tail], MAX_WINDOW_PREFIX, MIN_REPEAT).unwrap(),
        [head.as_slice(), &tail].concat()
    );
    assert!(
        compact_prefix(&[], MAX_PREFIX, MIN_REPEAT)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn dictionary_choice_charges_its_storage_and_reconstructs_every_wire() {
    // The small second record provides no raw prefix. Repeated signed wires
    // give the compacted upper-quartile exemplar a measurable net saving.
    let mut rows = [HISTORY[1]; GROUP_LEN];
    rows[1] = b"x";
    let prepared = runs::pack(HISTORY[1]).unwrap().unwrap();
    let mut frames = [prepared.as_slice(); GROUP_LEN];
    frames[1] = rows[1];
    let mut independent = FrameEncoder::new(&[]);
    let mut sizes = [0; GROUP_LEN];
    for (i, row) in frames.iter().enumerate() {
        sizes[i] = independent.pack(row).unwrap().len();
    }
    let compact = compact_prefix(&[&prepared], MAX_PREFIX, MIN_REPEAT).unwrap();
    let mut plan = PrefixPlan::default();
    plan.consider(&frames, &sizes, compact.clone(), false, &mut independent)
        .unwrap();
    let saving = plan.savings;
    assert!(saving > 0 && plan.relative & 3 == 1);
    assert_eq!(ranked(&[9, 3, 9, 6])[..4], [1, 3, 0, 2]);
    let mut archive = WireArchive::open(Cursor::new(encode(&rows))).unwrap();
    assert_eq!(
        read_extent(
            &mut archive.reader,
            &mut archive.decoder,
            &archive.entries,
            0,
            None
        )
        .unwrap(),
        compact
    );
    // Candidate pricing uses complete zstd frames. The final raw-history
    // record extents also omit their exactly reconstructible headers.
    let omitted: u64 = archive
        .entries
        .iter()
        .filter(|e| e.coding != e.coding.framing())
        .map(|e| single_segment_header(&mut [0; 17], e.wire_len, 0).len() as u64)
        .sum();
    assert_eq!(
        archive.entries.last().unwrap().end + saving + omitted,
        sizes.iter().sum::<usize>() as u64
    );
    for (i, row) in rows.iter().enumerate().rev() {
        assert_eq!(archive.read(i, row.len()).unwrap(), *row);
    }
}

#[test]
fn unrelated_large_exemplar_keeps_the_more_useful_raw_prefix() {
    let mut state = 17u64;
    let outliers: Vec<Vec<_>> = (0..5)
        .map(|_| {
            (0..2 * MAX_PREFIX)
                .map(|_| {
                    state = state
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1);
                    (state >> 56) as u8
                })
                .collect()
        })
        .collect();
    let mut rows = [HISTORY[1]; GROUP_LEN];
    for (slot, outlier) in rows[GROUP_LEN - outliers.len()..].iter_mut().zip(&outliers) {
        *slot = outlier;
    }
    let mut archive = WireArchive::open(Cursor::new(encode(&rows))).unwrap();
    let prepared = runs::pack(HISTORY[1]).unwrap().unwrap();
    let raw = &prepared[..(prepared.len() / 2).min(MAX_PREFIX)];
    assert_eq!(
        read_extent(
            &mut archive.reader,
            &mut archive.decoder,
            &archive.entries,
            0,
            None
        )
        .unwrap(),
        raw
    );
}

#[test]
fn packed_directory_lengths_and_integer_widths_are_minimal() {
    let row = Extent {
        expanded_len: 0,
        end: u64::MAX,
        wire_len: 11,
        checksum: 99,
        coding: Coding::PrefixZstd,
    };
    for count in [0, 1, 4, 5, 11, 12, 127, 128, 546, 547, 16_383, 16_384] {
        let stored_width = if count == 0 { 1 } else { 8 };
        assert_eq!(
            directory_len(count, stored_width, 1, 0).unwrap(),
            Directory::encode_index(&vec![row; count]).unwrap().len()
        );
    }
    assert_eq!(width(0), 1);
    for bytes in 1..=8 {
        let highest = u64::MAX >> (8 * (8 - bytes));
        assert_eq!(width(highest), bytes);
        if bytes < 8 {
            assert_eq!(width(highest + 1), bytes + 1);
        }
    }
    assert!(directory_len(usize::MAX, 1, 1, 0).is_err());
}

#[test]
fn point_reads_recover_distinct_captured_wires_across_group_boundaries() {
    let wires = HISTORY
        .into_iter()
        .cycle()
        .take(2 * GROUP_LEN + 1)
        .collect::<Vec<_>>();
    let mut archive = WireArchive::open(Cursor::new(encode(&wires))).unwrap();
    assert_eq!(archive.len(), wires.len());
    assert!(!archive.is_empty());
    // Alternate between groups to exercise lookup of distinct cached prefixes.
    for i in (0..wires.len()).map(|i| (i * 17) % wires.len()) {
        assert_eq!(archive.read(i, wires[i].len()).unwrap(), wires[i]);
    }
    assert!(archive.read(wires.len(), usize::MAX).is_err());
}

#[test]
fn empty_and_uncompressed_wires_are_addressable() {
    let mut empty = WireArchive::open(Cursor::new(encode(&[]))).unwrap();
    assert!(empty.is_empty());
    assert!(empty.read(0, usize::MAX).is_err());
    let mut data = WireArchive::open(Cursor::new(encode(&[b"", b"first", b"", b"last"]))).unwrap();
    assert_eq!(data.entries[0].wire_len, 0);
    assert_eq!(data.read(2, 0).unwrap(), b"");
    assert_eq!(data.read(3, 4).unwrap(), b"last");
}

#[test]
fn writing_reports_errors_from_the_final_buffer_flush() {
    struct FailsOnFlush;
    impl Write for FailsOnFlush {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::other("flush failed"))
        }
    }
    assert!(matches!(write(FailsOnFlush, &[b"AB"]), Err(Error::Io(_))));
}

#[test]
fn prefix_compression_is_independent_of_input_aliasing() {
    let copies: Vec<Vec<u8>> = (0..4).map(|_| HISTORY[1].to_vec()).collect();
    let distinct: Vec<_> = copies.iter().map(Vec::as_slice).collect();
    let aliased = encode(&[HISTORY[1]; 4]);
    assert_eq!(aliased, encode(&distinct));
    let archive = WireArchive::open(Cursor::new(aliased)).unwrap();
    assert!(
        archive.entries[1..]
            .iter()
            .all(|entry| entry.coding == Coding::PrefixZstdBody)
    );
}

#[test]
fn distinct_history_improves_on_individually_stored_blocks() {
    // Current independent dense storage frames for these three captured signed blocks.
    let standalone = 11_279;
    assert!(encode(&HISTORY).len() * 100 < standalone * 85);
}

#[test]
fn index_checksum_extent_bounds_and_selected_wire_crc_are_checked() {
    let data = encode(&[b"first", b"second"]);
    let mut bad = data.clone();
    bad[5] ^= 1;
    let mut archive = WireArchive::open(Cursor::new(&bad)).unwrap();
    assert_eq!(archive.read(0, 5).unwrap(), b"first");
    assert!(matches!(archive.read(1, 6), Err(Error::ChecksumMismatch)));

    for cut in [0, 1, 7, 8, data.len() - 1] {
        assert!(WireArchive::open(Cursor::new(&data[..cut])).is_err());
    }
    let mut corrupt = data.clone();
    let footer = data.len() - 8;
    corrupt[footer - 1] ^= 1;
    assert!(WireArchive::open(Cursor::new(corrupt)).is_err());
    let mut shifted = data.clone();
    shifted.insert(0, 0);
    assert!(WireArchive::open(Cursor::new(shifted)).is_err());
}

#[test]
fn indexed_reads_limit_io_to_the_selected_span_and_its_prefix() {
    #[derive(Default)]
    struct Traced {
        file: Cursor<Vec<u8>>,
        reads: Vec<(u64, usize)>,
    }
    impl Read for Traced {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let offset = self.file.position();
            let n = self.file.read(buf)?;
            self.reads.push((offset, n));
            Ok(n)
        }
    }
    impl Seek for Traced {
        fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
            self.file.seek(pos)
        }
    }

    let input = Traced {
        file: Cursor::new(encode(&HISTORY)),
        ..Traced::default()
    };
    let mut a = WireArchive::open(input).unwrap();
    assert!(
        a.reader
            .reads
            .iter()
            .all(|&(pos, _)| pos >= a.entries.last().unwrap().end)
    );
    a.reader.reads.clear();
    let slot = (1..a.entries.len())
        .find(|&i| a.entries[i].coding == Coding::PrefixZstdBody)
        .unwrap();
    let idx = slot - 1;
    let size = HISTORY[idx].len();
    assert!(matches!(
        a.read(idx, size - 1),
        Err(Error::ArchiveLengthExceeded { .. })
    ));
    assert!(a.reader.reads.is_empty());
    assert_eq!(a.read(idx, size).unwrap(), HISTORY[idx]);
    let offset = a.entries[slot - 1].end;
    let requested = (offset, (a.entries[slot].end - offset) as usize);
    assert_eq!(a.reader.reads, [(0, a.entries[0].end as usize), requested]);
    a.reader.reads.clear();
    assert_eq!(a.read(idx, size).unwrap(), HISTORY[idx]);
    assert_eq!(a.reader.reads, [requested]);

    // Both ends of a full window use the same prefix, including mask bit 63.
    // Read the last record first, with an empty cache, then the first record.
    let wires = [HISTORY[1]; RECORDS_PER_WINDOW];
    let mut a = WireArchive::open(Traced {
        file: Cursor::new(encode(&wires)),
        ..Default::default()
    })
    .unwrap();
    for i in [RECORDS_PER_WINDOW - 1, 0] {
        let slot = i + i / GROUP_LEN + 1;
        assert_eq!(a.entries[slot].coding, Coding::WindowPrefixZstdBody);
        let offset = a.entries[slot - 1].end;
        let wanted = (offset, (a.entries[slot].end - offset) as usize);
        a.reader.reads.clear();
        assert_eq!(a.read(i, wires[i].len()).unwrap(), wires[i]);
        if i == 0 {
            assert_eq!(a.reader.reads, [wanted]);
        } else {
            assert_eq!(a.reader.reads, [(0, a.entries[0].end as usize), wanted]);
        }
    }
}

#[test]
fn damaged_prefix_and_relative_frame_fail_independently() {
    let bytes = encode(&HISTORY);
    let entries = WireArchive::open(Cursor::new(bytes.as_slice()))
        .unwrap()
        .entries;
    let slot = (1..entries.len())
        .find(|&i| entries[i].coding == Coding::PrefixZstdBody)
        .unwrap();
    for offset in [0, entries[slot - 1].end as usize] {
        let mut bad = bytes.clone();
        bad[offset] ^= 0x80;
        let mut archive = WireArchive::open(Cursor::new(bad)).unwrap();
        assert!(archive.read(slot - 1, usize::MAX).is_err());
    }
}

#[test]
fn prefix_cache_retains_other_groups_and_bounds_resident_prefixes() {
    const CACHE_WINDOWS: usize = CACHE_BYTES / RANKED_PREFIX;
    let mut wires = vec![&b"x"[..]; RECORDS_PER_WINDOW * CACHE_WINDOWS + GROUP_LEN];
    for group in [0, GROUPS_PER_WINDOW, CACHE_WINDOWS * GROUPS_PER_WINDOW] {
        let first = group * GROUP_LEN;
        wires[first..first + GROUP_LEN].fill(HISTORY[1]);
    }
    let mut archive = WireArchive::open(Cursor::new(encode(&wires))).unwrap();
    assert_eq!(archive.cache.len(), CACHE_WINDOWS);
    assert!(archive.cache.iter().all(|window| window.index.is_none()));
    let read =
        |archive: &mut WireArchive<_>, group| archive.read(group * GROUP_LEN, HISTORY[1].len());
    assert_eq!(read(&mut archive, 0).unwrap(), HISTORY[1]);
    assert_eq!(read(&mut archive, GROUPS_PER_WINDOW).unwrap(), HISTORY[1]);
    // Reading the next window kept the first window’s verified prefix resident.
    archive.reader.get_mut()[0] ^= 0x80;
    assert_eq!(read(&mut archive, 0).unwrap(), HISTORY[1]);
    // The group 256 slots away competes for that entry and forces a reload.
    assert_eq!(
        read(&mut archive, CACHE_WINDOWS * GROUPS_PER_WINDOW).unwrap(),
        HISTORY[1]
    );
    assert!(read(&mut archive, 0).is_err());
    assert_eq!(read(&mut archive, GROUPS_PER_WINDOW).unwrap(), HISTORY[1]);
}

#[test]
fn shared_prefix_is_bounded_and_resolves_within_its_own_window() {
    let mut state = 1337_u64;
    let mut random = || {
        (0..MAX_WINDOW_PREFIX + 4096)
            .map(|_| {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                (state >> 56) as u8
            })
            .collect::<Vec<_>>()
    };
    let (first, second) = (random(), random());
    let wires = [
        [first.as_slice(); RECORDS_PER_WINDOW].as_slice(),
        &[second.as_slice(); GROUP_LEN + 1],
    ]
    .concat();
    let mut a = WireArchive::open(Cursor::new(encode(&wires))).unwrap();
    for group in 0..6 {
        let prefix = a.entries[group * (GROUP_LEN + 1)];
        assert_eq!(
            prefix.wire_len,
            if group % GROUPS_PER_WINDOW == 0 {
                RANKED_PREFIX as u64
            } else {
                0
            }
        );
    }
    for i in [
        wires.len() - 1,
        RECORDS_PER_WINDOW - 1,
        3,
        RECORDS_PER_WINDOW,
    ] {
        assert_eq!(a.read(i, wires[i].len()).unwrap(), wires[i]);
    }
}

#[test]
fn directory_rejects_invalid_dictionary_sizes_and_references() {
    // A single byte of unverified compressed body is enough to validate each
    // extent structurally. No decompressor is invoked while opening a directory.
    let empty = Extent {
        expanded_len: 0,
        end: 0,
        wire_len: 0,
        checksum: 0,
        coding: Coding::Plain,
    };
    let rejects = |changes: &[(usize, u64, Coding)]| {
        let mut rows = vec![empty; GROUP_LEN + 3];
        let mut end = 0;
        for (i, row) in rows.iter_mut().enumerate() {
            if let Some(&(_, len, coding)) = changes.iter().find(|&&(slot, _, _)| slot == i) {
                row.wire_len = len;
                row.coding = coding;
                end += 1;
            }
            row.end = end;
        }
        let mut file = vec![0; end as usize];
        let index = Directory::encode_index(&rows).unwrap();
        file.extend_from_slice(&index);
        file.extend_from_slice(&(index.len() as u64).to_le_bytes());
        assert!(WireArchive::open(Cursor::new(file)).is_err());
    };
    let follower = GROUP_LEN + 1;
    rejects(&[(0, MAX_WINDOW_PREFIX as u64 + 1, Coding::Zstd)]);
    rejects(&[(follower, MAX_PREFIX as u64 + 1, Coding::Zstd)]);
    rejects(&[
        (0, MAX_WINDOW_PREFIX as u64, Coding::Zstd),
        (follower, 2, Coding::Zstd),
    ]);
    rejects(&[(0, 2, Coding::WindowPrefixZstd)]);
    rejects(&[
        (0, MAX_WINDOW_PREFIX as u64, Coding::Zstd),
        (1, 2, Coding::PrefixZstd),
    ]);
    rejects(&[
        (follower, 2, Coding::Zstd),
        (follower + 1, 2, Coding::WindowPrefixZstd),
    ]);
}

#[test]
fn temporal_prefix_covers_different_records_and_respects_cache_budget() {
    let mut state = 13_u64;
    // Each record includes one of six distinct regions. Keep the full window
    // cheap to test while making more than 32 KiB of shared history valuable.
    let candidates: Vec<Vec<u8>> = (0..6)
        .map(|_| {
            (0..TEMPORAL_SAMPLE_BYTES)
                .map(|_| {
                    state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                    (state >> 56) as u8
                })
                .collect()
        })
        .collect();
    let mut wires = vec![&[][..]; (CACHE_BYTES / RANKED_PREFIX + 1) * RECORDS_PER_WINDOW];
    for (i, wire) in wires[..RECORDS_PER_WINDOW].iter_mut().enumerate() {
        *wire = &candidates[i % candidates.len()];
    }
    let mut archive = WireArchive::open(Cursor::new(encode(&wires))).unwrap();
    let prefix = archive.entries[0].wire_len as usize;
    assert!((RANKED_PREFIX + 1..=MAX_WINDOW_PREFIX).contains(&prefix));
    assert_eq!(archive.cache.len(), CACHE_BYTES / prefix);
    for i in (0..RECORDS_PER_WINDOW).rev() {
        assert_eq!(archive.read(i, wires[i].len()).unwrap(), wires[i]);
    }
    assert!(archive.read(wires.len() - 1, 0).unwrap().is_empty());
}

#[test]
fn frame_encoder_reuses_workspace_without_carrying_record_history() {
    let prefix = &HISTORY[1][..1024];
    let mut encoder = FrameEncoder::new(prefix);
    for wire in [b"".as_slice(), b"AB", &[1; 31]] {
        assert_eq!(encoder.pack(wire).unwrap(), wire);
        assert!(encoder.ctx.is_none());
    }
    for wire in [HISTORY[1], b"short", HISTORY[2], b"", HISTORY[1]] {
        let mut fresh = FrameEncoder::new(prefix);
        assert_eq!(encoder.pack(wire).unwrap(), fresh.pack(wire).unwrap());
    }
}

#[test]
fn prepared_dictionaries_and_magic_prefixed_history_restore_independent_frames() {
    let mut prefix = [0; MAX_PREFIX + 2048];
    let mut state = 1_u32;
    for byte in &mut prefix {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *byte = (state >> 24) as u8;
    }
    for first_word in [*b"data", zstd_safe::MAGIC_DICTIONARY.to_le_bytes()] {
        prefix[..4].copy_from_slice(&first_word);
        let mut encoder = FrameEncoder::new(&prefix);
        for range in [0..1500, 31..2016, 0..1500] {
            // Use a separate backing allocation, as with records in a real archive.
            let wire = prefix[MAX_PREFIX + range.start..MAX_PREFIX + range.end].to_vec();
            let packed = encoder.pack(&wire).unwrap();
            assert!(packed.len() < wire.len());
            let mut restored = Vec::with_capacity(wire.len());
            let mut decoder = DCtx::create();
            decoder.ref_prefix(&prefix).unwrap();
            decoder.decompress(&mut restored, packed).unwrap();
            assert_eq!(restored, wire);
        }
    }
}

#[test]
fn temporal_compaction_keeps_a_shorter_verified_match() {
    let input: Vec<u8> = (0..160_u8).collect();
    let sample = [&input[..], &input[..TEMPORAL_MIN_REPEAT - 1]];
    assert_eq!(
        compact_prefix(&sample, MAX_WINDOW_PREFIX, TEMPORAL_MIN_REPEAT).unwrap(),
        sample.concat()
    );
    assert_eq!(
        compact_prefix(&sample, RANKED_PREFIX, MIN_REPEAT).unwrap(),
        input
    );
}

#[test]
fn plain_archive_golden() {
    let bytes = encode(&[b"AB"]);
    let hex = bytes.iter().map(|v| format!("{v:02x}")).collect::<String>();
    assert_eq!(
        hex,
        concat!(
            "41424e52543000017ad3513f0b5d42214a3b72ae04f03bdd001b00000000000000",
            "5e281b3805c2effa001a190101000000000000000000000000020248d3b4f2e8c6",
            "da07004300000000000000",
        )
    );
    assert_eq!(
        WireArchive::open(Cursor::new(bytes))
            .unwrap()
            .read(0, 2)
            .unwrap(),
        b"AB"
    );
}

#[test]
fn shared_donor_refinement_credits_the_stored_frame_once() {
    let prefix = b"common bytes in neighboring signed records".repeat(256);
    let original_len = prefix.len();
    let mut plan = PrefixPlan {
        prefix,
        stored_prefix_len: original_len,
        savings: 37,
        ..Default::default()
    };
    plan.refine_shared_prefix().unwrap();
    let stored = plan.refined_prefix.as_deref().unwrap();
    assert_eq!(stored.len(), plan.stored_prefix_len);
    assert_eq!(plan.savings, 37 + (original_len - stored.len()) as u64);
    assert_eq!(
        zstd::bulk::decompress(stored, original_len).unwrap(),
        plan.prefix
    );
    let savings = plan.savings;
    plan.refine_shared_prefix().unwrap();
    assert_eq!(plan.savings, savings);
    let mut local = PrefixPlan {
        prefix: vec![7; MAX_PREFIX],
        stored_prefix_len: MAX_PREFIX,
        ..Default::default()
    };
    local.refine_shared_prefix().unwrap();
    assert!(local.refined_prefix.is_none());
}

#[test]
fn reused_decoder_treats_dictionary_magic_as_raw_prefix_bytes() {
    let mut prefix = zstd_safe::MAGIC_DICTIONARY.to_le_bytes().to_vec();
    prefix.extend((0..200).map(|i| (i * 97) as u8));
    let independent = vec![45; 512];
    let relative = prefix.clone();
    let mut entries = Vec::new();
    let mut data = Vec::new();
    append(&mut data, &mut entries, &prefix, &prefix, Coding::Plain).unwrap();
    for (wire, donor, coding) in [
        (&independent, &[][..], Coding::Zstd),
        (&relative, prefix.as_slice(), Coding::PrefixZstd),
        // This entry omits the raw prefix required by its frame.
        (&relative, prefix.as_slice(), Coding::Zstd),
    ] {
        let mut encoder = FrameEncoder::new(donor);
        let packed = encoder.pack(wire).unwrap();
        assert!(packed.len() < wire.len());
        append(&mut data, &mut entries, wire, packed, coding).unwrap();
    }
    let index = Directory::encode_index(&entries).unwrap();
    data.extend_from_slice(&index);
    data.extend_from_slice(&(index.len() as u64).to_le_bytes());
    let mut reader = WireArchive::open(Cursor::new(data)).unwrap();
    assert!(reader.decoder.is_none());
    assert_eq!(reader.read(0, independent.len()).unwrap(), independent);
    assert!(reader.decoder.is_some());
    assert_eq!(reader.read(1, relative.len()).unwrap(), relative);
    assert!(matches!(reader.read(2, relative.len()), Err(Error::Io(_))));
    assert_eq!(reader.read(0, independent.len()).unwrap(), independent);
}

#[test]
fn packed_directory_checks_frame_identity_length_checksum_and_budget() {
    let entries = (0..160u64)
        .map(|i| Extent {
            expanded_len: 0,
            end: i * 733,
            wire_len: i + 811,
            checksum: i.wrapping_mul(0x9e37_79b9_7f4a_7c15),
            coding: Coding::Zstd,
        })
        .collect::<Vec<_>>();
    let bytes = Directory::encode_index(&entries).unwrap();
    let header = Header::read(bytes.as_slice()).unwrap();
    assert_eq!(header.layout(), WireLayout::Dense);
    assert_eq!(header.compression, crate::core::Compression::None);
    let decoded = Directory::decode_index(&bytes).unwrap();
    assert_eq!(Directory::encode_index(&decoded).unwrap(), bytes);
    for offset in [6, 23, 31, Header::SIZE, bytes.len() - 1] {
        let mut bad = bytes.clone();
        bad[offset] ^= 1;
        assert!(Directory::decode_index(&bad).is_err());
    }
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(Directory::decode_index(&trailing).is_err());
    assert!(Directory::decode_index(&bytes[..bytes.len() - 1]).is_err());
    let limits = crate::DecodeLimits::new(100_000, 100_000, 100_000, 128, 128);
    assert!(
        crate::core::with_decode_limits_scope(limits, || Directory::decode_index(&bytes)).is_err()
    );
}

#[test]
fn packed_directory_restores_every_integer_width_and_coding() {
    let codings = [
        Coding::Plain,
        Coding::Zstd,
        Coding::PrefixZstd,
        Coding::WindowPrefixZstd,
        Coding::TrainedDictionary,
        Coding::AnchoredPrefix,
        Coding::AnchoredDictionary,
        Coding::ZstdBody,
        Coding::PrefixZstdBody,
        Coding::WindowPrefixZstdBody,
    ];
    for stored_width in 1..=8 {
        for wire_width in 1..=8 {
            let stored_max = u64::MAX >> (8 * (8 - stored_width));
            let wire_max = u64::MAX >> (8 * (8 - wire_width));
            let rows: Vec<_> = codings
                .iter()
                .enumerate()
                .map(|(i, &coding)| Extent {
                    expanded_len: 0,
                    end: stored_max,
                    wire_len: wire_max - i as u64,
                    checksum: u64::MAX ^ (1 << i),
                    coding,
                })
                .collect();
            let bytes = Directory::encode_index(&rows).unwrap();
            let wrapper: Directory =
                crate::decode_canonical_with_layout(&bytes, WireLayout::Dense).unwrap();
            assert_eq!(
                wrapper.table[..3],
                [stored_width as u8, wire_width as u8, 0]
            );
            let restored = Directory::decode_index(&bytes).unwrap();
            assert_eq!(restored.len(), rows.len());
            for (e, r) in restored.iter().zip(&rows) {
                assert_eq!(
                    (e.end, e.wire_len, e.checksum, e.coding),
                    (r.end, r.wire_len, r.checksum, r.coding)
                );
            }
            assert_eq!(
                bytes.len(),
                directory_len(rows.len(), stored_width, wire_width, 0).unwrap()
            );
        }
    }
}

#[test]
fn packed_directory_rejects_invalid_rows_and_cumulative_overflow() {
    let frame = |table| {
        crate::encode_canonical_with_layout(&Directory { table }, WireLayout::Dense).unwrap()
    };
    for bad in [
        vec![],
        vec![1],
        vec![0, 1],
        vec![1, 0],
        vec![9, 1],
        vec![1, 9],
        vec![2, 1],
        vec![1, 2],
        vec![1, 1, 1],
        vec![1, 1, 9],
        vec![1, 1, 0, 0],
    ] {
        assert!(Directory::decode_index(&frame(bad)).is_err());
    }
    assert!(Directory::expand(&[1, 1, 0]).unwrap().is_empty());
    let mut row = vec![1, 1, 0, 5, 7, 1, 2, 3, 4, 5, 6, 7, 8, 0];
    let decoded = Directory::expand(&row).unwrap();
    assert_eq!(decoded[0].checksum, 0x0807_0605_0403_0201);
    *row.last_mut().unwrap() = 10;
    assert!(Directory::decode_index(&frame(row)).is_err());
    let mut oversized_width = vec![2, 1, 0];
    oversized_width.extend_from_slice(&[1, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert!(Directory::decode_index(&frame(oversized_width)).is_err());
    let mut overflow = vec![8, 1, 0];
    for stored in [u64::MAX, 1] {
        overflow.extend_from_slice(&stored.to_le_bytes());
        overflow.extend_from_slice(&[0; 10]);
    }
    assert!(Directory::decode_index(&frame(overflow)).is_err());
}

#[test]
fn packed_directory_field_framing_is_canonical() {
    let bytes = Directory::encode_index(&[Extent {
        expanded_len: 0,
        end: 17,
        wire_len: 31,
        checksum: 41,
        coding: Coding::WindowPrefixZstd,
    }])
    .unwrap();
    let flags = WireLayout::Dense.code();
    let payload = crate::canonical_frame_payload::<Directory>(&bytes, flags).unwrap();
    let compare = |frame: &[u8]| {
        let generic = crate::decode_canonical_with_layout::<Directory>(frame, WireLayout::Dense)
            .and_then(|d| Directory::expand(&d.table));
        let fast = Directory::decode_index(frame);
        assert_eq!(generic.is_ok(), fast.is_ok());
        if let Ok(rows) = fast {
            assert_eq!(Directory::encode_index(&rows).unwrap(), frame);
        }
    };
    for i in 0..Header::SIZE {
        let mut changed = bytes.clone();
        changed[i] ^= 1;
        compare(&changed);
    }
    for i in 0..payload.len() {
        for bit in 0..8 {
            let mut changed = payload.to_vec();
            changed[i] ^= 1 << bit;
            let framed =
                crate::core::frame_bare_with_header_flags::<Directory>(&changed, flags).unwrap();
            compare(&framed);
        }
    }
    for malformed in [
        [&[payload[0] | 0x80, 0], &payload[1..]].concat(),
        [&[payload[0] + 1, payload[1] | 0x80, 0], &payload[2..]].concat(),
        [payload, &[0]].concat(),
        payload[..payload.len() - 1].to_vec(),
        vec![11, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 2],
    ] {
        let framed =
            crate::core::frame_bare_with_header_flags::<Directory>(&malformed, flags).unwrap();
        assert!(Directory::decode_index(&framed).is_err());
        compare(&framed);
    }
}

#[test]
fn directory_reader_preserves_enclosing_decode_and_encode_accounting() {
    let bytes = Directory::encode_index(
        &[Extent {
            expanded_len: 0,
            end: 0,
            wire_len: 0,
            checksum: 0,
            coding: Coding::Plain,
        }; 9],
    )
    .unwrap();
    let generic = |frame: &[u8]| {
        let directory: Directory = crate::decode_canonical_with_layout(frame, WireLayout::Dense)?;
        Directory::expand(&directory.table)
    };
    for limits in [
        crate::canonical_decode_limits(bytes.len()),
        crate::DecodeLimits::new(8, 40, 100, 64, 2),
    ] {
        let measured = |decode: fn(&[u8]) -> Result<Vec<Extent>, Error>| {
            crate::core::with_decode_limits_scope(limits, || {
                let result = decode(&bytes)
                    .map(|rows| rows.len())
                    .map_err(|e| format!("{e:?}"));
                (result, crate::core::active_decode_limits_remaining())
            })
        };
        assert_eq!(measured(Directory::decode_index), measured(generic));
    }
    let measured = |decode: fn(&[u8]) -> Result<Vec<Extent>, Error>| {
        let limits = crate::core::EncodeWorkLimits {
            max_frame_bytes: bytes.len(),
            max_byte_visits: 8,
            max_operations: 4,
            max_depth: 8,
        };
        crate::core::with_bounded_encode_work(limits, || decode(&bytes).map(|rows| rows.len()))
            .map_err(|e| format!("{e:?}"))
    };
    let expected = measured(generic);
    assert!(expected.is_err());
    assert_eq!(measured(Directory::decode_index), expected);
}

#[test]
fn shared_prefix_limit_preserves_the_resident_window_count() {
    assert_eq!(window_prefix_limit(0), MAX_WINDOW_PREFIX);
    assert_eq!(window_prefix_limit(RECORDS_PER_WINDOW), MAX_WINDOW_PREFIX);
    for windows in 1..=2 * CACHE_BYTES / BASE_WINDOW_PREFIX {
        let last = windows * RECORDS_PER_WINDOW;
        let limit = window_prefix_limit(last);
        assert_eq!(window_prefix_limit(last - RECORDS_PER_WINDOW + 1), limit);
        assert!((BASE_WINDOW_PREFIX..=MAX_WINDOW_PREFIX).contains(&limit));
        assert!(CACHE_BYTES / limit >= windows.min(CACHE_BYTES / BASE_WINDOW_PREFIX));
    }
    assert_eq!(window_prefix_limit(usize::MAX), BASE_WINDOW_PREFIX);
}

#[test]
fn compaction_finds_repeated_bytes_past_a_16_bit_offset() {
    let mut state = 19_u64;
    let sample: Vec<u8> = (0..MAX_SAMPLE + 2048)
        .map(|_| {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            (state >> 56) as u8
        })
        .collect();
    let (first, tail) = sample.split_at(MAX_SAMPLE);
    let repeated = &tail[tail.len() - 128..];
    let prefix = compact_prefix(&[first, tail, repeated], MAX_WINDOW_PREFIX, 128).unwrap();
    assert_eq!(prefix, sample);
}

#[test]
fn small_archives_can_share_history_above_64_kib() {
    let mut seed = 7_u64;
    // Seven regions exercise every residue under the odd dyadic sample ordinals.
    let samples: Vec<Vec<u8>> = (0..7)
        .map(|_| {
            (0..TEMPORAL_SAMPLE_BYTES)
                .map(|_| {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                    (seed >> 56) as u8
                })
                .collect()
        })
        .collect();
    let wires: Vec<_> = (0..RECORDS_PER_WINDOW)
        .map(|i| samples[i % samples.len()].as_slice())
        .collect();
    let mut archive = WireArchive::open(Cursor::new(encode(&wires))).unwrap();
    assert!(archive.entries[0].wire_len > (64 * 1024));
    for (i, wire) in wires.iter().enumerate().rev() {
        assert_eq!(archive.read(i, wire.len()).unwrap(), *wire);
    }
}

#[test]
fn temporal_samples_preserve_the_first_envelope_and_bound_later_interiors() {
    let short = (0..128).map(|i| i as u8).collect::<Vec<_>>();
    assert_eq!(temporal_sample(&[], true), &[]);
    assert_eq!(temporal_sample(&short, false), short);
    assert_eq!(temporal_sample(&short, true), &short[4..120]);
    let long = (0..2 * TEMPORAL_SAMPLE_BYTES)
        .map(|i| i as u8)
        .collect::<Vec<_>>();
    assert_eq!(
        temporal_sample(&long, false),
        &long[..TEMPORAL_SAMPLE_BYTES]
    );
    assert_eq!(
        temporal_sample(&long, true),
        &long[512..512 + TEMPORAL_SAMPLE_BYTES]
    );
}

#[test]
fn trained_window_charges_tables_and_rejects_missing_or_wrong_frame_ids() {
    let rows: Vec<_> = HISTORY
        .into_iter()
        .cycle()
        .take(RECORDS_PER_WINDOW)
        .collect();
    let prefix = HISTORY[0];
    let donor = trained_dictionary(prefix, &rows).unwrap().unwrap();
    let id = zstd_safe::get_dict_id_from_dict(&donor).unwrap().get();
    assert_eq!(
        id,
        DICTIONARY_ID_BASE | (hardware_crc64(prefix) as u32 & 0x7fff)
    );
    assert!(donor.len() <= prefix.len());
    let bounded: Vec<_> = rows
        .iter()
        .map(|s| &s[..s.len().min(TEMPORAL_SAMPLE_BYTES)])
        .collect();
    assert_eq!(
        trained_dictionary(prefix, &bounded).unwrap().as_deref(),
        Some(donor.as_slice())
    );
    assert!(
        trained_dictionary(prefix, &[&[][..]; RECORDS_PER_WINDOW])
            .unwrap()
            .is_none()
    );
    assert!(
        trained_dictionary(&prefix[..MAX_PREFIX], &rows)
            .unwrap()
            .is_none()
    );

    let mut other = donor.clone();
    other[4..8].copy_from_slice(&(id ^ 1).to_le_bytes());
    let wire = HISTORY[1];
    let mut bytes = Vec::new();
    let mut entries = Vec::new();
    append(
        &mut bytes,
        &mut entries,
        &donor,
        &donor,
        Coding::TrainedDictionary,
    )
    .unwrap();
    for (dictionary, trained) in [(&donor[..], true), (&other[..], true), (&[][..], false)] {
        let mut encoder = FrameEncoder::for_plan(dictionary, trained);
        let stored = encoder.pack(wire).unwrap();
        assert!(stored.len() < wire.len());
        append(
            &mut bytes,
            &mut entries,
            wire,
            stored,
            Coding::WindowPrefixZstd,
        )
        .unwrap();
    }
    // Corrupt the entropy tables but preserve the dictionary ID, outer checksum
    // and valid record, isolating the donor failure during the first lookup.
    let mut damaged = bytes.clone();
    damaged[8..donor.len()].fill(0xff);
    let mut damaged_entries = entries.clone();
    damaged_entries[0].checksum = hardware_crc64(&damaged[..donor.len()]);
    for (data, rows) in [(&mut bytes, entries), (&mut damaged, damaged_entries)] {
        let index = Directory::encode_index(&rows).unwrap();
        data.extend_from_slice(&index);
        data.extend_from_slice(&(index.len() as u64).to_le_bytes());
    }
    let mut malformed = WireArchive::open(Cursor::new(damaged)).unwrap();
    assert!(matches!(
        malformed.read(0, wire.len()),
        Err(Error::LengthMismatch)
    ));
    assert!(malformed.cache[0].prefixes[0].is_none());

    let mut reader = WireArchive::open(Cursor::new(bytes)).unwrap();
    for i in [1, 2] {
        assert!(matches!(
            reader.read(i, wire.len()),
            Err(Error::LengthMismatch)
        ));
        assert!(reader.cache[0].prefixes[0].is_none());
    }
    // The cap covers reading the donor but cannot also fund the record.
    let limits = crate::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, donor.len(), 64);
    let result = crate::core::with_decode_limits_scope(limits, || reader.read(0, wire.len()));
    assert!(result.is_err());
    assert!(reader.cache[0].prefixes[0].is_none());
    assert_eq!(reader.read(0, wire.len()).unwrap(), wire);
    assert!(matches!(
        reader.cache[0].prefixes[0],
        Some(CachedPrefix::TrainedBytes { .. })
    ));
    // A second access promotes the validated donor without rereading it. A
    // constrained allocation attempt must leave the retained bytes available.
    reader.reader.get_mut()[0] ^= 0xff;
    let result = crate::core::with_decode_limits_scope(limits, || reader.read(0, wire.len()));
    assert!(result.is_err());
    assert!(matches!(
        reader.cache[0].prefixes[0],
        Some(CachedPrefix::TrainedBytes { .. })
    ));
    assert_eq!(reader.read(0, wire.len()).unwrap(), wire);
    let Some(CachedPrefix::Trained(prepared)) = &reader.cache[0].prefixes[0] else {
        panic!("second trained lookup must prepare the dictionary");
    };
    assert!(prepared.sizeof() <= donor.len() + DICTIONARY_TABLE_BYTES);
    for i in [1, 2] {
        assert!(matches!(
            reader.read(i, wire.len()),
            Err(Error::LengthMismatch)
        ));
    }
}

#[test]
fn prepared_window_cache_counts_table_bytes_and_rejects_malformed_donors() {
    let windows = CACHE_BYTES / (MAX_WINDOW_PREFIX + DICTIONARY_TABLE_BYTES) + 2;
    let slots_per_window = RECORDS_PER_WINDOW + GROUPS_PER_WINDOW;
    let mut rows = Vec::new();
    for window in 0..windows {
        for slot in 0..slots_per_window {
            let donor = slot == 0;
            rows.push(Extent {
                expanded_len: 0,
                end: window as u64 + 1,
                wire_len: if donor { MAX_WINDOW_PREFIX as u64 } else { 0 },
                checksum: 0,
                coding: if donor {
                    Coding::TrainedDictionary
                } else {
                    Coding::Plain
                },
            });
        }
    }
    let assemble = |rows: Vec<Extent>| {
        let index = Directory::encode_index(&rows).unwrap();
        let mut bytes = vec![0; windows];
        bytes.extend_from_slice(&index);
        bytes.extend_from_slice(&(index.len() as u64).to_le_bytes());
        bytes
    };
    let archive = WireArchive::open(Cursor::new(assemble(rows.clone()))).unwrap();
    assert_eq!(archive.cache.len(), windows - 2);
    for slot in [1, GROUP_LEN + 1] {
        let mut bad = rows.clone();
        bad[slot].coding = Coding::TrainedDictionary;
        assert!(WireArchive::open(Cursor::new(assemble(bad))).is_err());
    }
    rows[0].wire_len = MAX_PREFIX as u64;
    assert!(WireArchive::open(Cursor::new(assemble(rows))).is_err());
}

#[test]
fn writer_selects_trained_history_when_its_tables_fit_the_cache() {
    let wires: Vec<_> = HISTORY
        .into_iter()
        .cycle()
        .take(RECORDS_PER_WINDOW)
        .collect();
    let mut small = WireArchive::open(Cursor::new(encode(&wires))).unwrap();
    assert_eq!(small.entries[0].coding, Coding::TrainedDictionary);
    assert!(
        small
            .entries
            .iter()
            .any(|e| e.coding == Coding::WindowPrefixZstdBody)
    );
    for i in (0..wires.len()).rev() {
        assert_eq!(small.read(i, wires[i].len()).unwrap(), wires[i]);
    }
    // Empty filler windows change cache admission without adding compression work.
    let windows = CACHE_BYTES / (MAX_WINDOW_PREFIX + DICTIONARY_TABLE_BYTES) + 1;
    let mut long_wires = wires.clone();
    long_wires.resize(windows * RECORDS_PER_WINDOW, &[]);
    let mut long = WireArchive::open(Cursor::new(encode(&long_wires))).unwrap();
    assert_ne!(long.entries[0].coding, Coding::TrainedDictionary);
    assert_eq!(long.cache.len(), windows);
    assert_eq!(long.read(0, wires[0].len()).unwrap(), wires[0]);
    assert!(long.read(long.len() - 1, 0).unwrap().is_empty());
}

#[test]
fn measured_trained_frames_fit_the_budget_and_match_recompression() {
    let rows: Vec<_> = HISTORY
        .into_iter()
        .cycle()
        .take(RECORDS_PER_WINDOW)
        .collect();
    let dictionary = trained_dictionary(HISTORY[0], &rows).unwrap().unwrap();
    let mut trial = FrameEncoder::for_plan(&dictionary, true);
    let measured = HISTORY.map(|wire| trial.pack(wire).unwrap().to_vec());
    let largest = (0..measured.len())
        .max_by_key(|&i| measured[i].len())
        .unwrap();
    let smallest = (0..measured.len())
        .min_by_key(|&i| measured[i].len())
        .unwrap();
    assert!(measured[largest].len() > measured[smallest].len());
    // Room for two small frames. The larger middle record must be recompressed,
    // while the later small frame still fits. Slot 2 represents an independent record.
    let payload = 2 * measured[smallest].len();
    let mut cache = MeasuredFrames::new(4, 4 * size_of::<Vec<u8>>() + payload).unwrap();
    cache.remember(0, &measured[smallest]).unwrap();
    cache.remember(1, &measured[largest]).unwrap();
    cache.remember(3, &measured[smallest]).unwrap();
    assert_eq!(cache.remaining, 0);
    assert!(cache.frames[1].is_empty() && cache.frames[2].is_empty());
    let mut emission = FrameEncoder::for_plan(&dictionary, true);
    for index in [0, 3] {
        assert_eq!(
            cache.pack(index, HISTORY[smallest], &mut emission).unwrap(),
            measured[smallest]
        );
        assert!(emission.ctx.is_none() && emission.dictionary.is_none());
    }
    assert_eq!(
        cache.pack(1, HISTORY[largest], &mut emission).unwrap(),
        measured[largest]
    );
    assert!(emission.dictionary.is_some());
}

#[test]
fn first_donor_restores_later_window_dictionaries_without_reading_other_records() {
    // Repeat one window of ordinary records. Distinct suffixes with a small
    // alphabet give the trained entropy tables work beyond raw prefix matches.
    let mut state = 1_u32;
    let ordinary: Vec<_> = HISTORY
        .into_iter()
        .cycle()
        .take(RECORDS_PER_WINDOW)
        .map(|wire| {
            let mut record: Vec<_> = wire.iter().map(|b| b ^ 0x02).collect();
            record.extend((0..256).map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 28) as u8
            }));
            record
        })
        .collect();
    let rows: Vec<_> = ordinary
        .iter()
        .map(Vec::as_slice)
        .cycle()
        .take(3 * RECORDS_PER_WINDOW)
        .collect();
    let bytes = encode(&rows);
    let mut reader = WireArchive::open(Cursor::new(bytes.clone())).unwrap();
    let window_slots = GROUPS_PER_WINDOW * (GROUP_LEN + 1);
    assert!(reader.pinned_first_window);
    assert_eq!(
        reader.entries[window_slots].coding,
        Coding::AnchoredDictionary
    );
    assert_eq!(
        reader.entries[2 * window_slots].coding,
        Coding::AnchoredDictionary
    );
    let record = 2 * RECORDS_PER_WINDOW;
    assert_eq!(
        reader.read(record, rows[record].len()).unwrap(),
        rows[record]
    );
    assert_eq!(reader.cache[0].index, Some(0));
    assert_eq!(reader.cache[1].index, None);
    assert_eq!(reader.cache[2].index, Some(2));
    // A later cold window uses the retained anchor even after its disk extent is damaged.
    reader.reader.get_mut()[0] ^= 0xff;
    assert_eq!(
        reader.read(RECORDS_PER_WINDOW, usize::MAX).unwrap(),
        rows[RECORDS_PER_WINDOW]
    );
    assert!(matches!(
        reader.cache[0].prefixes[0],
        Some(CachedPrefix::Trained(_))
    ));
    // A fresh reader verifies both levels. Damaged donors cannot supply a record.
    for offset in [0, reader.entries[2 * window_slots - 1].end as usize] {
        let mut damaged = bytes.clone();
        damaged[offset] ^= 0x80;
        let mut decoder = WireArchive::open(Cursor::new(damaged)).unwrap();
        assert!(decoder.read(record, usize::MAX).is_err());
        assert!(decoder.cache[2].prefixes[0].is_none());
    }
}

#[test]
fn anchored_raw_group_donor_and_structural_checks() {
    let anchor = &HISTORY[1][..MAX_PREFIX];
    let mut data = Vec::new();
    let mut entries = Vec::new();
    append(&mut data, &mut entries, anchor, anchor, Coding::Plain).unwrap();
    for _ in 1..(GROUP_LEN + 1) * GROUPS_PER_WINDOW {
        append(&mut data, &mut entries, &[], &[], Coding::Plain).unwrap();
    }
    let mut enc = FrameEncoder::with_level(anchor, ANCHORED_DONOR_LEVEL);
    let packed = enc.pack(anchor).unwrap();
    assert!(packed.len() < anchor.len());
    let donor = entries.len();
    append(
        &mut data,
        &mut entries,
        anchor,
        packed,
        Coding::AnchoredPrefix,
    )
    .unwrap();
    let mut enc = FrameEncoder::for_plan(anchor, false);
    let wire = HISTORY[1];
    let packed = enc.pack(wire).unwrap();
    append(&mut data, &mut entries, wire, packed, Coding::PrefixZstd).unwrap();
    let assemble = |entries: Vec<Extent>| {
        let index = Directory::encode_index(&entries).unwrap();
        let mut file = data.clone();
        file.extend_from_slice(&index);
        file.extend_from_slice(&(index.len() as u64).to_le_bytes());
        file
    };
    let mut reader = WireArchive::open(Cursor::new(assemble(entries.clone()))).unwrap();
    assert_eq!(reader.read(RECORDS_PER_WINDOW, wire.len()).unwrap(), wire);
    for (slot, coding) in [
        (0, Coding::AnchoredPrefix),
        (1, Coding::AnchoredPrefix),
        (donor, Coding::AnchoredDictionary),
        (donor + 1, Coding::AnchoredPrefix),
    ] {
        let mut bad = entries.clone();
        bad[slot].coding = coding;
        assert!(WireArchive::open(Cursor::new(assemble(bad))).is_err());
    }
}

#[test]
fn single_segment_sizes_and_dictionary_ids_roundtrip_through_zstd() {
    for (size, size_bytes) in [
        (0_u64, 1),
        (255, 1),
        (256, 2),
        (65_791, 2),
        (65_792, 4),
        (u32::MAX as u64, 4),
        (u64::from(u32::MAX) + 1, 8),
    ] {
        for (id, id_bytes) in [
            (0_u32, 0),
            (1, 1),
            (255, 1),
            (256, 2),
            (u16::MAX as u32, 2),
            (u32::from(u16::MAX) + 1, 4),
        ] {
            let mut buf = [0; 17];
            let header = single_segment_header(&mut buf, size, id);
            assert_eq!(header.len(), 5 + size_bytes + id_bytes);
            assert_eq!(
                zstd_safe::get_frame_content_size(header).unwrap(),
                Some(size)
            );
            assert_eq!(
                zstd_safe::get_dict_id_from_frame(header).map_or(0, |n| n.get()),
                id
            );
        }
    }
}

#[test]
fn record_body_requires_the_exact_expected_header_and_preserves_other_frames() {
    let wire = HISTORY[1];
    let mut ctx = CCtx::create();
    let mut frame = Vec::with_capacity(zstd_safe::compress_bound(wire.len()));
    ctx.set_parameter(CParameter::ChecksumFlag(true)).unwrap();
    ctx.compress2(&mut frame, wire).unwrap();
    assert_eq!(
        record_body(&frame, wire.len() as u64, Coding::Zstd, 0),
        (&frame[..], Coding::Zstd)
    );
    // An ordinary full frame with the checksum flag still reads through its declared coding.
    let empty = Extent {
        expanded_len: 0,
        end: 0,
        wire_len: 0,
        checksum: 0,
        coding: Coding::Plain,
    };
    let mut entries = vec![empty];
    let mut archive = Vec::new();
    append(&mut archive, &mut entries, wire, &frame, Coding::Zstd).unwrap();
    let index = Directory::encode_index(&entries).unwrap();
    archive.extend_from_slice(&index);
    archive.extend_from_slice(&(index.len() as u64).to_le_bytes());
    assert_eq!(
        WireArchive::open(Cursor::new(archive))
            .unwrap()
            .read(0, wire.len())
            .unwrap(),
        wire
    );

    ctx.set_parameter(CParameter::ChecksumFlag(false)).unwrap();
    ctx.compress2(&mut frame, wire).unwrap();
    let (_, coding) = record_body(&frame, wire.len() as u64, Coding::Zstd, 0);
    assert_eq!(coding, Coding::ZstdBody);
    for (len, id) in [
        (wire.len() as u64 + 1, 0),
        (wire.len() as u64, DICTIONARY_ID_BASE),
    ] {
        assert_eq!(
            record_body(&frame, len, Coding::Zstd, id),
            (&frame[..], Coding::Zstd)
        );
    }
    assert_eq!(
        record_body(&frame, frame.len() as u64, Coding::Zstd, 0),
        (&frame[..], Coding::Zstd)
    );
}

#[test]
fn body_record_rejects_changed_lengths_and_truncated_or_trailing_payloads() {
    let wire = HISTORY[1];
    let emitted = encode(&[wire]);
    let reader = WireArchive::open(Cursor::new(&emitted)).unwrap();
    assert_eq!(reader.entries[1].coding, Coding::ZstdBody);
    let frame_len = reader.entries[1].wire_len;
    let valid = &emitted[..reader.entries[1].end as usize];
    let assemble = |stored: &[u8], len| {
        let mut entries = reader.entries.clone();
        entries[1].end = stored.len() as u64;
        entries[1].wire_len = len;
        let index = Directory::encode_index(&entries).unwrap();
        let mut file = stored.to_vec();
        file.extend_from_slice(&index);
        file.extend_from_slice(&(index.len() as u64).to_le_bytes());
        WireArchive::open(Cursor::new(file))
    };
    assert_eq!(
        assemble(valid, frame_len)
            .unwrap()
            .read(0, wire.len())
            .unwrap(),
        wire
    );
    for bad in [&valid[..valid.len() - 1], &([valid, &[0][..]].concat())[..]] {
        assert!(
            assemble(bad, frame_len)
                .unwrap()
                .read(0, usize::MAX)
                .is_err()
        );
    }
    assert!(
        assemble(valid, frame_len + 1)
            .unwrap()
            .read(0, usize::MAX)
            .is_err()
    );
    assert!(assemble(&valid[..2], frame_len).is_err());
    // The omitted header is charged when checking that this was a shorter frame.
    assert!(assemble(valid, valid.len() as u64 + 1).is_err());
}

#[test]
fn packed_runs_restore_odd_hex_tails_and_arbitrary_bytes() {
    let mut original = vec![0xff, 0, b'F', b'a'];
    original.extend((0..=255).flat_map(|byte| [1, byte]));
    original.extend_from_slice(b"0123456789abcdef12345!0123456789ABCDEF");
    original.extend([0, 1, 0xff]);
    let packed = runs::pack(&original).unwrap().unwrap();
    assert!(packed.len() < original.len());
    assert_eq!(runs::restore(&packed, original.len()).unwrap(), original);
    for plain in [&[][..], b"123456789abcdef", b"0123456789ABCDEF", &[1; 15]] {
        assert!(runs::pack(plain).unwrap().is_none());
    }
    let mut repeated = vec![0; 1024 * 1024 + 1];
    repeated[..32].fill(b'a');
    assert!(runs::pack(&repeated).unwrap().is_none());
}

#[test]
fn packed_run_stream_rejects_malformed_descriptors_and_size() {
    let valid = [2, 0, 16, 1, 2, 3, 4, 5, 6, 7, 8];
    assert!(runs::restore(&valid, 16).is_ok());
    for len in 0..valid.len() {
        assert!(runs::restore(&valid[..len], 16).is_err());
    }
    for bad in [
        &[0][..],
        &[2, 0, 14],
        &[1, 0],
        &[2, 1, 16],
        &[0x82, 0, 0, 16],
    ] {
        assert!(runs::restore(bad, 16).is_err());
    }
    assert!(runs::restore(&valid, 15).is_err());
    assert!(runs::restore(&valid, 17).is_err());
}

#[test]
fn filtered_point_reads_bound_original_size_and_verify_original_crc() {
    let wires: Vec<Vec<u8>> = (0..130u8)
        .map(|i| {
            let mut wire = vec![i];
            wire.extend((0..=255u8).flat_map(|b| [1, b.wrapping_add(i)]));
            wire.extend_from_slice(b"!deadbeef0123456789abcdef0123456789!");
            wire
        })
        .collect();
    let refs: Vec<_> = wires.iter().map(Vec::as_slice).collect();
    let mut bytes = Vec::new();
    write(&mut bytes, &refs).unwrap();
    let mut archive = WireArchive::open(Cursor::new(&bytes)).unwrap();
    assert!(archive.entries.iter().all(|e| !e.coding.is_anchored()));
    for i in [129, 0, 65, 16, 63] {
        let wire = &wires[i];
        let slot = 1 + i + i / GROUP_LEN;
        assert_eq!(archive.entries[slot].expanded_len, wire.len() as u64);
        assert_eq!(archive.entries[slot].checksum, hardware_crc64(wire));
        assert!(matches!(
            archive.read(i, wire.len() - 1),
            Err(Error::ArchiveLengthExceeded { .. })
        ));
        assert_eq!(&archive.read(i, wire.len()).unwrap(), wire);
    }
    archive.entries[1].checksum ^= 1;
    assert!(matches!(
        archive.read(0, wires[0].len()),
        Err(Error::ChecksumMismatch)
    ));
    let mut entries = archive.entries.clone();
    let stored = entries.last().unwrap().end as usize;
    for slot in [0, 1, 2] {
        entries[slot].expanded_len = match slot {
            0 => 1024,
            1 => entries[slot].wire_len,
            _ => entries[slot].wire_len * 2 + 1,
        };
        let index = Directory::encode_index(&entries).unwrap();
        let mut corrupt = bytes[..stored].to_vec();
        corrupt.extend_from_slice(&index);
        corrupt.extend_from_slice(&(index.len() as u64).to_le_bytes());
        assert!(WireArchive::open(Cursor::new(corrupt)).is_err());
        entries[slot] = archive.entries[slot];
    }
}
