//! Lowercase hexadecimal text for Mochi's canonical payloads, signatures and hashes.

/// Encode bytes as two lowercase hexadecimal digits each, without a prefix.
#[must_use]
pub fn encode_lower_hex(bytes: &[u8]) -> String {
    let len = bytes.len().checked_mul(2).expect("hex length fits usize");
    let mut encoded = vec![0; len];
    // Independent pairs let LLVM vectorize both nibble conversion and interleaving.
    let digit = |nibble: u8| {
        if nibble < 10 {
            b'0' + nibble
        } else {
            (b'a' - 10) + nibble
        }
    };
    let (pairs, _) = encoded.as_chunks_mut::<2>();
    for (&byte, pair) in bytes.iter().zip(pairs) {
        pair[0] = digit(byte >> 4);
        pair[1] = digit(byte & 0x0f);
    }
    String::from_utf8(encoded).expect("hex digits are ASCII")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_lower_hex_is_lowercase_complete_and_unprefixed() {
        assert_eq!(encode_lower_hex(&[]), "");
        assert_eq!(encode_lower_hex(&[0x0a]), "0a");
        assert_eq!(
            encode_lower_hex(&[0, 1, 15, 16, 127, 128, 254, 255]),
            "00010f107f80feff"
        );
        let all_bytes: Vec<u8> = (0..=u8::MAX).collect();
        let expected = concat!(
            "000102030405060708090a0b0c0d0e0f",
            "101112131415161718191a1b1c1d1e1f",
            "202122232425262728292a2b2c2d2e2f",
            "303132333435363738393a3b3c3d3e3f",
            "404142434445464748494a4b4c4d4e4f",
            "505152535455565758595a5b5c5d5e5f",
            "606162636465666768696a6b6c6d6e6f",
            "707172737475767778797a7b7c7d7e7f",
            "808182838485868788898a8b8c8d8e8f",
            "909192939495969798999a9b9c9d9e9f",
            "a0a1a2a3a4a5a6a7a8a9aaabacadaeaf",
            "b0b1b2b3b4b5b6b7b8b9babbbcbdbebf",
            "c0c1c2c3c4c5c6c7c8c9cacbcccdcecf",
            "d0d1d2d3d4d5d6d7d8d9dadbdcdddedf",
            "e0e1e2e3e4e5e6e7e8e9eaebecedeeef",
            "f0f1f2f3f4f5f6f7f8f9fafbfcfdfeff",
        );
        assert_eq!(encode_lower_hex(&all_bytes), expected);
        assert_eq!(
            encode_lower_hex(&all_bytes.repeat(256)),
            expected.repeat(256)
        );
    }

    #[test]
    #[ignore = "run with optimizations and --nocapture to measure 4 MiB hexadecimal exports"]
    fn measure_wire_hex() {
        use std::{
            fmt::Write as _,
            hint::black_box,
            time::{Duration, Instant},
        };

        fn formatted(bytes: &[u8]) -> String {
            let mut text = String::with_capacity(bytes.len() * 2);
            for byte in bytes {
                write!(text, "{byte:02x}").unwrap();
            }
            text
        }
        let input = (0..=u8::MAX).collect::<Vec<_>>().repeat(16 * 1024);
        assert_eq!(encode_lower_hex(&input), formatted(&input));
        let measure = |encode: fn(&[u8]) -> String| {
            let start = Instant::now();
            black_box(encode(black_box(&input)));
            start.elapsed()
        };
        let mut old = [Duration::ZERO; 9];
        let mut new = old;
        for (index, (old_time, new_time)) in old.iter_mut().zip(&mut new).enumerate() {
            if index % 2 == 0 {
                *old_time = measure(formatted);
                *new_time = measure(encode_lower_hex);
            } else {
                *new_time = measure(encode_lower_hex);
                *old_time = measure(formatted);
            }
        }
        old.sort_unstable();
        new.sort_unstable();
        eprintln!(
            "4 MiB input, median of 9: formatted {:?}, paired digits {:?}",
            old[4], new[4]
        );
    }
}
