//! Contiguous patterns in the flagged payloads of offset and dictionary enum blocks.

use super::ncb_enum::{
    assert_enum_rows, collect_flag_true_payloads, has_name_code, has_pattern_window,
};
use norito::columnar::{
    self as ncb, EnumBorrow,
    EnumBorrow::{Code, Name},
};

type Row = (u64, EnumBorrow<'static>, bool);

#[test]
fn name_predicates_preserve_anchored_prefix_windows() {
    let contains =
        |seq: &[EnumBorrow<'_>]| has_name_code(seq, |name| name.starts_with('a'), 53..=54);
    for (name, expected) in [
        ("", false),
        ("a", true),
        ("alpha", true),
        ("a\n", true),
        ("a\r\nmore", true),
        ("a\0é", true),
        ("á", false),
        ("éa", false),
        ("\na", false),
        ("\0a", false),
        ("ba", false),
    ] {
        let seq = [Name(name), Code(53)];
        assert_eq!(contains(&seq), expected, "{name:?}");
        assert!(!contains(&seq[..1]));
    }
    assert!(!contains(&[Code(53), Code(54)]));
}

fn non_decreasing_codes(window: &[EnumBorrow<'_>]) -> bool {
    matches!(window.first(), Some(Code(_)))
        && window
            .windows(2)
            .all(|pair| matches!(pair, [Code(a), Code(b)] if a <= b))
}

fn has_three_codes_between(seq: &[EnumBorrow<'_>], first: &str, last: &str) -> bool {
    seq.windows(5)
        .any(|w| w[0] == Name(first) && non_decreasing_codes(&w[1..4]) && w[4] == Name(last))
}

#[test]
fn code_runs_require_contiguous_codes_and_both_names() {
    assert!(!non_decreasing_codes(&[]));
    assert!(non_decreasing_codes(&[Code(1)]));
    assert!(!non_decreasing_codes(&[Name("x")]));
    let mut seq = [Name("a"), Code(1), Code(1), Code(2), Name("b")];
    assert!(has_three_codes_between(&seq, "a", "b"));
    assert!(!has_three_codes_between(&seq, "a", "c"));
    assert!(!has_three_codes_between(&seq, "b", "b"));
    assert!(!has_three_codes_between(&seq[..4], "a", "b"));
    seq[2] = Name("x");
    assert!(!has_three_codes_between(&seq, "a", "b"));
}

// Insert the same alternating noise before each pattern and number the
// resulting rows consecutively, including the unflagged rows.
fn append(rows: &mut Vec<Row>, filler: usize, pattern: &[EnumBorrow<'static>]) {
    const NAMES: &[&str] = &[
        "aa", "bb", "cc", "dd", "ee", "ko", "kot", "koto", "koto2", "alpha", "abacus", "zz",
    ];
    for i in 0..filler {
        let (value, flag) = if i % 2 == 0 {
            (Name(NAMES[i % NAMES.len()]), i % 3 != 1)
        } else {
            (Code(45 + (i % 40) as u32), true)
        };
        rows.push((rows.len() as u64 + 1, value, flag));
    }
    for &value in pattern {
        rows.push((rows.len() as u64 + 1, value, true));
    }
}

fn assert_contains_multi_windows(dict: bool) {
    for (a, b, c, d) in [(0, 0, 0, 0), (1, 2, 3, 4), (4, 3, 2, 1)] {
        let mut rows = Vec::new();
        let first = [Name("aa"), Code(50), Code(50), Name("bb")];
        let last = [
            Name("aa"),
            Code(60),
            Code(61),
            Code(61),
            Name("cc"),
            Code(62),
            Name("dd"),
        ];
        append(&mut rows, a, &first);
        append(&mut rows, b, &[Name("alpha"), Code(53)]);
        append(&mut rows, c, &[Code(61), Name("kotodama")]);
        append(&mut rows, d, &last);

        let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, dict, true);
        let view = ncb::view_ncb_u64_enum_bool(&bytes).unwrap();
        assert_enum_rows(&view, &rows);
        let seq = collect_flag_true_payloads(&view);
        assert!(has_pattern_window(&seq, &first));
        assert!(has_name_code(&seq, |s| s.starts_with('a'), 53..=54));
        assert!(
            seq.windows(2)
                .any(|w| matches!(w, [Code(60..=61), Name(s)] if s.starts_with("kot")))
        );
        assert!(has_pattern_window(&seq, &last));
        assert!(has_three_codes_between(&seq, "aa", "cc"));
    }
}

#[test]
fn offsets_contains_multi_windows() {
    assert_contains_multi_windows(false);
}

#[test]
fn dict_contains_multi_windows() {
    assert_contains_multi_windows(true);
}

fn assert_negative_decreasing_codes_window(dict: bool) {
    for (prefix, suffix) in [(0, 0), (1, 2), (3, 1)] {
        let mut rows = Vec::new();
        append(
            &mut rows,
            prefix,
            &[Name("alpha"), Code(60), Code(62), Code(61), Name("beta")],
        );
        append(&mut rows, suffix, &[]);
        let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, dict, true);
        let view = ncb::view_ncb_u64_enum_bool(&bytes).unwrap();
        assert_enum_rows(&view, &rows);
        let seq = collect_flag_true_payloads(&view);
        assert!(has_pattern_window(&seq, &[Code(60), Code(62), Code(61)]));
        assert!(!seq.windows(3).any(non_decreasing_codes));
        assert!(!has_three_codes_between(&seq, "alpha", "beta"));
    }
}

#[test]
fn offsets_negative_decreasing_codes_window() {
    assert_negative_decreasing_codes_window(false);
}

#[test]
fn dict_negative_decreasing_codes_window() {
    assert_negative_decreasing_codes_window(true);
}

fn assert_non_decreasing_codes_window(dict: bool) {
    for (codes, prefix, suffix) in [
        (&[40, 40, 41, 42][..], 0, 0),
        (&[60, 63, 63, 65, 66], 1, 2),
        (&[80, 80, 80, 80], 4, 1),
    ] {
        let mut rows = Vec::new();
        let pattern: Vec<_> = codes.iter().copied().map(Code).collect();
        append(&mut rows, prefix, &pattern);
        append(&mut rows, suffix, &[]);
        let bytes = ncb::encode_ncb_u64_enum_bool(&rows, true, dict, true);
        let view = ncb::view_ncb_u64_enum_bool(&bytes).unwrap();
        assert_enum_rows(&view, &rows);
        let seq = collect_flag_true_payloads(&view);
        assert!(seq.windows(codes.len()).any(non_decreasing_codes));
        assert!(has_pattern_window(&seq, &pattern));
    }
}

#[test]
fn offsets_non_decreasing_codes_window() {
    assert_non_decreasing_codes_window(false);
}

#[test]
fn dict_non_decreasing_codes_window() {
    assert_non_decreasing_codes_window(true);
}
