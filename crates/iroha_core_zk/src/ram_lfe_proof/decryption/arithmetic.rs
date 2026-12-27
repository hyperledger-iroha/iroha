//! Check one coefficient of the affine BGV decryption or public-key equation
//! at a single 50-bit prime. The caller binds each carry and intermediate
//! bit and enforces the ternary encoding and the centered magnitude bound.

use iroha_zkp_vole::{field::Gf256, quicksilver::ConstraintSystem};
use zeroize::Zeroizing;

use super::super::execution::machine::add;

const WIDTH: usize = 50;
const ACCUMULATOR: usize = 66;
const MAX_DEGREE: usize = 32_768;
const MAX_MAGNITUDE_BITS: usize = 320;

/// Each reduction step binds 51 subtraction carries and 50 selected bits.
/// The signed adjustment binds 50 carries and 50 selected bits. Each secret
/// coefficient and the final adjustment use one 66-bit addition.
pub(super) const fn bindings(n: usize, magnitude_bits: usize) -> usize {
    (n + 1) * ACCUMULATOR + 2 * WIDTH + (magnitude_bits + ACCUMULATOR) * (2 * WIDTH + 1)
}

/// Direct zero checks on the final remainder, excluding the bindings.
pub(super) const fn constraints(_n: usize, _magnitude_bits: usize) -> usize {
    WIDTH
}

/// Reduce little-endian bits modulo a 50-bit prime from the most significant
/// bit down. After each shift the candidate is below 2q. The carry of
/// candidate + 2^51 - q selects the subtracted result.
pub(in crate::ram_lfe_proof) fn remainder<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    modulus: u64,
    bits: &[C::Value],
) -> Zeroizing<Vec<C::Value>> {
    let offset = (1_u64 << (WIDTH + 1)) - modulus;
    let minus: [C::Value; WIDTH + 1] = std::array::from_fn(|i| cs.bit(offset & (1 << i) != 0));
    let mut result = Zeroizing::new(vec![cs.bit(false); WIDTH]);
    let mut shifted = Zeroizing::new(vec![cs.bit(false); WIDTH + 1]);
    for &bit in bits.iter().rev() {
        shifted[0] = bit;
        shifted[1..].copy_from_slice(&result);
        let reduced = add(cs, bind, &shifted, &minus, false);
        for i in 0..WIDTH {
            result[i] = bind(
                cs,
                cs.mul_add(
                    reduced[WIDTH + 1],
                    cs.add(shifted[i], reduced[i]),
                    shifted[i],
                ),
            );
        }
    }
    result
}

/// Enforce `constant + (mask * secret)[index] = (-1)^negative * magnitude`
/// modulo the public prime, in the ring with `X^n = -1`. Each ternary
/// coefficient is a disjoint pair of positive and negative indicator bits.
pub(super) fn check<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    modulus: u64,
    public_constant: u64,
    mask: &[u64],
    index: usize,
    secret: &[C::Value],
    negative: C::Value,
    magnitude: &[C::Value],
) {
    let n = mask.len();
    if !(1..=MAX_DEGREE).contains(&n)
        || index >= n
        || secret.len() != 2 * n
        || !(1..=MAX_MAGNITUDE_BITS).contains(&magnitude.len())
        || !(1_u64 << (WIDTH - 1)..1_u64 << WIDTH).contains(&modulus)
        || public_constant >= modulus
        || mask.iter().any(|&x| x >= modulus)
    {
        cs.constrain(cs.bit(true));
        return;
    }

    // At most n + 2 terms, each at most q, fit in 66 bits. Only public
    // indices and public mask bits select operations on the secret wires.
    let mut sum = Zeroizing::new(vec![cs.bit(false); ACCUMULATOR]);
    let mut term = Zeroizing::new(vec![cs.bit(false); ACCUMULATOR]);
    for (i, value) in sum[..WIDTH].iter_mut().enumerate() {
        *value = cs.bit(public_constant & (1 << i) != 0);
    }
    for (j, pair) in secret.chunks_exact(2).enumerate() {
        let coefficient = mask[(index + n - j) % n];
        let opposite = if coefficient == 0 {
            0
        } else {
            modulus - coefficient
        };
        // Terms of degree index + n change sign when reduced by X^n + 1.
        let (plus, minus) = if j > index {
            (opposite, coefficient)
        } else {
            (coefficient, opposite)
        };
        for (i, bit) in term[..WIDTH].iter_mut().enumerate() {
            *bit = match (plus & (1 << i) != 0, minus & (1 << i) != 0) {
                (false, false) => cs.bit(false),
                (true, false) => pair[0],
                (false, true) => pair[1],
                (true, true) => cs.add(pair[0], pair[1]),
            };
        }
        sum = add(cs, bind, &sum[..ACCUMULATOR], &term, false);
    }

    // Move the signed right side to the left. For a positive magnitude add
    // q - r (including q for r = 0), and for a negative magnitude add r.
    let r = remainder(cs, bind, modulus, magnitude);
    let q: [C::Value; WIDTH] = std::array::from_fn(|i| cs.bit(modulus & (1 << i) != 0));
    let inverted = Zeroizing::new(
        r.iter()
            .map(|&bit| cs.add_bit(bit, true))
            .collect::<Vec<_>>(),
    );
    let complement = add(cs, bind, &q, &inverted, true);
    for i in 0..WIDTH {
        term[i] = bind(
            cs,
            cs.mul_add(negative, cs.add(r[i], complement[i]), complement[i]),
        );
    }
    sum = add(cs, bind, &sum[..ACCUMULATOR], &term, false);
    let residual = remainder(cs, bind, modulus, &sum[..ACCUMULATOR]);
    for &bit in residual.iter() {
        cs.constrain(bit);
    }
}

#[cfg(test)]
mod tests {
    use iroha_fhe::{bgv::BgvCandidate, modular::mod_pow_u64, ntt::negacyclic_multiply_ntt};

    use super::*;
    use crate::ram_lfe_proof::circuit::Trace;

    fn bits(value: u64) -> [bool; 320] {
        std::array::from_fn(|i| i < 64 && value & (1 << i) != 0)
    }

    fn accepts(
        q: u64,
        constant: u64,
        mask: &[u64],
        index: usize,
        secret: &[bool],
        negative: bool,
        magnitude: &[bool],
    ) -> bool {
        let mut trace = Trace::empty(0);
        let mut count = 0;
        check(
            &mut trace,
            &mut |_, bit| {
                count += 1;
                bit
            },
            q,
            constant,
            mask,
            index,
            secret,
            negative,
            magnitude,
        );
        assert_eq!(count, bindings(mask.len(), magnitude.len()));
        assert_eq!(trace.constraints, constraints(mask.len(), magnitude.len()));
        !trace.invalid
    }

    #[test]
    fn full_affine_row_matches_native_negacyclic_product() {
        let profile = BgvCandidate::AffineF257.review_parameters().unwrap();
        let n = 1_usize << profile.log_degree;
        let q = profile.main_primes[0];
        assert_eq!(n, 32_768);
        assert_eq!(bindings(n, 320), 2_201_840);
        assert_eq!(constraints(n, 320), 50);
        let mask: Vec<_> = (0..n).map(|i| q - 1 - i as u64 * 123_457).collect();
        let mut secret = Zeroizing::new(vec![false; 2 * n]);
        let mut native = Zeroizing::new(vec![0; n]);
        for (i, pair) in secret.chunks_exact_mut(2).enumerate() {
            pair[0] = i % 3 == 0;
            pair[1] = i % 3 == 1;
            native[i] = [1, q - 1, 0][i % 3];
        }
        let product = Zeroizing::new(
            negacyclic_multiply_ntt(&mask, &native, profile.main_roots[0], q).unwrap(),
        );
        let index = n / 2 + 1;
        let magnitude = bits((product[index] + q - 1) % q);
        assert!(accepts(q, q - 1, &mask, index, &secret, false, &magnitude));
        assert!(!accepts(q, 0, &mask, index, &secret, false, &magnitude));

        // At the last coefficient no term wraps. All n + 1 terms equal
        // q - 1, so this sum exceeds u64 and has residue -(n + 1).
        for pair in secret.chunks_exact_mut(2) {
            pair.copy_from_slice(&[true, false]);
        }
        assert!(u128::from(q - 1) * (n as u128 + 1) > u128::from(u64::MAX));
        assert!(accepts(
            q,
            q - 1,
            &vec![q - 1; n],
            n - 1,
            &secret,
            true,
            &bits(n as u64 + 1),
        ));
    }

    #[test]
    fn signed_row_checks_wraparound_and_every_argument() {
        let q = BgvCandidate::AffineF257
            .review_parameters()
            .unwrap()
            .main_primes[1];
        let mask = [31, 43, 17, 0];
        let mut secret = [true, false, false, true, false, false, true, false];
        // For 1 - X + X^3 the first coefficient is 7 + 31 - 43 = -5.
        assert!(accepts(q, 7, &mask, 0, &secret, true, &bits(5)));
        assert!(accepts(q, 7, &mask, 0, &secret, true, &bits(q + 5)));
        assert!(accepts(q, 7, &mask, 0, &secret, false, &bits(q - 5)));
        assert!(!accepts(q, 7, &mask, 0, &secret, false, &bits(5)));
        assert!(!accepts(q, 7, &mask, 0, &secret, true, &bits(6)));
        assert!(!accepts(q, 7, &mask, 1, &secret, true, &bits(5)));
        assert!(accepts(q, 7, &mask, 3, &secret, false, &bits(21)));
        assert!(!accepts(q, 7, &[31, 44, 17, 0], 0, &secret, true, &bits(5)));
        secret[0] = false;
        assert!(!accepts(q, 7, &mask, 0, &secret, true, &bits(5)));
    }

    #[test]
    fn reductions_cover_zero_one_and_the_full_magnitude_width() {
        let q = BgvCandidate::AffineF257
            .review_parameters()
            .unwrap()
            .main_primes[2];
        let zero = [false; 2];
        for sign in [false, true] {
            assert!(accepts(q, 0, &[0], 0, &zero, sign, &[false]));
            assert!(accepts(q, 0, &[0], 0, &zero, sign, &bits(q)));
        }
        assert!(accepts(q, q - 1, &[0], 0, &zero, true, &[true]));
        let expected = (mod_pow_u64(2, 320, q) + q - 1) % q;
        let mut wide = [true; 320];
        assert!(accepts(q, expected, &[0], 0, &zero, false, &wide));
        wide[319] = false;
        assert!(!accepts(q, expected, &[0], 0, &zero, false, &wide));
    }

    #[test]
    fn malformed_public_shape_fails_before_any_binding() {
        let q = BgvCandidate::AffineF257
            .review_parameters()
            .unwrap()
            .main_primes[0];
        for (modulus, constant, coefficient, index, secret_bits, width) in [
            (q, q, 0, 0, 2, 1),
            (q, 0, q, 0, 2, 1),
            (q, 0, 0, 1, 2, 1),
            (q, 0, 0, 0, 1, 1),
            (q, 0, 0, 0, 2, 0),
            (q, 0, 0, 0, 2, 321),
            (1 << 48, 0, 0, 0, 2, 1),
            (1 << 50, 0, 0, 0, 2, 1),
        ] {
            let mut trace = Trace::empty(0);
            check(
                &mut trace,
                &mut |_, _| unreachable!("malformed public row"),
                modulus,
                constant,
                &[coefficient],
                index,
                &vec![false; secret_bits],
                false,
                &vec![false; width],
            );
            assert!(trace.invalid);
        }
    }
}
