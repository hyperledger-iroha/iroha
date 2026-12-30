//! Tests for adaptive enum-shaped rows AoS/columnar Norito encoding.
use norito::columnar::{
    ADAPTIVE_ENUM_TAG_AOS, ADAPTIVE_ENUM_TAG_NCB, EnumBorrow, RowEnumOwned,
    decode_rows_u64_enum_bool_adaptive, encode_ncb_u64_enum_bool,
    encode_rows_u64_enum_bool_adaptive, should_use_columnar,
};

#[test]
fn adaptive_enum_small_roundtrip() {
    use EnumBorrow::{Code, Name};

    // Short unique names, widely spaced IDs and alternating high bits in
    // the codes leave little room for dictionary or delta savings.
    let rows: Vec<_> = [
        Name("n00"),
        Code(0),
        Name("n02"),
        Code(0x8000_0000),
        Name("n04"),
        Code(0),
        Name("n06"),
        Code(0x8000_0000),
        Name("n08"),
        Code(0),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, payload)| ((i as u64) << 60, payload, i % 3 == 0))
    .collect();
    let bytes = encode_rows_u64_enum_bool_adaptive(&rows);
    assert!(matches!(
        bytes[0],
        ADAPTIVE_ENUM_TAG_AOS | ADAPTIVE_ENUM_TAG_NCB
    ));
    assert_enum_roundtrip(&rows, &bytes);
}

#[test]
fn adaptive_enum_large_prefers_columnar() {
    let rows: Vec<_> = (0..128u64)
        .map(|i| {
            let value = if i % 4 == 0 {
                EnumBorrow::Name("user")
            } else {
                EnumBorrow::Code((1000 + i % 16) as u32)
            };
            (i, value, i % 5 == 0)
        })
        .collect();
    let bytes = encode_rows_u64_enum_bool_adaptive(&rows);
    let expected_tag = if should_use_columnar(rows.len()) {
        ADAPTIVE_ENUM_TAG_NCB
    } else {
        ADAPTIVE_ENUM_TAG_AOS
    };
    assert_eq!(bytes[0], expected_tag);
    assert_enum_roundtrip(&rows, &bytes);
}

#[test]
fn adaptive_enum_dictionary_accounts_for_padded_name_and_code_columns() {
    use std::cmp::Ordering;

    // With one distinct one-byte name, the dictionary overhead past the common
    // offsets/code words is 12 bytes. Plain names occupy a multiple of four.
    for (names, dict_vs_plain) in [
        (8, Ordering::Greater),
        (11, Ordering::Equal),
        (13, Ordering::Less),
    ] {
        let rows: Vec<_> = (0..128u32)
            .map(|i| {
                let payload = if i % 2 == 0 && i / 2 < names {
                    EnumBorrow::Name("x")
                } else {
                    EnumBorrow::Code(i)
                };
                (u64::from(i), payload, i % 3 == 0)
            })
            .collect();
        let plain = encode_ncb_u64_enum_bool(&rows, true, false, true);
        let dict = encode_ncb_u64_enum_bool(&rows, true, true, true);
        assert_eq!(dict.len().cmp(&plain.len()), dict_vs_plain);
        let adaptive = encode_rows_u64_enum_bool_adaptive(&rows);
        let expected = if dict.len() < plain.len() {
            dict
        } else {
            plain
        };
        assert_eq!(adaptive[0], ADAPTIVE_ENUM_TAG_NCB);
        assert_eq!(&adaptive[1..], expected.as_slice());
    }
}

#[test]
fn adaptive_enum_short_repeated_names_preserve_raw_ids_and_codes() {
    let names = ["待機", "paid", "open", "é"];
    let rows: Vec<_> = (0..256usize)
        .map(|i| {
            let id = if i % 2 == 0 { 0 } else { u64::MAX };
            let payload = if i % 2 == 0 {
                EnumBorrow::Name(names[(i / 2) % names.len()])
            } else {
                EnumBorrow::Code(if i % 4 == 1 { 0 } else { u32::MAX })
            };
            (id, payload, i % 3 == 0)
        })
        .collect();
    let dict = encode_ncb_u64_enum_bool(&rows, false, true, false);
    let plain = encode_ncb_u64_enum_bool(&rows, false, false, false);
    assert!(dict.len() < plain.len());
    let adaptive = encode_rows_u64_enum_bool_adaptive(&rows);
    assert_eq!(adaptive[0], ADAPTIVE_ENUM_TAG_NCB);
    assert_eq!(&adaptive[1..], dict.as_slice());
    assert_enum_roundtrip(&rows, &adaptive);
}

#[test]
fn adaptive_enum_code_delta_recovers_after_a_large_first_jump() {
    let mut codes = std::iter::once(0).chain((0..).map(|step| u32::MAX - step));
    let rows: Vec<_> = (0..128)
        .map(|id| {
            let payload = if id % 4 == 0 {
                EnumBorrow::Name("ready")
            } else {
                EnumBorrow::Code(codes.next().unwrap())
            };
            (id, payload, id % 3 == 0)
        })
        .collect();
    let raw = encode_ncb_u64_enum_bool(&rows, true, true, false);
    let delta = encode_ncb_u64_enum_bool(&rows, true, true, true);
    // After the common four-byte base there is one five-byte jump and 94 one-byte steps.
    assert_eq!(raw.len() - delta.len(), 4 * 95 - (5 + 94));
    let adaptive = encode_rows_u64_enum_bool_adaptive(&rows);
    assert_eq!(adaptive[0], ADAPTIVE_ENUM_TAG_NCB);
    assert_eq!(&adaptive[1..], delta.as_slice());
    assert_enum_roundtrip(&rows, &adaptive);
}

#[test]
fn adaptive_enum_code_delta_uses_raw_codes_on_ties() {
    // The final pair needs exactly four bytes for its zigzag delta.
    for codes in [&[][..], &[7], &[0, 1 << 21]] {
        let rows: Vec<_> = (0..128)
            .map(|i| {
                let payload = codes
                    .get(i)
                    .map_or(EnumBorrow::Name("ready"), |&code| EnumBorrow::Code(code));
                (i as u64, payload, i % 3 == 0)
            })
            .collect();
        let raw = encode_ncb_u64_enum_bool(&rows, true, true, false);
        let delta = encode_ncb_u64_enum_bool(&rows, true, true, true);
        assert_eq!(raw.len(), delta.len());
        let adaptive = encode_rows_u64_enum_bool_adaptive(&rows);
        assert_eq!(adaptive[0], ADAPTIVE_ENUM_TAG_NCB);
        assert_eq!(&adaptive[1..], raw.as_slice());
        assert_enum_roundtrip(&rows, &adaptive);
    }
}

#[test]
fn adaptive_enum_code_deltas_match_forced_sizes_at_chunk_boundaries() {
    for count in [31, 32, 33, 63, 64, 65] {
        // A five-byte jump costs one extra byte; a one-byte repeat saves three.
        let crossover = 3 * count / 4;
        for jumps in [crossover - 1, crossover, crossover + 1] {
            for jumps_first in [true, false] {
                let mut code = 0u32;
                let mut rows = vec![
                    (0, EnumBorrow::Name("ready"), false),
                    (1, EnumBorrow::Name("ready"), true),
                    (2, EnumBorrow::Code(code), false),
                ];
                for i in 0..count {
                    let jump = if jumps_first {
                        i < jumps
                    } else {
                        i >= count - jumps
                    };
                    if jump {
                        code = !code;
                    }
                    let id = rows.len() as u64;
                    rows.push((id, EnumBorrow::Name("ready"), true));
                    rows.push((id + 1, EnumBorrow::Code(code), false));
                }
                let raw = encode_ncb_u64_enum_bool(&rows, true, true, false);
                let delta = encode_ncb_u64_enum_bool(&rows, true, true, true);
                let adaptive = encode_rows_u64_enum_bool_adaptive(&rows);
                let expected = if delta.len() < raw.len() { delta } else { raw };
                assert_eq!(adaptive[0], ADAPTIVE_ENUM_TAG_NCB);
                assert_eq!(
                    &adaptive[1..],
                    expected.as_slice(),
                    "{count} deltas, {jumps} jumps, jumps_first={jumps_first}"
                );
            }
        }
    }
}

#[test]
fn forced_enum_dictionary_handles_zero_or_many_distinct_names() {
    let unique: Vec<_> = (0..1025).map(|i| format!("name-{i}")).collect();
    let names: Vec<_> = unique
        .iter()
        .enumerate()
        .map(|(i, name)| (i as u64, EnumBorrow::Name(name.as_str()), i % 2 == 0))
        .collect();
    let codes = [(0, EnumBorrow::Code(42), true)];
    for rows in [codes.as_slice(), names.as_slice()] {
        let dict = encode_ncb_u64_enum_bool(rows, false, true, false);
        assert_eq!(dict[4], 0xe1, "forced dictionary descriptor");
        let mut adaptive = vec![ADAPTIVE_ENUM_TAG_NCB];
        adaptive.extend_from_slice(&dict);
        assert_enum_roundtrip(rows, &adaptive);
    }
}

fn assert_enum_roundtrip(rows: &[(u64, EnumBorrow<'_>, bool)], bytes: &[u8]) {
    let decoded = decode_rows_u64_enum_bool_adaptive(bytes).expect("decode enum rows");
    assert_eq!(decoded.len(), rows.len());
    for (i, (id, payload, flag)) in decoded.iter().enumerate() {
        let value = match payload {
            RowEnumOwned::Name(name) => EnumBorrow::Name(name),
            RowEnumOwned::Code(code) => EnumBorrow::Code(*code),
        };
        assert_eq!((*id, value, *flag), rows[i], "row {i}");
    }
}
