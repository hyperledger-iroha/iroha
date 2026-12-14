//! Golden-like tests for AoS ad-hoc bodies and borrowed views.
//! Validates roundtrip and truncation detection for common shapes.
use norito::{
    aos,
    core::{Error, WireLayout, WireLayoutGuard},
};
#[test]
fn aos_view_str_bool_roundtrip() {
    let rows: Vec<(u64, &str, bool)> = vec![(1, "alice", true), (2, "bob", false)];
    let body = norito::aos::encode_rows_u64_str_bool(&rows);
    let view = norito::columnar::view_aos_u64_str_bool(&body).expect("view");
    assert_eq!(view.len(), rows.len());
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(view.id(i), row.0);
        assert_eq!(view.name(i).unwrap(), row.1);
        assert_eq!(view.flag(i), row.2);
    }
}
#[test]
fn aos_view_bytes_u32_bool_roundtrip() {
    let rows: Vec<(u64, &[u8], u32, bool)> = vec![
        (10, b"xyz".as_slice(), 7, true),
        (11, b"".as_slice(), 0, false),
    ];
    let body = norito::aos::encode_rows_u64_bytes_u32_bool(&rows);
    let view = norito::columnar::view_aos_u64_bytes_u32_bool(&body).expect("view");
    assert_eq!(view.len(), rows.len());
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(view.id(i), row.0);
        assert_eq!(view.data(i), row.1);
        assert_eq!(view.val(i), row.2);
        assert_eq!(view.flag(i), row.3);
    }
}
#[test]
fn aos_view_opt_str_bool_roundtrip() {
    let rows: Vec<(u64, Option<&str>, bool)> = vec![(1, Some("aa"), true), (2, None, false)];
    let body = norito::aos::encode_rows_u64_optstr_bool(&rows);
    let view = norito::columnar::view_aos_u64_optstr_bool(&body).expect("view");
    assert_eq!(view.len(), rows.len());
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(view.id(i), row.0);
        let got = view.name(i).unwrap();
        assert_eq!(got, row.1);
        assert_eq!(view.flag(i), row.2);
    }
}
#[test]
fn aos_enum_view_roundtrip() {
    use norito::columnar::AosEnumRef;
    let rows: Vec<(u64, norito::columnar::EnumBorrow<'_>, bool)> = vec![
        (5, norito::columnar::EnumBorrow::Name("aaa"), true),
        (6, norito::columnar::EnumBorrow::Code(42), false),
    ];
    // For enum AoS, use columnar helper which accounts for the minimal header policy for enums.
    let body = norito::aos::encode_rows_u64_enum_bool(&rows);
    let view = norito::columnar::view_aos_u64_enum_bool(&body).expect("view");
    assert_eq!(view.len(), rows.len());
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(view.id(i), row.0);
        match view.payload(i).unwrap() {
            AosEnumRef::Name(s) => {
                assert!(matches!(row.1, norito::columnar::EnumBorrow::Name(_)) && s == "aaa")
            }
            AosEnumRef::Code(v) => {
                assert!(matches!(row.1, norito::columnar::EnumBorrow::Code(_)) && v == 42)
            }
        }
        assert_eq!(view.flag(i), row.2);
    }
}
#[test]
fn aos_view_truncation_detected() {
    let rows: Vec<(u64, &str, bool)> = vec![(1, "alice", true), (2, "bob", false)];
    let mut body = norito::aos::encode_rows_u64_str_bool(&rows);
    // Truncate the last byte; view parse should fail with LengthMismatch
    body.pop();
    let res = norito::columnar::view_aos_u64_str_bool(&body);
    assert!(res.is_err());
    if let Err(e) = res {
        assert!(matches!(e, Error::LengthMismatch));
    }
}
#[test]
fn aos_bytes_view_truncation_detected() {
    // Two rows bytes body; then truncate
    let rows: Vec<(u64, &[u8], bool)> =
        vec![(1, b"ab".as_slice(), true), (2, b"".as_slice(), false)];
    let mut body = norito::aos::encode_rows_u64_bytes_bool(&rows);
    body.pop();
    let res = norito::columnar::view_aos_u64_bytes_bool(&body);
    assert!(res.is_err());
    if let Err(e) = res {
        assert!(matches!(e, Error::LengthMismatch));
    }
}
#[test]
fn aos_view_optstr_truncation_detected() {
    let rows: Vec<(u64, Option<&str>, bool)> = vec![(1, Some("aa"), true), (2, None, false)];
    let mut body = norito::aos::encode_rows_u64_optstr_bool(&rows);
    // Truncate the last byte; view parse should fail with LengthMismatch
    body.pop();
    let res = norito::columnar::view_aos_u64_optstr_bool(&body);
    assert!(res.is_err());
    if let Err(e) = res {
        assert!(matches!(e, Error::LengthMismatch));
    }
}
#[test]
fn aos_enum_view_truncation_detected() {
    use norito::columnar::EnumBorrow;
    let rows: Vec<(u64, norito::columnar::EnumBorrow<'_>, bool)> = vec![
        (5, EnumBorrow::Name("aaa"), true),
        (6, EnumBorrow::Code(42), false),
    ];
    let mut body = norito::aos::encode_rows_u64_enum_bool(&rows);
    // Truncate a byte; enum AoS view must detect mismatch as well
    body.pop();
    let res = norito::columnar::view_aos_u64_enum_bool(&body);
    assert!(res.is_err());
    if let Err(e) = res {
        assert!(matches!(e, Error::LengthMismatch));
    }
}
#[test]
fn aos_enum_view_invalid_tag_detected() {
    use norito::columnar::EnumBorrow;
    // Start with a valid single-row AoS enum body with a Code payload
    let rows: Vec<(u64, norito::columnar::EnumBorrow<'_>, bool)> =
        vec![(1, EnumBorrow::Code(7), true)];
    let mut body = norito::aos::encode_rows_u64_enum_bool(&rows);
    // Locate the tag byte and set it to an invalid value (2)
    let mut off = 0usize;
    let (_n, used) = norito::core::read_len_from_slice(&body[off..]).expect("len");
    off += used; // after [len]
    off += 8; // id
    assert!(off < body.len());
    body[off] = 2; // invalid tag
    // View must reject with InvalidTag
    let res = norito::columnar::view_aos_u64_enum_bool(&body);
    assert!(res.is_err());
    if let Err(e) = res {
        assert!(matches!(e, Error::InvalidTag { .. }));
    }
}
#[test]
fn aos_enum_view_invalid_utf8_detected() {
    use norito::columnar::EnumBorrow;
    // Start with a valid single-row AoS enum body with a Name payload
    let rows: Vec<(u64, norito::columnar::EnumBorrow<'_>, bool)> =
        vec![(1, EnumBorrow::Name("n"), true)];
    let mut body = norito::aos::encode_rows_u64_enum_bool(&rows);
    // Walk the AoS enum body to locate the string byte and corrupt it
    let mut off = 0usize;
    let (_n, used) = norito::core::read_len_from_slice(&body[off..]).expect("len");
    off += used; // after [len]
    assert!(off + 8 < body.len());
    off += 8; // id
    assert_eq!(body[off], 0u8, "expected NAME tag");
    off += 1; // tag
    let (slen, used) = norito::core::read_len_from_slice(&body[off..]).expect("slen");
    off += used; // start of string bytes
    assert!(slen >= 1 && off + slen <= body.len());
    // Corrupt first byte to invalid UTF-8 (0xFF)
    body[off] = 0xff;
    // Build view and ensure payload() returns InvalidUtf8
    let view = norito::columnar::view_aos_u64_enum_bool(&body).expect("view builds");
    let res = view.payload(0);
    assert!(res.is_err());
    if let Err(e) = res {
        assert!(matches!(e, Error::InvalidUtf8));
    }
}
#[test]
fn aos_view_str_invalid_utf8_detected() {
    // Single row: (1, "a", true)
    let rows: Vec<(u64, &str, bool)> = vec![(1, "a", true)];
    let mut body = norito::aos::encode_rows_u64_str_bool(&rows);
    // Locate start of string bytes and corrupt first byte
    let mut off = 0usize;
    let (_n, used) = norito::core::read_len_from_slice(&body[off..]).expect("len");
    off += used; // after [len]
    off += 1; // version byte
    off += 8; // id
    let (_slen, used) = norito::core::read_len_from_slice(&body[off..]).expect("slen");
    off += used; // start of str bytes
    assert!(off < body.len());
    body[off] = 0xff; // invalidate utf8
    let view = norito::columnar::view_aos_u64_str_bool(&body).expect("view builds");
    let res = view.name(0);
    assert!(res.is_err());
    if let Err(e) = res {
        assert!(matches!(e, Error::InvalidUtf8));
    }
}
#[test]
fn aos_view_str_u32_invalid_utf8_detected() {
    // Single row: (1, "a", 3, true)
    let rows: Vec<(u64, &str, u32, bool)> = vec![(1, "a", 3, true)];
    let mut body = norito::aos::encode_rows_u64_str_u32_bool(&rows);
    // Locate start of string bytes and corrupt first byte
    let mut off = 0usize;
    let (_n, used) = norito::core::read_len_from_slice(&body[off..]).expect("len");
    off += used; // after [len]
    off += 1; // version byte
    off += 8; // id
    let (_slen, used) = norito::core::read_len_from_slice(&body[off..]).expect("slen");
    off += used; // start of str bytes
    assert!(off < body.len());
    body[off] = 0xff; // invalidate utf8
    // Use the correct AoS str_u32 view helper
    let view = norito::columnar::view_aos_u64_str_u32_bool(&body).expect("view str-u32 ok");
    let res = view.name(0);
    assert!(res.is_err());
    if let Err(e) = res {
        assert!(matches!(e, Error::InvalidUtf8));
    }
}
#[test]
fn aos_optstr_view_invalid_utf8_detected() {
    // Start with a valid single-row AoS opt-str body with Some("a")
    let rows: Vec<(u64, Option<&str>, bool)> = vec![(1, Some("a"), true)];
    let mut body = norito::aos::encode_rows_u64_optstr_bool(&rows);
    // Walk the AoS opt-str body to locate the string byte and corrupt it
    let mut off = 0usize;
    let (_n, used) = norito::core::read_len_from_slice(&body[off..]).expect("len");
    off += used; // after [len]
    // Skip version nibble for opt-str AoS
    assert!(off < body.len());
    off += 1;
    // Row fields
    assert!(off + 8 < body.len());
    off += 8; // id
    assert_eq!(body[off], 1u8, "expected present=Some tag");
    off += 1; // tag
    let (slen, used) = norito::core::read_len_from_slice(&body[off..]).expect("slen");
    off += used; // start of string bytes
    assert!(slen >= 1 && off + slen <= body.len());
    // Corrupt first byte to invalid UTF-8 (0xFF)
    body[off] = 0xff;
    // Build view and ensure name(0) returns InvalidUtf8
    let view = norito::columnar::view_aos_u64_optstr_bool(&body).expect("view builds");
    let res = view.name(0);
    assert!(res.is_err());
    if let Err(e) = res {
        assert!(matches!(e, Error::InvalidUtf8));
    }
}
#[test]
fn aos_view_str_u32_truncation_detected() {
    use norito::core::Error;
    let rows: Vec<(u64, &str, u32, bool)> = vec![(1, "a", 3, true), (2, "", 0, false)];
    let mut body = norito::aos::encode_rows_u64_str_u32_bool(&rows);
    body.pop();
    let res = norito::columnar::view_aos_u64_str_u32_bool(&body);
    assert!(res.is_err());
    if let Err(e) = res {
        assert!(matches!(e, Error::LengthMismatch));
    }
}
#[test]
fn aos_view_bytes_u32_truncation_detected() {
    use norito::core::Error;
    let rows: Vec<(u64, &[u8], u32, bool)> = vec![
        (1, b"xy".as_slice(), 3, true),
        (2, b"".as_slice(), 0, false),
    ];
    let mut body = norito::aos::encode_rows_u64_bytes_u32_bool(&rows);
    body.pop();
    let res = norito::columnar::view_aos_u64_bytes_u32_bool(&body);
    assert!(res.is_err());
    if let Err(e) = res {
        assert!(matches!(e, Error::LengthMismatch));
    }
}
#[test]
fn aos_optu32_view_truncation_detected() {
    // Build a valid body for rows: (10, Some(7), true), (11, None, false)
    let rows: Vec<(u64, Option<u32>, bool)> = vec![(10, Some(7), true), (11, None, false)];
    let mut body = norito::aos::encode_rows_u64_optu32_bool(&rows);
    // Truncate the last byte; view should fail with LengthMismatch
    body.pop();
    let res = norito::columnar::view_aos_u64_optu32_bool(&body);
    assert!(res.is_err());
    if let Err(e) = res {
        assert!(matches!(e, Error::LengthMismatch));
    }
}

// These compact prefixes cover one-, two- and three-byte lengths.
const AOS_LENGTH_VECTORS: &[(usize, &[u8])] = &[
    (0, &[0]),
    (1, &[1]),
    (127, &[127]),
    (128, &[0x80, 1]),
    (16_383, &[0xff, 0x7f]),
    (16_384, &[0x80, 0x80, 1]),
];

#[test]
fn aos_string_and_byte_rows_match_length_boundary_vectors() {
    let id = 0xfedc_ba98_7654_3210u64;
    let value = 0x8765_4321u32;
    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        let _layout = WireLayoutGuard::enter(layout);
        for &(len, prefix) in AOS_LENGTH_VECTORS {
            let name = "é".repeat(len / 2) + &"x".repeat(len % 2);
            let field = name.as_bytes();
            let flag = len % 2 != 0;
            let mut expected = if layout == WireLayout::Fixed {
                1u64.to_le_bytes().to_vec()
            } else {
                vec![1]
            };
            expected.push(1); // AoS format version
            expected.extend_from_slice(&id.to_le_bytes());
            if layout == WireLayout::Fixed {
                expected.extend_from_slice(&(len as u64).to_le_bytes());
            } else {
                expected.extend_from_slice(prefix);
            }
            expected.extend_from_slice(field);
            expected.push(u8::from(flag));

            assert_eq!(
                aos::encode_rows_u64_str_bool(&[(id, &name, flag)]),
                expected
            );
            assert_eq!(
                aos::encode_rows_u64_bytes_bool(&[(id, field, flag)]),
                expected
            );
            if len == 127 {
                *expected.last_mut().unwrap() = 0xff; // Every nonzero flag byte decodes to true.
            }
            assert_eq!(
                aos::decode_rows_u64_str_bool(&expected).unwrap(),
                [(id, name.clone(), flag)]
            );
            assert_eq!(
                aos::decode_rows_u64_bytes_bool(&expected).unwrap(),
                [(id, field.to_vec(), flag)]
            );

            expected.pop();
            expected.extend_from_slice(&value.to_le_bytes());
            expected.push(u8::from(flag));
            assert_eq!(
                aos::encode_rows_u64_str_u32_bool(&[(id, &name, value, flag)]),
                expected
            );
            assert_eq!(
                aos::encode_rows_u64_bytes_u32_bool(&[(id, field, value, flag)]),
                expected
            );
            if len == 127 {
                *expected.last_mut().unwrap() = 0x80;
            }
            assert_eq!(
                aos::decode_rows_u64_str_u32_bool(&expected).unwrap(),
                [(id, name.clone(), value, flag)]
            );
            assert_eq!(
                aos::decode_rows_u64_bytes_u32_bool(&expected).unwrap(),
                [(id, field.to_vec(), value, flag)]
            );
        }
    }
}

#[test]
fn aos_string_row_count_crosses_each_prefix_boundary() {
    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        let _layout = WireLayoutGuard::enter(layout);
        for &(count, compact_prefix) in AOS_LENGTH_VECTORS {
            let count_le = (count as u64).to_le_bytes();
            let prefix = if layout == WireLayout::Fixed {
                &count_le[..]
            } else {
                compact_prefix
            };
            let mut header = prefix.to_vec();
            header.push(1); // AoS format version
            let name_prefix = if layout == WireLayout::Fixed { 8 } else { 1 };
            let three = aos::encode_rows_u64_str_bool(&vec![(0, "", true); count]);
            let four = aos::encode_rows_u64_str_u32_bool(&vec![(0, "", u32::MAX, true); count]);
            for (body, row_len) in [
                (three, 8 + name_prefix + 1),
                (four, 8 + name_prefix + 4 + 1),
            ] {
                assert!(body.starts_with(&header));
                assert_eq!(body.len(), header.len() + count * row_len);
            }
        }
    }
}

#[test]
fn aos_string_decoders_report_structural_errors_before_invalid_utf8() {
    fn check(
        body: Vec<u8>,
        decode_text: impl Fn(&[u8]) -> Result<(), Error>,
        decode_bytes: impl Fn(&[u8]) -> Result<(), Error>,
    ) {
        assert!(matches!(decode_text(&body), Err(Error::InvalidUtf8)));
        decode_bytes(&body).expect("arbitrary byte rows are valid");
        let mut trailing = body.clone();
        trailing.push(0xee);
        for malformed in [&body[..body.len() - 1], &body[..body.len() - 4], &trailing] {
            let structure = decode_bytes(malformed).unwrap_err();
            assert!(!matches!(structure, Error::InvalidUtf8));
            assert_eq!(
                decode_text(malformed).unwrap_err().to_string(),
                structure.to_string()
            );
        }
    }

    let bad = [0xff; 16];
    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        let _layout = WireLayoutGuard::enter(layout);
        check(
            aos::encode_rows_u64_bytes_bool(&[(13, &bad, true), (u64::MAX, b"ok", false)]),
            |body| aos::decode_rows_u64_str_bool(body).map(drop),
            |body| aos::decode_rows_u64_bytes_bool(body).map(drop),
        );
        check(
            aos::encode_rows_u64_bytes_u32_bool(&[
                (13, &bad, 77, true),
                (u64::MAX, b"ok", 0, false),
            ]),
            |body| aos::decode_rows_u64_str_u32_bool(body).map(drop),
            |body| aos::decode_rows_u64_bytes_u32_bool(body).map(drop),
        );
    }
}

#[test]
fn aos_views_borrow_mixed_width_fields_across_layouts() {
    use norito::columnar::*;

    let long = "é".repeat(64);
    let rows = [
        (8, "", 0, false),
        (9, "雪", 27, true),
        (u64::MAX, long.as_str(), u32::MAX, false),
    ];
    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        let _layout = WireLayoutGuard::enter(layout);
        let mut body = aos::encode_rows_u64_str_u32_bool(&rows);
        body.push(17); // A view stops at the declared row count.
        let text = view_aos_u64_str_u32_bool(&body).unwrap();
        let bytes = view_aos_u64_bytes_u32_bool(&body).unwrap();
        assert_eq!(text.len(), rows.len());
        assert!(!text.is_empty() && !bytes.is_empty());
        for (i, &(id, name, value, flag)) in rows.iter().enumerate() {
            let field = text.name(i).unwrap();
            assert_eq!(
                (text.id(i), field, text.val(i), text.flag(i)),
                (id, name, value, flag)
            );
            assert_eq!(
                (bytes.id(i), bytes.val(i), bytes.flag(i)),
                (id, value, flag)
            );
            assert!(std::ptr::eq(field.as_bytes(), bytes.data(i)));
            assert!(body.as_ptr_range().contains(&field.as_ptr()));
        }
        assert!(aos::decode_rows_u64_str_u32_bool(&body).is_err());

        let names = [(1, None, true), (2, Some(""), false), (3, Some("雪"), true)];
        let body = aos::encode_rows_u64_optstr_bool(&names);
        let view = view_aos_u64_optstr_bool(&body).unwrap();
        for (i, &(id, name, flag)) in names.iter().enumerate() {
            assert_eq!(
                (view.id(i), view.name(i).unwrap(), view.flag(i)),
                (id, name, flag)
            );
        }
        assert!(
            body.as_ptr_range()
                .contains(&view.name(2).unwrap().unwrap().as_ptr())
        );
    }
}

#[test]
fn aos_optional_integer_view_keeps_zero_distinct_from_absence() {
    use norito::columnar::view_aos_u64_optu32_bool;

    let rows = [
        (1, Some(0), false),
        (2, None, true),
        (3, Some(u32::MAX), true),
    ];
    for layout in [WireLayout::Fixed, WireLayout::Compact, WireLayout::Dense] {
        let _layout = WireLayoutGuard::enter(layout);
        let mut body = aos::encode_rows_u64_optu32_bool(&rows);
        assert_eq!(aos::decode_rows_u64_optu32_bool(&body).unwrap(), rows);
        let (_, start) = aos::read_len_and_ver(&body).unwrap();
        body[start + 8] = 2;
        let view = view_aos_u64_optu32_bool(&body).unwrap();
        assert_eq!(view.len(), rows.len());
        for (i, &row) in rows.iter().enumerate() {
            assert_eq!((view.id(i), view.val(i), view.flag(i)), row);
        }
        assert!(matches!(
            aos::decode_rows_u64_optu32_bool(&body),
            Err(Error::InvalidTag { tag: 2, .. })
        ));
    }
}
