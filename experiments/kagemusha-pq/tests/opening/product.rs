//! Convert the terminal multilinear evaluation into a coefficient identity.
//! The verifier needs only the evaluation point and authenticated openings.

use anyhow::{Result, ensure};
use plonky2::field::{
    fft::{fft_root_table, ifft_with_options},
    polynomial::PolynomialCoeffs,
    types::Field,
};

const MAX_ROW_BITS: usize = 15;
type Split<E> = (Vec<E>, Vec<E>, E);

// For N = 2^k, write R(X) = product_i (r_i + (1-r_i) X^(2^i)).
// Its coefficients are the reversed equality weights, so the coefficient
// of X^(N-1) in C = P R is the terminal multilinear evaluation of P.
// Shift by two and separate the adjacent scalar a = C[N-2]. This puts
// the target coefficient strictly above degree N, even if the opening
// quotient's degree bound admits an original polynomial of degree N.
pub(super) fn split<E: Field>(coeffs: &[E], rows: &[E], terminal: E) -> Result<Split<E>> {
    ensure!((1..=MAX_ROW_BITS).contains(&rows.len()) && rows.len() < E::TWO_ADICITY);
    let n = 1usize << rows.len();
    ensure!(coeffs.len() == n, "invalid product geometry");

    // Zero padding to 2N prevents cyclic wrap. Both forward transforms
    // can skip their first butterfly. Reuse the roots for the inverse.
    let roots = fft_root_table::<E>(2 * n);
    let mut left = PolynomialCoeffs::zero(2 * n);
    left.coeffs[..n].copy_from_slice(coeffs);
    let mut right = super::eq_weights(rows);
    right.reverse();
    right.resize(2 * n, E::ZERO);
    let mut values = left.fft_with_options(Some(1), Some(&roots));
    let weights = PolynomialCoeffs::new(right).fft_with_options(Some(1), Some(&roots));
    for (value, weight) in values.values.iter_mut().zip(weights.values) {
        *value *= weight;
    }
    let mut low = ifft_with_options(values, None, Some(&roots)).coeffs;
    ensure!(low[n - 1] == terminal, "wrong terminal coefficient");
    let high = low.split_off(n);
    let adjacent = low[n - 2];
    low.copy_within(..n - 2, 2);
    low[..2].fill(E::ZERO);
    Ok((low, high, adjacent))
}

// Before sampling x the transcript must bind P, the row challenges, the
// terminal, both auxiliary commitments and the adjacent scalar. The caller
// authenticates the three openings P(x), A(x), H(x) at that same x.
pub(super) fn verify<E: Field>(x: E, p: E, rows: &[E], terminal: E, aux: [E; 3]) -> Result<()> {
    ensure!((1..=MAX_ROW_BITS).contains(&rows.len()) && rows.len() < E::TWO_ADICITY);
    ensure!(x.is_nonzero(), "zero product challenge");
    let mut power = x;
    let mut r = E::ONE;
    for &bit in rows {
        r *= bit + (E::ONE - bit) * power;
        power = power.square();
    }
    let [low, high, adjacent] = aux;
    ensure!(
        x.square() * p * r == low + power * (adjacent + x * (terminal + x * high)),
        "terminal product identity failed"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use plonky2::field::{
        extension::quadratic::QuadraticExtension as Quad, goldilocks_field::GoldilocksField as F,
    };
    type E = Quad<F>;

    #[test]
    fn product_matches_direct_convolution_and_binds_openings() -> Result<()> {
        let x = Quad([F::from_canonical_u32(13), F::ONE]);
        let point = [x, E::ZERO, E::ONE, x + E::ONE, -x];
        for k in 1..=point.len() {
            let rows = &point[..k];
            let n = 1usize << k;
            let p = PolynomialCoeffs::new(x.powers().take(n).collect());
            let mut expected = vec![E::ZERO; 2 * n];
            for i in 0..n {
                let weight: E = rows
                    .iter()
                    .enumerate()
                    .map(|(j, &r)| if i >> j & 1 == 1 { r } else { E::ONE - r })
                    .product();
                for (j, &c) in p.coeffs.iter().enumerate() {
                    expected[n - 1 - i + j] += c * weight;
                }
            }
            let y = expected[n - 1];
            let (low, high, adjacent) = split(&p.coeffs, rows, y)?;
            assert_eq!(&low[..2], &[E::ZERO; 2]);
            assert_eq!(&low[2..], &expected[..n - 2]);
            assert_eq!(adjacent, expected[n - 2]);
            assert_eq!(&high, &expected[n..]);
            let aux = [
                PolynomialCoeffs::new(low).eval(x),
                PolynomialCoeffs::new(high).eval(x),
                adjacent,
            ];
            let value = p.eval(x);
            verify(x, value, rows, y, aux)?;
            for j in 0..3 {
                let mut changed = aux;
                changed[j] += E::ONE;
                assert!(verify(x, value, rows, y, changed).is_err());
            }
            assert!(verify(x, value + E::ONE, rows, y, aux).is_err());
            assert!(verify(x, value, rows, y + E::ONE, aux).is_err());
            assert!(split(&p.coeffs, rows, y + E::ONE).is_err());
        }
        Ok(())
    }

    #[test]
    fn product_preserves_both_endpoints_at_full_width() -> Result<()> {
        let n = 1 << MAX_ROW_BITS;
        let rows = [E::from_canonical_u32(3); MAX_ROW_BITS];
        let mut p = PolynomialCoeffs::zero(n);
        p.coeffs[0] = E::ONE;
        p.coeffs[n - 1] = E::TWO;
        let y = rows.iter().map(|&r| E::ONE - r).product::<E>()
            + E::TWO * rows.iter().copied().product::<E>();
        let (low, high, adjacent) = split(&p.coeffs, &rows, y)?;
        let x = Quad([F::ONE, F::TWO]);
        let aux = [
            PolynomialCoeffs::new(low).eval(x),
            PolynomialCoeffs::new(high).eval(x),
            adjacent,
        ];
        verify(x, p.eval(x), &rows, y, aux)?;
        let mut changed = rows;
        changed[0] += E::ONE;
        assert!(verify(x, p.eval(x), &changed, y, aux).is_err());
        Ok(())
    }

    #[test]
    fn product_rejects_bad_dimensions_and_zero_challenge() {
        let z = E::ZERO;
        for rows in [&[][..], &[z; MAX_ROW_BITS + 1][..]] {
            assert!(split(&[], rows, z).is_err());
            assert!(verify(E::ONE, z, rows, z, [z; 3]).is_err());
        }
        assert!(split(&[z; 3], &[z], z).is_err());
        assert!(verify(z, z, &[z], z, [z; 3]).is_err());
    }
}
