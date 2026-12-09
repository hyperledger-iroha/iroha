//! Canonical JSON string escaping for ordinary and bounded destinations.
use super::preflight;

pub(super) fn write_content(text: &str, out: &mut String) {
    let Ok(()) = try_write_content(text, |chunk| {
        out.push_str(chunk);
        Ok::<(), std::convert::Infallible>(())
    });
}

/// Emit plain UTF-8 runs and canonical ASCII escapes in wire order.
pub(super) fn try_write_content<E>(
    mut text: &str,
    mut emit: impl FnMut(&str) -> Result<(), E>,
) -> Result<(), E> {
    // Fixed-width spellings let the uncommon controls use a single six-byte append.
    const CONTROL_HEX: &str = concat!(
        r"\u0000\u0001\u0002\u0003\u0004\u0005\u0006\u0007",
        r"\u0008\u0009\u000a\u000b\u000c\u000d\u000e\u000f",
        r"\u0010\u0011\u0012\u0013\u0014\u0015\u0016\u0017",
        r"\u0018\u0019\u001a\u001b\u001c\u001d\u001e\u001f",
    );
    while !text.is_empty() {
        let end = plain_prefix(text.as_bytes());
        let (plain, rest) = text.split_at(end);
        if !plain.is_empty() {
            emit(plain)?;
        }
        text = rest;
        // Consume adjacent escapes together. Each one is ASCII, so the suffix
        // always starts at a UTF-8 scalar boundary.
        while let Some(&byte) = text.as_bytes().first() {
            let escape = match byte {
                b'"' => "\\\"",
                b'\\' => "\\\\",
                b'\n' => "\\n",
                b'\r' => "\\r",
                b'\t' => "\\t",
                8 => "\\b",
                12 => "\\f",
                control @ 0..=31 => {
                    let start = usize::from(control) * 6;
                    &CONTROL_HEX[start..start + 6]
                }
                _ => break,
            };
            emit(escape)?;
            text = &text[1..];
        }
    }
    Ok(())
}

fn plain_prefix(bytes: &[u8]) -> usize {
    let rest = bytes;
    #[cfg(all(
        feature = "simd-accel",
        target_arch = "aarch64",
        target_feature = "neon"
    ))]
    let rest = {
        use core::arch::aarch64::*;
        let mut rest = rest;
        while let Some((block, tail)) = rest.split_first_chunk::<16>() {
            // SAFETY: NEON is enabled and the load stays within the 16-byte block.
            let special = unsafe {
                let word = vld1q_u8(block.as_ptr());
                let folded = veorq_u8(word, vdupq_n_u8(2));
                vmaxvq_u8(vorrq_u8(
                    vcleq_u8(folded, vdupq_n_u8(32)),
                    vceqq_u8(word, vdupq_n_u8(b'\\')),
                ))
            };
            if special != 0 {
                break;
            }
            rest = tail;
        }
        rest
    };
    #[cfg(all(
        target_arch = "x86_64",
        any(feature = "simd-accel", target_feature = "avx2")
    ))]
    let rest = if std::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 was detected or enabled at compile time.
        unsafe { skip_plain_avx2(rest) }
    } else {
        rest
    };
    bytes.len() - rest.len() + preflight::plain_string_prefix(rest)
}

#[cfg(all(
    target_arch = "x86_64",
    any(feature = "simd-accel", target_feature = "avx2")
))]
#[target_feature(enable = "avx2")]
unsafe fn skip_plain_avx2(mut rest: &[u8]) -> &[u8] {
    use core::arch::x86_64::*;
    let threshold = _mm256_set1_epi8(32);
    while let Some((block, tail)) = rest.split_first_chunk::<32>() {
        // SAFETY: the unaligned load stays within the 32-byte block.
        let word = unsafe { _mm256_loadu_si256(block.as_ptr().cast()) };
        let folded = _mm256_xor_si256(word, _mm256_set1_epi8(2));
        let low = _mm256_cmpeq_epi8(_mm256_max_epu8(folded, threshold), threshold);
        let slash = _mm256_cmpeq_epi8(word, _mm256_set1_epi8(b'\\' as i8));
        if _mm256_movemask_epi8(_mm256_or_si256(low, slash)) != 0 {
            break;
        }
        rest = tail;
    }
    rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_byte_and_lane_matches_the_scalar_escape_predicate() {
        for lane in 0..65 {
            for byte in 0..=u8::MAX {
                let mut input = [0xa5; 65];
                input[lane] = byte;
                let expected = if matches!(byte, b'"' | b'\\' | 0..=31) {
                    lane
                } else {
                    input.len()
                };
                assert_eq!(plain_prefix(&input), expected, "byte {byte} at {lane}");
            }
        }
    }

    #[test]
    fn escaped_controls_and_multibyte_runs_match_the_checked_writer() {
        for padding in 0..65 {
            let input = format!(
                "{}🦀é{}🦀é",
                "x".repeat(padding),
                (0u8..=31).map(char::from).collect::<String>()
            );
            let mut encoded = String::from("prefix");
            super::super::write_json_string(&input, &mut encoded);
            let checked = super::super::to_json_bounded(&input, usize::MAX).unwrap();
            assert_eq!(encoded, format!("prefix{checked}"));
            assert_eq!(super::super::from_json::<String>(&checked).unwrap(), input);
        }
    }
}
