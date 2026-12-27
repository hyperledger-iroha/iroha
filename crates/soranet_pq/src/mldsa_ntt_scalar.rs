//! Portable four-point ML-DSA butterflies.
use super::{INVERSE_SCALE, N, Poly, Q, VERIFICATION_ROOT, ZETAS, root_factors};

/// Lay out f and k separately in traversal order, including for the inverse.
#[inline]
fn root<const INVERSE: bool>(groups: usize, index: usize) -> [i32; 2] {
    let table = &const {
        let mut entries = [[0; N]; 2];
        let mut count = 1;
        while count < N {
            let mut i = 0;
            while i < count {
                let zeta = if INVERSE {
                    -ZETAS[2 * count - 1 - i]
                } else {
                    ZETAS[count + i]
                };
                [entries[0][count + i], entries[1][count + i]] = root_factors(zeta);
                i += 1;
            }
            count *= 2;
        }
        entries
    };
    [table[0][groups + index], table[1][groups + index]]
}

#[inline]
fn multiply(x: i32, [f, k]: [i32; 2]) -> i32 {
    // The signed low word of x*k is x*k − m*2^32, including at ties.
    // The exact Montgomery quotient x*f + m*q fits in i32, even though
    // the individual products only need their low words.
    let m = ((i64::from(x) * i64::from(k) + (1_i64 << 31)) >> 32) as i32;
    x.wrapping_mul(f).wrapping_add(m.wrapping_mul(Q))
}

#[inline]
fn butterfly<const INVERSE: bool>(a: i32, b: i32, root: [i32; 2]) -> (i32, i32) {
    if INVERSE {
        (a + b, multiply(a - b, root))
    } else {
        let y = multiply(b, root);
        (a + y, a - y)
    }
}

#[inline]
fn paired_stages<const STRIDE: usize, const INVERSE: bool, const FUSE: bool>(poly: &mut Poly) {
    const {
        assert!(N.is_multiple_of(4 * STRIDE));
        assert!(!FUSE || (INVERSE && 4 * STRIDE == N));
    }
    let groups = N / (4 * STRIDE);
    let lines = poly.coeffs.as_chunks_mut::<STRIDE>().0;
    for (i, [a, b, c, d]) in lines.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let parent = if FUSE {
            root_factors(VERIFICATION_ROOT)
        } else {
            root::<INVERSE>(groups, i)
        };
        let even = root::<INVERSE>(2 * groups, 2 * i);
        let odd = root::<INVERSE>(2 * groups, 2 * i + 1);
        for j in 0..STRIDE {
            if INVERSE {
                (a[j], b[j]) = butterfly::<true>(a[j], b[j], even);
                (c[j], d[j]) = butterfly::<true>(c[j], d[j], odd);
                (a[j], c[j]) = butterfly::<true>(a[j], c[j], parent);
                (b[j], d[j]) = butterfly::<true>(b[j], d[j], parent);
                if FUSE {
                    a[j] = multiply(a[j], root_factors(INVERSE_SCALE));
                    b[j] = multiply(b[j], root_factors(INVERSE_SCALE));
                }
            } else {
                (a[j], c[j]) = butterfly::<false>(a[j], c[j], parent);
                (b[j], d[j]) = butterfly::<false>(b[j], d[j], parent);
                (a[j], b[j]) = butterfly::<false>(a[j], b[j], even);
                (c[j], d[j]) = butterfly::<false>(c[j], d[j], odd);
            }
        }
    }
}

pub(super) fn ntt(poly: &mut Poly) {
    paired_stages::<64, false, false>(poly);
    finish_verification_ntt(poly);
}

/// The final six stages are shared with the scaled verification transforms.
#[inline]
pub(super) fn finish_verification_ntt(poly: &mut Poly) {
    paired_stages::<16, false, false>(poly);
    paired_stages::<4, false, false>(poly);
    paired_stages::<1, false, false>(poly);
}

#[inline]
fn inverse<const VERIFY: bool>(poly: &mut Poly) {
    paired_stages::<1, true, false>(poly);
    paired_stages::<4, true, false>(poly);
    paired_stages::<16, true, false>(poly);
    paired_stages::<64, true, VERIFY>(poly);
    if !VERIFY {
        for x in &mut poly.coeffs {
            *x = multiply(*x, root_factors(INVERSE_SCALE));
        }
    }
}

pub(super) fn invntt_tomont(poly: &mut Poly) {
    inverse::<false>(poly);
}

pub(super) fn invntt_for_verification(poly: &mut Poly) {
    inverse::<true>(poly);
}

#[cfg(test)]
mod tests {
    use super::super::montgomery_reduce;
    use super::*;

    #[test]
    fn rounded_scalar_products_match_signed_montgomery_at_ties_and_extremes() {
        for zeta in ZETAS
            .into_iter()
            .flat_map(|z| [z, -z])
            .chain([INVERSE_SCALE, VERIFICATION_ROOT])
        {
            let split = root_factors(zeta);
            // q^-1 is odd. The low word of ±tie*k is 0x80000000.
            let tie = if zeta == 0 {
                0
            } else {
                1 << (31 - zeta.trailing_zeros())
            };
            for input in [
                i32::MIN,
                i32::MAX,
                -1,
                0,
                1,
                -Q,
                Q,
                i32::MIN + 1,
                tie,
                -tie,
                tie - 1,
                tie + 1,
            ] {
                assert_eq!(
                    multiply(input, split),
                    montgomery_reduce(i64::from(input) * i64::from(zeta)),
                );
            }
        }
    }

    #[test]
    fn paired_scalar_stages_match_direct_radix_two() {
        // Evaluate one radix-two level at a time with the ordinary signed
        // Montgomery reduction, independent of the precomputed factors.
        for inverse in [false, true] {
            let mut state = 0x4487_0065_u32;
            for _ in 0..12 {
                let mut reference = Poly::default();
                for x in &mut reference.coeffs {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    *x = (state % (2 * Q - 1) as u32) as i32 - (Q - 1);
                }
                let mut actual = reference.clone();
                for stage in 0..N.ilog2() {
                    let groups = if inverse {
                        N >> (stage + 1)
                    } else {
                        1 << stage
                    };
                    let size = N / groups;
                    for (i, block) in reference.coeffs.chunks_exact_mut(size).enumerate() {
                        let z = if inverse {
                            -ZETAS[2 * groups - 1 - i]
                        } else {
                            ZETAS[groups + i]
                        };
                        let scale = |x: i32| montgomery_reduce(i64::from(z) * i64::from(x));
                        let (lo, hi) = block.split_at_mut(size / 2);
                        for (a, b) in lo.iter_mut().zip(hi) {
                            (*a, *b) = if inverse {
                                (*a + *b, scale(*a - *b))
                            } else {
                                let y = scale(*b);
                                (*a + y, *a - y)
                            };
                        }
                    }
                }
                if inverse {
                    for x in &mut reference.coeffs {
                        *x = montgomery_reduce(i64::from(*x) * i64::from(INVERSE_SCALE));
                    }
                    invntt_tomont(&mut actual);
                } else {
                    ntt(&mut actual);
                }
                assert_eq!(actual.coeffs, reference.coeffs);
            }
        }
    }
}
