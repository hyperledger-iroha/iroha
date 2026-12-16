//! Validation and dense indexing for NCB enum views.
use norito::{
    DecodeLimits, Error,
    columnar::{ColEnumRef, EnumBorrow, encode_ncb_u64_enum_bool, view_ncb_u64_enum_bool},
    with_decode_limits,
};

#[test]
fn ncb_enum_invalid_tag_detected() {
    let rows = [
        (1u64, EnumBorrow::Name("a"), true),
        (2u64, EnumBorrow::Code(7), false),
    ];
    let mut body = encode_ncb_u64_enum_bool(&rows, false, false, false);
    // The aligned header and fixed-width IDs precede the tags.
    body[8 + 8 * rows.len()] = 2;
    assert!(matches!(
        view_ncb_u64_enum_bool(&body),
        Err(Error::InvalidTag { .. })
    ));
}

#[test]
fn ncb_enum_checks_padding_after_plain_names_even_without_codes() {
    let rows = [
        (1, EnumBorrow::Name("x"), true),
        (2, EnumBorrow::Code(7), false),
    ];
    for n in 1..=2 {
        for delta in [false, true] {
            let mut body = encode_ncb_u64_enum_bool(&rows[..n], false, false, delta);
            view_ncb_u64_enum_bool(&body).expect("valid padding");
            // One flag byte follows the optional four-byte code or delta base.
            let codes_start = body.len() - 1 - 4 * (n - 1);
            assert_eq!(&body[codes_start - 4..codes_start], b"x\0\0\0");
            body[codes_start - 1] = 1;
            assert!(matches!(
                view_ncb_u64_enum_bool(&body),
                Err(Error::LengthMismatch)
            ));
        }
    }
}

#[test]
fn ncb_enum_charges_rows_and_dictionary_entries_once() {
    let rows = [
        (1, EnumBorrow::Name("same"), true),
        (2, EnumBorrow::Code(17), true),
        (3, EnumBorrow::Name("same"), false),
    ];
    let body = encode_ncb_u64_enum_bool(&rows, false, true, false);
    let decode = |total| {
        with_decode_limits(DecodeLimits::new(3, 1024, total, 4096, 8), || {
            view_ncb_u64_enum_bool(&body)
        })
    };
    assert_eq!(decode(4).unwrap().names_count(), 2);
    assert!(matches!(
        decode(3),
        Err(Error::TotalElementsExceeded {
            attempted: 4,
            limit: 3
        })
    ));
}

#[test]
fn ncb_enum_flag_scans_skip_empty_words_and_keep_owned_results() {
    // Word 0 has only a flagged code, word 1 only names, and word 2
    // ends with both variants in a partial byte.
    let rows: Vec<_> = (0..130)
        .map(|i| {
            let payload = match i {
                64 => EnumBorrow::Name("東京"),
                127 => EnumBorrow::Name(""),
                128 => EnumBorrow::Name("last"),
                _ => EnumBorrow::Code(i),
            };
            (
                u64::from(i) + 100,
                payload,
                matches!(i, 63 | 64 | 127..=129),
            )
        })
        .collect();
    for compressed in [false, true] {
        let (names, codes, ids) = {
            let body = encode_ncb_u64_enum_bool(&rows, compressed, compressed, compressed);
            let view = view_ncb_u64_enum_bool(&body).unwrap();
            assert!(view.iter_names_flag_true_indexed().eq(["東京", "", "last"]));
            assert!(view.iter_codes_flag_true_indexed().eq([63, 129]));
            (
                view.iter_names_flag_true_fast_rev(),
                view.iter_codes_flag_true_fast_rev(),
                view.iter_ids_flag_true_fast_rev(),
            )
        };
        assert!(names.eq(["last", "", "東京"]));
        assert!(codes.eq([129, 63]));
        assert!(ids.eq([229, 228, 227, 164, 163]));
    }
}

#[test]
fn ncb_enum_dense_ranks_and_flagged_rows_cross_chunk_boundaries() {
    let rows: Vec<_> = (0..517u32)
        .map(|i| {
            let value = match i % 5 {
                0 => EnumBorrow::Name("日本"),
                1 => EnumBorrow::Name(""),
                _ => EnumBorrow::Code(i),
            };
            (u64::from(i), value, i % 3 != 0)
        })
        .collect();
    for compressed in [false, true] {
        let body = encode_ncb_u64_enum_bool(&rows, compressed, compressed, compressed);
        let view = view_ncb_u64_enum_bool(&body).unwrap();
        let (mut names, mut codes) = (0, 0);
        let mut flagged_names = Vec::new();
        let mut flagged_codes = Vec::new();
        assert_eq!(view.len(), rows.len());
        assert!(!view.is_empty());
        let mut cursor = view.rows();
        for (i, (id, expected, flag)) in rows.iter().enumerate() {
            let row = cursor.next().unwrap();
            assert_eq!((row.id(), row.flag(), row.tag()), (*id, *flag, view.tag(i)));
            match (expected, row.payload().unwrap()) {
                (EnumBorrow::Name(name), ColEnumRef::Name(actual)) => {
                    assert_eq!(actual, *name);
                    assert_eq!(view.name_k(names).unwrap(), *name);
                    names += 1;
                    if *flag {
                        flagged_names.push(*name);
                    }
                }
                (EnumBorrow::Code(code), ColEnumRef::Code(actual)) => {
                    assert_eq!(actual, *code);
                    assert_eq!(view.code_k(codes).unwrap(), *code);
                    codes += 1;
                    if *flag {
                        flagged_codes.push(*code);
                    }
                }
                _ => panic!("wrong variant at row {i}"),
            }
        }
        assert!(cursor.next().is_none());
        assert_eq!((view.names_count(), view.codes_count()), (names, codes));
        assert!(matches!(
            view.name_k(usize::MAX),
            Err(Error::LengthMismatch)
        ));
        assert!(matches!(view.code_k(codes), Err(Error::LengthMismatch)));
        assert!(
            view.iter_names_flag_true_fast()
                .eq(flagged_names.iter().copied())
        );
        assert!(
            view.iter_codes_flag_true_fast()
                .eq(flagged_codes.iter().copied())
        );
        assert!(view.iter_names_flag_true_indexed().eq(flagged_names));
        assert!(view.iter_codes_flag_true_indexed().eq(flagged_codes));
    }
}
