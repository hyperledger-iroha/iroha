//! Hardware carry-less word products. Dispatch once per complete field operation.
//!
//! [`try_mul`] serves every field and leaves the reduction to its caller. The sums
//! of products of `GF(2^256)`, the field of the 256-bit rows, have a kernel of their
//! own ([`dot`], [`mul_word`]) that forms and reduces them in vector registers.
//!
//! Operands may be the prover's secrets. The word products that a kernel adds up are
//! held in arrays, which are erased before it returns, as [`super`] does with its
//! product buffers. An optimized build may keep them in registers instead: where the
//! compiler keeps or spills a value is not under the control of this code.

use zeroize::Zeroize;

use self::lanes::{Lane, cross, down, high_high, low_low, up, xor};
use super::Gf256;

/// Whether this CPU has carry-less multiplication.
#[inline]
fn available() -> bool {
    // Rust's AArch64 "aes" feature includes FEAT_PMULL.
    #[cfg(target_arch = "aarch64")]
    let available = std::arch::is_aarch64_feature_detected!("neon")
        && std::arch::is_aarch64_feature_detected!("aes");
    // SSE2 is part of the x86-64 baseline.
    #[cfg(target_arch = "x86_64")]
    let available = std::arch::is_x86_feature_detected!("pclmulqdq");
    available
}

#[inline]
pub(super) fn try_mul<const A: usize, const B: usize, const N: usize>(
    a: &[u64; A],
    b: &[u64; B],
    out: &mut [u64; N],
) -> bool {
    let available = available();
    if available {
        // SAFETY: `available` has checked the target features of `multiply`.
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

/// The operations on one 128-bit register of two 64-bit words. A word is a binary
/// polynomial of degree below 64 and a register one of degree below 128.
#[cfg(target_arch = "aarch64")]
mod lanes {
    use core::arch::aarch64::{
        uint64x2_t, vcombine_u64, vcreate_u64, vdupq_n_u64, veorq_u64, vextq_u64, vgetq_lane_u64,
        vmull_high_p64, vmull_p64, vreinterpretq_p64_u64, vreinterpretq_u64_p128,
    };

    pub(super) type Lane = uint64x2_t;

    #[inline]
    #[target_feature(enable = "neon,aes")]
    pub(super) fn load(low: u64, high: u64) -> Lane {
        vcombine_u64(vcreate_u64(low), vcreate_u64(high))
    }

    #[inline]
    #[target_feature(enable = "neon,aes")]
    pub(super) fn store(lane: Lane) -> [u64; 2] {
        [vgetq_lane_u64::<0>(lane), vgetq_lane_u64::<1>(lane)]
    }

    #[inline]
    #[target_feature(enable = "neon,aes")]
    pub(super) fn xor(left: Lane, right: Lane) -> Lane {
        veorq_u64(left, right)
    }

    /// The low 64 coefficients times `x^64`.
    #[inline]
    #[target_feature(enable = "neon,aes")]
    pub(super) fn up(lane: Lane) -> Lane {
        vextq_u64::<1>(vdupq_n_u64(0), lane)
    }

    /// The quotient by `x^64`.
    #[inline]
    #[target_feature(enable = "neon,aes")]
    pub(super) fn down(lane: Lane) -> Lane {
        vextq_u64::<1>(lane, vdupq_n_u64(0))
    }

    /// The product of the low words.
    #[inline]
    #[target_feature(enable = "neon,aes")]
    pub(super) fn low_low(left: Lane, right: Lane) -> Lane {
        vreinterpretq_u64_p128(vmull_p64(
            vgetq_lane_u64::<0>(left),
            vgetq_lane_u64::<0>(right),
        ))
    }

    /// The product of the high words.
    #[inline]
    #[target_feature(enable = "neon,aes")]
    pub(super) fn high_high(left: Lane, right: Lane) -> Lane {
        vreinterpretq_u64_p128(vmull_high_p64(
            vreinterpretq_p64_u64(left),
            vreinterpretq_p64_u64(right),
        ))
    }

    /// The sum of the two products of a low and a high word.
    #[inline]
    #[target_feature(enable = "neon,aes")]
    pub(super) fn cross(left: Lane, right: Lane) -> Lane {
        let swapped = vextq_u64::<1>(right, right);
        xor(low_low(left, swapped), high_high(left, swapped))
    }
}

/// The operations on one 128-bit register of two 64-bit words. A word is a binary
/// polynomial of degree below 64 and a register one of degree below 128.
#[cfg(target_arch = "x86_64")]
mod lanes {
    use core::arch::x86_64::{
        __m128i, _mm_clmulepi64_si128, _mm_cvtsi128_si64, _mm_set_epi64x, _mm_slli_si128,
        _mm_srli_si128, _mm_unpackhi_epi64, _mm_xor_si128,
    };

    pub(super) type Lane = __m128i;

    #[inline]
    #[target_feature(enable = "pclmulqdq")]
    pub(super) fn load(low: u64, high: u64) -> Lane {
        _mm_set_epi64x(high.cast_signed(), low.cast_signed())
    }

    #[inline]
    #[target_feature(enable = "pclmulqdq")]
    pub(super) fn store(lane: Lane) -> [u64; 2] {
        [
            _mm_cvtsi128_si64(lane).cast_unsigned(),
            _mm_cvtsi128_si64(_mm_unpackhi_epi64(lane, lane)).cast_unsigned(),
        ]
    }

    #[inline]
    #[target_feature(enable = "pclmulqdq")]
    pub(super) fn xor(left: Lane, right: Lane) -> Lane {
        _mm_xor_si128(left, right)
    }

    /// The low 64 coefficients times `x^64`.
    #[inline]
    #[target_feature(enable = "pclmulqdq")]
    pub(super) fn up(lane: Lane) -> Lane {
        _mm_slli_si128::<8>(lane)
    }

    /// The quotient by `x^64`.
    #[inline]
    #[target_feature(enable = "pclmulqdq")]
    pub(super) fn down(lane: Lane) -> Lane {
        _mm_srli_si128::<8>(lane)
    }

    /// The product of the low words.
    #[inline]
    #[target_feature(enable = "pclmulqdq")]
    pub(super) fn low_low(left: Lane, right: Lane) -> Lane {
        _mm_clmulepi64_si128::<0x00>(left, right)
    }

    /// The product of the high words.
    #[inline]
    #[target_feature(enable = "pclmulqdq")]
    pub(super) fn high_high(left: Lane, right: Lane) -> Lane {
        _mm_clmulepi64_si128::<0x11>(left, right)
    }

    /// The sum of the two products of a low and a high word.
    #[inline]
    #[target_feature(enable = "pclmulqdq")]
    pub(super) fn cross(left: Lane, right: Lane) -> Lane {
        xor(
            _mm_clmulepi64_si128::<0x10>(left, right),
            _mm_clmulepi64_si128::<0x01>(left, right),
        )
    }
}

/// The two registers of an element.
#[inline]
#[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon,aes"))]
#[cfg_attr(target_arch = "x86_64", target_feature(enable = "pclmulqdq"))]
fn load(element: &Gf256) -> [Lane; 2] {
    let [w0, w1, w2, w3] = element.0;
    [lanes::load(w0, w1), lanes::load(w2, w3)]
}

/// The element in two registers.
#[inline]
#[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon,aes"))]
#[cfg_attr(target_arch = "x86_64", target_feature(enable = "pclmulqdq"))]
fn store([low, high]: [Lane; 2]) -> Gf256 {
    let ([w0, w1], [w2, w3]) = (lanes::store(low), lanes::store(high));
    Gf256([w0, w1, w2, w3])
}

/// `sum_i a[i] * b[i]` in `GF(2^256)`, reduced once, or `None` on a CPU without
/// carry-less multiplication.
#[inline]
pub(super) fn dot<const N: usize>(a: &[Gf256; N], b: &[Gf256; N]) -> Option<Gf256> {
    if !available() {
        return None;
    }
    // SAFETY: `available` has checked the target features.
    Some(unsafe { dot_available(a, b) })
}

/// `a * value` in `GF(2^256)` for a polynomial `value` of degree below 64, or
/// `None` on a CPU without carry-less multiplication.
#[inline]
pub(super) fn mul_word(a: &Gf256, value: u64) -> Option<Gf256> {
    if !available() {
        return None;
    }
    // SAFETY: `available` has checked the target features.
    Some(unsafe { mul_word_available(a, value) })
}

/// The body of [`dot`].
#[inline]
#[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon,aes"))]
#[cfg_attr(target_arch = "x86_64", target_feature(enable = "pclmulqdq"))]
fn dot_available<const N: usize>(a: &[Gf256; N], b: &[Gf256; N]) -> Gf256 {
    let zero = lanes::load(0, 0);
    // Word products at even positions 0, 2, 4, 6 and at odd positions 1, 3, 5.
    let mut even = [zero; 4];
    let mut odd = [zero; 3];
    for (a, b) in a.iter().zip(b) {
        let (a, b) = (load(a), load(b));
        for (i, &left) in a.iter().enumerate() {
            for (j, &right) in b.iter().enumerate() {
                even[i + j] = xor(even[i + j], low_low(left, right));
                even[i + j + 1] = xor(even[i + j + 1], high_high(left, right));
                odd[i + j] = xor(odd[i + j], cross(left, right));
            }
        }
    }
    let words_01 = xor(even[0], up(odd[0]));
    let words_23 = xor(xor(even[1], down(odd[0])), up(odd[1]));
    let words_45 = xor(xor(even[2], down(odd[1])), up(odd[2]));
    let words_67 = xor(even[3], down(odd[2]));
    even.zeroize();
    odd.zeroize();
    // `x^256 = x^10 + x^5 + x^2 + 1`: word `4 + i` is folded into word `i`.
    let modulus = lanes::load(Gf256::LOW, Gf256::LOW);
    let word_5 = high_high(words_45, modulus);
    let word_7 = high_high(words_67, modulus);
    let low = xor(xor(words_01, low_low(words_45, modulus)), up(word_5));
    let high = xor(
        xor(words_23, low_low(words_67, modulus)),
        xor(down(word_5), up(word_7)),
    );
    // At most ten coefficients are left at and above `x^256`.
    store([xor(low, low_low(down(word_7), modulus)), high])
}

/// The body of [`mul_word`].
#[inline]
#[cfg_attr(target_arch = "aarch64", target_feature(enable = "neon,aes"))]
#[cfg_attr(target_arch = "x86_64", target_feature(enable = "pclmulqdq"))]
fn mul_word_available(a: &Gf256, value: u64) -> Gf256 {
    let [words_01, words_23] = load(a);
    let value = lanes::load(value, value);
    // Word products at positions 0, 1, 2 and 3.
    let mut products = [
        low_low(words_01, value),
        high_high(words_01, value),
        low_low(words_23, value),
        high_high(words_23, value),
    ];
    let low = xor(products[0], up(products[1]));
    let high = xor(products[2], xor(down(products[1]), up(products[3])));
    let word_4 = down(products[3]);
    products.zeroize();
    // Word 4 of the product, below `x^64`, is folded into words 0 and 1.
    let modulus = lanes::load(Gf256::LOW, Gf256::LOW);
    store([xor(low, low_low(word_4, modulus)), high])
}
