//! Small, fixed-arity multiscalar products for public partial-proof verification.

use blstrs::{G1Affine, G1Projective, G2Affine, G2Projective, Scalar};
use group::{Curve as _, Group as _};

// blst exposes separate functions for the two groups. Each proof equation has
// a fixed number of terms. Use only for public scalars and subgroup points.
macro_rules! proof_msm {
    ($name:ident, $bounded:ident, $affine:ty, $projective:ty, $terms:literal,
     $words:literal, $scratch_size:path, $multiply:path) => {
        pub(super) fn $name(points: [$affine; $terms], scalars: [Scalar; $terms]) -> $affine {
            $bounded(points, scalars, &mut [0; $words])
        }

        #[allow(unsafe_code)]
        fn $bounded(
            points: [$affine; $terms],
            scalars: [Scalar; $terms],
            scratch: &mut [blst::limb_t],
        ) -> $affine {
            // SAFETY: this size query takes only the fixed, nonzero point count.
            if unsafe { $scratch_size($terms) } > size_of_val(scratch) {
                return points
                    .into_iter()
                    .zip(scalars)
                    .map(|(point, scalar)| <$projective>::from(point) * scalar)
                    .fold(<$projective>::identity(), |sum, term| sum + term)
                    .to_affine();
            }
            let point_ptrs = points
                .each_ref()
                .map(|point| core::ptr::from_ref(point.as_ref()));
            let scalar_bytes = scalars.map(|scalar| scalar.to_bytes_le());
            let scalar_ptrs = scalar_bytes.each_ref().map(|bytes| bytes.as_ptr());
            let mut sum = <$projective>::identity();
            // SAFETY: each pointer refers to a live, distinct array element.
            // blstrs supplies the native point representations. blst reads 255
            // bits from each 32-byte LE scalar and writes to limb-aligned
            // scratch of at least the queried byte size and one native result.
            unsafe {
                $multiply(
                    sum.as_mut(),
                    point_ptrs.as_ptr(),
                    $terms,
                    scalar_ptrs.as_ptr(),
                    255,
                    scratch.as_mut_ptr(),
                );
            }
            sum.to_affine()
        }
    };
}

proof_msm!(
    g1,
    g1_with_scratch,
    G1Affine,
    G1Projective,
    3,
    48,
    blst::blst_p1s_mult_pippenger_scratch_sizeof,
    blst::blst_p1s_mult_pippenger
);
proof_msm!(
    g2,
    g2_with_scratch,
    G2Affine,
    G2Projective,
    4,
    96,
    blst::blst_p2s_mult_pippenger_scratch_sizeof,
    blst::blst_p2s_mult_pippenger
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_allocations::without_allocations;

    #[test]
    fn public_msms_match_both_proof_equations_without_allocating() {
        // Distinct bases and negative challenges exercise the subtraction on
        // the right of each original equation. -1 sets bit 254 of the scalar.
        let g1 = G1Projective::generator();
        let g2 = G2Projective::generator();
        let [message_h0, message_h1, sigma] =
            [2, 5, 11_u64].map(|n| (g1 * Scalar::from(n)).to_affine());
        let [generator, generator_h, generator_v, public_share] =
            [1, 3, 7, 13_u64].map(|n| (g2 * Scalar::from(n)).to_affine());
        let zero = Scalar::from(0_u64);
        let one = Scalar::from(1_u64);
        for (z_s, z_r, z_u, challenge) in [
            (zero, zero, zero, zero),
            (one, zero, -one, one),
            (-one, one, zero, -one),
            (Scalar::from(5_u64), Scalar::from(9_u64), -one, zero),
        ] {
            let expected_y = (G1Projective::from(message_h0) * z_s
                + G1Projective::from(message_h1) * z_r
                - G1Projective::from(sigma) * challenge)
                .to_affine();
            let expected_x = (G2Projective::from(generator) * z_s
                + G2Projective::from(generator_h) * z_r
                + G2Projective::from(generator_v) * z_u
                - G2Projective::from(public_share) * challenge)
                .to_affine();
            without_allocations(|| {
                for actual in [
                    super::g1([message_h0, message_h1, sigma], [z_s, z_r, -challenge]),
                    g1_with_scratch(
                        [message_h0, message_h1, sigma],
                        [z_s, z_r, -challenge],
                        &mut [],
                    ),
                ] {
                    assert_eq!(actual, expected_y);
                    assert_ne!(actual, (G1Projective::from(expected_y) + g1).to_affine());
                }
                for actual in [
                    super::g2(
                        [generator, generator_h, generator_v, public_share],
                        [z_s, z_r, z_u, -challenge],
                    ),
                    g2_with_scratch(
                        [generator, generator_h, generator_v, public_share],
                        [z_s, z_r, z_u, -challenge],
                        &mut [],
                    ),
                ] {
                    assert_eq!(actual, expected_x);
                    assert_ne!(actual, (G2Projective::from(expected_x) + g2).to_affine());
                }
            });
        }
    }
    #[test]
    fn zero_and_opposite_bases_cancel_with_full_width_scalars() {
        let g1 = G1Projective::generator();
        let g2 = G2Projective::generator();
        let zero1 = G1Projective::identity().to_affine();
        let zero2 = G2Projective::identity().to_affine();
        let high = -Scalar::from(1_u64);
        without_allocations(|| {
            assert_eq!(
                super::g1([zero1, g1.to_affine(), (-g1).to_affine()], [high; 3]),
                zero1
            );
            assert_eq!(
                super::g2([g2.to_affine(), zero2, (-g2).to_affine(), zero2], [high; 4]),
                zero2
            );
        });
    }
}
