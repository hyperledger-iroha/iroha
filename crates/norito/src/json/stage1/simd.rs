//! SIMD finds quotes and structural punctuation. Both instruction sets use
//! the same byte offsets, escape rules and scalar tail.

use super::{QuoteState, StructIndex, extend_struct_index_scalar};

#[cfg(target_arch = "aarch64")]
const WIDTH: usize = 16;
#[cfg(target_arch = "x86_64")]
const WIDTH: usize = 32;

// A byte is structural when its two table entries share a bit. The bits
// select high nibbles 2 (comma), 3 (colon), 5 (brackets) and 7 (braces).
const LOW: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 12, 1, 12, 0, 0];
const HIGH: [u8; 16] = [0, 0, 1, 2, 0, 4, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0];

#[cfg(target_arch = "aarch64")]
#[inline]
#[target_feature(enable = "neon")]
unsafe fn classify(block: &[u8; WIDTH]) -> (u32, u32) {
    use core::arch::aarch64::*;

    // SAFETY: Each load reads exactly one 16-byte array.
    unsafe {
        let bytes = vld1q_u8(block.as_ptr());
        let low = vqtbl1q_u8(vld1q_u8(LOW.as_ptr()), vandq_u8(bytes, vdupq_n_u8(15)));
        let high = vqtbl1q_u8(vld1q_u8(HIGH.as_ptr()), vshrq_n_u8(bytes, 4));
        // Each true lane contributes its bit exactly once in each half.
        let bits = vld1_u8([1, 2, 4, 8, 16, 32, 64, 128].as_ptr());
        let mask = |v| {
            let lo = vaddv_u8(vand_u8(vget_low_u8(v), bits));
            let hi = vaddv_u8(vand_u8(vget_high_u8(v), bits));
            u32::from(lo) | (u32::from(hi) << 8)
        };
        (
            mask(vceqq_u8(bytes, vdupq_n_u8(b'"'))),
            mask(vtstq_u8(low, high)),
        )
    }
}

#[cfg(target_arch = "x86_64")]
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn classify(block: &[u8; WIDTH]) -> (u32, u32) {
    use core::arch::x86_64::*;

    // SAFETY: Each unaligned load reads the exact width of its array.
    unsafe {
        let bytes = _mm256_loadu_si256(block.as_ptr().cast());
        let table = |t: &[u8; 16]| _mm256_broadcastsi128_si256(_mm_loadu_si128(t.as_ptr().cast()));
        let nibble = _mm256_set1_epi8(15);
        let low = _mm256_shuffle_epi8(table(&LOW), _mm256_and_si256(bytes, nibble));
        let high = _mm256_shuffle_epi8(
            table(&HIGH),
            _mm256_and_si256(_mm256_srli_epi16(bytes, 4), nibble),
        );
        let other = _mm256_cmpeq_epi8(_mm256_and_si256(low, high), _mm256_setzero_si256());
        let quotes = _mm256_cmpeq_epi8(bytes, _mm256_set1_epi8(b'"' as i8));
        (
            _mm256_movemask_epi8(quotes) as u32,
            !_mm256_movemask_epi8(other) as u32,
        )
    }
}

#[inline]
fn trailing_backslashes(prefix: &[u8]) -> usize {
    prefix.iter().rev().take_while(|&&b| b == b'\\').count()
}

/// # Safety
/// The caller must check for NEON on aarch64 or AVX2 on x86_64.
#[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon"))]
#[cfg_attr(target_arch = "x86_64", target_feature(enable = "avx2"))]
unsafe fn build(input: &str) -> StructIndex {
    let bytes = input.as_bytes();
    let (blocks, tail) = bytes.as_chunks::<WIDTH>();
    let mut offsets = Vec::new();
    let mut in_string = false;
    for (index, block) in blocks.iter().enumerate() {
        // SAFETY: classify requires the same target feature as this function.
        let (quotes, punctuation) = unsafe { classify(block) };
        let mut candidates = quotes | punctuation;
        while candidates != 0 {
            let lane = candidates.trailing_zeros();
            candidates &= candidates - 1;
            let pos = index * WIDTH + lane as usize;
            if quotes & (1 << lane) != 0 {
                // A run may span several full vectors. Only a quote inside
                // a string can be escaped, and each run is inspected once.
                if in_string && trailing_backslashes(&bytes[..pos]) % 2 == 1 {
                    continue;
                }
                in_string = !in_string;
            } else if in_string {
                continue;
            }
            offsets.push(pos as u32);
        }
    }
    if !tail.is_empty() {
        let base = bytes.len() - tail.len();
        let state = if !in_string {
            QuoteState::Outside
        } else if trailing_backslashes(&bytes[..base]) % 2 == 1 {
            QuoteState::Escaped
        } else {
            QuoteState::Inside
        };
        extend_struct_index_scalar(tail, base, &mut offsets, state);
    }
    StructIndex { offsets }
}

pub(super) fn try_build(input: &str) -> Option<(&'static str, StructIndex)> {
    #[cfg(target_arch = "x86_64")]
    let tag = if cfg!(target_feature = "avx2") {
        "avx2-ct"
    } else if std::arch::is_x86_feature_detected!("avx2") {
        "avx2"
    } else {
        return None;
    };
    #[cfg(target_arch = "aarch64")]
    let tag = if cfg!(target_feature = "neon") {
        "neon-ct"
    } else if std::arch::is_aarch64_feature_detected!("neon") {
        "neon"
    } else {
        return None;
    };
    // SAFETY: The required instruction set is enabled at compile time
    // or was detected on this CPU.
    Some((tag, unsafe { build(input) }))
}

#[cfg(test)]
mod tests {
    use super::super::build_struct_index_scalar;
    use super::*;

    #[test]
    fn simd_matches_scalar_across_vector_and_tail_boundaries() {
        if try_build("").is_none() {
            return;
        }
        for pad in 0..WIDTH {
            for run in [
                0,
                1,
                2,
                3,
                4,
                WIDTH,
                WIDTH + 1,
                WIDTH + 2,
                2 * WIDTH + 1,
                63,
                66,
            ] {
                let suffix = if run % 2 == 1 { "a\"" } else { "" };
                let input = format!("[\"{}{}\"{suffix},0]", "a".repeat(pad), "\\".repeat(run));
                for tail in ["", " ".repeat(WIDTH).as_str()] {
                    let doc = format!("{input}{tail}");
                    assert_eq!(
                        try_build(&doc).unwrap().1.offsets,
                        build_struct_index_scalar(&doc).offsets,
                        "pad={pad}, run={run}, len={}",
                        doc.len()
                    );
                }
            }
        }
    }

    #[test]
    fn simd_ignores_backslashes_before_opening_quotes() {
        let input = r#"[\"a",2,3,4,5,6,7]"#.repeat(3);
        if let Some((_, got)) = try_build(&input) {
            assert_eq!(got.offsets, build_struct_index_scalar(&input).offsets);
        }
    }
}
