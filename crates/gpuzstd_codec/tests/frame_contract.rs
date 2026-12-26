//! Interoperate with the reference Zstd implementation on actual compressed blocks.

use gpuzstd_codec::{
    GpuZstdSequence,
    zstd_frame::{ZstdDecodeError, decode_frame, encode_frame},
};

fn literal_frame(input: &[u8], checksum: bool) -> Vec<u8> {
    let seq = GpuZstdSequence {
        lit_len: input.len() as u32,
        ..Default::default()
    };
    encode_frame(input, 1 << 17, &[1], &[0], &[seq], checksum).unwrap()
}

#[test]
fn standard_decoder_reads_huffman_codes_in_symbol_order() {
    let input = [0, 1, 2, 3].repeat(16);
    let encoded = literal_frame(&input, false);
    assert_eq!(zstd::decode_all(encoded.as_slice()).unwrap(), input);
    // The fourth weight is implicit. Each four-symbol group occupies one byte.
    let mut expected = vec![
        0x28, 0xb5, 0x2f, 0xfd, 0x20, 64, 0xc5, 0, 0, 2, 4, 5, 0x82, 0x11, 0x10,
    ];
    expected.extend([0x1b; 16]);
    expected.extend([1, 0]);
    assert_eq!(encoded, expected);
    assert_eq!(decode_frame(&encoded).unwrap(), input);
}

#[test]
fn compressed_literals_cross_stream_and_header_boundaries() {
    for len in [96, 1023, 1024, 1025, 16383, 16384, 16385, 32768, 131072] {
        for alphabet in [3, 4, 7, 17] {
            let input: Vec<_> = (0..len).map(|i| (i % alphabet) as u8).collect();
            let frame = literal_frame(&input, true);
            // A raw block would conceal invalid entropy coding.
            let header_len = if len < 256 {
                6
            } else if len < 65792 {
                7
            } else {
                9
            };
            assert_eq!((frame[header_len] >> 1) & 3, 2);
            assert_eq!(frame[header_len + 3] & 3, 2);
            assert_eq!(zstd::decode_all(frame.as_slice()).unwrap(), input);
            assert_eq!(decode_frame(&frame).unwrap(), input);
        }
    }
}

#[test]
fn a_short_literal_prefix_does_not_hide_a_long_match() {
    let input = b"abc".repeat(16);
    let sequence = GpuZstdSequence {
        lit_len: 3,
        match_len: 45,
        offset: 3,
        reserved: 0,
    };
    let frame = encode_frame(&input, 1024, &[1], &[0], &[sequence], false).unwrap();
    assert!(frame.len() < input.len());
    assert_eq!(&frame[9..13], b"\x18abc");
    assert_eq!(zstd::decode_all(frame.as_slice()).unwrap(), input);
}

#[test]
fn match_with_all_three_extra_fields_roundtrips() {
    let payload: Vec<_> = (0..53).map(|i| 200 + i % 3).collect();
    let sequence = GpuZstdSequence {
        lit_len: 17,
        match_len: 36,
        offset: 3,
        reserved: 0,
    };
    let frame = encode_frame(&payload, 1024, &[1], &[0], &[sequence], true).unwrap();
    assert_eq!(decode_frame(&frame).unwrap(), payload);
}

#[test]
fn only_one_complete_standard_frame_is_accepted() {
    let payload = b"unknown content size".repeat(512);
    let frame = zstd::encode_all(payload.as_slice(), 3).unwrap();
    assert_eq!(decode_frame(&frame).unwrap(), payload);
    for cut in 0..frame.len() {
        assert!(
            decode_frame(&frame[..cut]).is_err(),
            "accepted prefix of {cut} bytes"
        );
    }
    for invalid in [
        [frame.as_slice(), &frame].concat(),
        [frame.as_slice(), &[0]].concat(),
        vec![0x50, 0x2a, 0x4d, 0x18, 0, 0, 0, 0],
    ] {
        assert_eq!(decode_frame(&invalid), Err(ZstdDecodeError::InvalidInput));
    }
}

#[test]
fn output_limit_is_enforced_with_and_without_a_declared_content_size() {
    use gpuzstd_codec::zstd_frame::decode_frame_with_limit;

    let payload = [0, 1, 2].repeat(8192);
    for frame in [
        literal_frame(&payload, true),
        zstd::encode_all(payload.as_slice(), 1).unwrap(),
    ] {
        for limit in [0, 1, payload.len() - 1] {
            assert_eq!(
                decode_frame_with_limit(&frame, limit),
                Err(ZstdDecodeError::Capacity)
            );
        }
        assert_eq!(
            decode_frame_with_limit(&frame, payload.len()).unwrap(),
            payload
        );
    }
    // A bogus 64-bit content size must not become an allocation request.
    let mut invalid = vec![0x28, 0xb5, 0x2f, 0xfd, 0xe0];
    invalid.extend(u64::MAX.to_le_bytes());
    invalid.extend([1, 0, 0]);
    assert_eq!(
        decode_frame_with_limit(&invalid, 1),
        Err(ZstdDecodeError::InvalidInput)
    );
    let dictionary = [0x28, 0xb5, 0x2f, 0xfd, 0x21, 1, 0, 1, 0, 0];
    assert_eq!(decode_frame(&dictionary), Err(ZstdDecodeError::Unsupported));
    // An explicit zero ID still describes a self-contained frame.
    for (flag, width) in [(1, 1), (2, 2), (3, 4)] {
        let mut frame = vec![0x28, 0xb5, 0x2f, 0xfd, 0x20 | flag];
        frame.extend(vec![0; width]);
        frame.extend([4, 0x21, 0, 0]);
        frame.extend(b"test");
        assert_eq!(decode_frame(&frame).unwrap(), b"test");
    }
}

#[test]
fn device_sequences_must_reconstruct_their_chunk() {
    use gpuzstd_codec::zstd_frame::ZstdEncodeError::InvalidInput;
    let valid = GpuZstdSequence {
        lit_len: 3,
        match_len: 6,
        offset: 3,
        reserved: 0,
    };
    let tail = GpuZstdSequence::default();
    for malformed in [
        GpuZstdSequence { offset: 0, ..valid },
        GpuZstdSequence { offset: 4, ..valid },
        GpuZstdSequence { offset: 2, ..valid },
        GpuZstdSequence {
            reserved: 1,
            ..valid
        },
        GpuZstdSequence {
            match_len: u32::MAX,
            ..valid
        },
    ] {
        assert_eq!(
            encode_frame(b"abcabcabc", 9, &[1], &[0], &[malformed], false),
            Err(InvalidInput)
        );
    }
    for seqs in [
        &[valid, tail, tail][..],
        &[valid, GpuZstdSequence { offset: 1, ..tail }],
    ] {
        assert_eq!(
            encode_frame(b"abcabcabc", 9, &[seqs.len() as u32], &[0], seqs, false),
            Err(InvalidInput)
        );
    }
    let input = b"abcabcabcabcabcabc";
    for (counts, offsets) in [([1, 1], [0, 0]), ([1, 0], [0, 1]), ([1, 1], [1, 0])] {
        assert_eq!(
            encode_frame(input, 9, &counts, &offsets, &[valid, valid], false),
            Err(InvalidInput)
        );
    }
    let frame = encode_frame(input, 9, &[1, 1], &[0, 1], &[valid, valid], true).unwrap();
    assert_eq!(decode_frame(&frame).unwrap(), input);
}

#[test]
fn small_and_large_chunk_sizes_do_not_overflow_frame_fields() {
    let payload = b"hello";
    let tail = GpuZstdSequence {
        lit_len: 1,
        ..Default::default()
    };
    let frame = encode_frame(payload, 1, &[1; 5], &[0, 1, 2, 3, 4], &[tail; 5], false).unwrap();
    assert_eq!(decode_frame(&frame).unwrap(), payload);
    let frame = encode_frame(b"a", usize::MAX, &[1], &[0], &[tail], true).unwrap();
    assert_eq!(decode_frame(&frame).unwrap(), b"a");
    let large = vec![1; 131073];
    let oversized = GpuZstdSequence {
        lit_len: large.len() as u32,
        ..tail
    };
    assert!(encode_frame(&large, large.len(), &[1], &[0], &[oversized], true).is_err());
}
