//! Regression tests for `ArchiveView` validation behaviour.
use norito::core::{self, DecodeFromSlice, Error, Header, from_bytes_view, to_bytes};

#[test]
fn archive_view_rejects_trailing_bytes() {
    let bytes = to_bytes(&0x1234_u16).expect("serialize payload");
    let view = from_bytes_view(&bytes).expect("view");
    // The u8 decoder consumes one byte and leaves the high byte behind.
    assert_eq!(u8::decode_from_slice(view.as_bytes()).unwrap(), (0x34, 1));
    for result in [
        view.decode_unchecked::<u8>(),
        view.decode_exact_with::<u16, _, _>(u8::decode_from_slice),
    ] {
        assert!(matches!(result, Err(Error::LengthMismatch)), "{result:?}");
    }
}

#[test]
fn archive_view_rejects_excess_padding() {
    let payload = vec![1_u8, 2, 3, 4];
    let mut bytes = to_bytes(&payload).expect("serialize payload");
    bytes.insert(Header::SIZE, 0);
    let view = from_bytes_view(&bytes).expect("view");
    for result in [
        view.decode::<Vec<u8>>(),
        view.decode_exact::<Vec<u8>>(),
        view.decode_exact_with::<Vec<u8>, _, _>(|_| panic!("invalid padding")),
        core::decode_from_bytes::<Vec<u8>>(&bytes),
    ] {
        assert!(matches!(result, Err(Error::LengthMismatch)), "{result:?}");
    }
    assert_eq!(view.decode_unchecked::<Vec<u8>>().unwrap(), payload);
}

#[test]
fn archive_view_rejects_schema_mismatch() {
    let mut bytes = to_bytes(&42u32).expect("serialize payload");
    // The schema mismatch wins even when the padding is also wrong.
    for extra_padding in [false, true] {
        if extra_padding {
            bytes.insert(Header::SIZE, 0);
        }
        let view = from_bytes_view(&bytes).expect("view");
        for result in [
            view.decode::<i32>(),
            view.decode_exact::<i32>(),
            view.decode_exact_with::<i32, _, _>(|_| panic!("invalid schema")),
            core::decode_from_bytes::<i32>(&bytes),
        ] {
            assert!(matches!(result, Err(Error::SchemaMismatch)), "{result:?}");
        }
        assert_eq!(view.decode_unchecked::<i32>().unwrap(), 42);
    }
}

#[test]
fn archive_view_limits_use_the_payload_length_while_direct_decode_uses_the_frame() {
    // A count of 65 exceeds the eight-byte payload's 64-element allowance.
    // The full frame allows this count and then fails on the missing bytes.
    let frame = core::frame_bare_with_header_flags::<Vec<u8>>(&65u64.to_le_bytes(), 0).unwrap();
    let view = from_bytes_view(&frame).unwrap();
    for result in [
        view.decode::<Vec<u8>>(),
        view.decode_exact::<Vec<u8>>(),
        view.decode_exact_with::<Vec<u8>, _, _>(Vec::<u8>::decode_from_slice),
        view.decode_unchecked::<Vec<u8>>(),
    ] {
        assert!(
            matches!(
                result,
                Err(Error::SequenceLengthExceeded {
                    length: 65,
                    limit: 64
                })
            ),
            "{result:?}"
        );
    }
    assert!(matches!(
        core::decode_from_bytes::<Vec<u8>>(&frame),
        Err(Error::LengthMismatch)
    ));
}
