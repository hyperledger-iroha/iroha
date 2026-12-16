//! NCB enum projections, repeated values and golden wire fixtures.

use super::ncb_enum::{assert_enum_rows, assert_hex_fixture};
use norito::columnar::{self as ncb, EnumBorrow, RowEnumOwned};

#[test]
fn offsets_id_code_delta_iter_samples() {
    // id-delta ON, code-delta ON, offsets-based names (no dict)
    let rows: Vec<(u64, EnumBorrow<'_>, bool)> = vec![
        (100, EnumBorrow::Name("p"), true),
        (101, EnumBorrow::Code(7), false),
        (103, EnumBorrow::Code(9), true), // flag true code
        (104, EnumBorrow::Name("q"), true),
        (110, EnumBorrow::Code(9), false),
        (111, EnumBorrow::Name("r"), true),
    ];
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, false, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    assert_enum_rows(&view, &rows);
}

#[test]
fn dict_id_code_delta_iter_samples() {
    // id-delta ON, dict ON, code-delta ON
    let rows: Vec<(u64, EnumBorrow<'_>, bool)> = vec![
        (1, EnumBorrow::Name("aa"), true),
        (3, EnumBorrow::Name("bb"), false),
        (4, EnumBorrow::Code(10), true),
        (10, EnumBorrow::Name("aa"), true),
        (11, EnumBorrow::Code(12), false),
        (20, EnumBorrow::Name("cc"), true),
    ];
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, true, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    assert_enum_rows(&view, &rows);
}

#[test]
fn offsets_repeating_names_zero_delta_codes() {
    let rows: Vec<(u64, EnumBorrow<'_>, bool)> = vec![
        (100, EnumBorrow::Name("xx"), true),
        (101, EnumBorrow::Code(200), true),
        (102, EnumBorrow::Code(200), false),
        (103, EnumBorrow::Name("xx"), true),
        (104, EnumBorrow::Code(200), true),
        (105, EnumBorrow::Code(200), true),
        (106, EnumBorrow::Name("xx"), false),
        (107, EnumBorrow::Code(201), true),
        (108, EnumBorrow::Code(201), false),
        (109, EnumBorrow::Name("xx"), true),
    ];
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, false, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    assert_enum_rows(&view, &rows);
    assert!(view.iter_names_flag_true_fast().eq(["xx", "xx", "xx"]));
    assert!(view.iter_codes_flag_true_fast().eq([200, 200, 200, 201]));
    assert!(
        view.iter_codes_flag_true_fast()
            .skip(1)
            .take(2)
            .eq([200, 200])
    );
}

#[test]
fn dict_repeating_names_zero_delta_codes() {
    let rows: Vec<(u64, EnumBorrow<'_>, bool)> = vec![
        (1, EnumBorrow::Name("aa"), true),
        (2, EnumBorrow::Code(50), true),
        (3, EnumBorrow::Code(50), true),
        (4, EnumBorrow::Name("bb"), false),
        (5, EnumBorrow::Code(50), true),
        (6, EnumBorrow::Name("aa"), true),
        (7, EnumBorrow::Code(51), false),
        (8, EnumBorrow::Code(51), true),
        (9, EnumBorrow::Name("bb"), true),
    ];
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, true, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    assert_enum_rows(&view, &rows);
    assert!(view.iter_names_flag_true_fast().take(2).eq(["aa", "aa"]));
    assert_eq!(view.iter_codes_flag_true_fast().nth(2), Some(50));
}

fn offsets_long_repeats() -> Vec<(u64, EnumBorrow<'static>, bool)> {
    let mut rows: Vec<(u64, EnumBorrow<'_>, bool)> = Vec::new();
    for i in 0..30u64 {
        let id = 100 + i;
        let flag = i % 3 != 1;
        if i % 7 == 0 || i % 7 == 3 {
            let name = if i % 14 < 7 { "aa" } else { "bb" };
            rows.push((id, EnumBorrow::Name(name), flag));
        } else if i < 18 {
            rows.push((id, EnumBorrow::Code(300), flag));
        } else {
            rows.push((id, EnumBorrow::Code(301), flag));
        }
    }
    rows
}

#[test]
fn offsets_long_repeats_zero_delta_codes() {
    let rows = offsets_long_repeats();
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, false, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    assert_enum_rows(&view, &rows);
    let codes: Vec<_> = view.iter_codes_flag_true_fast().collect();
    assert!(codes.windows(3).any(|window| window == [300; 3]));
    assert!(codes.windows(2).any(|window| window == [301; 2]));
}

#[test]
fn offsets_long_repeats_fixture() {
    let bytes = ncb::encode_ncb_u64_enum_bool(&offsets_long_repeats(), true, false, true);
    assert_hex_fixture(
        "tests/data/enum_offsets_long_repeats_zero_delta_codes.hex",
        &bytes,
    );
}

fn dict_long_repeats() -> Vec<(u64, EnumBorrow<'static>, bool)> {
    let mut rows: Vec<(u64, EnumBorrow<'_>, bool)> = Vec::new();
    for i in 0..28u64 {
        let id = 1 + i;
        let flag = i % 4 != 2;
        if i % 6 == 0 || i % 6 == 4 {
            let name = if i % 12 < 6 { "aa" } else { "cc" };
            rows.push((id, EnumBorrow::Name(name), flag));
        } else if i < 16 {
            rows.push((id, EnumBorrow::Code(50), flag));
        } else {
            rows.push((id, EnumBorrow::Code(51), flag));
        }
    }
    rows
}

#[test]
fn dict_long_repeats_zero_delta_codes() {
    let rows = dict_long_repeats();
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, true, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    assert_enum_rows(&view, &rows);
    let codes: Vec<_> = view.iter_codes_flag_true_fast().collect();
    assert!(codes.windows(3).any(|window| window == [50; 3]));
    assert!(codes.windows(2).any(|window| window == [51; 2]));
}

#[test]
fn dict_long_repeats_fixture() {
    let bytes = ncb::encode_ncb_u64_enum_bool(&dict_long_repeats(), true, true, true);
    assert_hex_fixture(
        "tests/data/enum_dict_long_repeats_zero_delta_codes.hex",
        &bytes,
    );
}

fn collect_flag_true_payloads(view: &ncb::NcbU64EnumBoolView<'_>) -> Vec<RowEnumOwned> {
    view.rows()
        .filter(|row| row.flag())
        .map(|row| match row.payload().unwrap() {
            ncb::ColEnumRef::Name(name) => RowEnumOwned::Name(name.to_owned()),
            ncb::ColEnumRef::Code(code) => RowEnumOwned::Code(code),
        })
        .collect()
}

fn has_alternating_name_code(
    seq: &[RowEnumOwned],
    expected_name: &str,
    expected_code: u32,
    min_pairs: usize,
) -> bool {
    if min_pairs == 0 {
        return true;
    }
    seq.windows(min_pairs * 2).any(|window| {
        let (pairs, _) = window.as_chunks::<2>();
        pairs.iter().all(|pair| {
            matches!(pair, [RowEnumOwned::Name(name), RowEnumOwned::Code(code)]
                if name == expected_name && *code == expected_code)
        })
    })
}

fn has_pattern_window(seq: &[RowEnumOwned], pattern: &[RowEnumOwned]) -> bool {
    !pattern.is_empty() && seq.windows(pattern.len()).any(|window| window == pattern)
}

// Predicate-based pattern matching
#[derive(Debug, Clone)]
enum Pred {
    NameEq(String),
    NameAny,
    CodeEq(u32),
    CodeGe(u32),
    NameMatches(fn(&str) -> bool),
    CodeIn(core::ops::RangeInclusive<u32>),
}
fn has_pattern_window_pred(seq: &[RowEnumOwned], pattern: &[Pred]) -> bool {
    !pattern.is_empty()
        && seq.windows(pattern.len()).any(|window| {
            window
                .iter()
                .zip(pattern)
                .all(|(value, predicate)| match (value, predicate) {
                    (RowEnumOwned::Name(a), Pred::NameEq(b)) => a == b,
                    (RowEnumOwned::Name(_), Pred::NameAny) => true,
                    (RowEnumOwned::Name(a), Pred::NameMatches(predicate)) => predicate(a),
                    (RowEnumOwned::Code(a), Pred::CodeEq(b)) => a == b,
                    (RowEnumOwned::Code(a), Pred::CodeGe(b)) => a >= b,
                    (RowEnumOwned::Code(a), Pred::CodeIn(r)) => r.contains(a),
                    _ => false,
                })
        })
}

#[test]
fn pattern_windows_handle_empty_and_shifted_matches() {
    let seq = [
        RowEnumOwned::Code(8),
        RowEnumOwned::Name("aa".into()),
        RowEnumOwned::Code(3),
    ];
    assert!(has_alternating_name_code(&[], "aa", 3, 0));
    assert!(has_alternating_name_code(&seq, "aa", 3, 1));
    assert!(!has_alternating_name_code(&seq, "aa", 3, 2));
    assert!(!has_pattern_window(&seq, &[]));
    assert!(has_pattern_window(&seq, &seq[1..]));
    assert!(!has_pattern_window(&seq[1..], &seq));
    assert!(!has_pattern_window_pred(&seq, &[]));
    assert!(has_pattern_window_pred(&seq, &[Pred::NameAny, p_code(3)]));
    assert!(!has_pattern_window_pred(&seq, &[Pred::NameAny, p_code(8)]));
}

// Small builder helpers (function-based DSL)
fn p_name(s: &str) -> Pred {
    Pred::NameEq(s.to_string())
}
fn p_name_matches(predicate: fn(&str) -> bool) -> Pred {
    Pred::NameMatches(predicate)
}
fn p_code(v: u32) -> Pred {
    Pred::CodeEq(v)
}
fn p_code_ge(v: u32) -> Pred {
    Pred::CodeGe(v)
}
fn p_code_in(start: u32, end: u32) -> Pred {
    Pred::CodeIn(start..=end)
}
#[test]
fn name_prefix_predicates_preserve_boundaries() {
    for (predicate, prefix) in [
        (p_name_matches(|name| name.starts_with('a')), "a"),
        (p_name_matches(|name| name.starts_with("koto")), "koto"),
        (p_name_matches(|name| name.starts_with("kot")), "kot"),
        (p_name_matches(|name| name.starts_with('c')), "c"),
        (p_name_matches(|name| name.starts_with('e')), "e"),
    ] {
        let pattern = [predicate, p_code_in(53, 54)];
        for suffix in ["", "suffix", "é", "\n", "\r\nmore", "\0"] {
            let name = format!("{prefix}{suffix}");
            let seq = [RowEnumOwned::Name(name.clone()), RowEnumOwned::Code(53)];
            assert!(has_pattern_window_pred(&seq, &pattern), "{name:?}");
            assert!(!has_pattern_window_pred(&seq[..1], &pattern));
        }
        for name in [
            String::new(),
            prefix[..prefix.len() - 1].to_owned(),
            format!("x{prefix}"),
            format!("é{prefix}"),
            format!("\n{prefix}"),
            format!("\0{prefix}"),
            prefix.to_uppercase(),
        ] {
            let seq = [RowEnumOwned::Name(name.clone()), RowEnumOwned::Code(53)];
            assert!(!has_pattern_window_pred(&seq, &pattern), "{name:?}");
        }
        assert!(!has_pattern_window_pred(
            &[RowEnumOwned::Code(53), RowEnumOwned::Code(54)],
            &pattern,
        ));
    }
}
#[test]
fn name_alternative_prefix_predicate_preserves_both_branches() {
    let pattern = [
        p_name_matches(|name| name.starts_with("kokro") || name.starts_with("kokoro")),
        p_code_ge(74),
    ];
    for (name, expected) in [
        ("kokro", true),
        ("kokoro", true),
        ("kokro\nmore", true),
        ("kokoro\r\nmore", true),
        ("kokro\0é", true),
        ("kokoroé", true),
        ("", false),
        ("kokr", false),
        ("kokor", false),
        ("koro", false),
        ("kokooro", false),
        ("xkokro", false),
        ("ékokoro", false),
        ("\nkokro", false),
        ("\0kokoro", false),
    ] {
        let seq = [RowEnumOwned::Name(name.to_owned()), RowEnumOwned::Code(74)];
        assert_eq!(
            has_pattern_window_pred(&seq, &pattern),
            expected,
            "{name:?}"
        );
        assert!(!has_pattern_window_pred(&seq[..1], &pattern));
    }
}

#[test]
fn offsets_alternating_pattern_regex_like() {
    // Build a pure alternating pattern: [Name("aa"), Code(300)] * 8 with all flags true.
    let mut rows: Vec<(u64, EnumBorrow<'_>, bool)> = Vec::new();
    for i in 0..16u64 {
        let id = 10 + i;
        if i % 2 == 0 {
            rows.push((id, EnumBorrow::Name("aa"), true));
        } else {
            rows.push((id, EnumBorrow::Code(300), true));
        }
    }
    // Turn on id+code deltas (names are offsets-based; no dict)
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, false, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    let seq = collect_flag_true_payloads(&view);
    assert!(has_alternating_name_code(&seq, "aa", 300, 6)); // at least 6 pairs
}
#[test]
fn dict_alternating_pattern_regex_like() {
    // Alternating with dict ON: [Name("zz"), Code(77)] * 5 over id-delta, code-delta, dict.
    let mut rows: Vec<(u64, EnumBorrow<'_>, bool)> = Vec::new();
    for i in 0..10u64 {
        let id = 1 + i;
        if i % 2 == 0 {
            rows.push((id, EnumBorrow::Name("zz"), true));
        } else {
            rows.push((id, EnumBorrow::Code(77), true));
        }
    }
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, true, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    let seq = collect_flag_true_payloads(&view);
    assert!(has_alternating_name_code(&seq, "zz", 77, 4));
}
#[test]
fn offsets_complex_window_pattern() {
    // Construct a sequence containing the window [Name("aa"), Code(300), Code(300), Name("bb")]
    let rows: Vec<(u64, EnumBorrow<'_>, bool)> = vec![
        (10, EnumBorrow::Code(299), false),
        (11, EnumBorrow::Name("aa"), true),
        (12, EnumBorrow::Code(300), true),
        (13, EnumBorrow::Code(300), true),
        (14, EnumBorrow::Name("bb"), true),
        (15, EnumBorrow::Code(301), false),
    ];
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, false, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    let seq = collect_flag_true_payloads(&view);
    let pat = [
        RowEnumOwned::Name("aa".to_string()),
        RowEnumOwned::Code(300),
        RowEnumOwned::Code(300),
        RowEnumOwned::Name("bb".to_string()),
    ];
    assert!(
        has_pattern_window(&seq, &pat),
        "sequence {seq:?} missing pattern"
    );
}
#[test]
fn offsets_nested_window_fixture() {
    let rows: Vec<(u64, EnumBorrow<'_>, bool)> = vec![
        (10, EnumBorrow::Code(299), false),
        (11, EnumBorrow::Name("aa"), true),
        (12, EnumBorrow::Code(300), true),
        (13, EnumBorrow::Code(300), true),
        (14, EnumBorrow::Name("bb"), true),
        (15, EnumBorrow::Code(300), true),
        (16, EnumBorrow::Code(301), false),
    ];
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, false, true);
    use std::path::Path;
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/enum_offsets_nested_window.hex");
    let hex = std::fs::read_to_string(&path).expect("read fixture");
    let hex = hex.trim();
    let r#gen = {
        let mut s = String::with_capacity(bytes.len() * 2);
        for b in &bytes {
            use core::fmt::Write as _;
            let _ = write!(&mut s, "{b:02x}");
        }
        s
    };
    assert_eq!(r#gen, hex, "offsets nested window fixture mismatch");
}
#[test]
fn dict_complex_window_pattern() {
    // With dict ON, include window [Name("aa"), Code(50), Code(50), Name("bb")]
    let rows: Vec<(u64, EnumBorrow<'_>, bool)> = vec![
        (1, EnumBorrow::Name("aa"), true),
        (2, EnumBorrow::Code(50), true),
        (3, EnumBorrow::Code(50), true),
        (4, EnumBorrow::Name("bb"), true),
        (5, EnumBorrow::Code(51), false),
    ];
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, true, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    let seq = collect_flag_true_payloads(&view);
    let pat = [
        RowEnumOwned::Name("aa".to_string()),
        RowEnumOwned::Code(50),
        RowEnumOwned::Code(50),
        RowEnumOwned::Name("bb".to_string()),
    ];
    assert!(
        has_pattern_window(&seq, &pat),
        "sequence {seq:?} missing pattern"
    );
}
#[test]
fn offsets_predicate_pattern_window() {
    // Create sequence where a predicate pattern exists: Name("aa"), Code(>=300), Name(any)
    let rows: Vec<(u64, EnumBorrow<'_>, bool)> = vec![
        (10, EnumBorrow::Name("cc"), false),
        (11, EnumBorrow::Name("aa"), true),
        (12, EnumBorrow::Code(305), true),
        (13, EnumBorrow::Name("dd"), true),
    ];
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, false, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    let seq = collect_flag_true_payloads(&view);
    let pat = [
        Pred::NameEq("aa".to_string()),
        Pred::CodeGe(300),
        Pred::NameAny,
    ];
    assert!(
        has_pattern_window_pred(&seq, &pat),
        "sequence {seq:?} missing pred pattern"
    );
}
fn mixed_nested_rows() -> [(u64, EnumBorrow<'static>, bool); 9] {
    [
        (1, EnumBorrow::Name("aa"), true),
        (2, EnumBorrow::Code(50), true),
        (3, EnumBorrow::Code(51), true),
        (4, EnumBorrow::Name("bb"), true),
        (5, EnumBorrow::Name("alpha"), true),
        (6, EnumBorrow::Code(53), true),
        (7, EnumBorrow::Name("zz"), false),
        (8, EnumBorrow::Code(54), true),
        (9, EnumBorrow::Name("abacus"), true),
    ]
}

#[test]
fn dict_mixed_nested_windows_pattern_dsl() {
    // Mixed windows with dict-coded names and changing codes.
    // Sequence contains: [Name("aa"), Code(50), Code(51), Name("bb")] and
    // a later window matching [Name starting with "a", Code in 53..=54].
    let rows = mixed_nested_rows();
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, true, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    let seq = collect_flag_true_payloads(&view);
    // Check for the complex nested window using the DSL
    let pat1 = vec![p_name("aa"), p_code(50), p_code(51), p_name("bb")];
    assert!(
        has_pattern_window_pred(&seq, &pat1),
        "missing pat1 in {seq:?}"
    );
    // Prefix + range-based match
    let pat2 = vec![
        p_name_matches(|name| name.starts_with('a')),
        p_code_in(53, 54),
    ];
    assert!(
        has_pattern_window_pred(&seq, &pat2),
        "missing pat2 in {seq:?}"
    );
}
#[test]
fn dict_mixed_nested_windows_fixture() {
    // Same sequence as above; keep fixture stable for any codec/layout drift checks.
    let rows = mixed_nested_rows();
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, true, true);
    assert_hex_fixture("tests/data/enum_dict_mixed_nested_windows.hex", &bytes);
}
#[test]
fn dict_mixed_overlapping_windows_pattern_dsl_and_fixture() {
    // Overlapping windows with dict-coded names and code deltas.
    // Windows present:
    //  - [Name("ko"), Code(60), Name("ko")]
    //  - [Code in 60..=61, Name starting with "koto"]
    let rows: Vec<(u64, EnumBorrow<'_>, bool)> = vec![
        (1, EnumBorrow::Name("ko"), true),
        (2, EnumBorrow::Code(60), true),
        (3, EnumBorrow::Name("ko"), true),
        (4, EnumBorrow::Code(60), true),
        (5, EnumBorrow::Code(61), true),
        (6, EnumBorrow::Name("kotodama"), true),
    ];
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, true, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    let seq = collect_flag_true_payloads(&view);
    let pat1 = vec![p_name("ko"), p_code(60), p_name("ko")];
    assert!(
        has_pattern_window_pred(&seq, &pat1),
        "missing pat1 in {seq:?}"
    );
    let pat2 = vec![
        p_code_in(60, 61),
        p_name_matches(|name| name.starts_with("koto")),
    ];
    assert!(
        has_pattern_window_pred(&seq, &pat2),
        "missing pat2 in {seq:?}"
    );
    assert_hex_fixture("tests/data/enum_dict_mixed_overlapping_windows.hex", &bytes);
}
#[test]
fn offsets_mixed_nested_windows_pattern_dsl() {
    // Offsets-based names (no dict) variant of mixed nested windows.
    let rows = mixed_nested_rows();
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, false, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    let seq = collect_flag_true_payloads(&view);
    let pat1 = vec![p_name("aa"), p_code(50), p_code(51), p_name("bb")];
    assert!(
        has_pattern_window_pred(&seq, &pat1),
        "missing pat1 in {seq:?}"
    );
    let pat2 = vec![
        p_name_matches(|name| name.starts_with('a')),
        p_code_in(53, 54),
    ];
    assert!(
        has_pattern_window_pred(&seq, &pat2),
        "missing pat2 in {seq:?}"
    );
}
#[test]
fn offsets_mixed_nested_windows_fixture() {
    // Fixture for offsets-based mixed nested windows.
    let rows = mixed_nested_rows();
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, false, true);
    assert_hex_fixture("tests/data/enum_offsets_mixed_nested_windows.hex", &bytes);
}
#[test]
fn offsets_mixed_overlapping_windows_pattern_dsl_and_fixture() {
    // Offsets-based names (no dict) overlapping windows variant.
    let rows: Vec<(u64, EnumBorrow<'_>, bool)> = vec![
        (1, EnumBorrow::Name("ko"), true),
        (2, EnumBorrow::Code(60), true),
        (3, EnumBorrow::Name("ko"), true),
        (4, EnumBorrow::Code(60), true),
        (5, EnumBorrow::Code(61), true),
        (6, EnumBorrow::Name("kotodama"), true),
    ];
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, false, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    let seq = collect_flag_true_payloads(&view);
    let pat1 = vec![p_name("ko"), p_code(60), p_name("ko")];
    assert!(
        has_pattern_window_pred(&seq, &pat1),
        "missing pat1 in {seq:?}"
    );
    let pat2 = vec![
        p_code_in(60, 61),
        p_name_matches(|name| name.starts_with("koto")),
    ];
    assert!(
        has_pattern_window_pred(&seq, &pat2),
        "missing pat2 in {seq:?}"
    );
    assert_hex_fixture(
        "tests/data/enum_offsets_mixed_overlapping_windows.hex",
        &bytes,
    );
}
#[test]
fn dict_long_nested_windows_a_pattern_and_fixture() {
    // Longer nested windows with dict-coded names and varied code deltas (non-decreasing).
    let rows: Vec<(u64, EnumBorrow<'_>, bool)> = vec![
        (1, EnumBorrow::Name("aa"), true),
        (2, EnumBorrow::Code(60), true),
        (3, EnumBorrow::Code(60), true),
        (4, EnumBorrow::Name("bb"), true),
        (5, EnumBorrow::Code(61), false),
        (6, EnumBorrow::Name("cc"), true),
        (7, EnumBorrow::Code(61), true),
        (8, EnumBorrow::Name("dd"), true),
        (9, EnumBorrow::Code(63), true),
        (10, EnumBorrow::Name("aa"), true),
        (11, EnumBorrow::Code(62), true),
        (12, EnumBorrow::Code(62), true),
        (13, EnumBorrow::Name("cc"), true),
        (14, EnumBorrow::Code(63), true),
        (15, EnumBorrow::Code(63), true),
        (16, EnumBorrow::Name("ee"), true),
        (17, EnumBorrow::Code(64), false),
        (18, EnumBorrow::Name("bb"), true),
        (19, EnumBorrow::Code(65), true),
        (20, EnumBorrow::Name("aa"), true),
    ];
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, true, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    let seq = collect_flag_true_payloads(&view);
    // Windows to assert
    let p1 = vec![p_name("aa"), p_code(60), p_code(60), p_name("bb")];
    assert!(has_pattern_window_pred(&seq, &p1));
    let p2 = vec![
        p_name_matches(|name| name.starts_with('c')),
        p_code_in(61, 62),
    ];
    assert!(has_pattern_window_pred(&seq, &p2));
    let p3 = vec![
        p_name("aa"),
        p_code_in(62, 63),
        p_code_in(62, 63),
        p_name_matches(|name| name.starts_with('c')),
    ];
    assert!(has_pattern_window_pred(&seq, &p3));
    let p4 = vec![
        p_code_in(63, 65),
        p_name_matches(|name| name.starts_with('e')),
    ];
    assert!(has_pattern_window_pred(&seq, &p4));
    assert_hex_fixture("tests/data/enum_dict_long_nested_windows_a.hex", &bytes);
}
#[test]
fn dict_long_nested_windows_b_overlaps_and_fixture() {
    // Even longer pattern-rich sequence with overlapping windows.
    let rows: Vec<(u64, EnumBorrow<'_>, bool)> = vec![
        (1, EnumBorrow::Name("ko"), true),
        (2, EnumBorrow::Code(70), true),
        (3, EnumBorrow::Code(70), true),
        (4, EnumBorrow::Name("ko"), true),
        (5, EnumBorrow::Name("koto"), true),
        (6, EnumBorrow::Code(71), true),
        (7, EnumBorrow::Name("koto2"), true),
        (8, EnumBorrow::Code(71), true),
        (9, EnumBorrow::Code(72), true),
        (10, EnumBorrow::Name("kot"), true),
        (11, EnumBorrow::Code(72), true),
        (12, EnumBorrow::Code(73), true),
        (13, EnumBorrow::Name("koto"), true),
        (14, EnumBorrow::Code(73), true),
        (15, EnumBorrow::Name("koto3"), false),
        (16, EnumBorrow::Name("kokoro"), true),
        (17, EnumBorrow::Code(74), true),
        (18, EnumBorrow::Name("koto"), true),
    ];
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, true, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    let seq = collect_flag_true_payloads(&view);
    // Overlapping windows
    let w1 = vec![p_name("ko"), p_code(70), p_code(70), p_name("ko")];
    assert!(has_pattern_window_pred(&seq, &w1));
    let w2 = vec![
        p_name_matches(|name| name.starts_with("koto")),
        p_code_in(71, 73),
        p_name_matches(|name| name.starts_with("kot")),
    ];
    assert!(has_pattern_window_pred(&seq, &w2));
    let w3 = vec![
        p_code_in(72, 73),
        p_name_matches(|name| name.starts_with("koto")),
    ];
    assert!(has_pattern_window_pred(&seq, &w3));
    let w4 = vec![
        p_name_matches(|name| name.starts_with("kokro") || name.starts_with("kokoro")),
        p_code_ge(74),
    ];
    assert!(has_pattern_window_pred(&seq, &w4));
    assert_hex_fixture("tests/data/enum_dict_long_nested_windows_b.hex", &bytes);
}
#[test]
fn offsets_long_nested_windows_a_pattern_and_fixture() {
    // Offsets-based names (no dict) variant of the long nested windows sequence.
    let rows: Vec<(u64, EnumBorrow<'_>, bool)> = vec![
        (1, EnumBorrow::Name("aa"), true),
        (2, EnumBorrow::Code(60), true),
        (3, EnumBorrow::Code(60), true),
        (4, EnumBorrow::Name("bb"), true),
        (5, EnumBorrow::Code(61), false),
        (6, EnumBorrow::Name("cc"), true),
        (7, EnumBorrow::Code(61), true),
        (8, EnumBorrow::Name("dd"), true),
        (9, EnumBorrow::Code(63), true),
        (10, EnumBorrow::Name("aa"), true),
        (11, EnumBorrow::Code(62), true),
        (12, EnumBorrow::Code(62), true),
        (13, EnumBorrow::Name("cc"), true),
        (14, EnumBorrow::Code(63), true),
        (15, EnumBorrow::Code(63), true),
        (16, EnumBorrow::Name("ee"), true),
        (17, EnumBorrow::Code(64), false),
        (18, EnumBorrow::Name("bb"), true),
        (19, EnumBorrow::Code(65), true),
        (20, EnumBorrow::Name("aa"), true),
    ];
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, false, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    let seq = collect_flag_true_payloads(&view);
    let p1 = vec![p_name("aa"), p_code(60), p_code(60), p_name("bb")];
    assert!(has_pattern_window_pred(&seq, &p1));
    let p2 = vec![
        p_name_matches(|name| name.starts_with('c')),
        p_code_in(61, 62),
    ];
    assert!(has_pattern_window_pred(&seq, &p2));
    let p3 = vec![
        p_name("aa"),
        p_code_in(62, 63),
        p_code_in(62, 63),
        p_name_matches(|name| name.starts_with('c')),
    ];
    assert!(has_pattern_window_pred(&seq, &p3));
    let p4 = vec![
        p_code_in(63, 65),
        p_name_matches(|name| name.starts_with('e')),
    ];
    assert!(has_pattern_window_pred(&seq, &p4));
    assert_hex_fixture("tests/data/enum_offsets_long_nested_windows_a.hex", &bytes);
}
#[test]
fn offsets_long_nested_windows_b_overlaps_and_fixture() {
    // Offsets-based names (no dict) variant of the overlapping windows sequence.
    let rows: Vec<(u64, EnumBorrow<'_>, bool)> = vec![
        (1, EnumBorrow::Name("ko"), true),
        (2, EnumBorrow::Code(70), true),
        (3, EnumBorrow::Code(70), true),
        (4, EnumBorrow::Name("ko"), true),
        (5, EnumBorrow::Name("koto"), true),
        (6, EnumBorrow::Code(71), true),
        (7, EnumBorrow::Name("koto2"), true),
        (8, EnumBorrow::Code(71), true),
        (9, EnumBorrow::Code(72), true),
        (10, EnumBorrow::Name("kot"), true),
        (11, EnumBorrow::Code(72), true),
        (12, EnumBorrow::Code(73), true),
        (13, EnumBorrow::Name("koto"), true),
        (14, EnumBorrow::Code(73), true),
        (15, EnumBorrow::Name("koto3"), false),
        (16, EnumBorrow::Name("kokoro"), true),
        (17, EnumBorrow::Code(74), true),
        (18, EnumBorrow::Name("koto"), true),
    ];
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, false, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    let seq = collect_flag_true_payloads(&view);
    let w1 = vec![p_name("ko"), p_code(70), p_code(70), p_name("ko")];
    assert!(has_pattern_window_pred(&seq, &w1));
    let w2 = vec![
        p_name_matches(|name| name.starts_with("koto")),
        p_code_in(71, 73),
        p_name_matches(|name| name.starts_with("kot")),
    ];
    assert!(has_pattern_window_pred(&seq, &w2));
    let w3 = vec![
        p_code_in(72, 73),
        p_name_matches(|name| name.starts_with("koto")),
    ];
    assert!(has_pattern_window_pred(&seq, &w3));
    let w4 = vec![
        p_name_matches(|name| name.starts_with("kokro") || name.starts_with("kokoro")),
        p_code_ge(74),
    ];
    assert!(has_pattern_window_pred(&seq, &w4));
    assert_hex_fixture("tests/data/enum_offsets_long_nested_windows_b.hex", &bytes);
}
#[test]
fn offsets_id_code_delta_alt_names_and_codes() {
    // Alternating code deltas with repeated names; id-delta ON, code-delta ON, no dict
    // Rows layout (id increments small; codes repeat then bump):
    // 0: id=100, Name("aa"), flag=T
    // 1: id+1,  Code(100),    flag=F
    // 2: id+1,  Code(100),    flag=T
    // 3: id+2,  Name("aa"),   flag=T
    // 4: id+1,  Code(101),    flag=F
    // 5: id+1,  Code(101),    flag=T
    // 6: id+2,  Name("bb"),   flag=T
    // 7: id+1,  Code(102),    flag=F
    // 8: id+1,  Code(102),    flag=T
    // 9: id+2,  Name("bb"),   flag=T
    let rows: Vec<(u64, EnumBorrow<'_>, bool)> = vec![
        (100, EnumBorrow::Name("aa"), true),
        (101, EnumBorrow::Code(100), false),
        (102, EnumBorrow::Code(100), true),
        (104, EnumBorrow::Name("aa"), true),
        (105, EnumBorrow::Code(101), false),
        (106, EnumBorrow::Code(101), true),
        (108, EnumBorrow::Name("bb"), true),
        (109, EnumBorrow::Code(102), false),
        (110, EnumBorrow::Code(102), true),
        (112, EnumBorrow::Name("bb"), true),
    ];
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, false, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    assert_eq!(view.len(), rows.len());
    // Validate specific subsequences via iterators
    let names_true: Vec<String> = view
        .iter_names_flag_true_fast()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(names_true, vec!["aa", "aa", "bb", "bb"]);
    let codes_true: Vec<u32> = view.iter_codes_flag_true_fast().collect();
    assert_eq!(codes_true, vec![100, 101, 102]);
    // Check subsequence: skip first name, next two are ["aa", "bb"]
    let names_slice: Vec<String> = view
        .iter_names_flag_true_fast()
        .skip(1)
        .take(2)
        .map(|s| s.to_string())
        .collect();
    assert_eq!(names_slice, vec!["aa", "bb"]);
    // Codes subsequence: skip one, expect [101, 102]
    let codes_slice: Vec<u32> = view.iter_codes_flag_true_fast().skip(1).take(2).collect();
    assert_eq!(codes_slice, vec![101, 102]);
}
#[test]
fn dict_id_code_delta_alt_names_and_codes() {
    // Same alternating pattern, but with dict ON and id+code deltas ON.
    let rows: Vec<(u64, EnumBorrow<'_>, bool)> = vec![
        (1, EnumBorrow::Name("aa"), true),
        (2, EnumBorrow::Code(10), false),
        (3, EnumBorrow::Code(10), true),
        (5, EnumBorrow::Name("aa"), true),
        (6, EnumBorrow::Code(11), false),
        (7, EnumBorrow::Code(11), true),
        (9, EnumBorrow::Name("bb"), true),
        (10, EnumBorrow::Code(12), false),
        (11, EnumBorrow::Code(12), true),
        (13, EnumBorrow::Name("bb"), true),
    ];
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, true, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).expect("view");
    assert_eq!(view.len(), rows.len());
    // Names via dict should resolve correctly
    let names_true: Vec<String> = view
        .iter_names_flag_true_fast()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(names_true, vec!["aa", "aa", "bb", "bb"]);
    let codes_true: Vec<u32> = view.iter_codes_flag_true_fast().collect();
    assert_eq!(codes_true, vec![10, 11, 12]);
    // Specific slices
    let names_slice: Vec<String> = view
        .iter_names_flag_true_fast()
        .skip(2)
        .take(2)
        .map(|s| s.to_string())
        .collect();
    assert_eq!(names_slice, vec!["bb", "bb"]);
    let codes_slice: Vec<u32> = view.iter_codes_flag_true_fast().take(2).collect();
    assert_eq!(codes_slice, vec![10, 11]);
}
