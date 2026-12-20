//! Deterministic tests for optional columns and NCB invariants.
use norito::columnar::*;

#[test]
fn standalone_columns_keep_their_padding_after_unaligned_delta_ids() {
    // Ten rows have two bitmap bytes. Nine one-byte deltas put the start
    // of the optional column at byte 25, one byte past a word boundary.
    let mut names = [None; 10];
    names[0] = Some("");
    names[8] = Some("雪");
    let mut values = [None; 10];
    values[0] = Some(0);
    values[8] = Some(u32::MAX);
    let (strings, count) = encode_opt_str_column(&names);
    assert_eq!(count, 2);
    assert_eq!(
        strings,
        [
            1, 1, 0, 0, // presence and two zero pad bytes
            0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, // three offsets
            0xe9, 0x9b, 0xaa,
        ]
    );
    let (numbers, count) = encode_opt_u32_column(&values);
    assert_eq!(count, 2);
    assert_eq!(numbers, [1, 1, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255]);

    let ids = [0_u64, 1, 2, 3, 4, 5, 6, 7, 8, 9];
    let strings_block = encode_ncb_u64_optstr_bool(&ids.map(|i| (i, names[i as usize], i == 9)));
    let numbers_block = encode_ncb_u64_optu32_bool(&ids.map(|i| (i, values[i as usize], i == 9)));
    for (block, column) in [(strings_block, strings), (numbers_block, numbers)] {
        assert_eq!(&block[16..25], &[2; 9]);
        assert_eq!(&block[25..block.len() - 2], column);
        assert_eq!(&block[block.len() - 2..], &[0, 2]);
    }
}

#[test]
fn optstr_invariants() {
    let cases: Vec<Vec<(u64, Option<&str>, bool)>> = vec![
        Vec::new(),
        vec![(0, None, false)],
        vec![(1, Some(""), true), (2, None, false), (3, Some("aa"), true)],
        vec![
            (10, Some("alpha"), true),
            (10, Some("beta"), false),
            (12, None, true),
            (14, Some("gamma"), false),
        ],
    ];
    for rows in cases {
        let ncb = encode_ncb_u64_optstr_bool(&rows);
        let view = view_ncb_u64_optstr_bool(&ncb).expect("view optstr");
        assert_eq!(view.len(), rows.len());
        for (idx, row) in rows.iter().enumerate() {
            assert_eq!(view.id(idx), row.0);
            assert_eq!(view.name(idx).expect("name call ok"), row.1);
            assert_eq!(view.flag(idx), row.2);
        }
        let mut prefixed = Vec::with_capacity(ncb.len() + 1);
        prefixed.push(0xCC);
        prefixed.extend_from_slice(&ncb);
        let misaligned = view_ncb_u64_optstr_bool(&prefixed[1..]).expect("view misaligned optstr");
        assert_eq!(misaligned.len(), rows.len());
        for (idx, row) in rows.iter().enumerate() {
            assert_eq!(misaligned.id(idx), row.0);
            assert_eq!(misaligned.name(idx).expect("name call ok"), row.1);
            assert_eq!(misaligned.flag(idx), row.2);
        }
    }
}
#[test]
fn optu32_invariants() {
    let cases: Vec<Vec<(u64, Option<u32>, bool)>> = vec![
        Vec::new(),
        vec![(0, None, false)],
        vec![
            (1, Some(0), true),
            (2, None, false),
            (3, Some(u32::MAX), true),
        ],
        vec![
            (10, Some(42), true),
            (10, Some(43), false),
            (12, None, true),
            (14, Some(44), false),
        ],
    ];
    for rows in cases {
        let ncb = encode_ncb_u64_optu32_bool(&rows);
        let view = view_ncb_u64_optu32_bool(&ncb).expect("view optu32");
        assert_eq!(view.len(), rows.len());
        for (idx, row) in rows.iter().enumerate() {
            assert_eq!(view.id(idx), row.0);
            assert_eq!(view.val(idx), row.1);
            assert_eq!(view.flag(idx), row.2);
        }
        let mut prefixed = Vec::with_capacity(ncb.len() + 2);
        prefixed.extend_from_slice(&[0xAA, 0xBB]);
        prefixed.extend_from_slice(&ncb);
        let misaligned = view_ncb_u64_optu32_bool(&prefixed[2..]).expect("view misaligned optu32");
        assert_eq!(misaligned.len(), rows.len());
        for (idx, row) in rows.iter().enumerate() {
            assert_eq!(misaligned.id(idx), row.0);
            assert_eq!(misaligned.val(idx), row.1);
            assert_eq!(misaligned.flag(idx), row.2);
        }
    }
}
