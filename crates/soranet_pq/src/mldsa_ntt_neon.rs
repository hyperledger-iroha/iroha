//! Four-lane butterflies for the forward and inverse ML-DSA transforms.
use core::arch::aarch64::*;

use super::{INVERSE_SCALE, N, Poly, Q, VERIFICATION_ROOT, ZETAS};

#[inline]
#[target_feature(enable = "neon")]
fn load(words: &[i32; 4]) -> int32x4_t {
    // SAFETY: four initialized coefficients are available; NEON permits unaligned loads.
    #[allow(unsafe_code)]
    unsafe {
        vld1q_s32(words.as_ptr())
    }
}

#[inline]
#[target_feature(enable = "neon")]
fn store(words: &mut [i32; 4], value: int32x4_t) {
    // SAFETY: the exclusive destination holds all four lanes.
    #[allow(unsafe_code)]
    unsafe {
        vst1q_s32(words.as_mut_ptr(), value)
    }
}

/// For an even root r, k = r/q mod 2^32 (signed) is also even.
/// Write r = factor * 2^32 + k*q and store k/2 for the doubling multiply.
const fn factors(root: i32) -> [i32; 2] {
    let [factor, k] = super::root_factors(root);
    [factor, k / 2]
}

/// Each stage pair uses one root and the two children below it.
/// The inverse traverses each level in reverse and negates the roots.
const fn stage_roots<const INVERSE: bool>(groups: usize, index: usize) -> [[i32; 2]; 3] {
    if INVERSE {
        let i = 2 * groups - 1 - index;
        [
            factors(-ZETAS[i]),
            factors(-ZETAS[2 * i + 1]),
            factors(-ZETAS[2 * i]),
        ]
    } else {
        let i = groups + index;
        [
            factors(ZETAS[i]),
            factors(ZETAS[2 * i]),
            factors(ZETAS[2 * i + 1]),
        ]
    }
}

#[derive(Clone, Copy)]
struct Twiddle {
    factor: int32x4_t,
    half: int32x4_t,
}
impl Twiddle {
    #[inline]
    #[target_feature(enable = "neon")]
    fn splat([factor, half]: [i32; 2]) -> Self {
        Self {
            factor: vdupq_n_s32(factor),
            half: vdupq_n_s32(half),
        }
    }
    #[inline]
    #[target_feature(enable = "neon")]
    fn lane<const INDEX: i32>(self) -> Self {
        Self {
            factor: vdupq_laneq_s32::<INDEX>(self.factor),
            half: vdupq_laneq_s32::<INDEX>(self.half),
        }
    }
    #[inline]
    #[target_feature(enable = "neon")]
    fn multiply(self, value: int32x4_t) -> int32x4_t {
        // m = floor((value*k + 2^31)/2^32), including ties toward +infinity.
        // Thus value*k - m*2^32 is exactly the signed Montgomery correction.
        // REDC(value*r) = value*factor + m*q. The low-word operations wrap
        // modulo 2^32, and |half| <= 2^30 excludes SQRDMULH saturation.
        let m = vqrdmulhq_s32(value, self.half);
        vmlaq_n_s32(vmulq_s32(value, self.factor), m, Q)
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn butterfly<const INVERSE: bool>(
        self,
        lo: int32x4_t,
        hi: int32x4_t,
    ) -> (int32x4_t, int32x4_t) {
        if INVERSE {
            (vaddq_s32(lo, hi), self.multiply(vsubq_s32(lo, hi)))
        } else {
            let product = self.multiply(hi);
            (vaddq_s32(lo, product), vsubq_s32(lo, product))
        }
    }
}

#[inline]
#[target_feature(enable = "neon")]
fn four_point<const INVERSE: bool>(
    pair: Twiddle,
    even: Twiddle,
    odd: Twiddle,
    int32x4x4_t(a, b, c, d): int32x4x4_t,
) -> int32x4x4_t {
    if INVERSE {
        let (a, b) = even.butterfly::<true>(a, b);
        let (c, d) = odd.butterfly::<true>(c, d);
        let (a, c) = pair.butterfly::<true>(a, c);
        let (b, d) = pair.butterfly::<true>(b, d);
        int32x4x4_t(a, b, c, d)
    } else {
        let (a, c) = pair.butterfly::<false>(a, c);
        let (b, d) = pair.butterfly::<false>(b, d);
        let (a, b) = even.butterfly::<false>(a, b);
        let (c, d) = odd.butterfly::<false>(c, d);
        int32x4x4_t(a, b, c, d)
    }
}

/// Keep both radix-two stages in registers across four equal-size quarters.
#[inline]
#[target_feature(enable = "neon")]
fn paired_stages<const BLOCK: usize, const INVERSE: bool, const FUSE: bool>(coeffs: &mut [i32; N]) {
    let roots = &const {
        assert!(BLOCK.is_multiple_of(16) && N.is_multiple_of(BLOCK));
        assert!(!FUSE || (INVERSE && BLOCK == N));
        let mut table = [[[0; 4]; 2]; N / 16];
        let mut i = 0;
        while i < N / BLOCK {
            let mut r = stage_roots::<INVERSE>(N / BLOCK, i);
            if FUSE {
                r[0] = factors(VERIFICATION_ROOT);
            }
            // Two vector loads replace six scalar broadcasts. Keep the
            // last root in lane 3 so both loads span the complete vector.
            table[i][0] = [r[0][0], r[1][0], 0, r[2][0]];
            table[i][1] = [r[0][1], r[1][1], 0, r[2][1]];
            i += 1;
        }
        table
    };
    for (block, &roots) in coeffs.as_chunks_mut::<BLOCK>().0.iter_mut().zip(roots) {
        let packed = Twiddle {
            factor: load(&roots[0]),
            half: load(&roots[1]),
        };
        let pair = packed.lane::<0>();
        let even = packed.lane::<1>();
        let odd = packed.lane::<3>();
        let vectors = block.as_chunks_mut::<4>().0;
        let stride = BLOCK / 16;
        // Interleave two independent butterflies in the wider stages.
        let step = if BLOCK >= 64 { 2 } else { 1 };
        for first in (0..stride).step_by(step) {
            for j in first..first + step {
                let inputs = int32x4x4_t(
                    load(&vectors[j]),
                    load(&vectors[j + stride]),
                    load(&vectors[j + 2 * stride]),
                    load(&vectors[j + 3 * stride]),
                );
                let mut result = four_point::<INVERSE>(pair, even, odd, inputs);
                if FUSE {
                    let scale = Twiddle::splat(factors(INVERSE_SCALE));
                    result.0 = scale.multiply(result.0);
                    result.1 = scale.multiply(result.1);
                }
                store(&mut vectors[j], result.0);
                store(&mut vectors[j + stride], result.1);
                store(&mut vectors[j + 2 * stride], result.2);
                store(&mut vectors[j + 3 * stride], result.3);
            }
        }
    }
}

/// Fuse the two shortest butterfly stages. Each lane holds a separate four-point block.
#[inline]
#[target_feature(enable = "neon")]
fn four_point_blocks<const INVERSE: bool, const VERIFY: bool>(coefficients: &mut [i32; N]) {
    let roots = &const {
        // Transpose each group of four root triples at compile time so the
        // two shortest stages can use contiguous loads in either direction.
        let mut table = [[[[0; 4]; 2]; 3]; N / 16];
        let mut i = 0;
        while i < N / 4 {
            let roots = stage_roots::<INVERSE>(N / 4, i);
            let mut j = 0;
            while j < 3 {
                table[i / 4][j][0][i % 4] = roots[j][0];
                table[i / 4][j][1][i % 4] = roots[j][1];
                j += 1;
            }
            i += 1;
        }
        table
    };
    for (words, &roots) in coefficients.as_chunks_mut::<16>().0.iter_mut().zip(roots) {
        let [pair, even, odd] = roots.map(|[factor, half]| Twiddle {
            factor: load(&factor),
            half: load(&half),
        });
        // A pointwise product commutes with a common permutation. Keep
        // four-point outputs as four contiguous vectors until the inverse
        // consumes them. The little-endian dot kernel uses this same order.
        let transposed = VERIFY && cfg!(target_endian = "little");
        // SAFETY: each load and store spans exactly this 16-word block.
        #[allow(unsafe_code)]
        let inputs = unsafe {
            if transposed && INVERSE {
                vld1q_s32_x4(words.as_ptr())
            } else {
                vld4q_s32(words.as_ptr())
            }
        };
        let result = four_point::<INVERSE>(pair, even, odd, inputs);
        // SAFETY: words is an exclusive reference to the entire 16-word destination.
        #[allow(unsafe_code)]
        unsafe {
            if transposed && !INVERSE {
                vst1q_s32_x4(words.as_mut_ptr(), result)
            } else {
                vst4q_s32(words.as_mut_ptr(), result)
            }
        }
    }
}

/// The first six inverse levels are common to both final rounding intervals.
#[inline]
#[target_feature(enable = "neon")]
fn inverse_prefix<const VERIFY: bool>(coeffs: &mut [i32; N]) {
    four_point_blocks::<true, VERIFY>(coeffs);
    paired_stages::<16, true, false>(coeffs);
    paired_stages::<64, true, false>(coeffs);
}

#[inline]
#[target_feature(enable = "neon")]
fn transform<const INVERSE: bool, const VERIFY: bool>(coeffs: &mut [i32; N]) {
    if INVERSE {
        inverse_prefix::<VERIFY>(coeffs);
        paired_stages::<256, true, VERIFY>(coeffs);
        if !VERIFY {
            let scale = Twiddle::splat(factors(INVERSE_SCALE));
            for block in coeffs.as_chunks_mut::<4>().0 {
                store(block, scale.multiply(load(block)));
            }
        }
    } else {
        paired_stages::<256, false, false>(coeffs);
        finish_forward::<VERIFY>(coeffs);
    }
}

#[inline]
#[target_feature(enable = "neon")]
fn finish_forward<const VERIFY: bool>(coeffs: &mut [i32; N]) {
    paired_stages::<64, false, false>(coeffs);
    paired_stages::<16, false, false>(coeffs);
    four_point_blocks::<false, VERIFY>(coeffs);
}

/// Finish the six levels after the scaled public four-point transform.
pub(super) fn finish_verification_ntt(poly: &mut Poly) {
    // SAFETY: this module is compiled only for targets with NEON.
    #[allow(unsafe_code)]
    unsafe {
        finish_forward::<true>(&mut poly.coeffs);
    }
}

pub(super) fn ntt(poly: &mut Poly) {
    // SAFETY: this module is compiled only for targets with NEON.
    #[allow(unsafe_code)]
    unsafe {
        transform::<false, false>(&mut poly.coeffs)
    }
}

pub(super) fn invntt_tomont(poly: &mut Poly) {
    // SAFETY: this module is compiled only for targets with NEON.
    #[allow(unsafe_code)]
    unsafe {
        transform::<true, false>(&mut poly.coeffs)
    }
}

/// Transpose each 4×4 group to the verification NTT order. Applying
/// this permutation twice returns the original frequency order.
pub(in super::super) fn verification_order(poly: &mut Poly) {
    if cfg!(target_endian = "little") {
        for block in poly.coeffs.as_chunks_mut::<16>().0 {
            // SAFETY: this module requires NEON and both accesses cover
            // exactly the same, exclusively borrowed 16-word block.
            #[allow(unsafe_code)]
            unsafe {
                let columns = vld4q_s32(block.as_ptr());
                vst1q_s32_x4(block.as_mut_ptr(), columns);
            }
        }
    }
}

pub(in super::super) fn verification_ntt(poly: &mut Poly) {
    // SAFETY: this module is compiled only for targets with NEON.
    #[allow(unsafe_code)]
    unsafe {
        transform::<false, true>(&mut poly.coeffs)
    }
}

#[cfg(test)]
pub(super) fn invntt_for_verification(poly: &mut Poly) {
    // SAFETY: this module is compiled only for targets with NEON.
    #[allow(unsafe_code)]
    unsafe {
        transform::<true, true>(&mut poly.coeffs)
    }
}

/// Combine the last inverse butterfly with the hint calculation. With
/// R = 2^32, write the root as r = R·f + k·q, so x ≡ f·y modulo q. Then
///
/// `k·y − y·r/q ≡ −R·x/q (mod R)`.
///
/// Rounding −r·2³¹/q contributes less than 1/2 unit for |y| ≤ 2³¹
/// because q is odd. SQRDMULH adds at most 1/2 unit. When x ≡ 0,
/// y·r/q is an integer and the final rounding recovers it exactly.
#[inline]
#[target_feature(enable = "neon")]
fn hint_term<const ROOT: i32>(y: int32x4_t) -> int32x4_t {
    let k = super::root_factors(ROOT)[1];
    let reciprocal = const {
        let q = Q as i64;
        let rounded = (-(ROOT as i64) * (1_i64 << 31) + q / 2).div_euclid(q);
        assert!(rounded > i32::MIN as i64 && rounded <= i32::MAX as i64);
        rounded as i32
    };
    vmlaq_n_s32(vqrdmulhq_n_s32(y, reciprocal), y, k)
}

/// Let e, o and p be the ordinary roots represented by −ζ₃, −ζ₂
/// and −ζ₁. Since pe = o and −po = e, the odd branches before the
/// final scale are eb + od and ob + ed. Their sum and difference
/// have multipliers e + o and e − o. Fold 1/2 into each root so
/// only two fixed-point products are needed for both branches.
/// The roots below include the inverse scale R²/N in Montgomery form.
const fn odd_root(sum: bool) -> i32 {
    let e = -ZETAS[3] as i64;
    let o = -ZETAS[2] as i64;
    let root = if sum { e + o } else { e - o };
    let half_scale = 1_i64 << (31 - N.ilog2());
    (root * half_scale).rem_euclid(Q as i64) as i32
}

#[inline]
#[target_feature(enable = "neon")]
fn odd_hint_words(b: int32x4_t, d: int32x4_t) -> (int32x4_t, int32x4_t) {
    let sum = hint_term::<{ odd_root(true) }>(vaddq_s32(b, d));
    let diff = hint_term::<{ odd_root(false) }>(vsubq_s32(b, d));
    // Both products have error < 1, hence either combination has
    // error < 2. At an exact bin edge this error is an integer in
    // {−1,0,1}. Bias both outputs up by one unit to keep the edge
    // in its own bin. Elsewhere the gap exceeds five units.
    let biased = vaddq_s32(sum, vdupq_n_s32(1));
    (vaddq_s32(biased, diff), vsubq_s32(biased, diff))
}

/// Return h = floor(−B·x/q) mod B for B = (q − 1)/γ₂. For 32 bins h
/// occupies the top five bits. For 88 bins the whole byte holds a signed h.
///
/// Let w be the signed word from the final butterfly. Modulo R = 2³²,
/// w = −R·x/q + ε, with |ε| < 3 including the odd-branch bias. For x
/// nonzero mod q the distance to a bin edge is at least R/(B·q) > 5
/// because B divides q−1. At zero the error is nonnegative. Thus
/// floor(B·w/R) is exact modulo B, also when w wraps around ±R/2.
///
/// For B = 88, SQDMULH by 44·2²⁴ puts floor(88·w/R) in the high
/// byte, in [−44, 43]. Taking the upper byte after the first floor
/// discards 24 fractional bits without another rounding.
pub(super) fn inverse_hint_bytes<const BINS: i32>(poly: &mut Poly) -> [u8; N] {
    const {
        assert!(BINS == 32 || BINS == 88);
        assert!((Q - 1) % BINS == 0 && (1_i64 << 32) > 5 * BINS as i64 * Q as i64);
    }
    // SAFETY: this module requires NEON. Each four-vector group produces
    // 16 consecutive bytes in each of the four 64-byte output quarters.
    #[allow(unsafe_code)]
    unsafe {
        inverse_prefix::<true>(&mut poly.coeffs);
        // Six levels bound each magnitude by 64 × 7,374,362.
        // The remaining four-term sums, including b ± d, fit in
        // 256 × 7,374,362 = 1,887,836,672 < 2³¹.
        let vectors = poly.coeffs.as_chunks::<4>().0;
        let block = |j: usize| {
            let x = load(&vectors[j]);
            let y = load(&vectors[j + 16]);
            let z = load(&vectors[j + 32]);
            let w = load(&vectors[j + 48]);
            let a = vaddq_s32(x, y);
            let b = vsubq_s32(x, y);
            let c = vaddq_s32(z, w);
            let d = vsubq_s32(z, w);
            let (left, right) = odd_hint_words(b, d);
            let words = [
                hint_term::<INVERSE_SCALE>(vaddq_s32(a, c)),
                left,
                hint_term::<VERIFICATION_ROOT>(vsubq_s32(a, c)),
                right,
            ];
            if BINS == 88 {
                words.map(|word| vqdmulhq_n_s32(word, 44 << 24))
            } else {
                words
            }
        };
        // Narrow while the butterflies are resident. On little-endian
        // CPUs each unzip selects the upper half of every lane.
        let pair = |i| {
            let lo = block(i);
            let hi = block(i + 1);
            let upper = |k: usize| {
                if cfg!(target_endian = "little") {
                    vuzp2q_s16(vreinterpretq_s16_s32(lo[k]), vreinterpretq_s16_s32(hi[k]))
                } else {
                    vshrn_high_n_s32::<16>(vshrn_n_s32::<16>(lo[k]), hi[k])
                }
            };
            [upper(0), upper(1), upper(2), upper(3)]
        };
        let mut result = [0; N];
        for first in (0..16).step_by(4) {
            let lo = pair(first);
            let hi = pair(first + 2);
            for k in 0..4 {
                let bytes = if cfg!(target_endian = "little") {
                    vuzp2q_u8(vreinterpretq_u8_s16(lo[k]), vreinterpretq_u8_s16(hi[k]))
                } else {
                    vreinterpretq_u8_s8(vshrn_high_n_s16::<8>(vshrn_n_s16::<8>(lo[k]), hi[k]))
                };
                vst1q_u8(result.as_mut_ptr().add(64 * k + 4 * first), bytes);
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_point_hint_matches_every_rounding_boundary() {
        fn check<const ROOT: i32>(bins: i32) {
            let q = i64::from(Q);
            // Invert the ordinary multiplier to place outputs on either
            // side of every boundary for every signed lift of the input.
            let factor = i64::from(super::super::root_factors(ROOT)[0]);
            let mut inverse = 1;
            for i in (0..23).rev() {
                inverse = inverse * inverse % q;
                if (q - 2) & (1 << i) != 0 {
                    inverse = inverse * factor % q;
                }
            }
            assert_eq!((factor * inverse).rem_euclid(q), 1);
            for boundary in 0..i64::from(bins) {
                for lift in -257..=256 {
                    let inputs = [-1, 0, 1, 2].map(|offset| {
                        let x = boundary * ((q - 1) / i64::from(bins)) + offset;
                        let y = (x * inverse).rem_euclid(q) + lift * q;
                        i32::try_from(y.clamp(i64::from(i32::MIN), i64::from(i32::MAX))).unwrap()
                    });
                    let mut out = [0; 4];
                    // SAFETY: this module is built only for NEON targets.
                    #[allow(unsafe_code)]
                    unsafe {
                        store(&mut out, hint_term::<ROOT>(load(&inputs)));
                    }
                    assert_eq!(
                        out.map(
                            |v| (((i64::from(v) * i64::from(bins)) >> 32) as i32).rem_euclid(bins)
                        ),
                        inputs.map(|y| {
                            let raw = i64::from(y) * i64::from(ROOT);
                            let x = super::super::montgomery_reduce(raw).rem_euclid(Q);
                            (-bins * x).div_euclid(Q).rem_euclid(bins)
                        })
                    );
                }
            }
        }
        for bins in [32, 88] {
            check::<INVERSE_SCALE>(bins);
            check::<VERIFICATION_ROOT>(bins);
            check::<{ odd_root(true) }>(bins);
            check::<{ odd_root(false) }>(bins);
        }
    }

    #[test]
    fn odd_hint_words_preserve_cancellation_and_extreme_sums() {
        use super::super::{montgomery_reduce, root_factors};
        const BOUND: i32 = 128 * 7_374_362;
        let q = i64::from(Q);
        let p = i64::from(root_factors(-ZETAS[1])[0]);
        let multiply = |x: i32, r: i32| montgomery_reduce(i64::from(x) * i64::from(r));
        for i in -512i32..=512 {
            let v = (i * 1_800_001).clamp(-BOUND, BOUND);
            // Choose b ≡ −pd so eb + od vanishes. Reversing the
            // coefficients forces cancellation on the other branch.
            let b0 = i32::try_from((-p * i64::from(v)).rem_euclid(q)).unwrap();
            let b = [b0, v, BOUND, -BOUND];
            let d = [v, b0, BOUND, BOUND];
            let mut left = [0; 4];
            let mut right = [0; 4];
            // SAFETY: this module is built only for NEON targets.
            #[allow(unsafe_code)]
            unsafe {
                let (x, y) = odd_hint_words(load(&b), load(&d));
                store(&mut left, x);
                store(&mut right, y);
            }
            for j in 0..4 {
                // Compare to the two ordinary inverse butterflies.
                let u = multiply(b[j], -ZETAS[3]);
                let w = multiply(d[j], -ZETAS[2]);
                for bins in [32, 88] {
                    let code = |x: i32| (-bins * x).div_euclid(Q).rem_euclid(bins);
                    let actual =
                        |v: i32| (((i64::from(v) * i64::from(bins)) >> 32) as i32).rem_euclid(bins);
                    assert_eq!(actual(left[j]), code(multiply(u + w, INVERSE_SCALE)));
                    assert_eq!(actual(right[j]), code(multiply(u - w, VERIFICATION_ROOT)));
                }
            }
        }
    }

    #[test]
    fn inverse_bytes_match_both_sides_of_every_bin() {
        fn check<const BINS: i32>() {
            let gamma = (Q - 1) / BINS;
            for boundary in 0..BINS {
                let values =
                    core::array::from_fn(|i| (boundary * gamma + i as i32 - 128).rem_euclid(Q));
                let mut row = Poly { coeffs: values };
                verification_ntt(&mut row);
                for x in &mut row.coeffs {
                    *x = super::super::montgomery_reduce(i64::from(*x));
                }
                let encoded = inverse_hint_bytes::<BINS>(&mut row);
                for (byte, x) in encoded.into_iter().zip(values) {
                    let h = if BINS == 32 {
                        i32::from(byte >> 3)
                    } else {
                        let signed = i32::from(byte as i8);
                        assert!((-44..44).contains(&signed));
                        signed.rem_euclid(88)
                    };
                    assert_eq!(h, (-BINS * x).div_euclid(Q).rem_euclid(BINS));
                }
            }
        }
        check::<32>();
        check::<88>();
    }

    #[test]
    fn rounded_products_match_signed_montgomery_at_ties_and_extremes() {
        // SAFETY: this module is compiled only for targets with NEON.
        #[allow(unsafe_code)]
        unsafe {
            check_all_twiddles()
        }
    }

    #[target_feature(enable = "neon")]
    fn check_all_twiddles() {
        for zeta in ZETAS
            .into_iter()
            .flat_map(|z| [z, -z])
            .chain([INVERSE_SCALE, VERIFICATION_ROOT])
        {
            let twiddle = Twiddle::splat(factors(zeta));
            // q^-1 is odd. For a nonzero root, this input puts bit 31
            // alone in the correction's low word, an exact rounding tie.
            let tie = if zeta == 0 {
                0
            } else {
                1 << (31 - zeta.trailing_zeros())
            };
            for input in [
                [i32::MIN, i32::MAX, -1, 0],
                [1, -Q, Q, i32::MIN + 1],
                [tie, -tie, tie - 1, tie + 1],
            ] {
                let mut out = [0; 4];
                store(&mut out, twiddle.multiply(load(&input)));
                assert_eq!(
                    out,
                    input.map(|a| super::super::montgomery_reduce(i64::from(a) * i64::from(zeta)))
                );
            }
        }
    }
}
