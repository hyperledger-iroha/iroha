//! Negative tests for NCB (columnar) borrowed views.
//! Exercise malformed descriptors, offsets, tags, and bounds.

use norito::{columnar::*, core::Error};

// The count and descriptor occupy five bytes. IDs start at the next u64 boundary.
const IDS_START: usize = 8;
const FIRST_ID_DELTA: usize = IDS_START + 8;

#[track_caller]
fn assert_length_mismatch<T>(result: Result<T, Error>) {
    match result {
        Err(Error::LengthMismatch) => {}
        Err(error) => panic!("expected LengthMismatch, got {error:?}"),
        Ok(_) => panic!("accepted malformed NCB block"),
    }
}

// Locate a known, unique blob in the valid fixture. This keeps mutations
// independent of the encoding and alignment of all preceding columns.
#[track_caller]
fn blob_start(body: &[u8], blob: &str) -> usize {
    let mut matches = body
        .windows(blob.len())
        .enumerate()
        .filter(|(_, window)| *window == blob.as_bytes());
    let (start, _) = matches.next().expect("fixture blob");
    assert!(matches.next().is_none(), "ambiguous fixture blob");
    start
}

fn corrupt_utf8(body: &mut [u8], blob: &str) {
    let start = blob_start(body, blob);
    body[start] = 0xff;
}

fn corrupt_first_dict_code(body: &mut [u8], blob: &str, entries: u32) {
    let start = blob_start(body, blob);
    // The count precedes entries + 1 offsets. Codes follow the padded blob.
    let count = start - 4 * (entries as usize + 2);
    assert_eq!(&body[count..count + 4], &entries.to_le_bytes());
    let code = (start + blob.len()).next_multiple_of(4);
    assert_eq!(&body[code..code + 4], &0u32.to_le_bytes());
    body[code..code + 4].copy_from_slice(&entries.to_le_bytes());
}

fn corrupt_first_id_delta(body: &mut [u8]) {
    // All fixtures start with IDs 1 and 2. Change zigzag(+1) to zigzag(-2).
    assert_eq!(&body[IDS_START..FIRST_ID_DELTA], &1u64.to_le_bytes());
    assert_eq!(body[FIRST_ID_DELTA], 2);
    body[FIRST_ID_DELTA] = 3;
}

#[test]
fn str_bool_invalid_descriptor_and_short() {
    assert_length_mismatch(view_ncb_u64_str_bool(&[]));
    let mut body = encode_ncb_u64_str_bool(&[(1, "a", true)]);
    view_ncb_u64_str_bool(&body).unwrap();
    body[4] = 0xff;
    assert!(matches!(
        view_ncb_u64_str_bool(&body),
        Err(Error::Message(_))
    ));
}

#[test]
fn str_bool_truncated_ids_and_offsets() {
    let rows = [(1, "a", true), (2, "b", false)];
    for (body, descriptor, ids_end) in [
        (encode_ncb_u64_str_bool_no_dict(&rows), 0x13, IDS_START + 16),
        (
            encode_ncb_u64_str_bool_delta(&rows),
            0x53,
            FIRST_ID_DELTA + 1,
        ),
    ] {
        assert_eq!(body[4], descriptor);
        assert_eq!(view_ncb_u64_str_bool(&body).unwrap().len(), rows.len());
        let offsets_end = blob_start(&body, "ab");
        assert_length_mismatch(view_ncb_u64_str_bool(&body[..ids_end - 1]));
        assert_length_mismatch(view_ncb_u64_str_bool(&body[..offsets_end - 1]));

        // A missing byte inside the block shifts the following columns.
        for position in [IDS_START, offsets_end - 8] {
            let mut shifted = body.clone();
            shifted.remove(position);
            assert!(view_ncb_u64_str_bool(&shifted).is_err());
        }
    }
}

#[test]
fn str_bool_invalid_utf8_offsets_blob() {
    let mut body = encode_ncb_u64_str_bool(&[(1, "aa", true), (2, "bb", false)]);
    assert_eq!(body[4], 0x53);
    view_ncb_u64_str_bool(&body).unwrap();
    corrupt_utf8(&mut body, "aabb");
    assert!(matches!(
        view_ncb_u64_str_bool(&body),
        Err(Error::InvalidUtf8)
    ));
}

#[test]
fn str_bool_invalid_utf8_dict_blob() {
    let rows = [
        (1, "abcdefgh", true),
        (2, "abcdefgh", false),
        (3, "abcdefgh", true),
        (4, "abcdefgh", false),
        (5, "abcdefgh", false),
    ];
    let mut body = encode_ncb_u64_str_bool_force_dict(&rows);
    assert_eq!(body[4], 0x93);
    view_ncb_u64_str_bool(&body).unwrap();
    corrupt_utf8(&mut body, "abcdefgh");
    assert!(matches!(
        view_ncb_u64_str_bool(&body),
        Err(Error::InvalidUtf8)
    ));
}

#[test]
fn str_bool_delta_ids_unterminated_varint() {
    let rows = [(1, "a", true), (2, "b", false), (3, "c", true)];
    let mut body = encode_ncb_u64_str_bool_delta(&rows);
    assert_eq!(body[4], 0x53);
    view_ncb_u64_str_bool(&body).unwrap();
    let end = FIRST_ID_DELTA + 2;
    assert_eq!(&body[FIRST_ID_DELTA..end], &[2, 2]);
    body[end - 1] |= 0x80;
    assert_length_mismatch(view_ncb_u64_str_bool(&body[..end]));
}

#[test]
fn str_bool_delta_ids_non_canonical_varint() {
    let mut body = encode_ncb_u64_str_bool_delta(&[(1, "a", true), (2, "b", false)]);
    assert_eq!(body[4], 0x53);
    view_ncb_u64_str_bool(&body).unwrap();
    // Use one padding byte for the overlong 0x82 0x00, keeping all later columns intact.
    assert_eq!(&body[FIRST_ID_DELTA..FIRST_ID_DELTA + 2], &[2, 0]);
    body[FIRST_ID_DELTA] = 0x82;
    assert_length_mismatch(view_ncb_u64_str_bool(&body));
}

#[test]
fn enum_code_delta_unterminated_varint() {
    let rows = [
        (1, EnumBorrow::Code(5), true),
        (2, EnumBorrow::Code(9), false),
    ];
    let mut body = encode_ncb_u64_enum_bool(&rows, false, false, true);
    assert_eq!(body[4], 0x65);
    view_ncb_u64_enum_bool(&body).unwrap();
    // Both rows are codes. The final delta is zigzag(+4), followed by one flag byte.
    let delta = body.len() - 2;
    assert_eq!(&body[delta..], &[8, 1]);
    body[delta] |= 0x80;
    assert_length_mismatch(view_ncb_u64_enum_bool(&body[..=delta]));
}

#[test]
fn bytes_bool_offsets_out_of_bounds_and_short_bits() {
    let mut body = encode_ncb_u64_bytes_bool(&[(1, b"xy", true), (2, b"z", false)]);
    view_ncb_u64_bytes_bool(&body).unwrap();
    let blob = blob_start(&body, "xyz");
    assert_eq!(&body[blob - 4..blob], &3u32.to_le_bytes());
    body[blob - 4..blob].copy_from_slice(&4u32.to_le_bytes());
    assert_length_mismatch(view_ncb_u64_bytes_bool(&body));
    body[blob - 4..blob].copy_from_slice(&3u32.to_le_bytes());
    body.pop();
    assert_length_mismatch(view_ncb_u64_bytes_bool(&body));
}

#[test]
fn enum_invalid_descriptor_and_tag_and_dict_code_oob() {
    let rows = [(1, EnumBorrow::Name("n"), true)];
    let mut body = encode_ncb_u64_enum_bool(&rows, false, false, false);
    view_ncb_u64_enum_bool(&body).unwrap();
    body[4] = 0;
    assert!(matches!(
        view_ncb_u64_enum_bool(&body),
        Err(Error::Message(_))
    ));

    let mut body = encode_ncb_u64_enum_bool(&rows, false, false, false);
    let tags = IDS_START + 8 * rows.len();
    assert_eq!(body[tags], 0);
    body[tags] = 9;
    assert!(matches!(
        view_ncb_u64_enum_bool(&body),
        Err(Error::InvalidTag { .. })
    ));

    let rows = [
        (1, EnumBorrow::Name("aa"), true),
        (2, EnumBorrow::Code(7), false),
    ];
    let mut body = encode_ncb_u64_enum_bool(&rows, false, true, false);
    assert_eq!(body[4], 0xe1);
    view_ncb_u64_enum_bool(&body).unwrap();
    corrupt_first_dict_code(&mut body, "aa", 1);
    assert_length_mismatch(view_ncb_u64_enum_bool(&body));
}

#[test]
fn str_bool_dict_codes_out_of_range() {
    let rows = [(1, "alpha", true), (2, "beta", false), (3, "alpha", true)];
    let mut body = encode_ncb_u64_str_bool_force_dict(&rows);
    assert_eq!(body[4], 0x93);
    assert_eq!(view_ncb_u64_str_bool(&body).unwrap().len(), rows.len());
    corrupt_first_dict_code(&mut body, "alphabeta", 2);
    assert_length_mismatch(view_ncb_u64_str_bool(&body));
}

#[test]
fn str_bool_id_delta_underflow() {
    let mut body = encode_ncb_u64_str_bool_delta(&[(1, "a", true), (2, "b", false)]);
    assert_eq!(body[4], 0x53);
    view_ncb_u64_str_bool(&body).unwrap();
    corrupt_first_id_delta(&mut body);
    assert_length_mismatch(view_ncb_u64_str_bool(&body));
}

#[test]
fn bytes_bool_id_delta_underflow() {
    let mut body = encode_ncb_u64_bytes_bool(&[(1, b"aa", true), (2, b"bb", false)]);
    assert_eq!(body[4], 0x54);
    view_ncb_u64_bytes_bool(&body).unwrap();
    corrupt_first_id_delta(&mut body);
    assert_length_mismatch(view_ncb_u64_bytes_bool(&body));
}

#[test]
fn str_u32_bool_names_offsets_len_not_multiple_of_4() {
    let mut body = encode_ncb_u64_str_u32_bool(&[(1, "aa", 3, true), (2, "b", 1, false)]);
    assert_eq!(body[4], 0x77);
    view_ncb_u64_str_u32_bool(&body).unwrap();
    let end = blob_start(&body, "aab");
    assert_length_mismatch(view_ncb_u64_str_u32_bool(&body[..end - 1]));
    body.remove(end - 4);
    assert!(view_ncb_u64_str_u32_bool(&body).is_err());
}

#[test]
fn u64_u32_bool_id_delta_underflow() {
    let mut body = encode_ncb_u64_u32_bool(&[(1, 10, true), (2, 11, false)], true, false);
    assert_eq!(body[4], 0x23);
    view_ncb_u64_u32_bool(&body).unwrap();
    corrupt_first_id_delta(&mut body);
    assert_length_mismatch(view_ncb_u64_u32_bool(&body));
}

#[test]
fn u64_u32_bool_id_delta_overflow_rejected() {
    let mut body = encode_ncb_u64_u32_bool(&[(0, 10, true), (1 << 62, 11, false)], true, false);
    assert_eq!(body[4], 0x23);
    view_ncb_u64_u32_bool(&body).unwrap();
    // Zigzag(2^62) uses the highest bit of a u64. Only the low bit of
    // the tenth byte can be set. Leave all following columns intact.
    let tenth = FIRST_ID_DELTA + 9;
    assert_eq!(&body[FIRST_ID_DELTA..tenth], &[0x80; 9]);
    assert_eq!(body[tenth], 1);
    body[tenth] = 2;
    assert_length_mismatch(view_ncb_u64_u32_bool(&body));
}

fn reverse_last_offsets(body: &mut [u8]) {
    let start = blob_start(body, "abc");
    assert_eq!(&body[start - 8..start - 4], &2u32.to_le_bytes());
    assert_eq!(&body[start - 4..start], &3u32.to_le_bytes());
    body[start - 8..start].rotate_left(4);
}

#[test]
fn str_u32_bool_names_offsets_non_monotonic() {
    let rows = [(1, "ab", 3, true), (1 + (1u64 << 56), "c", 1, false)];
    let mut body = encode_ncb_u64_str_u32_bool(&rows);
    assert_eq!(body[4], 0x37);
    view_ncb_u64_str_u32_bool(&body).unwrap();
    reverse_last_offsets(&mut body);
    assert_length_mismatch(view_ncb_u64_str_u32_bool(&body));
}

#[test]
fn str_u32_bool_id_delta_underflow() {
    let rows = [(1, "a", 10, true), (2, "b", 11, false)];
    let policy = ComboPolicy::default()
        .with_id_delta(true)
        .with_dictionary(false)
        .with_u32_delta(false);
    let mut body = encode_ncb_u64_str_u32_bool_with_policy(&rows, policy);
    assert_eq!(body[4], 0x73);
    view_ncb_u64_str_u32_bool(&body).unwrap();
    corrupt_first_id_delta(&mut body);
    assert_length_mismatch(view_ncb_u64_str_u32_bool(&body));
}

#[test]
fn bytes_u32_bool_offsets_non_monotonic() {
    let mut body =
        encode_ncb_u64_bytes_u32_bool(&[(1, b"ab", 3, true), (1 + (1u64 << 56), b"c", 1, false)]);
    assert_eq!(body[4], 0x38);
    view_ncb_u64_bytes_u32_bool(&body).unwrap();
    reverse_last_offsets(&mut body);
    assert_length_mismatch(view_ncb_u64_bytes_u32_bool(&body));
}

#[test]
fn bytes_u32_bool_id_delta_underflow() {
    let mut body = encode_ncb_u64_bytes_u32_bool(&[(1, b"aa", 10, true), (2, b"bb", 11, false)]);
    assert_eq!(body[4], 0x78);
    view_ncb_u64_bytes_u32_bool(&body).unwrap();
    corrupt_first_id_delta(&mut body);
    assert_length_mismatch(view_ncb_u64_bytes_u32_bool(&body));
}

#[test]
fn str_u32_bool_invalid_utf8_offsets_blob() {
    let mut body = encode_ncb_u64_str_u32_bool(&[(1, "aa", 3, true), (2, "bb", 7, false)]);
    assert_eq!(body[4], 0x77);
    view_ncb_u64_str_u32_bool(&body).unwrap();
    corrupt_utf8(&mut body, "aabb");
    assert!(matches!(
        view_ncb_u64_str_u32_bool(&body),
        Err(Error::InvalidUtf8)
    ));
}

#[test]
fn str_u32_bool_invalid_utf8_dict_blob() {
    let rows = [
        (1, "abcdefgh", 1, true),
        (2, "abcdefgh", 2, false),
        (3, "abcdefgh", 3, true),
        (4, "abcdefgh", 4, false),
        (5, "abcdefgh", 5, true),
    ];
    let mut body = encode_ncb_u64_str_u32_bool(&rows);
    assert_eq!(body[4], 0xf7);
    view_ncb_u64_str_u32_bool(&body).unwrap();
    corrupt_utf8(&mut body, "abcdefgh");
    assert!(matches!(
        view_ncb_u64_str_u32_bool(&body),
        Err(Error::InvalidUtf8)
    ));
}

#[test]
fn optstr_bool_invalid_utf8_blob() {
    let rows = [
        (1, Some("aa"), true),
        (2, None, false),
        (3, Some("b"), true),
    ];
    let mut body = encode_ncb_u64_optstr_bool(&rows);
    assert_eq!(body[4], 0x5b);
    view_ncb_u64_optstr_bool(&body).unwrap();
    corrupt_utf8(&mut body, "aab");
    assert!(matches!(
        view_ncb_u64_optstr_bool(&body),
        Err(Error::InvalidUtf8)
    ));
}

#[test]
fn bytes_u32_bool_bytes_offsets_len_not_multiple_of_4() {
    let mut body = encode_ncb_u64_bytes_u32_bool(&[(1, b"xy", 3, true), (2, b"z", 0, false)]);
    assert_eq!(body[4], 0x78);
    view_ncb_u64_bytes_u32_bool(&body).unwrap();
    let end = blob_start(&body, "xyz");
    assert_length_mismatch(view_ncb_u64_bytes_u32_bool(&body[..end - 1]));
    body.remove(end - 8);
    assert!(view_ncb_u64_bytes_u32_bool(&body).is_err());
}

#[test]
fn enum_tags_count_mismatch_names_section_small() {
    let rows = [
        (1, EnumBorrow::Name("aaa"), true),
        (2, EnumBorrow::Code(7), false),
    ];
    let mut body = encode_ncb_u64_enum_bool(&rows, false, false, false);
    view_ncb_u64_enum_bool(&body).unwrap();
    // Change the second tag from CODE to NAME without adding a name offset.
    let tags = IDS_START + 8 * rows.len();
    assert_eq!(&body[tags..tags + 2], &[0, 1]);
    body[tags + 1] = 0;
    assert!(view_ncb_u64_enum_bool(&body).is_err());
}

// In both four-column shapes the two u32 values immediately precede a single
// flag byte. Check both encodings independently of the ID and blob layout.
#[track_caller]
fn check_value_errors(
    fixed: &[u8],
    mut delta: Vec<u8>,
    read: impl Fn(&[u8]) -> Result<[u32; 2], Error>,
) {
    assert_eq!(read(fixed).unwrap(), [0, u32::MAX]);
    assert!(fixed.ends_with(&[0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 1]));
    assert_length_mismatch(read(&fixed[..fixed.len() - 1])); // missing flags
    assert_length_mismatch(read(&fixed[..fixed.len() - 2])); // incomplete second u32

    assert_eq!(read(&delta).unwrap(), [0, 1]);
    let last = delta.len() - 2;
    assert_eq!(&delta[last..], &[2, 1]);
    // Zigzag(-1) underflows the zero base, with the entire flag byte intact.
    delta[last] = 1;
    assert_length_mismatch(read(&delta));
    // Zigzag(+1) with the continuation bit set needs another byte.
    delta[last] = 0x82;
    assert_length_mismatch(read(&delta[..=last]));
    // Even with a terminator and the original flags, the overlong delta is invalid.
    delta.insert(last + 1, 0);
    assert_length_mismatch(read(&delta));
}

#[test]
fn str_u32_bool_truncated_values_and_delta_unterminated() {
    for (id, fixed_desc, delta_desc) in [(u64::MAX, 0x33, 0x37), (2, 0x73, 0x77)] {
        let encode =
            |last| encode_ncb_u64_str_u32_bool(&[(1, "a", 0, true), (id, "bb", last, false)]);
        let fixed = encode(u32::MAX);
        let delta = encode(1);
        assert_eq!((fixed[4], delta[4]), (fixed_desc, delta_desc));
        check_value_errors(&fixed, delta, |body| {
            let view = view_ncb_u64_str_u32_bool(body)?;
            Ok([view.val(0), view.val(1)])
        });
    }
}

#[test]
fn bytes_u32_bool_truncated_values_and_delta_unterminated() {
    for (id, fixed_desc, delta_desc) in [(u64::MAX, 0x34, 0x38), (2, 0x74, 0x78)] {
        let encode =
            |last| encode_ncb_u64_bytes_u32_bool(&[(1, b"abc", 0, true), (id, b"d", last, false)]);
        let fixed = encode(u32::MAX);
        let delta = encode(1);
        assert_eq!((fixed[4], delta[4]), (fixed_desc, delta_desc));
        check_value_errors(&fixed, delta, |body| {
            let view = view_ncb_u64_bytes_u32_bool(body)?;
            Ok([view.val(0), view.val(1)])
        });
    }
}

#[test]
fn bytes_u32_bool_invalid_descriptor() {
    let mut body = encode_ncb_u64_bytes_u32_bool(&[(1, b"a", 2, true)]);
    view_ncb_u64_bytes_u32_bool(&body).unwrap();
    body[4] = 0xff;
    assert!(matches!(
        view_ncb_u64_bytes_u32_bool(&body),
        Err(Error::Message(_))
    ));
}

#[test]
fn bytes_u32_bool_non_monotonic_offsets() {
    let mut body = encode_ncb_u64_bytes_u32_bool(&[(1, b"ab", 3, true), (2, b"c", 5, false)]);
    assert_eq!(body[4], 0x78);
    assert_eq!(view_ncb_u64_bytes_u32_bool(&body).unwrap().len(), 2);
    // Keep the final offset and blob length unchanged. Only the middle offset is invalid.
    let start = blob_start(&body, "abc");
    assert_eq!(&body[start - 4..start], &3u32.to_le_bytes());
    body[start - 8..start - 4].copy_from_slice(&4u32.to_le_bytes());
    assert_length_mismatch(view_ncb_u64_bytes_u32_bool(&body));
}

#[test]
fn enum_bool_id_delta_underflow() {
    let rows = [
        (1, EnumBorrow::Name("alpha"), true),
        (2, EnumBorrow::Code(7), false),
    ];
    let mut body = encode_ncb_u64_enum_bool(&rows, true, false, false);
    assert_eq!(body[4], 0x63);
    view_ncb_u64_enum_bool(&body).unwrap();
    corrupt_first_id_delta(&mut body);
    assert_length_mismatch(view_ncb_u64_enum_bool(&body));
}

#[test]
fn u64_u32_bool_delta_underflow_rejected() {
    let rows = [(10, 0, true), (20, 1, false)];
    let mut body = encode_ncb_u64_u32_bool(&rows, false, true);
    assert_eq!(body[4], 0x25);
    assert_eq!(view_ncb_u64_u32_bool(&body).unwrap().len(), rows.len());
    let delta = body.len() - 2;
    assert_eq!(&body[delta..], &[2, 1]);
    body[delta] = 1; // zigzag(-1) underflows the zero base.
    assert_length_mismatch(view_ncb_u64_u32_bool(&body));
}

#[test]
fn name_offsets_must_land_on_utf8_boundaries() {
    // The blob remains valid UTF-8. Only the boundary between its names is bad.
    fn split_first_char(mut body: Vec<u8>) -> Vec<u8> {
        let start = blob_start(&body, "éx");
        assert_eq!(&body[start - 8..start - 4], &2u32.to_le_bytes());
        body[start - 8] = 1;
        body
    }

    let rows = [(1, "é", true), (2, "x", false)];
    for body in [
        encode_ncb_u64_str_bool_no_dict(&rows),
        encode_ncb_u64_str_bool_force_dict(&rows),
    ] {
        let view = view_ncb_u64_str_bool(&body).unwrap();
        assert_eq!(view.iter_names().collect::<Vec<_>>(), ["é", "x"]);
        assert!(matches!(
            view_ncb_u64_str_bool(&split_first_char(body)),
            Err(Error::InvalidUtf8)
        ));
    }

    let combo = encode_ncb_u64_str_u32_bool(&[(1, "é", 9, true), (2, "x", 7, false)]);
    assert!(matches!(
        view_ncb_u64_str_u32_bool(&split_first_char(combo)),
        Err(Error::InvalidUtf8)
    ));

    let variants = [
        (1, EnumBorrow::Name("é"), true),
        (2, EnumBorrow::Code(9), false),
        (3, EnumBorrow::Name("x"), true),
    ];
    for dict in [false, true] {
        let body = encode_ncb_u64_enum_bool(&variants, false, dict, false);
        assert!(matches!(
            view_ncb_u64_enum_bool(&split_first_char(body)),
            Err(Error::InvalidUtf8)
        ));
    }

    let opt = encode_opt_str_column(&[Some("é"), None, Some("x")]).0;
    assert!(matches!(
        view_opt_str_column(&split_first_char(opt), 3),
        Err(Error::InvalidUtf8)
    ));
    let block = encode_ncb_u64_optstr_bool(&[(1, Some("é"), true), (2, Some("x"), false)]);
    assert!(matches!(
        view_ncb_u64_optstr_bool(&split_first_char(block)),
        Err(Error::InvalidUtf8)
    ));
}

#[test]
fn embedded_optional_names_check_extent_before_charging_the_field() {
    use norito::{DecodeLimits, with_decode_limits};

    let mut block = encode_ncb_u64_optstr_bool(&[(1, Some("x"), true)]);
    // The last offset precedes a one-byte blob and one byte of flags.
    let last = block.len() - 6;
    block[last..last + 4].copy_from_slice(&100u32.to_le_bytes());
    let result = with_decode_limits(DecodeLimits::new(1, 8, 1, 4096, 8), || {
        view_ncb_u64_optstr_bool(&block)
    });
    assert!(matches!(result, Err(Error::LengthMismatch)));
}

#[test]
fn optional_dense_indexes_span_partial_and_empty_chunks() {
    let values: Vec<_> = (0..521u32)
        .map(|i| (i % 3 == 0 && !(256..512).contains(&i)).then_some(i))
        .collect();
    let names: Vec<_> = values
        .iter()
        .map(|v| v.map(|i| if i == 0 { "" } else { "雪" }))
        .collect();
    let (numbers, _) = encode_opt_u32_column(&values);
    let (texts, _) = encode_opt_str_column(&names);
    let numbers = view_opt_u32_column(&numbers, values.len()).unwrap();
    let texts = view_opt_str_column(&texts, names.len()).unwrap();
    for i in 0..values.len() {
        assert_eq!(numbers.get(i), values[i]);
        assert_eq!(texts.get(i).unwrap(), names[i]);
    }
    for i in [values.len(), usize::MAX] {
        assert_eq!(numbers.get(i), None);
        assert_eq!(texts.get(i).unwrap(), None);
    }
}
