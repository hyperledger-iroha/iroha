//! Adaptive tests for combo shapes: (u64, &str, u32, bool) and (u64, &[u8], u32, bool).
use norito::{
    columnar as ncb,
    columnar::{
        ADAPTIVE_TAG_AOS, ADAPTIVE_TAG_NCB, ComboPolicy, decode_rows_u64_bytes_u32_bool_adaptive,
        decode_rows_u64_str_u32_bool_adaptive, encode_ncb_u64_str_u32_bool_with_policy,
        encode_rows_u64_bytes_u32_bool_adaptive, encode_rows_u64_str_u32_bool_adaptive,
        should_use_columnar, view_ncb_u64_str_u32_bool,
    },
};
fn decode_ncb_str_u32_bool(body: &[u8]) -> Vec<(u64, String, u32, bool)> {
    let view = view_ncb_u64_str_u32_bool(body).expect("view");
    (0..view.len())
        .map(|i| {
            (
                view.id(i),
                view.name(i).expect("name").to_string(),
                view.val(i),
                view.flag(i),
            )
        })
        .collect()
}
#[test]
fn adaptive_str_u32_small_prefers_aos() {
    let mut rows_owned: Vec<(u64, String, u32, bool)> = Vec::new();
    for i in 0..24u64 {
        rows_owned.push((
            // Use very large deltas for IDs so NCB's id-delta is not beneficial
            // (each delta varint >= 8 bytes ⇒ raw ids are chosen).
            i << 48,
            // Keep names short and mostly unique to avoid dict; offsets cost dominates for NCB.
            format!("name{i:02}"),
            // Use very large u32 deltas so NCB's u32-delta is not beneficial
            // (each delta varint is 5 bytes ⇒ raw u32 column is chosen).
            ((i as u32) << 30),
            i % 2 == 0,
        ));
    }
    let rows_borrowed: Vec<(u64, &str, u32, bool)> = rows_owned
        .iter()
        .map(|(id, s, v, b)| (*id, s.as_str(), *v, *b))
        .collect();
    let bytes = encode_rows_u64_str_u32_bool_adaptive(&rows_borrowed);
    let aos_len = norito::aos::encode_rows_u64_str_u32_bool(&rows_borrowed).len();
    let ncb_len = ncb::encode_ncb_u64_str_u32_bool(&rows_borrowed).len();
    let expected_tag = if ncb_len < aos_len {
        ADAPTIVE_TAG_NCB
    } else {
        ADAPTIVE_TAG_AOS
    };
    assert_eq!(bytes[0], expected_tag);
    let decoded = decode_rows_u64_str_u32_bool_adaptive(&bytes).expect("decode");
    assert_eq!(decoded, rows_owned);
}
#[test]
fn adaptive_str_u32_large_prefers_ncb() {
    let mut rows_owned: Vec<(u64, String, u32, bool)> = Vec::new();
    for i in 0..160u64 {
        // >= 64 to prefer columnar
        rows_owned.push((
            i * 3,
            format!("user_{:04}", i % 42),
            1000 + (i as u32 % 17),
            i % 3 == 0,
        ));
    }
    let rows_borrowed: Vec<(u64, &str, u32, bool)> = rows_owned
        .iter()
        .map(|(id, s, v, b)| (*id, s.as_str(), *v, *b))
        .collect();
    let bytes = encode_rows_u64_str_u32_bool_adaptive(&rows_borrowed);
    let expected_tag = if should_use_columnar(rows_borrowed.len()) {
        ADAPTIVE_TAG_NCB
    } else {
        ADAPTIVE_TAG_AOS
    };
    assert_eq!(bytes[0], expected_tag);
    let decoded = decode_rows_u64_str_u32_bool_adaptive(&bytes).expect("decode");
    assert_eq!(decoded, rows_owned);
}
#[test]
fn adaptive_str_u32_small_can_choose_ncb_when_beneficial() {
    // Repeated small strings favor dictionary even for small n
    let rows_owned: Vec<(u64, String, u32, bool)> = vec![
        (1, "x".to_string(), 7, true),
        (2, "x".to_string(), 8, false),
        (3, "x".to_string(), 9, true),
        (4, "x".to_string(), 10, false),
        (5, "x".to_string(), 11, true),
        (6, "x".to_string(), 12, false),
        (7, "x".to_string(), 13, true),
        (8, "x".to_string(), 14, false),
    ];
    let rows_borrowed: Vec<(u64, &str, u32, bool)> = rows_owned
        .iter()
        .map(|(id, s, v, b)| (*id, s.as_str(), *v, *b))
        .collect();
    let bytes = encode_rows_u64_str_u32_bool_adaptive(&rows_borrowed);
    // Ensure roundtrip regardless of tag; small two-pass may choose NCB here.
    assert!(bytes[0] == ADAPTIVE_TAG_NCB || bytes[0] == ADAPTIVE_TAG_AOS);
    let decoded = decode_rows_u64_str_u32_bool_adaptive(&bytes).expect("decode");
    assert_eq!(decoded, rows_owned);
}
#[test]
fn adaptive_bytes_u32_small_prefers_aos() {
    let mut rows_owned: Vec<(u64, Vec<u8>, u32, bool)> = Vec::new();
    for i in 0..24u64 {
        rows_owned.push((
            // Force large ID deltas to defeat id-delta heuristics in NCB.
            i << 48,
            // Small varying byte blobs; offsets overhead dominates for NCB at small n.
            vec![i as u8; (i as usize % 5) + 1],
            // Force large u32 deltas to defeat value-delta heuristics in NCB.
            ((i as u32) << 30),
            i % 2 == 1,
        ));
    }
    let rows_borrowed: Vec<(u64, &[u8], u32, bool)> = rows_owned
        .iter()
        .map(|(id, b, v, f)| (*id, b.as_slice(), *v, *f))
        .collect();
    let bytes = encode_rows_u64_bytes_u32_bool_adaptive(&rows_borrowed);
    let aos_len = norito::aos::encode_rows_u64_bytes_u32_bool(&rows_borrowed).len();
    let ncb_len = ncb::encode_ncb_u64_bytes_u32_bool(&rows_borrowed).len();
    let expected_tag = if ncb_len < aos_len {
        ADAPTIVE_TAG_NCB
    } else {
        ADAPTIVE_TAG_AOS
    };
    assert_eq!(bytes[0], expected_tag);
    let decoded = decode_rows_u64_bytes_u32_bool_adaptive(&bytes).expect("decode");
    assert_eq!(decoded, rows_owned);
}
#[test]
fn adaptive_bytes_u32_large_prefers_ncb() {
    let mut rows_owned: Vec<(u64, Vec<u8>, u32, bool)> = Vec::new();
    for i in 0..160u64 {
        let len = 6 + (i as usize % 4);
        rows_owned.push((
            i * 5,
            vec![(i % 251) as u8; len],
            3000 + (i as u32 % 11),
            i % 3 == 1,
        ));
    }
    let rows_borrowed: Vec<(u64, &[u8], u32, bool)> = rows_owned
        .iter()
        .map(|(id, b, v, f)| (*id, b.as_slice(), *v, *f))
        .collect();
    let bytes = encode_rows_u64_bytes_u32_bool_adaptive(&rows_borrowed);
    let expected_tag = if should_use_columnar(rows_borrowed.len()) {
        ADAPTIVE_TAG_NCB
    } else {
        ADAPTIVE_TAG_AOS
    };
    assert_eq!(bytes[0], expected_tag);
    let decoded = decode_rows_u64_bytes_u32_bool_adaptive(&bytes).expect("decode");
    assert_eq!(decoded, rows_owned);
}
#[test]
fn small_n_str_bool_long_repeated_prefers_ncb() {
    // Long repeated strings allow dictionary to dominate even at small N
    let s = "x".repeat(64);
    let rows: Vec<(u64, &str, bool)> = (0..8u64).map(|i| (i, s.as_str(), i % 2 == 0)).collect();
    let bytes = ncb::encode_rows_u64_str_bool_adaptive(&rows);
    assert_eq!(bytes[0], ncb::ADAPTIVE_TAG_NCB);
    let out = ncb::decode_rows_u64_str_bool_adaptive(&bytes).expect("decode");
    let expected: Vec<(u64, String, bool)> = rows
        .iter()
        .map(|(a, b, c)| (*a, (*b).to_string(), *c))
        .collect();
    assert_eq!(out, expected);
}
#[test]
fn small_n_enum_name_repeated_prefers_ncb() {
    // Enum with repeated Name strings should select dictionary-coded NCB
    let s = "name-repeat".repeat(8);
    let rows: Vec<(u64, ncb::EnumBorrow<'_>, bool)> = (0..8u64)
        .map(|i| (i * 3, ncb::EnumBorrow::Name(s.as_str()), i % 3 == 0))
        .collect();
    let bytes = ncb::encode_rows_u64_enum_bool_adaptive(&rows);
    assert_eq!(bytes[0], ncb::ADAPTIVE_ENUM_TAG_NCB);
    let out = ncb::decode_rows_u64_enum_bool_adaptive(&bytes).expect("decode");
    let expected: Vec<(u64, ncb::RowEnumOwned, bool)> = rows
        .iter()
        .map(|(id, e, f)| match e {
            ncb::EnumBorrow::Name(s) => (*id, ncb::RowEnumOwned::Name((*s).to_string()), *f),
            ncb::EnumBorrow::Code(v) => (*id, ncb::RowEnumOwned::Code(*v), *f),
        })
        .collect();
    assert_eq!(out, expected);
}
#[test]
fn small_n_u32_bool_prefers_ncb() {
    // For (u64,u32,bool) at n=8, NCB is slightly smaller due to bitset
    let rows: Vec<(u64, u32, bool)> = (0..8u64)
        .map(|i| (i * 10, (i as u32) * 7, i % 2 == 1))
        .collect();
    let bytes = ncb::encode_rows_u64_u32_bool_adaptive(&rows);
    assert_eq!(bytes[0], ncb::ADAPTIVE_TAG_NCB);
    let out = ncb::decode_rows_u64_u32_bool_adaptive(&bytes).expect("decode");
    assert_eq!(out, rows);
}
#[test]
fn combo_policy_can_disable_dictionary() {
    const DICT_BIT: u8 = 0x80;
    let rows_owned: Vec<(u64, String, u32, bool)> = (0..16u64)
        .map(|i| {
            (
                i,
                format!("repeated_{:02}", i % 2),
                100 + (i as u32),
                i % 3 == 0,
            )
        })
        .collect();
    let rows_borrowed: Vec<(u64, &str, u32, bool)> = rows_owned
        .iter()
        .map(|(id, s, v, b)| (*id, s.as_str(), *v, *b))
        .collect();
    let default_bytes = ncb::encode_ncb_u64_str_u32_bool(&rows_borrowed);
    assert_ne!(
        default_bytes[4] & DICT_BIT,
        0,
        "heuristics should enable dict"
    );
    let forced_bytes = encode_ncb_u64_str_u32_bool_with_policy(
        &rows_borrowed,
        ComboPolicy::default().with_dictionary(false),
    );
    assert_eq!(forced_bytes[4] & DICT_BIT, 0);
    let decoded = decode_ncb_str_u32_bool(&forced_bytes);
    let expected: Vec<(u64, String, u32, bool)> = rows_owned
        .iter()
        .map(|(id, s, v, b)| (*id, s.clone(), *v, *b))
        .collect();
    assert_eq!(decoded, expected);
}
#[test]
fn combo_policy_can_force_dictionary() {
    const DICT_BIT: u8 = 0x80;
    let rows_owned: Vec<(u64, String, u32, bool)> = (0..12u64)
        .map(|i| {
            (
                i * 5,
                format!("unique_name_{i:03}"),
                200 + (i as u32),
                i % 2 == 0,
            )
        })
        .collect();
    let rows_borrowed: Vec<(u64, &str, u32, bool)> = rows_owned
        .iter()
        .map(|(id, s, v, b)| (*id, s.as_str(), *v, *b))
        .collect();
    let default_bytes = ncb::encode_ncb_u64_str_u32_bool(&rows_borrowed);
    assert_eq!(
        default_bytes[4] & DICT_BIT,
        0,
        "heuristics skip dict for unique names"
    );
    let forced_bytes = encode_ncb_u64_str_u32_bool_with_policy(
        &rows_borrowed,
        ComboPolicy::default().with_dictionary(true),
    );
    assert_ne!(forced_bytes[4] & DICT_BIT, 0);
    let decoded = decode_ncb_str_u32_bool(&forced_bytes);
    let expected: Vec<(u64, String, u32, bool)> = rows_owned
        .iter()
        .map(|(id, s, v, b)| (*id, s.clone(), *v, *b))
        .collect();
    assert_eq!(decoded, expected);
}

#[test]
fn combo_names_choose_the_smaller_complete_block_and_offsets_on_ties() {
    for name in ["", "a", "ab", "abc", "paid", "閉鎖", "repeated long name"] {
        for count in 1..=18 {
            let rows: Vec<_> = (0..count)
                .map(|i| (i as u64, if i % 3 == 0 { "x" } else { name }, i, i % 2 == 0))
                .collect();
            let encode = |dict| {
                encode_ncb_u64_str_u32_bool_with_policy(
                    &rows,
                    ComboPolicy::default().with_dictionary(dict),
                )
            };
            let offsets = encode(false);
            let dictionary = encode(true);
            let expected = if dictionary.len() < offsets.len() {
                dictionary
            } else {
                offsets
            };
            let actual = ncb::encode_ncb_u64_str_u32_bool(&rows);
            assert_eq!(actual, expected, "{name:?}, {count} rows");
            let owned: Vec<_> = rows
                .iter()
                .map(|&(id, s, v, f)| (id, s.to_owned(), v, f))
                .collect();
            assert_eq!(decode_ncb_str_u32_bool(&actual), owned);
        }
    }
}

#[test]
fn combo_forced_id_delta_checks_signed_range_in_both_directions() {
    for (first, second, fits) in [
        (0, i64::MAX as u64, true),
        (0, 1 << 63, false),
        (1 << 63, 0, true),
        ((1 << 63) + 1, 0, false),
    ] {
        let rows = [(first, "x", 1, false), (second, "y", 2, true)];
        let block = encode_ncb_u64_str_u32_bool_with_policy(
            &rows,
            ComboPolicy::default().with_id_delta(true),
        );
        assert_eq!(block[4] & 0x40 != 0, fits);
        let view = view_ncb_u64_str_u32_bool(&block).unwrap();
        assert_eq!((view.id(0), view.id(1)), (first, second));
    }
}

#[test]
fn combo_names_respect_the_entry_cap_with_automatic_and_forced_dictionaries() {
    let cap = norito::core::heuristics::get().combo_dict_max_entries;
    let names: Vec<_> = (0..=cap)
        .map(|i| format!("institution-account-label-{i}"))
        .collect();
    for distinct in [cap, cap + 1] {
        let rows: Vec<_> = names[..distinct]
            .iter()
            .cycle()
            .take(2 * distinct)
            .enumerate()
            .map(|(i, s)| (i as u64, s.as_str(), i as u32, false))
            .collect();
        let auto = ncb::encode_ncb_u64_str_u32_bool(&rows);
        let forced = encode_ncb_u64_str_u32_bool_with_policy(
            &rows,
            ComboPolicy::default().with_dictionary(true),
        );
        assert_eq!(auto, forced);
        assert_eq!(auto[4] & 0x80 != 0, distinct == cap);
    }
}

#[test]
fn combo_selects_the_shorter_complete_name_encoding() {
    let long = "x".repeat(256);
    let cases = [
        (vec!["JPY"; 32], std::cmp::Ordering::Less),
        (["あ", "い"].repeat(8), std::cmp::Ordering::Less),
        (vec!["hello"; 3], std::cmp::Ordering::Equal),
        (
            [vec![long.as_str()], vec![""; 15]].concat(),
            std::cmp::Ordering::Greater,
        ),
        (vec!["", "", ""], std::cmp::Ordering::Greater),
    ];
    for (names, expected_order) in cases {
        let rows: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, &name)| (i as u64, name, (i % 7) as u32, i % 2 == 0))
            .collect();
        let offsets = encode_ncb_u64_str_u32_bool_with_policy(
            &rows,
            ComboPolicy::default().with_dictionary(false),
        );
        let dictionary = encode_ncb_u64_str_u32_bool_with_policy(
            &rows,
            ComboPolicy::default().with_dictionary(true),
        );
        assert_eq!(dictionary.len().cmp(&offsets.len()), expected_order);
        let auto = ncb::encode_ncb_u64_str_u32_bool(&rows);
        assert_eq!(
            auto,
            if dictionary.len() < offsets.len() {
                dictionary
            } else {
                offsets
            }
        );
        let decoded = decode_ncb_str_u32_bool(&auto);
        assert_eq!(decoded.len(), rows.len());
        for ((id, name, value, flag), expected) in decoded.iter().zip(rows) {
            assert_eq!((*id, name.as_str(), *value, *flag), expected);
        }
    }
}

#[test]
fn combo_forced_dictionary_respects_distinct_entry_cap() {
    let cap = norito::core::heuristics::get().combo_dict_max_entries;
    let names: Vec<_> = (0..=cap).map(|i| format!("name-{i}")).collect();
    let rows: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(i, name)| (i as u64, name.as_str(), i as u32, true))
        .collect();
    let force = ComboPolicy::default().with_dictionary(true);
    let at_cap = encode_ncb_u64_str_u32_bool_with_policy(&rows[..cap], force);
    assert_ne!(at_cap[4] & 0x80, 0);
    let over_cap = encode_ncb_u64_str_u32_bool_with_policy(&rows, force);
    let offsets = encode_ncb_u64_str_u32_bool_with_policy(
        &rows,
        ComboPolicy::default().with_dictionary(false),
    );
    assert_eq!(over_cap, offsets);
}

#[test]
#[should_panic(expected = "NCB row count or name offsets exceed u32")]
fn combo_rejects_overflowing_plain_offsets_when_the_dictionary_is_over_cap() {
    let cap = norito::core::heuristics::get().combo_dict_max_entries;
    let unique: Vec<_> = (0..=cap).map(|i| i.to_string()).collect();
    let large = "a".repeat(1024 * 1024);
    let mut rows: Vec<_> = unique
        .iter()
        .map(|name| (1, name.as_str(), 2, true))
        .collect();
    rows.extend(std::iter::repeat_n((1, large.as_str(), 2, true), 4096));
    ncb::encode_ncb_u64_str_u32_bool(&rows);
}
#[test]
fn combo_policy_can_disable_id_delta() {
    const ID_DELTA_BIT: u8 = 0x40;
    let rows_owned: Vec<(u64, String, u32, bool)> = (0..16u64)
        .map(|i| (i, format!("user_{i:02}"), 400 + (i as u32), i % 2 == 0))
        .collect();
    let rows_borrowed: Vec<(u64, &str, u32, bool)> = rows_owned
        .iter()
        .map(|(id, s, v, b)| (*id, s.as_str(), *v, *b))
        .collect();
    let default_bytes = ncb::encode_ncb_u64_str_u32_bool(&rows_borrowed);
    assert_ne!(
        default_bytes[4] & ID_DELTA_BIT,
        0,
        "heuristics should use id delta"
    );
    let forced_bytes = encode_ncb_u64_str_u32_bool_with_policy(
        &rows_borrowed,
        ComboPolicy::default().with_id_delta(false),
    );
    assert_eq!(forced_bytes[4] & ID_DELTA_BIT, 0);
    let decoded = decode_ncb_str_u32_bool(&forced_bytes);
    let expected: Vec<(u64, String, u32, bool)> = rows_owned
        .iter()
        .map(|(id, s, v, b)| (*id, s.clone(), *v, *b))
        .collect();
    assert_eq!(decoded, expected);
}
#[test]
fn combo_policy_can_force_id_delta() {
    const ID_DELTA_BIT: u8 = 0x40;
    let rows_owned: Vec<(u64, String, u32, bool)> = (0..16u64)
        .map(|i| {
            (
                i << 48,
                format!("sparse_{i:02}"),
                800 + (i as u32),
                i % 2 == 1,
            )
        })
        .collect();
    let rows_borrowed: Vec<(u64, &str, u32, bool)> = rows_owned
        .iter()
        .map(|(id, s, v, b)| (*id, s.as_str(), *v, *b))
        .collect();
    let default_bytes = ncb::encode_ncb_u64_str_u32_bool(&rows_borrowed);
    assert_eq!(
        default_bytes[4] & ID_DELTA_BIT,
        0,
        "heuristics should avoid id delta"
    );
    let forced_bytes = encode_ncb_u64_str_u32_bool_with_policy(
        &rows_borrowed,
        ComboPolicy::default().with_id_delta(true),
    );
    assert_ne!(forced_bytes[4] & ID_DELTA_BIT, 0);
    let decoded = decode_ncb_str_u32_bool(&forced_bytes);
    let expected: Vec<(u64, String, u32, bool)> = rows_owned
        .iter()
        .map(|(id, s, v, b)| (*id, s.clone(), *v, *b))
        .collect();
    assert_eq!(decoded, expected);
}

#[test]
fn combo_forced_id_deltas_require_signed_wire_range() {
    let policy = ComboPolicy::default().with_id_delta(true);
    for (first, second, fits) in [
        (0, i64::MAX as u64, true),
        (0, 1u64 << 63, false),
        (1u64 << 63, 0, true),
        ((1u64 << 63) + 1, 0, false),
    ] {
        let rows = [(first, "a", 0, false), (second, "b", 1, true)];
        let bytes = encode_ncb_u64_str_u32_bool_with_policy(&rows, policy);
        assert_eq!(bytes[4] & 0x40 != 0, fits);
        let view = view_ncb_u64_str_u32_bool(&bytes).unwrap();
        assert_eq!((view.id(0), view.id(1)), (first, second));
    }
}
