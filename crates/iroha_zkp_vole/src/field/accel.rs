//! Hardware carry-less word products. Dispatch once per complete field product.

#[inline]
pub(super) fn try_mul<const A: usize, const B: usize, const N: usize>(
    a: &[u64; A],
    b: &[u64; B],
    out: &mut [u64; N],
) -> bool {
    // Rust's AArch64 "aes" feature includes FEAT_PMULL.
    #[cfg(target_arch = "aarch64")]
    let available = std::arch::is_aarch64_feature_detected!("neon")
        && std::arch::is_aarch64_feature_detected!("aes");
    #[cfg(target_arch = "x86_64")]
    let available = std::arch::is_x86_feature_detected!("pclmulqdq");
    if available {
        // SAFETY: the checks above cover the matching implementation's target
        // features. SSE2 is part of the x86-64 baseline.
        unsafe { multiply(a, b, out) };
    }
    available
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon,aes")]
fn multiply<const A: usize, const B: usize, const N: usize>(
    a: &[u64; A],
    b: &[u64; B],
    out: &mut [u64; N],
) {
    super::accumulate(a, b, out, |x, y| {
        let product = core::arch::aarch64::vmull_p64(x, y);
        (product as u64, (product >> 64) as u64)
    });
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "pclmulqdq")]
fn multiply<const A: usize, const B: usize, const N: usize>(
    a: &[u64; A],
    b: &[u64; B],
    out: &mut [u64; N],
) {
    use core::arch::x86_64::{
        _mm_clmulepi64_si128, _mm_cvtsi64_si128, _mm_cvtsi128_si64, _mm_srli_si128,
    };
    super::accumulate(a, b, out, |x, y| {
        let product = _mm_clmulepi64_si128::<0>(
            _mm_cvtsi64_si128(x.cast_signed()),
            _mm_cvtsi64_si128(y.cast_signed()),
        );
        (
            _mm_cvtsi128_si64(product).cast_unsigned(),
            _mm_cvtsi128_si64(_mm_srli_si128::<8>(product)).cast_unsigned(),
        )
    });
}
