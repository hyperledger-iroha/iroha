//! One batched quotient for all local and shifted claims.
//!
//! In each of the three PLONK phases, B_j = f_j + X^N r_j. The final
//! phase also commits M = L + X^N V. Draw weights after all claims.
//! A includes the pinned public columns and all private local columns.
//! C covers the shifted Zs. Only private columns contribute masks a, c.
//! The native verifier computes the public projection locally. The circuit
//! authenticates the same public rows against the pinned unsalted tree.
//!
//! T = L + (A - A(z))/(X-z) + (C - C(gz))/(X-gz) has length N-1.
//! H = (X-z)(X-gz)V + (X-gz)a + (X-z)c has length TAIL+1.
//!
//! At a base-field sample the verifier can reconstruct T from B, M,
//! the two weighted claims and H. No individual mask evaluations at
//! z or gz are disclosed. TODO: prove joint hiding and proximity in
//! the adaptive transcript before considering any protocol use.

use super::*;
use rayon::prelude::*;

pub(super) struct Weights {
    lambda: [E; COLUMNS + NEXT],
    public: Vec<E>,
    points: [E; 2],
    claimed: [E; 2],
}

#[inline]
fn accumulate(acc: &mut E, weight: E, value: F) {
    for i in 0..2 {
        acc.0[i] = acc.0[i].multiply_accumulate(weight.0[i], value);
    }
}

// Add the quotient by a monic linear factor, checking the constant
// remainder. The input includes only the low N original coefficients.
fn add_quotient(out: &mut [E], values: &[E], z: E, claim: E) -> Result<()> {
    ensure!(
        values.len() == out.len() && !out.is_empty(),
        "quotient length"
    );
    let mut carry = E::ZERO;
    for i in (1..values.len()).rev() {
        carry = values[i] + z * carry;
        out[i - 1] += carry;
    }
    ensure!(values[0] + z * carry == claim, "batched claim mismatch");
    Ok(())
}

impl Weights {
    pub(super) fn draw(sponge: &mut Sponge, z: E, claims: &[E]) -> Result<Self> {
        ensure!(claims.len() == COLUMNS + NEXT, "wrong number of claims");
        ensure!(
            !FieldExtension::<2>::is_in_basefield(&z),
            "base-field opening point"
        );
        let shifted = z * E::primitive_root_of_unity(LOG_N);
        let lambda: [_; COLUMNS + NEXT] =
            std::array::from_fn(|_| sponge.get_extension_challenge::<2>());
        let dot = |i: std::ops::Range<usize>| i.map(|j| lambda[j] * claims[j]).sum::<E>();
        let claimed = [dot(0..COLUMNS), dot(COLUMNS..COLUMNS + NEXT)];
        Ok(Self {
            lambda,
            public: Vec::new(),
            points: [z, shifted],
            claimed,
        })
    }

    /// Continue the same weight draw after the private and shifted terms.
    /// Precombine the fixed columns once, instead of evaluating every column
    /// at every query. They carry no random tail and add nothing to H.
    pub(super) fn with_public(
        mut self,
        sponge: &mut Sponge,
        oracle: &Batch,
        claims: &[E],
    ) -> Result<Self> {
        ensure!(
            !claims.is_empty()
                && claims.len() == oracle.polynomials.len()
                && !oracle.blinding
                && oracle.polynomials.iter().all(|p| p.len() == N)
                && self.public.is_empty(),
            "invalid public projection"
        );
        let weights: Vec<_> = claims
            .iter()
            .map(|_| sponge.get_extension_challenge::<2>())
            .collect();
        self.claimed[0] += weights.iter().zip(claims).map(|(&w, &y)| w * y).sum::<E>();
        self.public.resize(N, E::ZERO);
        const BLOCK: usize = 1024;
        self.public
            .par_chunks_mut(BLOCK)
            .enumerate()
            .for_each(|(i, out)| {
                let offset = i * BLOCK;
                for (&w, p) in weights.iter().zip(&oracle.polynomials) {
                    for (acc, &v) in out.iter_mut().zip(&p.coeffs[offset..]) {
                        accumulate(acc, w, v);
                    }
                }
            });
        Ok(self)
    }

    pub(super) fn response(&self, batches: &[Batch; 3]) -> Result<(Vec<E>, Vec<E>)> {
        let mut columns = Vec::with_capacity(COLUMNS);
        for (phase, batch) in batches.iter().enumerate() {
            let width = WIDTHS[phase];
            ensure!(
                batch.polynomials.len() == width + 2 * usize::from(phase == 2),
                "wrong source width"
            );
            for poly in &batch.polynomials[..width] {
                ensure!(
                    poly.len() == 2 * N && poly.coeffs[N + TAIL..].iter().all(Field::is_zero),
                    "wrong source padding"
                );
                columns.push(&poly.coeffs[..N + TAIL]);
            }
        }
        let mask = &batches[2].polynomials[WIDTHS[2]..];
        ensure!(
            mask.iter().all(|p| p.len() == 2 * N
                && p.coeffs[N - 1] == F::ZERO
                && p.coeffs[N + TAIL - 1..].iter().all(Field::is_zero)),
            "wrong response mask"
        );
        let at = |i| E::from_basefield_array([mask[0].coeffs[i], mask[1].coeffs[i]]);
        // Disjoint coefficient blocks, summing columns in a fixed order.
        let mut local = vec![E::ZERO; N + TAIL];
        local[..self.public.len()].copy_from_slice(&self.public);
        let mut next = vec![E::ZERO; N + TAIL];
        const BLOCK: usize = 1024;
        local
            .par_chunks_mut(BLOCK)
            .zip(next.par_chunks_mut(BLOCK))
            .enumerate()
            .for_each(|(block, (here, there))| {
                let start = block * BLOCK;
                for (j, column) in columns.iter().enumerate() {
                    let slice = &column[start..start + here.len()];
                    for (acc, &v) in here.iter_mut().zip(slice) {
                        accumulate(acc, self.lambda[j], v);
                    }
                    if (WIDTHS[0]..WIDTHS[0] + NEXT).contains(&j) {
                        let w = self.lambda[COLUMNS + j - WIDTHS[0]];
                        for (acc, &v) in there.iter_mut().zip(slice) {
                            accumulate(acc, w, v);
                        }
                    }
                }
            });
        let [z, gz] = self.points;
        let mut t: Vec<_> = (0..N).map(at).collect();
        add_quotient(&mut t, &local[..N], z, self.claimed[0])?;
        add_quotient(&mut t, &next[..N], gz, self.claimed[1])?;
        let mut h = vec![E::ZERO; CORRECTION];
        for i in 0..TAIL {
            let (a, c) = (local[N + i], next[N + i]);
            h[i] -= gz * a + z * c;
            h[i + 1] += a + c;
            if i < TAIL - 1 {
                let v = at(N + i);
                h[i] += z * gz * v;
                h[i + 1] -= (z + gz) * v;
                h[i + 2] += v;
            }
        }
        Ok((t, h))
    }

    pub(super) fn target(&self, x: F, values: &[F; COLUMNS], mask: E, h: &[E]) -> Result<E> {
        ensure!(h.len() == CORRECTION, "wrong correction length");
        let [mut a, mut c] = self.claimed.map(|claim| -claim);
        a += chunks::evaluate(&self.public, x);
        for (j, &v) in values.iter().enumerate() {
            accumulate(&mut a, self.lambda[j], v);
        }
        for j in 0..NEXT {
            accumulate(&mut c, self.lambda[COLUMNS + j], values[WIDTHS[0] + j]);
        }
        let [u, v] = self.points.map(|z| E::from(x) - z);
        let correction = h.iter().rev().fold(E::ZERO, |acc, &term| {
            FieldExtension::<2>::scalar_mul(&acc, x) + term
        });
        let high = FieldExtension::<2>::scalar_mul(&correction, x.exp_power_of_2(LOG_N));
        // The opening points are outside the base field, so u*v is nonzero.
        Ok(mask + (v * a + u * c - high) / (u * v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plonky2::field::polynomial::PolynomialCoeffs;

    #[test]
    fn quotient_matches_polynomial_division_and_checks_remainder() -> Result<()> {
        let z = E::from_basefield_array([F::TWO, F::ONE]);
        for n in [1, 2, 9, 65] {
            let p = PolynomialCoeffs::new(z.powers().take(n).collect());
            let claim = p.eval(z);
            let mut out = vec![E::ONE; n];
            add_quotient(&mut out, &p.coeffs, z, claim)?;
            assert_eq!(out[n - 1], E::ONE);
            if n > 1 {
                let expected = p.divide_by_linear(z);
                for (i, &x) in expected.coeffs.iter().enumerate() {
                    assert_eq!(out[i], E::ONE + x);
                }
            }
            assert!(add_quotient(&mut out, &p.coeffs, z, claim + E::ONE).is_err());
            assert!(add_quotient(&mut out[1..], &p.coeffs, z, claim).is_err());
        }
        Ok(())
    }

    #[test]
    fn public_projection_uses_one_weight_per_pinned_polynomial() -> Result<()> {
        let mut oracle = Batch::default();
        let z = E::from_basefield_array([F::TWO, F::ONE]);
        let mut sponge = Sponge::new();
        let mut expected = Sponge::new();
        for s in [&mut sponge, &mut expected] {
            s.observe_elements(&[F::ONE, F::TWO]);
        }
        let mut words = vec![F::ZERO; N];
        words[1] = F::ONE;
        oracle
            .polynomials
            .push(PolynomialCoeffs::new(words.clone()));
        words[1] = F::ZERO;
        words[N - 1] = F::TWO;
        oracle.polynomials.push(PolynomialCoeffs::new(words));
        let claims = [z, E::TWO * z.exp_u64((N - 1) as u64)];
        let draw = |s: &mut Sponge| Weights::draw(s, z, &[E::ZERO; COLUMNS + NEXT]);
        let mut bad = Sponge::new();
        assert!(
            draw(&mut bad)?
                .with_public(&mut bad, &oracle, &claims[..1])
                .is_err()
        );
        let weights = draw(&mut sponge)?.with_public(&mut sponge, &oracle, &claims)?;
        let _ = draw(&mut expected)?;
        let a = expected.get_extension_challenge::<2>();
        let b = expected.get_extension_challenge::<2>();
        assert_eq!(weights.claimed, [a * claims[0] + b * claims[1], E::ZERO]);
        assert_eq!(sponge.get_challenge(), expected.get_challenge());
        for x in [F::TWO, F::NEG_ONE] {
            let want = (a * (E::from(x) - claims[0])
                + b * (E::from(F::TWO * x.exp_u64((N - 1) as u64)) - claims[1]))
                / (E::from(x) - z);
            assert_eq!(
                weights.target(x, &[F::ZERO; COLUMNS], E::ZERO, &[E::ZERO; CORRECTION])?,
                want
            );
        }
        oracle.blinding = true;
        assert!(
            draw(&mut bad)?
                .with_public(&mut bad, &oracle, &claims)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn all_sources_bind_both_points_masks_and_ends_of_correction() -> Result<()> {
        let z = E::from_basefield_array([F::TWO, F::ONE]);
        let gz = z * E::primitive_root_of_unity(LOG_N);
        let scale = |j| F::from_canonical_usize(j + 1);
        let claim = |j, a: E| E::from(scale(j)) * (E::ONE + a.exp_u64((N - 1) as u64));
        let claims: Vec<_> = (0..COLUMNS)
            .map(|j| claim(j, z))
            .chain((0..NEXT).map(|j| claim(WIDTHS[0] + j, gz)))
            .collect();
        let draw = |a, ys: &[E]| {
            let mut sponge = Sponge::new();
            sponge.observe_elements(&[F::TWO]);
            Weights::draw(&mut sponge, a, ys)
        };
        assert!(draw(E::ONE, &claims).is_err());
        assert!(draw(z, &claims[..COLUMNS]).is_err());
        let weights = draw(z, &claims)?;
        let mut batches: [Batch; 3] = std::array::from_fn(|_| Batch::default());
        for (phase, batch) in batches.iter_mut().enumerate() {
            let offset = WIDTHS[..phase].iter().sum::<usize>();
            for j in offset..offset + WIDTHS[phase] {
                let mut p = vec![F::ZERO; 2 * N];
                p[0] = scale(j);
                p[N - 1] = scale(j);
                p[N] = scale(j + 4);
                p[N + TAIL - 1] = scale(j + 3);
                batch.polynomials.push(PolynomialCoeffs::new(p));
            }
        }
        for i in 0..2 {
            let mut p = vec![F::ZERO; 2 * N];
            for j in [0, N - 2, N, N + TAIL - 2] {
                p[j] = scale(i + j);
            }
            batches[2].polynomials.push(PolynomialCoeffs::new(p));
        }
        let (t, mut h) = weights.response(&batches)?;
        assert_eq!((t.len(), h.len(), t[N - 1]), (N, CORRECTION, E::ZERO));
        let polys: Vec<_> = batches.iter().flat_map(|b| b.polynomials.iter()).collect();
        for x in [F::ONE, F::coset_shift(), F::NEG_ONE] {
            let mut values = std::array::from_fn(|i| polys[i].eval(x));
            let pad = E::from_basefield_array([polys[COLUMNS].eval(x), polys[COLUMNS + 1].eval(x)]);
            let expected = reduce_with_powers(&t, E::from(x));
            assert_eq!(weights.target(x, &values, pad, &h)?, expected);
            assert!(weights.target(x, &values, pad, &h[1..]).is_err());
            assert_ne!(weights.target(x, &values, pad + E::ONE, &h)?, expected);
            for at in [0, CORRECTION - 1] {
                h[at] += E::ONE;
                assert_ne!(weights.target(x, &values, pad, &h)?, expected);
                h[at] -= E::ONE;
            }
            for j in [0, WIDTHS[0], COLUMNS - 1] {
                values[j] += F::ONE;
                assert_ne!(weights.target(x, &values, pad, &h)?, expected);
                values[j] -= F::ONE;
            }
        }
        for j in [0, WIDTHS[0], COLUMNS, COLUMNS + 1] {
            let mut wrong = claims.clone();
            wrong[j] += E::ONE;
            assert!(draw(z, &wrong)?.response(&batches).is_err());
        }
        batches[2].polynomials[WIDTHS[2]].coeffs[N - 1] = F::ONE;
        assert!(weights.response(&batches).is_err());
        batches[2].polynomials[WIDTHS[2]].coeffs[N - 1] = F::ZERO;
        batches[1].polynomials[0].coeffs[N + TAIL] = F::ONE;
        assert!(weights.response(&batches).is_err());
        batches[1].polynomials.pop();
        assert!(weights.response(&batches).is_err());
        Ok(())
    }
}
