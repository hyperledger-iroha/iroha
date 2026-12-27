//! Field and geometry conformance only. The proof exercise uses the real Send in the caller.
use super::*;
use p3_field::{TwoAdicField, extension::HasFrobenius};
use p3_whir::WhirConfigError;
use qp_plonky2_field::{
    extension::{quadratic::QuadraticExtension, quartic::QuarticExtension},
    goldilocks_field::GoldilocksField as G,
    types::{Field as QpField, PrimeField64 as QpPrimeField},
};
type Q = BinomialExtensionField<F, 2>;

#[test]
fn admissible_tables() -> Result<()> {
    for n in 19..=21 {
        let pcs = scheme(n)?;
        let cfg = &pcs.config;
        for claims in [2, 4] {
            cfg.validate_initial_claims(claims)?;
        }
        let report = cfg.hiding_base_case_security_report();
        println!(
            "n={n} q={:?} terminal={:?} masks={} report={:?} message_log={}",
            cfg.oracle_randomness(),
            cfg.randomized_terminal(),
            cfg.mask_queries(),
            report.round_by_round,
            cfg.final_round_config().num_variables
        );
        // Config-only diagnostic. Even a generous grinding allowance cannot
        // discharge the library's pre-grind batch check over a quadratic.
        let mut quad = params();
        quad.security_level = 128;
        quad.pow_bits = 42;
        let quad = ZkWhirConfig::<Q, F, Challenger>::new(n, quad, masks())?;
        for claims in [2, 4] {
            let result = quad.validate_initial_claims(claims);
            println!("quadratic n={n} status={result:?}");
            assert!(matches!(
                result,
                Err(WhirConfigError::InitialClaimsBelowTarget { .. })
            ));
        }
    }
    Ok(())
}

fn quartic(a: QuarticExtension<G>) -> E {
    E::new(a.0.map(|v| F::new(v.to_canonical_u64())))
}

fn quadratic(a: QuadraticExtension<G>) -> E {
    embed(a.0.map(|v| v.to_canonical_u64())).unwrap()
}

#[test]
fn matches_plonky2_quadratic_and_quartic() {
    let u = E::new([F::ZERO, F::ONE, F::ZERO, F::ZERO]);
    assert_eq!(u.square(), embed([0, 1]).unwrap());
    assert_eq!(u.square().square(), E::from(F::new(7)));
    let x =
        [0, 1, 2, 7, 17, 1 << 32, F::ORDER_U64 - 2, F::ORDER_U64 - 1].map(G::from_canonical_u64);
    for a in x {
        for b in x {
            let z = QuadraticExtension([a, b]);
            let w = QuadraticExtension([b, G::ONE]);
            assert_eq!(quadratic(z + w), quadratic(z) + quadratic(w));
            assert_eq!(quadratic(z * w), quadratic(z) * quadratic(w));
            assert_eq!(quadratic(w.inverse()), quadratic(w).inverse());
            assert_eq!(
                quadratic(z) * F::new(b.to_canonical_u64()),
                quadratic(z * QuadraticExtension::from(b))
            );
            let z = QuarticExtension([a, b, a + b, G::ONE]);
            let w = QuarticExtension([b, b - a, G::TWO, a]);
            assert_eq!(quartic(z + w), quartic(z) + quartic(w));
            assert_eq!(quartic(z * w), quartic(z) * quartic(w));
            assert_eq!(quartic(z * z), quartic(z).square());
            assert_eq!(quartic(z.inverse()), quartic(z).inverse());
            assert_eq!(quartic(z.exp_u64(F::ORDER_U64)), quartic(z).frobenius());
        }
    }
}

#[test]
fn compatible_p3_two_adic_tower() {
    for bits in 0..=34 {
        let x = E::two_adic_generator(bits);
        assert_eq!(x.exp_power_of_2(bits), E::ONE);
        if bits > 0 {
            assert_eq!(x.exp_power_of_2(bits - 1), E::NEG_ONE);
            assert_eq!(x.square(), E::two_adic_generator(bits - 1));
        }
        if bits <= 32 {
            assert_eq!(x, E::from(F::two_adic_generator(bits)));
        }
        if bits <= 33 {
            use p3_field::BasedVectorSpace;
            let y = Q::two_adic_generator(bits);
            let v: &[F] = y.as_basis_coefficients_slice();
            assert_eq!(
                x,
                embed([v[0].as_canonical_u64(), v[1].as_canonical_u64()]).unwrap()
            );
        }
        // Plonky2 and Plonky3 select different roots. Both preserve their
        // order through the embedding. WHIR must use Plonky3's DFT convention.
        let other = quartic(QuarticExtension::<G>::primitive_root_of_unity(bits));
        assert_eq!(other.exp_power_of_2(bits), E::ONE);
        if bits > 0 {
            assert_eq!(other.exp_power_of_2(bits - 1), E::NEG_ONE);
        }
    }
}

#[test]
fn adjacent_folds_match_lexicographic_poly() -> Result<()> {
    for n in [4, 13] {
        let words: Vec<_> = (1..=n as u64).map(|j| [j, j + 1]).collect();
        let values: Vec<_> = (0..1 << n).map(|i: u64| i * i + 7 * i).collect();
        let source = Poly::<F>::new(values.iter().copied().map(F::new).collect());
        let mut folded: Vec<_> = values
            .into_iter()
            .map(|v| QuadraticExtension::from(G::from_canonical_u64(v)))
            .collect();
        for coord in &words {
            let x = QuadraticExtension(coord.map(G::from_canonical_u64));
            folded = folded
                .chunks_exact(2)
                .map(|y| y[0] + x * (y[1] - y[0]))
                .collect();
        }
        assert_eq!(source.eval_base(&point(&words, n)?), quadratic(folded[0]));
    }
    Ok(())
}

#[test]
fn rejects_noncanonical_words_and_shapes() {
    assert!(base(F::ORDER_U64).is_err());
    assert!(embed([0, u64::MAX]).is_err());
    assert!(point(&[[1, 2]], 19).is_err());
    assert!(commit(vec![0; 13]).is_err());
    assert!(commit(vec![0; 16]).is_err());
    assert!(scheme(22).is_err());
}
