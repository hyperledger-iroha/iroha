//! NCB enum projections, repeated values and golden wire fixtures.

use super::ncb_enum::{
    assert_enum_rows, assert_hex_fixture, collect_flag_true_payloads, has_name_code,
    has_pattern_window,
};
use norito::columnar::{
    self as ncb, EnumBorrow,
    EnumBorrow::{Code, Name},
};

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

fn has_alternating_name_code(seq: &[EnumBorrow<'_>], name: &str, code: u32, pairs: usize) -> bool {
    let pair = [Name(name), Code(code)];
    pairs == 0
        || seq
            .windows(2 * pairs)
            .any(|w| w.as_chunks::<2>().0.iter().all(|item| *item == pair))
}

#[test]
fn pattern_windows_handle_empty_and_shifted_matches() {
    let seq = [Code(8), Name("aa"), Code(3)];
    assert!(has_alternating_name_code(&[], "aa", 3, 0));
    assert!(has_alternating_name_code(&seq, "aa", 3, 1));
    assert!(!has_alternating_name_code(&seq, "aa", 3, 2));
    assert!(!has_pattern_window(&seq, &[]));
    assert!(has_pattern_window(&seq, &seq[1..]));
    assert!(!has_pattern_window(&seq[1..], &seq));
    assert!(!has_name_code(&[], |_| true, 3..=3));
    assert!(has_name_code(&seq, |_| true, 3..=3));
    assert!(!has_name_code(&seq, |_| true, 8..=8));
}

#[test]
fn name_prefix_predicates_preserve_boundaries() {
    for prefix in ["a", "koto", "kot", "c", "e"] {
        let contains =
            |seq: &[EnumBorrow<'_>]| has_name_code(seq, |s| s.starts_with(prefix), 53..=54);
        for suffix in ["", "suffix", "é", "\n", "\r\nmore", "\0"] {
            let name = format!("{prefix}{suffix}");
            let seq = [Name(&name), Code(53)];
            assert!(contains(&seq), "{name:?}");
            assert!(!contains(&seq[..1]));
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
            let seq = [Name(&name), Code(53)];
            assert!(!contains(&seq), "{name:?}");
        }

        assert!(!contains(&[Code(53), Code(54)]));
    }
}

fn has_alternative_prefix(seq: &[EnumBorrow<'_>]) -> bool {
    has_name_code(
        seq,
        |s| s.starts_with("kokro") || s.starts_with("kokoro"),
        74..=u32::MAX,
    )
}

#[test]
fn name_alternative_prefix_predicate_preserves_both_branches() {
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
        let seq = [Name(name), Code(74)];
        assert_eq!(has_alternative_prefix(&seq), expected, "{name:?}");
        assert!(!has_alternative_prefix(&seq[..1]));
    }
    assert!(!has_alternative_prefix(&[Name("kokoro"), Code(73)]));
}

#[test]
fn offsets_alternating_pattern_regex_like() {
    let rows: [_; 16] =
        std::array::from_fn(|i| (10 + i as u64, [Name("aa"), Code(300)][i % 2], true));
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, false, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).unwrap();
    assert!(has_alternating_name_code(
        &collect_flag_true_payloads(&view),
        "aa",
        300,
        6
    ));
}

#[test]
fn dict_alternating_pattern_regex_like() {
    let rows: [_; 10] =
        std::array::from_fn(|i| (1 + i as u64, [Name("zz"), Code(77)][i % 2], true));
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, true, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).unwrap();
    assert!(has_alternating_name_code(
        &collect_flag_true_payloads(&view),
        "zz",
        77,
        4
    ));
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
    let pat = [Name("aa"), Code(300), Code(300), Name("bb")];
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
    let pat = [Name("aa"), Code(50), Code(50), Name("bb")];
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

    assert!(
        seq.windows(3)
            .any(|w| matches!(w, [Name("aa"), Code(300..), Name(_)])),
        "sequence {seq:?}"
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

fn check_mixed_nested_windows(dict: bool) {
    let rows = mixed_nested_rows();
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, dict, true);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).unwrap();
    assert_enum_rows(&view, &rows);
    let seq = collect_flag_true_payloads(&view);
    assert!(has_pattern_window(
        &seq,
        &[Name("aa"), Code(50), Code(51), Name("bb")]
    ));
    assert!(has_name_code(&seq, |s| s.starts_with('a'), 53..=54));
}

#[test]
fn dict_mixed_nested_windows_pattern_dsl() {
    check_mixed_nested_windows(true);
}

#[test]
fn offsets_mixed_nested_windows_pattern_dsl() {
    check_mixed_nested_windows(false);
}

#[test]
fn dict_mixed_nested_windows_fixture() {
    // Same sequence as above; keep fixture stable for any codec/layout drift checks.
    let rows = mixed_nested_rows();
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, true, true);
    assert_hex_fixture("tests/data/enum_dict_mixed_nested_windows.hex", &bytes);
}

#[test]
fn offsets_mixed_nested_windows_fixture() {
    // Fixture for offsets-based mixed nested windows.
    let rows = mixed_nested_rows();
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, false, true);
    assert_hex_fixture("tests/data/enum_offsets_mixed_nested_windows.hex", &bytes);
}

fn check_mixed_overlapping_windows(dict: bool, fixture: &str) {
    let rows = [
        (1, Name("ko"), true),
        (2, Code(60), true),
        (3, Name("ko"), true),
        (4, Code(60), true),
        (5, Code(61), true),
        (6, Name("kotodama"), true),
    ];
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, dict, true);
    assert_hex_fixture(fixture, &bytes);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).unwrap();
    assert_enum_rows(&view, &rows);
    let seq = collect_flag_true_payloads(&view);
    assert!(has_pattern_window(
        &seq,
        &[Name("ko"), Code(60), Name("ko")]
    ));
    assert!(
        seq.windows(2)
            .any(|w| matches!(w, [Code(60..=61), Name(s)] if s.starts_with("koto")))
    );
}

#[test]
fn dict_mixed_overlapping_windows_pattern_dsl_and_fixture() {
    check_mixed_overlapping_windows(true, "tests/data/enum_dict_mixed_overlapping_windows.hex");
}

#[test]
fn offsets_mixed_overlapping_windows_pattern_dsl_and_fixture() {
    check_mixed_overlapping_windows(
        false,
        "tests/data/enum_offsets_mixed_overlapping_windows.hex",
    );
}

fn check_long_nested_windows_a(dict: bool, fixture: &str) {
    let rows = [
        (1, Name("aa"), true),
        (2, Code(60), true),
        (3, Code(60), true),
        (4, Name("bb"), true),
        (5, Code(61), false),
        (6, Name("cc"), true),
        (7, Code(61), true),
        (8, Name("dd"), true),
        (9, Code(63), true),
        (10, Name("aa"), true),
        (11, Code(62), true),
        (12, Code(62), true),
        (13, Name("cc"), true),
        (14, Code(63), true),
        (15, Code(63), true),
        (16, Name("ee"), true),
        (17, Code(64), false),
        (18, Name("bb"), true),
        (19, Code(65), true),
        (20, Name("aa"), true),
    ];
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, dict, true);
    assert_hex_fixture(fixture, &bytes);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).unwrap();
    assert_enum_rows(&view, &rows);
    let seq = collect_flag_true_payloads(&view);
    assert!(has_pattern_window(
        &seq,
        &[Name("aa"), Code(60), Code(60), Name("bb")]
    ));
    assert!(has_name_code(&seq, |s| s.starts_with('c'), 61..=62));
    assert!(seq.windows(4).any(
        |w| matches!(w, [Name("aa"), Code(62..=63), Code(62..=63), Name(s)] if s.starts_with('c'))
    ));
    assert!(
        seq.windows(2)
            .any(|w| matches!(w, [Code(63..=65), Name(s)] if s.starts_with('e')))
    );
}

#[test]
fn dict_long_nested_windows_a_pattern_and_fixture() {
    check_long_nested_windows_a(true, "tests/data/enum_dict_long_nested_windows_a.hex");
}

#[test]
fn offsets_long_nested_windows_a_pattern_and_fixture() {
    check_long_nested_windows_a(false, "tests/data/enum_offsets_long_nested_windows_a.hex");
}

fn check_long_nested_windows_b(dict: bool, fixture: &str) {
    let rows = [
        (1, Name("ko"), true),
        (2, Code(70), true),
        (3, Code(70), true),
        (4, Name("ko"), true),
        (5, Name("koto"), true),
        (6, Code(71), true),
        (7, Name("koto2"), true),
        (8, Code(71), true),
        (9, Code(72), true),
        (10, Name("kot"), true),
        (11, Code(72), true),
        (12, Code(73), true),
        (13, Name("koto"), true),
        (14, Code(73), true),
        (15, Name("koto3"), false),
        (16, Name("kokoro"), true),
        (17, Code(74), true),
        (18, Name("koto"), true),
    ];
    let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, dict, true);
    assert_hex_fixture(fixture, &bytes);
    let view = ncb::view_ncb_u64_enum_bool(&bytes).unwrap();
    assert_enum_rows(&view, &rows);
    let seq = collect_flag_true_payloads(&view);
    assert!(has_pattern_window(
        &seq,
        &[Name("ko"), Code(70), Code(70), Name("ko")]
    ));
    assert!(seq.windows(3).any(|w| matches!(w, [Name(left), Code(71..=73), Name(right)] if left.starts_with("koto") && right.starts_with("kot"))));
    assert!(
        seq.windows(2)
            .any(|w| matches!(w, [Code(72..=73), Name(s)] if s.starts_with("koto")))
    );
    assert!(has_alternative_prefix(&seq));
}

#[test]
fn dict_long_nested_windows_b_overlaps_and_fixture() {
    check_long_nested_windows_b(true, "tests/data/enum_dict_long_nested_windows_b.hex");
}

#[test]
fn offsets_long_nested_windows_b_overlaps_and_fixture() {
    check_long_nested_windows_b(false, "tests/data/enum_offsets_long_nested_windows_b.hex");
}

#[test]
fn offsets_id_code_delta_alt_names_and_codes() {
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
    let names_true: Vec<_> = view.iter_names_flag_true_fast().collect();
    assert_eq!(names_true, vec!["aa", "aa", "bb", "bb"]);
    let codes_true: Vec<u32> = view.iter_codes_flag_true_fast().collect();
    assert_eq!(codes_true, vec![100, 101, 102]);
    // Check subsequence: skip first name, next two are ["aa", "bb"]
    let names_slice: Vec<_> = view.iter_names_flag_true_fast().skip(1).take(2).collect();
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
    let names_true: Vec<_> = view.iter_names_flag_true_fast().collect();
    assert_eq!(names_true, vec!["aa", "aa", "bb", "bb"]);
    let codes_true: Vec<u32> = view.iter_codes_flag_true_fast().collect();
    assert_eq!(codes_true, vec![10, 11, 12]);
    // Specific slices
    let names_slice: Vec<_> = view.iter_names_flag_true_fast().skip(2).take(2).collect();
    assert_eq!(names_slice, vec!["bb", "bb"]);
    let codes_slice: Vec<u32> = view.iter_codes_flag_true_fast().take(2).collect();
    assert_eq!(codes_slice, vec![10, 11]);
}
