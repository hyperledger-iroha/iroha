//! Varint helper coverage for compact length prefixes.
use norito::{
    Error,
    core::{self, DecodeFlagsGuard, header_flags},
};
#[test]
fn varint_len_prefix_len_counts_bytes() {
    assert_eq!(core::varint_len_prefix_len(0), 1);
    assert_eq!(core::varint_len_prefix_len(0x7f), 1);
    assert_eq!(core::varint_len_prefix_len(0x80), 2);
    assert_eq!(core::varint_len_prefix_len(0x3fff), 2);
    assert_eq!(core::varint_len_prefix_len(0x4000), 3);
}
#[test]
fn write_varint_len_helpers_encode_expected() {
    let mut buf = Vec::new();
    core::write_varint_len(&mut buf, 300).expect("write varint len");
    assert_eq!(buf, vec![0xac, 0x02]);
    let mut buf2 = Vec::new();
    core::write_varint_len_to_vec(&mut buf2, 300);
    assert_eq!(buf2, vec![0xac, 0x02]);
}
#[test]
fn compact_prefixes_match_stream_writes_and_reject_redundant_high_groups() {
    let flags = header_flags::COMPACT_LEN;
    let boundaries = (1..usize::BITS.div_ceil(7)).map(|group| 1usize << (7 * group));
    for value in (0usize..128).chain(boundaries.flat_map(|v| [v - 1, v, v + 1])) {
        let mut stream = Vec::new();
        core::write_varint_len(&mut stream, value as u64).unwrap();
        let mut encoded = Vec::new();
        core::write_len_to_vec_with_flags(&mut encoded, value as u64, flags);
        assert_eq!(encoded, stream);
        encoded.push(0xff);
        assert_eq!(
            core::inspect_raw_len_from_slice_with_flags(&encoded, flags).unwrap(),
            (value, stream.len())
        );
        let last = stream.last_mut().unwrap();
        *last |= 0x80;
        stream.push(0);
        assert!(matches!(
            core::inspect_raw_len_from_slice_with_flags(&stream, flags),
            Err(Error::LengthMismatch)
        ));
    }
}
#[test]
fn compact_len_overflow_varint_rejected() {
    let _guard = DecodeFlagsGuard::enter(header_flags::COMPACT_LEN);
    let mut bytes = vec![0x80; 9];
    bytes.push(0x02);
    let err = core::read_len_dyn_slice(&bytes).expect_err("overflow varint");
    assert!(matches!(err, Error::LengthMismatch));
    core::reset_decode_state();
}
#[test]
fn compact_len_rejects_non_canonical_varint() {
    let _guard = DecodeFlagsGuard::enter(header_flags::COMPACT_LEN);
    let bytes = vec![0x80, 0x00]; // overlong encoding of zero
    let err = core::read_len_dyn_slice(&bytes).expect_err("overlong varint");
    assert!(matches!(err, Error::LengthMismatch));
    core::reset_decode_state();
}
