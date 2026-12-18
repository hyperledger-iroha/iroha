//! A direct interleaved Reed–Solomon opening. No folding rounds.
//!
//! For each f write f(X)=sum_r X^r p_r(X^4/s^3), s the LDE shift.
//! Thus p_r has K coefficients and the quartet at u,-u,iu,-iu
//! determines all four p_r at t=u^4/s^3 on the smaller coset.
//! Combine random degree checks with both divided differences in one
//! masked response. The mask is committed *before* drawing the weights.

use super::*;
use plonky2::field::polynomial::PolynomialCoeffs;
use zeroize::Zeroizing;

pub(super) fn mask() -> Result<Batch> {
    let mut bytes = Zeroizing::new(vec![0u8; (2 * K + 32) * 8]);
    getrandom::fill(&mut bytes).map_err(|_| anyhow::anyhow!("mask entropy unavailable"))?;
    let mut values = bytes.as_chunks::<8>().0.iter().filter_map(|w| {
        let x = u64::from_le_bytes(*w);
        (x < F::ORDER).then(|| F::from_canonical_u64(x))
    });
    let mut columns = Vec::with_capacity(2);
    for _ in 0..2 {
        let column: Vec<_> = values.by_ref().take(K).collect();
        ensure!(column.len() == K, "mask sampling exhausted");
        columns.push(PolynomialCoeffs::new(column));
    }
    Ok(Batch::from_stripes(columns, RATE, true, 0))
}

fn block_point(z: E) -> E {
    FieldExtension::<2>::scalar_mul(&z.exp_power_of_2(2), F::coset_shift().cube().inverse())
}

fn powers(z: E) -> [E; 4] {
    [E::ONE, z, z * z, z.cube()]
}

struct Division {
    point: E,
    weights: Vec<[E; 4]>,
    claimed: E,
}

impl Division {
    fn draw(sponge: &mut Sponge, z: E, claims: &[E], offset: usize) -> Result<Self> {
        let point = block_point(z);
        ensure!(
            FieldExtension::<2>::to_basefield_array(&point)[1] != F::ZERO,
            "degenerate challenge"
        );
        let mut claimed = E::ZERO;
        let mut weights = vec![[E::ZERO; 4]; COLUMNS];
        for (j, &claim) in claims.iter().enumerate() {
            let alpha = sponge.get_extension_challenge::<2>();
            claimed += alpha * claim;
            weights[offset + j] = powers(z).map(|power| alpha * power);
        }
        Ok(Self {
            point,
            weights,
            claimed,
        })
    }

    fn add_quotient(&self, mut numerator: Vec<E>, out: &mut [E]) -> Result<()> {
        ensure!(!numerator.is_empty() && numerator.len() == out.len());
        numerator[0] -= self.claimed;
        let mut carry = E::ZERO;
        for (n, q) in numerator.into_iter().zip(out).rev() {
            *q += carry;
            carry = carry * self.point + n;
        }
        ensure!(carry == E::ZERO, "nonzero opening remainder");
        Ok(())
    }
}

pub(super) struct Weights {
    degree: Vec<[E; 4]>,
    local: Division,
    next: Division,
}

impl Weights {
    pub(super) fn draw(sponge: &mut Sponge, z: E, claims: &[E]) -> Result<Self> {
        ensure!(claims.len() == COLUMNS + NEXT);
        let shifted = z * E::primitive_root_of_unity(LOG_N);
        let degree = (0..COLUMNS)
            .map(|_| std::array::from_fn(|_| sponge.get_extension_challenge::<2>()))
            .collect();
        Ok(Self {
            degree,
            local: Division::draw(sponge, z, &claims[..COLUMNS], 0)?,
            next: Division::draw(sponge, shifted, &claims[COLUMNS..], WIDTHS[0])?,
        })
    }

    // Traverse each real polynomial exactly once. The three reductions share
    // the same coefficient layout and never allocate 316 materialized slices.
    pub(super) fn response(&self, batches: &[Batch; 3], pad: &Batch) -> Result<Vec<E>> {
        let mut q: Vec<E> = (0..K)
            .map(|i| {
                E::from_basefield_array([
                    pad.polynomials[0].coeffs[i],
                    pad.polynomials[1].coeffs[i],
                ])
            })
            .collect();
        let mut local = vec![E::ZERO; K];
        let mut next = vec![E::ZERO; K];
        let stride: Vec<_> = F::coset_shift().cube().powers().take(K).collect();
        for (j, poly) in batches.iter().flat_map(|b| &b.polynomials).enumerate() {
            ensure!(poly.len() == 4 * K);
            let shifted = (WIDTHS[0]..WIDTHS[0] + NEXT).contains(&j);
            for (i, group) in poly.coeffs.as_chunks::<4>().0.iter().enumerate() {
                for (r, &a) in group.iter().enumerate() {
                    let c = a * stride[i];
                    q[i] += FieldExtension::<2>::scalar_mul(&self.degree[j][r], c);
                    local[i] += FieldExtension::<2>::scalar_mul(&self.local.weights[j][r], c);
                    if shifted {
                        next[i] += FieldExtension::<2>::scalar_mul(&self.next.weights[j][r], c);
                    }
                }
            }
        }
        self.local.add_quotient(local, &mut q)?;
        self.next.add_quotient(next, &mut q)?;
        Ok(q)
    }

    pub(super) fn check(&self, q: &[E], position: usize, values: &[[F; 4]], mask: E) -> Result<()> {
        ensure!(q.len() == K && values.len() == COLUMNS && position < 1 << DEPTH);
        let exponent = plonky2::util::reverse_bits(position, DEPTH) as u64;
        let u = F::coset_shift() * F::primitive_root_of_unity(DEPTH + 2).exp_u64(exponent);
        let t = F::coset_shift() * F::primitive_root_of_unity(DEPTH).exp_u64(exponent);
        let mut degree = mask;
        let mut local = -self.local.claimed;
        let mut next = -self.next.claimed;
        let undo = Inverse::new(u);
        for (j, &group) in values.iter().enumerate() {
            for (r, c) in undo.residues(group).into_iter().enumerate() {
                degree += FieldExtension::<2>::scalar_mul(&self.degree[j][r], c);
                local += FieldExtension::<2>::scalar_mul(&self.local.weights[j][r], c);
                next += FieldExtension::<2>::scalar_mul(&self.next.weights[j][r], c);
            }
        }
        let at = <E as FieldExtension<2>>::from_basefield(t);
        let expected = degree + local / (at - self.local.point) + next / (at - self.next.point);
        let value = q
            .iter()
            .rev()
            .fold(E::ZERO, |v, &c| FieldExtension::<2>::scalar_mul(&v, t) + c);
        ensure!(value == expected, "direct response mismatch");
        Ok(())
    }
}

struct Inverse {
    inv: F,
    inv_i: F,
    quarter: F,
}

impl Inverse {
    fn new(u: F) -> Self {
        Self {
            inv: u.inverse(),
            inv_i: -F::primitive_root_of_unity(2),
            quarter: F::from_canonical_u64(4).inverse(),
        }
    }

    fn residues(&self, [a, b, c, d]: [F; 4]) -> [F; 4] {
        let odd = (a - b) * self.inv;
        let other = (c - d) * self.inv * self.inv_i;
        let inv2 = self.inv * self.inv;
        [
            (a + b + c + d) * self.quarter,
            (odd + other) * self.quarter,
            (a + b - c - d) * self.quarter * inv2,
            (odd - other) * self.quarter * inv2,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inverse_matches_dense_residue_evaluations() {
        for index in [0, 1, 1729, (1 << DEPTH) - 1] {
            let n = plonky2::util::reverse_bits(index, DEPTH) as u64;
            let u = F::coset_shift() * F::primitive_root_of_unity(DEPTH + 2).exp_u64(n);
            let t = F::coset_shift() * F::primitive_root_of_unity(DEPTH).exp_u64(n);
            assert_eq!(
                block_point(<E as FieldExtension<2>>::from_basefield(u)),
                <E as FieldExtension<2>>::from_basefield(t)
            );
            let i = F::primitive_root_of_unity(2);
            let coeffs: Vec<_> = (1..=77).map(F::from_canonical_usize).collect();
            let quad = [u, -u, i * u, -i * u]
                .map(|x| coeffs.iter().rev().fold(F::ZERO, |v, &c| v * x + c));
            let expected = std::array::from_fn(|r| {
                coeffs
                    .iter()
                    .skip(r)
                    .step_by(4)
                    .zip(u.exp_u64(4).powers())
                    .map(|(&c, x)| c * x)
                    .sum()
            });
            assert_eq!(Inverse::new(u).residues(quad), expected);
        }
    }

    #[test]
    fn quotient_rejects_inconsistent_claim_and_checks_degree() -> Result<()> {
        let z = E::from_basefield_array([F::TWO, F::ONE]);
        let mut div = Division::draw(&mut Sponge::new(), z, &[z], 0)?;
        let mut out = vec![E::ZERO; 3];
        let poly = vec![E::ONE, z, z * z];
        assert!(div.add_quotient(poly.clone(), &mut out).is_err());
        div.claimed = reduce_with_powers(&poly, div.point);
        out.fill(E::ZERO);
        div.add_quotient(poly.clone(), &mut out)?;
        assert_eq!(out[2], E::ZERO);
        assert_eq!(
            reduce_with_powers(&out, z) * (z - div.point),
            reduce_with_powers(&poly, z) - div.claimed
        );
        assert!(Division::draw(&mut Sponge::new(), E::ONE, &[z], 0).is_err());
        Ok(())
    }
}
