//! Conditional mask translation for one Z column shared by both claims.
//! The points and batching weights are fixed before choosing the translation.
//! This test does not cover committed roots or adaptive Fiat–Shamir queries.

use super::*;
use plonky2::field::{interpolation::interpolant, polynomial::PolynomialCoeffs, types::Sample};

#[test]
fn shared_column_preserves_both_claims_openings_and_batched_polynomials() {
    type Poly = PolynomialCoeffs<E>;
    let z = E::from_basefield_array([F::TWO, F::ONE]);
    let gz = z * E::primitive_root_of_unity(LOG_N);
    let conjugate = |a: E| E::from_basefield_array([a.0[0], -a.0[1]]);
    let roots = [z, gz, conjugate(z), conjugate(gz)];
    let linear = |a: E| Poly::new(vec![-a, E::ONE]);
    let divisor = &linear(z) * &linear(gz);
    let both = (&divisor * &(&linear(roots[2]) * &linear(roots[3]))).trimmed();
    assert_eq!(both.len(), 5);

    // Change the highest coefficient of f while preserving both claims.
    let mut df = Poly::zero(N);
    df.coeffs[N - both.len()..].copy_from_slice(&both.coeffs);
    let mut domain = F::primitive_root_of_unity(DEPTH)
        .powers()
        .map(|w| E::from(w * F::coset_shift()));
    let queries: Vec<_> = domain.by_ref().take(QUERIES).collect();
    let constraints: Vec<_> = queries
        .iter()
        .map(|&x| (x, -df.eval(x) / x.exp_power_of_2(LOG_N)))
        .chain(roots.map(|a| (a, E::ZERO)))
        .collect();
    assert_eq!(constraints.len(), TAIL);
    let dr = interpolant(&constraints).padded(TAIL);
    for delta in [&df, &dr] {
        assert!(delta.coeffs.iter().all(|c| c.0[1] == F::ZERO));
        for a in roots {
            assert_eq!(delta.eval(a), E::ZERO);
        }
    }

    let f = PolynomialCoeffs::new(F::rand_vec(N)).to_extension::<2>();
    let r = PolynomialCoeffs::new(F::rand_vec(TAIL)).to_extension::<2>();
    let low = Poly::new(E::rand_vec(N - 1));
    let high = Poly::new(E::rand_vec(TAIL - 1));
    let f2 = &f + &df;
    let r2 = &r + &dr;
    for a in [z, gz] {
        assert_eq!(f.eval(a), f2.eval(a));
    }

    let u = E::from_basefield_array([F::ONE, F::TWO]);
    let v = E::from_basefield_array([F::TWO, -F::ONE]);
    let quotient = |p: &Poly| &(&p.divide_by_linear(z) * u) + &(&p.divide_by_linear(gz) * v);
    let low2 = &low - &quotient(&df);
    let high2 = &high - &quotient(&dr);
    assert_eq!((low2.len(), high2.len()), (N - 1, TAIL - 1));

    // Compare all coefficients of T and H. Compute H by clearing both
    // denominators independently of the two divisions in the translation.
    let numerator = &(&linear(gz) * u) + &(&linear(z) * v);
    let h = |m: &Poly, tail: &Poly| &(&divisor * m) + &(&numerator * tail);
    let t = &low + &quotient(&f);
    assert_eq!(t, &low2 + &quotient(&f2));
    assert_eq!(h(&high, &r), h(&high2, &r2));
    assert_ne!(t, &low + &quotient(&f2));
    assert_ne!(h(&high, &r), h(&high, &r2));

    let opened = |p: &Poly, tail: &Poly, x: E| p.eval(x) + x.exp_power_of_2(LOG_N) * tail.eval(x);
    for x in queries {
        assert_ne!(df.eval(x), E::ZERO);
        assert_eq!(opened(&f, &r, x), opened(&f2, &r2, x));
        assert_eq!(opened(&low, &high, x), opened(&low2, &high2, x));
    }
    // After factoring out both minimal polynomials and X^(N-5), the
    // nonzero source difference has degree at most QUERIES + 4.
    assert!(domain.take(5).any(|x| opened(&df, &dr, x) != E::ZERO));
}
