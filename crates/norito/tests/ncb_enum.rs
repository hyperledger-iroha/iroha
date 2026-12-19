//! Tests for NCB enum layout and optional string column utilities.
use norito::columnar as ncb;

/// Compare every projection with the input, preserving row order and duplicates.
pub(super) fn assert_enum_rows(
    view: &ncb::NcbU64EnumBoolView<'_>,
    rows: &[(u64, ncb::EnumBorrow<'_>, bool)],
) {
    use super::ncb::assert_scan;
    use ncb::EnumBorrow;

    assert_eq!(view.len(), rows.len());
    assert_eq!(view.is_empty(), rows.is_empty());
    for (i, (id, payload, flag)) in rows.iter().enumerate() {
        assert_eq!((view.id(i), view.flag(i)), (*id, *flag), "row {i}");
        let tag = match payload {
            EnumBorrow::Name(_) => 0,
            EnumBorrow::Code(_) => 1,
        };
        assert_eq!(view.tag(i), tag, "tag at row {i}");
        assert_eq!(view.payload(i).unwrap(), *payload, "payload at row {i}");
    }

    let names = rows.iter().filter_map(|(_, value, flag)| match value {
        EnumBorrow::Name(name) => Some((*name, *flag)),
        EnumBorrow::Code(_) => None,
    });
    let codes = rows.iter().filter_map(|(_, value, flag)| match value {
        EnumBorrow::Code(code) => Some((*code, *flag)),
        EnumBorrow::Name(_) => None,
    });

    assert_eq!(view.rows().len(), rows.len());
    assert_eq!(view.iter_names_dense().len(), view.names_count());
    assert_eq!(view.iter_codes_dense().len(), view.codes_count());
    assert_scan(|| view.rows().map(|row| row.id()), rows.iter().map(|r| r.0));
    assert_scan(
        || view.iter_names_dense(),
        names.clone().map(|(name, _)| name),
    );
    assert_scan(
        || view.iter_codes_dense(),
        codes.clone().map(|(code, _)| code),
    );

    let ids = rows.iter().filter_map(|(id, _, flag)| flag.then_some(*id));
    let names = names.filter_map(|(name, flag)| flag.then_some(name));
    let codes = codes.filter_map(|(code, flag)| flag.then_some(code));
    assert_scan(|| view.iter_ids_flag_true_fast(), ids.clone());
    assert_scan(|| view.iter_names_flag_true_fast(), names.clone());
    assert_scan(|| view.iter_codes_flag_true_fast(), codes.clone());
    assert_scan(|| view.iter_names_flag_true_indexed(), names.clone());
    assert_scan(|| view.iter_codes_flag_true_indexed(), codes.clone());
    assert!(view.iter_ids_flag_true_fast_rev().eq(ids.rev()));
    assert!(view.iter_names_flag_true_fast_rev().eq(names.rev()));
    assert!(view.iter_codes_flag_true_fast_rev().eq(codes.rev()));
}

/// Collect the flagged payloads in row order without copying names.
pub(super) fn collect_flag_true_payloads<'a>(
    view: &'a ncb::NcbU64EnumBoolView<'_>,
) -> Vec<ncb::EnumBorrow<'a>> {
    view.rows()
        .filter(|row| row.flag())
        .map(|row| row.payload().unwrap())
        .collect()
}

/// Search exact, contiguous payloads, including overlapping matches.
pub(super) fn has_pattern_window(
    seq: &[ncb::EnumBorrow<'_>],
    pattern: &[ncb::EnumBorrow<'_>],
) -> bool {
    !pattern.is_empty() && seq.windows(pattern.len()).any(|window| window == pattern)
}

/// Find a matching name immediately followed by a code in the requested range.
pub(super) fn has_name_code(
    seq: &[ncb::EnumBorrow<'_>],
    accepts: impl Fn(&str) -> bool,
    codes: std::ops::RangeInclusive<u32>,
) -> bool {
    use ncb::EnumBorrow::{Code, Name};
    seq.windows(2).any(
        |pair| matches!(pair, [Name(name), Code(code)] if accepts(name) && codes.contains(code)),
    )
}

/// Compare against the checked-in hex. A missing fixture must fail the test.
pub(super) fn assert_hex_fixture(rel_path: &str, bytes: &[u8]) {
    use std::{fmt::Write as _, path::Path};

    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel_path);
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("cannot read {rel_path}: {err}"));
    let expected = expected.trim();
    assert!(expected.is_ascii(), "non-ASCII hex in {rel_path}");
    assert_eq!(
        expected.len(),
        bytes.len() * 2,
        "fixture length mismatch for {rel_path}"
    );
    let mut actual = String::with_capacity(2);
    for (i, byte) in bytes.iter().enumerate() {
        actual.clear();
        write!(&mut actual, "{byte:02x}").unwrap();
        assert_eq!(
            actual,
            &expected[2 * i..2 * i + 2],
            "fixture mismatch for {rel_path} at byte {i}"
        );
    }
}

#[test]
fn ncb_enum_roundtrip() {
    use ncb::EnumBorrow::{Code, Name};
    let rows = [
        (1, Name("alice"), true),
        (2, Code(42), false),
        (3, Name("carol"), true),
        (4, Code(7), false),
        (5, Name("dave"), true),
    ];
    let bytes = ncb::encode_ncb_u64_enum_bool(
        &rows, /*id-delta*/ false, /*dict*/ false, /*code-delta*/ false,
    );
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    assert_enum_rows(&view, &rows);
}

#[test]
fn ncb_enum_indexed_vs_fast_iter_match() {
    // Build a mixed dataset
    let rows: Vec<(u64, ncb::EnumBorrow<'_>, bool)> = (0..1024u64)
        .map(|i| {
            let en = if i % 3 == 0 {
                ncb::EnumBorrow::Name("alice")
            } else if i % 3 == 1 {
                ncb::EnumBorrow::Name("bob")
            } else {
                ncb::EnumBorrow::Code((i % 100) as u32)
            };
            let flag = i % 5 == 0 || i % 7 == 0;
            (i * 10 + 1, en, flag)
        })
        .collect();
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, false, false, false);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    assert_enum_rows(&view, &rows);
}

#[test]
fn ncb_enum_codes_indexed_vs_fast_iter_match() {
    let rows: Vec<(u64, ncb::EnumBorrow<'_>, bool)> = (0..2048u64)
        .map(|i| {
            let en = if i % 2 == 0 {
                ncb::EnumBorrow::Code((i % 100) as u32)
            } else {
                ncb::EnumBorrow::Name(if i % 3 == 0 { "alice" } else { "bob" })
            };
            let flag = i % 3 == 0 || i % 11 == 0;
            (i * 5 + 7, en, flag)
        })
        .collect();
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, false, false, false);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    assert_enum_rows(&view, &rows);
}

#[test]
fn ncb_enum_delta_ids() {
    let mut rows = Vec::new();
    for i in 0..32u64 {
        rows.push((
            i * 10,
            if i % 2 == 0 {
                ncb::EnumBorrow::Name("x")
            } else {
                ncb::EnumBorrow::Code(i as u32)
            },
            i % 3 == 0,
        ));
    }
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, false, false);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).unwrap();
    assert_enum_rows(&view, &rows);
}

#[test]
fn ncb_enum_codes_delta() {
    let mut rows = Vec::new();
    for i in 0..50u64 {
        let payload = if i % 3 == 0 {
            ncb::EnumBorrow::Code((i * 2) as u32)
        } else {
            ncb::EnumBorrow::Name("zz")
        };
        rows.push((i * 5, payload, i % 2 == 0));
    }
    let bytes = ncb::encode_ncb_u64_enum_bool(
        &rows, /*id-delta*/ false, /*dict*/ false, /*code-delta*/ true,
    );
    let view = ncb::view_ncb_u64_enum_bool(&bytes).unwrap();
    assert_enum_rows(&view, &rows);
}

#[test]
fn ncb_enum_dict_names() {
    // Build repeated names to exercise dictionary
    let mut rows = Vec::new();
    let names = ["alice", "bob", "alice", "carol", "bob", "alice"];
    for (i, name) in names.iter().enumerate() {
        let payload = if i % 2 == 0 {
            ncb::EnumBorrow::Name(name)
        } else {
            ncb::EnumBorrow::Code((i * 3) as u32)
        };
        rows.push(((i as u64) * 7, payload, i % 2 == 0));
    }
    let bytes = ncb::encode_ncb_u64_enum_bool(
        &rows, /*id-delta*/ false, /*dict*/ true, /*code-delta*/ false,
    );
    let view = ncb::view_ncb_u64_enum_bool(&bytes).unwrap();
    assert_enum_rows(&view, &rows);
}

#[test]
fn ncb_enum_dict_codes_out_of_range_rejected() {
    let rows = vec![
        (1u64, ncb::EnumBorrow::Name("alpha"), true),
        (2u64, ncb::EnumBorrow::Name("beta"), false),
    ];
    let mut bytes = ncb::encode_ncb_u64_enum_bool(
        &rows, /*id-delta*/ false, /*dict*/ true, /*code-delta*/ false,
    );
    let n = u32::from_le_bytes(bytes[0..4].try_into().unwrap()) as usize;
    assert_eq!(n, rows.len());
    // Fixed IDs begin at byte 8. The dictionary follows the tag bytes.
    let dict_start = (8 + 8 * n + n).next_multiple_of(4);
    let dict_len =
        u32::from_le_bytes(bytes[dict_start..dict_start + 4].try_into().unwrap()) as usize;
    let blob = dict_start + 4 + 4 * (dict_len + 1);
    let len = u32::from_le_bytes(bytes[blob - 4..blob].try_into().unwrap()) as usize;
    let off = (blob + len).next_multiple_of(4);
    bytes[off..off + 4].copy_from_slice(&(dict_len as u32).to_le_bytes());
    let res = ncb::view_ncb_u64_enum_bool(&bytes);
    assert!(res.is_err());
}

#[test]
fn ncb_enum_dict_names_codes_delta() {
    // Mix Name(Code by dict) and Code(u32) with code delta enabled
    let mut rows = Vec::new();
    for i in 0..40u32 {
        let payload = if i % 3 == 0 {
            ncb::EnumBorrow::Name("alpha")
        } else {
            ncb::EnumBorrow::Code(i * 7)
        };
        rows.push(((i as u64) * 9, payload, i % 2 == 0));
    }
    let bytes = ncb::encode_ncb_u64_enum_bool(
        &rows, /*id-delta*/ false, /*dict*/ true, /*code-delta*/ true,
    );
    let view = ncb::view_ncb_u64_enum_bool(&bytes).unwrap();
    assert_enum_rows(&view, &rows);
}

#[test]
fn ncb_enum_dense_iters_match() {
    // Mixed dataset
    let mut rows = Vec::new();
    for i in 0..30u32 {
        let payload = match i % 4 {
            0 | 1 => ncb::EnumBorrow::Name("x"),
            2 => ncb::EnumBorrow::Name("yy"),
            _ => ncb::EnumBorrow::Code(i),
        };
        rows.push(((i as u64) * 3, payload, i % 2 == 0));
    }
    for compressed in [false, true] {
        let bytes = ncb::encode_ncb_u64_enum_bool(&rows, false, compressed, compressed);
        let view = ncb::view_ncb_u64_enum_bool(&bytes).unwrap();
        assert_enum_rows(&view, &rows);
    }
}

#[test]
fn opt_str_column_basic() {
    let data = vec![Some("a"), None, Some("bb"), Some("ccc"), None];
    let (bytes, present) = ncb::encode_opt_str_column(&data);
    assert_eq!(present, 3);
    let view = ncb::view_opt_str_column(&bytes, data.len()).expect("view");
    assert_eq!(view.len(), data.len());
    for (i, expected) in data.into_iter().enumerate() {
        assert_eq!(view.get(i).unwrap(), expected);
    }
}

#[test]
fn opt_str_column_rejects_non_monotonic_offsets() {
    let data = vec![Some("a"), Some("bb"), Some("ccc")];
    let (mut bytes, present) = ncb::encode_opt_str_column(&data);
    let n_rows = data.len();
    let offs_start = n_rows.div_ceil(8).next_multiple_of(4);
    let offs_len = 4 * (present + 1);
    assert!(offs_start + offs_len <= bytes.len());
    let off2 = u32::from_le_bytes(bytes[offs_start + 8..offs_start + 12].try_into().unwrap());
    let bad = off2.saturating_add(1);
    bytes[offs_start + 4..offs_start + 8].copy_from_slice(&bad.to_le_bytes());
    let res = ncb::view_opt_str_column(&bytes, n_rows);
    assert!(res.is_err());
}

#[test]
fn opt_u32_column_basic() {
    let data = vec![Some(1u32), None, Some(2u32), None, Some(3u32), Some(4u32)];
    let (bytes, present) = ncb::encode_opt_u32_column(&data);
    assert_eq!(present, 4);
    let view = ncb::view_opt_u32_column(&bytes, data.len()).expect("view");
    for (i, expected) in data.into_iter().enumerate() {
        assert_eq!(view.get(i), expected);
    }
}
