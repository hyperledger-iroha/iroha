//! Four-lane butterflies for the forward and inverse ML-DSA transforms.
use core::arch::aarch64::*;

use super::{N, Poly, Q, QINV, ZETAS};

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

/// Doubling Montgomery multiplication, Algorithm 12 of Becker et al., TCHES 2022.
#[derive(Clone, Copy)]
struct Twiddle {
    root: int32x4_t,
    correction: int32x4_t,
}
impl Twiddle {
    #[inline]
    #[target_feature(enable = "neon")]
    fn new(root: int32x4_t) -> Self {
        Self {
            root,
            correction: vmulq_n_s32(root, QINV as i32),
        }
    }
    #[inline]
    #[target_feature(enable = "neon")]
    fn multiply(self, value: int32x4_t) -> int32x4_t {
        // a*root and t*q have identical low words. Their doubled high halves
        // therefore differ by exactly twice the scalar Montgomery quotient.
        // Neither root nor q can be i32::MIN, so SQDMULH cannot saturate.
        let t = vmulq_s32(value, self.correction);
        vhsubq_s32(vqdmulhq_s32(value, self.root), vqdmulhq_n_s32(t, Q))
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
fn stage<const BLOCK: usize, const INVERSE: bool>(coeffs: &mut [i32; N]) {
    let groups = N / BLOCK;
    for (i, block) in coeffs.as_chunks_mut::<BLOCK>().0.iter_mut().enumerate() {
        let root = if INVERSE {
            -ZETAS[2 * groups - 1 - i]
        } else {
            ZETAS[groups + i]
        };
        let twiddle = Twiddle::new(vdupq_n_s32(root));
        let (lo, hi) = block.split_at_mut(BLOCK / 2);
        for (lo, hi) in lo
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(hi.as_chunks_mut::<4>().0)
        {
            let (a, b) = twiddle.butterfly::<INVERSE>(load(lo), load(hi));
            store(lo, a);
            store(hi, b);
        }
    }
}

/// Fuse the two shortest butterfly stages. Each lane holds a separate four-point block.
#[inline]
#[target_feature(enable = "neon")]
fn four_point_blocks<const INVERSE: bool>(coefficients: &mut [i32; N]) {
    for (i, words) in coefficients.as_chunks_mut::<16>().0.iter_mut().enumerate() {
        let root = |index: usize, groups: usize| {
            if INVERSE {
                -ZETAS[2 * groups - 1 - index]
            } else {
                ZETAS[groups + index]
            }
        };
        let even = Twiddle::new(load(&core::array::from_fn(|lane| {
            root(8 * i + 2 * lane, 128)
        })));
        let odd = Twiddle::new(load(&core::array::from_fn(|lane| {
            root(8 * i + 2 * lane + 1, 128)
        })));
        let pair = Twiddle::new(load(&core::array::from_fn(|lane| root(4 * i + lane, 64))));
        // SAFETY: the interleaved load and store each span exactly this 16-word block.
        #[allow(unsafe_code)]
        let int32x4x4_t(a, b, c, d) = unsafe { vld4q_s32(words.as_ptr()) };
        let result = if INVERSE {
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
        };
        // SAFETY: words is an exclusive reference to the entire 16-word destination.
        #[allow(unsafe_code)]
        unsafe {
            vst4q_s32(words.as_mut_ptr(), result)
        }
    }
}

#[inline]
#[target_feature(enable = "neon")]
fn transform<const INVERSE: bool>(coeffs: &mut [i32; N]) {
    if INVERSE {
        four_point_blocks::<true>(coeffs);
        stage::<8, true>(coeffs);
        stage::<16, true>(coeffs);
        stage::<32, true>(coeffs);
        stage::<64, true>(coeffs);
        stage::<128, true>(coeffs);
        stage::<256, true>(coeffs);
        let scale = Twiddle::new(vdupq_n_s32(41_978));
        for block in coeffs.as_chunks_mut::<4>().0 {
            store(block, scale.multiply(load(block)));
        }
    } else {
        stage::<256, false>(coeffs);
        stage::<128, false>(coeffs);
        stage::<64, false>(coeffs);
        stage::<32, false>(coeffs);
        stage::<16, false>(coeffs);
        stage::<8, false>(coeffs);
        four_point_blocks::<false>(coeffs);
    }
}

pub(super) fn ntt(poly: &mut Poly) {
    // SAFETY: this module is compiled only for targets with NEON.
    #[allow(unsafe_code)]
    unsafe {
        transform::<false>(&mut poly.coeffs)
    }
}

pub(super) fn invntt_tomont(poly: &mut Poly) {
    // SAFETY: this module is compiled only for targets with NEON.
    #[allow(unsafe_code)]
    unsafe {
        transform::<true>(&mut poly.coeffs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doubling_matches_signed_montgomery_for_all_twiddles() {
        // SAFETY: this module is compiled only for targets with NEON.
        #[allow(unsafe_code)]
        unsafe {
            check_all_twiddles()
        }
    }

    #[target_feature(enable = "neon")]
    fn check_all_twiddles() {
        for zeta in ZETAS.into_iter().flat_map(|z| [z, -z]).chain([41_978]) {
            let twiddle = Twiddle::new(vdupq_n_s32(zeta));
            for input in [[i32::MIN, i32::MAX, -1, 0], [1, -Q, Q, i32::MIN + 1]] {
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
