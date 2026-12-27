//! Every NCB view requires a complete block with zero padding and no trailing bytes.

use norito::{Error, columnar::*};

type Read = fn(&[u8]) -> Result<(), Error>;

// One set flag per block leaves seven unused bits in the last byte.
fn one_row_blocks() -> [(Vec<u8>, Read); 8] {
    [
        (encode_ncb_u64_str_bool(&[(1, "a", true)]), |b| {
            view_ncb_u64_str_bool(b).map(drop)
        }),
        (encode_ncb_u64_bytes_bool(&[(1, b"a", true)]), |b| {
            view_ncb_u64_bytes_bool(b).map(drop)
        }),
        (
            encode_ncb_u64_u32_bool(&[(1, 7, true)], false, false),
            |b| view_ncb_u64_u32_bool(b).map(drop),
        ),
        (encode_ncb_u64_str_u32_bool(&[(1, "a", 7, true)]), |b| {
            view_ncb_u64_str_u32_bool(b).map(drop)
        }),
        (encode_ncb_u64_bytes_u32_bool(&[(1, b"a", 7, true)]), |b| {
            view_ncb_u64_bytes_u32_bool(b).map(drop)
        }),
        (encode_ncb_u64_optstr_bool(&[(1, Some("a"), true)]), |b| {
            view_ncb_u64_optstr_bool(b).map(drop)
        }),
        (encode_ncb_u64_optu32_bool(&[(1, Some(7), true)]), |b| {
            view_ncb_u64_optu32_bool(b).map(drop)
        }),
        (
            encode_ncb_u64_enum_bool(&[(1, EnumBorrow::Name("a"), true)], false, false, false),
            |b| view_ncb_u64_enum_bool(b).map(drop),
        ),
    ]
}

#[track_caller]
fn check_extent(mut body: Vec<u8>, read: Read) {
    read(&body).expect("complete fixture");
    for end in 0..body.len() {
        assert!(
            matches!(read(&body[..end]), Err(Error::LengthMismatch)),
            "prefix of {end} bytes in {body:?}"
        );
    }
    body.push(0);
    assert!(
        matches!(read(&body), Err(Error::LengthMismatch)),
        "accepted trailing zero in {body:?}"
    );
    *body.last_mut().unwrap() = 0xaa;
    assert!(
        matches!(read(&body), Err(Error::LengthMismatch)),
        "accepted trailing byte in {body:?}"
    );
}

#[test]
fn ncb_views_reject_trailing_bytes() {
    for (body, read) in one_row_blocks() {
        check_extent(body, read);
    }
}

#[test]
fn ncb_views_reject_bitset_padding_bits() {
    for (mut body, read) in one_row_blocks() {
        let last = body.len() - 1;
        assert_eq!(body[last], 1);
        for bit in 1..8 {
            body[last] = 1 | (1 << bit);
            assert!(
                matches!(read(&body), Err(Error::LengthMismatch)),
                "bit {bit} in {body:?}"
            );
        }
    }
}

#[test]
fn ncb_views_reject_nonzero_alignment_padding() {
    for (mut body, read) in one_row_blocks() {
        // The five-byte header is followed by eight-byte-aligned IDs.
        for offset in 5..8 {
            assert_eq!(body[offset], 0);
            body[offset] = 0xff;
            assert!(
                matches!(read(&body), Err(Error::LengthMismatch)),
                "byte {offset} in {body:?}"
            );
            body[offset] = 0;
        }
    }
}

#[test]
fn opt_columns_reject_padding_and_trailing() {
    let columns: [(_, Read); 2] = [
        (encode_opt_str_column(&[Some("a")]).0, |b| {
            view_opt_str_column(b, 1).map(drop)
        }),
        (encode_opt_u32_column(&[Some(7)]).0, |b| {
            view_opt_u32_column(b, 1).map(drop)
        }),
    ];
    for (mut column, read) in columns {
        assert_eq!(&column[..4], &[1, 0, 0, 0]);
        // The low bit is the only presence bit. The rest of the word is padding.
        for bit in 1..32 {
            let mask = 1 << (bit % 8);
            column[bit / 8] |= mask;
            assert!(
                matches!(read(&column), Err(Error::LengthMismatch)),
                "bit {bit} in {column:?}"
            );
            column[bit / 8] &= !mask;
        }
        check_extent(column, read);
    }
}
