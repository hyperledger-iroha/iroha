//! Tests for experimental Norito Column Blocks (NCB) prototype.
#![allow(clippy::needless_borrows_for_generic_args)]
#![allow(clippy::needless_range_loop)]
use norito::{
    columnar::{
        encode_ncb_u64_str_bool, encode_ncb_u64_str_bool_force_dict,
        encode_ncb_u64_str_bool_no_dict, materialize_ncb, should_use_columnar,
        view_ncb_u64_str_bool,
    },
    core,
};
#[test]
fn ncb_roundtrip_u64_str_bool() {
    let rows: Vec<(u64, String, bool)> = vec![
        (1, "alice".to_string(), true),
        (2, "bob".to_string(), false),
        (3, "carol".to_string(), true),
        (4, "dave".to_string(), false),
        (5, "eve".to_string(), true),
    ];
    let tuples: Vec<(u64, &str, bool)> =
        rows.iter().map(|(i, s, b)| (*i, s.as_str(), *b)).collect();
    // Encode NCB and create a view
    let bytes = encode_ncb_u64_str_bool(&tuples);
    let view = view_ncb_u64_str_bool(&bytes).expect("view");
    assert_eq!(view.len(), rows.len());
    for i in 0..rows.len() {
        assert_eq!(view.id(i), rows[i].0);
        assert_eq!(view.name(i).unwrap(), rows[i].1.as_str());
        assert_eq!(view.flag(i), rows[i].2);
    }
    // Materialize back into owned tuples
    let owned = materialize_ncb(view).expect("materialize");
    assert_eq!(owned, rows);
}
#[test]
fn ncb_threshold_heuristic() {
    let h = core::heuristics::get();
    assert!(!should_use_columnar(0));
    if h.aos_ncb_small_n > 0 {
        assert!(
            !should_use_columnar(h.aos_ncb_small_n - 1),
            "rows below threshold should stay AoS"
        );
    }
    assert!(
        !should_use_columnar(h.aos_ncb_small_n),
        "threshold row count should still use AoS/NCB two-pass"
    );
    assert!(
        should_use_columnar(h.aos_ncb_small_n.saturating_add(1)),
        "rows beyond threshold should enable columnar auto-selection"
    );
}
#[test]
fn ncb_column_iterators_offsets() {
    let rows: Vec<(u64, &str, bool)> = vec![
        (10, "alice", true),
        (20, "bob", false),
        (30, "carol", true),
        (40, "dave", false),
    ];
    let bytes = encode_ncb_u64_str_bool_no_dict(&rows);
    let view = view_ncb_u64_str_bool(&bytes).unwrap();
    assert_scan(|| view.iter_ids(), rows.iter().map(|r| r.0));
    assert_scan(|| view.iter_names(), rows.iter().map(|r| r.1));
    assert_scan(|| view.iter_flags(), rows.iter().map(|r| r.2));
    assert_eq!(view.rows().len(), rows.len());
    let mut names = view.iter_names();
    assert_eq!(names.next_back(), Some("dave"));
    assert_eq!(names.len(), rows.len() - 1);
}
#[test]
fn ncb_column_iterators_dict() {
    let rows: Vec<(u64, &str, bool)> = vec![
        (1, "x", true),
        (2, "y", false),
        (3, "x", true),
        (4, "y", false),
        (5, "x", true),
    ];
    let bytes = encode_ncb_u64_str_bool_force_dict(&rows);
    let view = view_ncb_u64_str_bool(&bytes).unwrap();
    assert_scan(|| view.iter_names(), rows.iter().map(|r| r.1));
}

/// Exercise forward, reverse and interleaved consumption against the source rows.
pub(super) fn assert_scan<T, I>(
    scan: impl Fn() -> I,
    mut expected: impl DoubleEndedIterator<Item = T> + Clone,
) where
    T: std::fmt::Debug + Eq,
    I: DoubleEndedIterator<Item = T>,
{
    assert!(scan().eq(expected.clone()));
    assert!(scan().rev().eq(expected.clone().rev()));
    let mut actual = scan();
    while let Some(last) = expected.next_back() {
        assert_eq!(actual.next_back(), Some(last));
        assert_eq!(actual.next(), expected.next());
    }
    assert_eq!(actual.next(), None);
    assert_eq!(actual.next_back(), None);
}

#[test]
fn ncb_name_lookups_bound_rows_and_deferred_dictionary_entries() {
    use norito::{Error, columnar as ncb};

    let plain = [(1, "雪", true), (2, "", false)];
    let numeric = [(1, "雪", 11, true), (2, "", 12, false)];
    for dictionary in [false, true] {
        let body = if dictionary {
            encode_ncb_u64_str_bool_force_dict(&plain)
        } else {
            encode_ncb_u64_str_bool_no_dict(&plain)
        };
        let strings = view_ncb_u64_str_bool(&body).unwrap();
        let policy = ncb::ComboPolicy::default()
            .with_dictionary(dictionary)
            .with_u32_delta(false);
        let mut body = ncb::encode_ncb_u64_str_u32_bool_with_policy(&numeric, policy);
        let combo = ncb::view_ncb_u64_str_u32_bool(&body).unwrap();
        for index in [plain.len(), usize::MAX] {
            assert!(matches!(strings.name(index), Err(Error::LengthMismatch)));
            assert!(matches!(combo.name(index), Err(Error::LengthMismatch)));
        }
        if dictionary {
            // The last dictionary code precedes two fixed u32s and a flag byte.
            let at = body.len() - 1 - 4 * numeric.len() - 4;
            body[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
            let combo = ncb::view_ncb_u64_str_u32_bool(&body).expect("codes are checked on access");
            assert_eq!(combo.name(0).unwrap(), "雪");
            assert!(matches!(combo.name(1), Err(Error::LengthMismatch)));
            assert_eq!(combo.val(1), 12);
        }
    }
}

#[test]
fn ncb_column_iterators_flag_true() {
    let labels: Vec<_> = (0..257).map(|i| format!("row-{i}")).collect();
    let rows: Vec<_> = labels
        .iter()
        .enumerate()
        .map(|(i, name)| {
            // Two empty words separate the first and last groups of set bits.
            let flag = !(64..192).contains(&i) && (i % 3 == 0 || i % 8 == 0);
            (1000 + i as u64, name.as_str(), flag)
        })
        .collect();
    for range in [
        0..0,
        0..5,
        0..63,
        0..64,
        0..65,
        64..192,
        0..193,
        64..193,
        0..255,
        0..256,
        0..257,
    ] {
        let rows = &rows[range];
        let positions = || (0..rows.len()).filter(|&i| rows[i].2);
        for bytes in [
            encode_ncb_u64_str_bool_no_dict(rows),
            encode_ncb_u64_str_bool_force_dict(rows),
        ] {
            // Slide a single allocation through all possible u64 alignments.
            let mut storage = vec![0u8; bytes.len() + 7];
            for offset in 0..8 {
                let body = &mut storage[offset..offset + bytes.len()];
                body.copy_from_slice(&bytes);
                let view = view_ncb_u64_str_bool(body).unwrap();
                let names = || positions().map(|i| rows[i].1);
                assert_eq!(view.len(), rows.len());
                assert_eq!(view.is_empty(), rows.is_empty());
                assert_scan(
                    || {
                        view.rows()
                            .map(|row| (row.id(), row.name().unwrap(), row.flag()))
                    },
                    rows.iter().copied(),
                );
                assert_scan(|| view.iter_flags(), rows.iter().map(|r| r.2));
                assert_scan(|| view.iter_ids_flag_true(), positions().map(|i| rows[i].0));
                assert_scan(|| view.iter_true_positions(), positions());
                assert_scan(|| view.iter_true_positions_popcount(), positions());
                assert_scan(|| view.iter_true_positions_popcount64(), positions());
                assert_scan(
                    || view.iter_true_positions_popcount64_aligned(),
                    positions(),
                );
                assert_scan(|| view.iter_true_positions_fast(), positions());
                assert_scan(|| view.iter_names_flag_true(), names());
                assert_scan(|| view.iter_names_flag_true_popcount(), names());
                assert_scan(|| view.iter_names_flag_true_popcount64(), names());
                assert_scan(|| view.iter_names_flag_true_popcount64_aligned(), names());
                assert_scan(|| view.iter_names_flag_true_fast(), names());
            }
        }
    }
}

#[test]
fn ncb_flag_index_masks_padding_and_intersects_different_lengths() {
    use norito::columnar::FlagsIndex;

    // A zero word between two nonzero words must not terminate either iterator.
    let mut bits = [0xff; 25];
    bits[8..16].fill(0);
    let even = FlagsIndex::build(&[0x55; 23], 177);
    for n in [0usize, 1, 63, 64, 65, 128, 129, 175, 192, 193] {
        let index = FlagsIndex::build(&bits[..n.div_ceil(8)], n);
        let positions = || (0..n).filter(|i| !(64..128).contains(i));
        let common = || positions().filter(|&i| i < 177 && i % 2 == 0);
        assert_scan(|| index.iter_positions(), positions());
        assert_scan(|| index.iter_positions_and(&even), common());
        assert_scan(|| even.iter_positions_and(&index), common());
    }
}

#[test]
fn str_block_matches_the_shortest_eligible_layout() {
    use norito::columnar::encode_ncb_u64_str_bool_delta;

    for name_width in [1, 2, 3, 4, 7, 8, 9, 28] {
        let repeated = "é".repeat(name_width / 2) + &"x".repeat(name_width % 2);
        for n in [5, 11, 12, 13, 63, 64, 65, 128] {
            for cardinality in [1, 4, n / 2, n] {
                let labels: Vec<_> = (0..cardinality)
                    .map(|i| {
                        if i == 0 {
                            repeated.clone()
                        } else {
                            format!("{repeated}{i}")
                        }
                    })
                    .collect();
                for sequential in [false, true] {
                    let rows: Vec<_> = (0..n)
                        .map(|i| {
                            let id = if sequential {
                                i as u64
                            } else if i % 2 == 0 {
                                0
                            } else {
                                u64::MAX
                            };
                            (id, labels[i % cardinality].as_str(), i % 3 == 0)
                        })
                        .collect();

                    let fixed = encode_ncb_u64_str_bool_no_dict(&rows);
                    let dict = encode_ncb_u64_str_bool_force_dict(&rows);
                    let offsets = if sequential {
                        let delta = encode_ncb_u64_str_bool_delta(&rows);
                        assert_eq!(delta[4], 0x53);
                        assert!(delta.len() < fixed.len());
                        delta
                    } else {
                        fixed
                    };
                    let expected = if dict.len() < offsets.len() {
                        dict
                    } else {
                        offsets
                    };
                    let actual = encode_ncb_u64_str_bool(&rows);
                    assert_eq!(
                        actual, expected,
                        "n={n} name_width={name_width} cardinality={cardinality} sequential={sequential}"
                    );
                    let view = view_ncb_u64_str_bool(&actual).unwrap();
                    for (i, &row) in rows.iter().enumerate() {
                        assert_eq!((view.id(i), view.name(i).unwrap(), view.flag(i)), row);
                    }
                }
            }
        }
    }
}

#[test]
fn str_block_dict_tie_uses_offsets() {
    let rows: Vec<_> = (0..13)
        .map(|i| (if i % 2 == 0 { 0 } else { u64::MAX }, "x", true))
        .collect();
    for (len, fixed_minus_dict) in [(11, -1), (12, 0), (13, 1)] {
        let rows = &rows[..len];
        let fixed = encode_ncb_u64_str_bool_no_dict(rows);
        let dict = encode_ncb_u64_str_bool_force_dict(rows);
        assert_eq!(fixed.len() as isize - dict.len() as isize, fixed_minus_dict);
        assert_eq!(
            encode_ncb_u64_str_bool(rows),
            if fixed_minus_dict > 0 { dict } else { fixed }
        );
    }
}

#[test]
fn str_block_delta_preference_and_tiny_empty_rows() {
    use norito::columnar::encode_ncb_u64_str_bool_delta;

    let rows = [(0, "", true), (1, "x", false), (2, "", false)];
    // The two-row empty-name exception applies to automatic ID selection.
    assert_eq!(
        encode_ncb_u64_str_bool(&rows[..2]),
        encode_ncb_u64_str_bool_no_dict(&rows[..2])
    );
    assert_eq!(encode_ncb_u64_str_bool_delta(&rows[..2])[4], 0x53);
    assert_eq!(
        encode_ncb_u64_str_bool(&rows),
        encode_ncb_u64_str_bool_delta(&rows)
    );
    assert_eq!(encode_ncb_u64_str_bool(&rows)[4], 0x53);

    // The explicit delta preference still selects automatically for an unrepresentable jump.
    let wide: Vec<_> = (0..16)
        .map(|i| ([0, u64::MAX][i % 2], "repeated label", true))
        .collect();
    assert_eq!(
        encode_ncb_u64_str_bool_delta(&wide),
        encode_ncb_u64_str_bool_force_dict(&wide)
    );
}

#[test]
fn integer_columns_match_across_delta_modes_and_input_alignments() {
    use norito::columnar::{encode_ncb_u64_u32_bool, view_ncb_u64_u32_bool};

    let rows = [
        (u64::MAX, u32::MAX, true),
        (i64::MAX as u64, 0, false),
        (0, 0x0123_4567, true),
        (0x0102_0304_0506_0708, 1, false),
    ];
    for id_delta in [false, true] {
        for value_delta in [false, true] {
            let body = encode_ncb_u64_u32_bool(&rows, id_delta, value_delta);
            let mut storage = vec![0; body.len() + 7];
            for shift in 0..8 {
                let bytes = &mut storage[shift..shift + body.len()];
                bytes.copy_from_slice(&body);
                let view = view_ncb_u64_u32_bool(bytes).unwrap();
                for (i, &row) in rows.iter().enumerate() {
                    assert_eq!((view.id(i), view.val(i), view.flag(i)), row);
                }
            }
        }
    }
}
