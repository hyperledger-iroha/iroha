//! Prover-local algebra check on the three existing PLONK sources.
//! A group of m base polynomials represents W(X) = sum_j X^j f_j(X^m).
//! For a nonbase quadratic point a, each claim f_j(a) = u_j + a v_j
//! uniquely specifies the remainder u_j + T v_j modulo the minimal
//! polynomial of a. Interleaving preserves every remainder separately.
//! TODO: a proof would need a hiding commitment to W in each proper
//! phase, a degree test and a recursive verifier. Nothing here opens W
//! to a receiver. No additional challenge or witness data leaves memory.

use super::*;
use plonky2::field::polynomial::PolynomialCoeffs;

struct Point {
    real: F,
    inverse_imag: F,
    trace: F,
    norm: F,
}

impl Point {
    fn new(a: E) -> Result<Self> {
        let [real, imag] = FieldExtension::<2>::to_basefield_array(&a);
        ensure!(imag != F::ZERO, "base-field descent point");
        let conjugate = E::from_basefield_array([real, -imag]);
        let [norm, residual] = FieldExtension::<2>::to_basefield_array(&(a * conjugate));
        ensure!(
            residual == F::ZERO && norm != F::ZERO,
            "invalid quadratic norm"
        );
        Ok(Self {
            real,
            inverse_imag: imag.inverse(),
            trace: real + real,
            norm,
        })
    }

    fn remainder(&self, y: E) -> [F; 2] {
        let [b, c] = FieldExtension::<2>::to_basefield_array(&y);
        let v = c * self.inverse_imag;
        [b - self.real * v, v]
    }

    // Emit the quotient in descending order without allocating a copy of
    // the private column. The two carries are adjacent quotient coefficients.
    fn divide(&self, f: &[F], mut emit: impl FnMut(F)) -> Result<[F; 2]> {
        let ([c0, c1], high) = f.split_first_chunk::<2>().context("short column")?;
        let (mut q0, mut q1) = (F::ZERO, F::ZERO);
        for &c in high.iter().rev() {
            let q = c + self.trace * q0 - self.norm * q1;
            emit(q);
            (q0, q1) = (q, q0);
        }
        Ok([*c0 - self.norm * q0, *c1 + self.trace * q0 - self.norm * q1])
    }

    // Divisibility is tested by exact remainders for every column. The
    // extra base-field evaluation only cross-checks the interleaving layout.
    fn group(
        &self,
        columns: &[PolynomialCoeffs<F>],
        claims: &[E],
        n: usize,
        x: F,
    ) -> Result<(F, usize)> {
        ensure!(
            !columns.is_empty() && columns.len() == claims.len(),
            "wrong descent group"
        );
        let t = x.exp_u64(columns.len() as u64);
        let divisor = t * t - self.trace * t + self.norm;
        ensure!(divisor != F::ZERO, "unexpected base-field root");
        let (mut source, mut quotient, mut residue) = (F::ZERO, F::ZERO, F::ZERO);
        let mut rejected = 0;
        for (f, &claim) in columns.iter().zip(claims).rev() {
            ensure!(f.len() == n, "wrong descent column length");
            let mut q = F::ZERO;
            let actual = self.divide(&f.coeffs, |c| q = c.multiply_accumulate(q, t))?;
            let [u, v] = self.remainder(claim);
            ensure!(actual == [u, v], "inconsistent descent claim");
            for delta in [E::ONE, E::from_basefield_array([F::ZERO, F::ONE])] {
                ensure!(
                    actual != self.remainder(claim + delta),
                    "accepted altered descent claim"
                );
                rejected += 1;
            }
            source = f.eval(t) + x * source;
            quotient = q + x * quotient;
            residue = u + t * v + x * residue;
        }
        ensure!(
            source == residue + divisor * quotient,
            "descent identity mismatch"
        );
        Ok((source, rejected))
    }
}

/// Measure the exact coefficient reduction on a fresh local commitment state.
pub(super) fn measure(head: &DirectHead<F, Config, 2>) -> Result<()> {
    let [wires, products, quotients] = &head.batches;
    // Check only the original low coefficients, independently of the mask.
    let low = |batch: &Batch, width: usize| -> Result<Vec<PolynomialCoeffs<F>>> {
        batch
            .polynomials
            .get(..width)
            .context("missing private columns")?
            .iter()
            .map(|p| {
                let coeffs = p.coeffs.get(..N).context("missing low coefficients")?;
                Ok(PolynomialCoeffs::new(coeffs.to_vec()))
            })
            .collect()
    };
    let wires = low(wires, WIDTHS[0])?;
    let products = low(products, WIDTHS[1])?;
    let quotients = low(quotients, WIDTHS[2])?;
    let o = &head.openings;
    ensure!(o.lookup_zs.is_empty() && o.lookup_zs_next.is_empty());
    let (zs, partials) = products.split_at(NEXT);
    let a = Point::new(head.zeta)?;
    let b = Point::new(head.zeta * E::primitive_root_of_unity(LOG_N))?;
    ensure!(
        a.trace != b.trace || a.norm != b.norm,
        "overlapping Z divisors"
    );
    let n = 1 << LOG_N;
    let x = F::coset_shift();
    let (_, wire_checks) = a.group(&wires, &o.wires, n, x)?;
    let (z, local_checks) = a.group(zs, &o.plonk_zs, n, x)?;
    let (z_next, shifted_checks) = b.group(zs, &o.plonk_zs_next, n, x)?;
    ensure!(z == z_next, "different interleaved Z sources");
    let (_, partial_checks) = a.group(partials, &o.partial_products, n, x)?;
    let (_, quotient_checks) = a.group(&quotients, &o.quotient_polys, n, x)?;
    let rejected = wire_checks + local_checks + shifted_checks + partial_checks + quotient_checks;
    let claims = COLUMNS + NEXT;
    ensure!(rejected == 2 * claims);
    println!(
        "descent columns={COLUMNS} length={n} sources=4 identities=5 claims={claims} rejected={rejected}"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn division_recovers_coefficients_and_quadratic_coordinates() -> Result<()> {
        let a = E::from_basefield_array([F::TWO, F::ONE]);
        let point = Point::new(a)?;
        assert!(Point::new(E::ONE).is_err());
        assert!(Point::new(E::ZERO).is_err());
        assert!(point.divide(&[F::ONE], |_| {}).is_err());
        for len in [2, 3, 8, 17, 129] {
            let f: Vec<_> = (1..=len).map(F::from_canonical_usize).collect();
            let mut q = Vec::new();
            let [u, v] = point.divide(&f, |c| q.push(c))?;
            assert_eq!(q.len(), len - 2);
            let mut rebuilt = vec![F::ZERO; len];
            rebuilt[0] = u;
            rebuilt[1] = v;
            for (i, &c) in q.iter().rev().enumerate() {
                rebuilt[i] += point.norm * c;
                rebuilt[i + 1] -= point.trace * c;
                rebuilt[i + 2] += c;
            }
            assert_eq!(rebuilt, f);
            let y = PolynomialCoeffs::new(f).to_extension::<2>().eval(a);
            assert_eq!(point.remainder(y), [u, v]);
        }
        Ok(())
    }

    #[test]
    fn interleaving_preserves_both_z_checks_and_rejects_swaps() -> Result<()> {
        let columns = [
            PolynomialCoeffs::new(vec![F::TWO, F::ONE, F::ZERO, F::ZERO]),
            PolynomialCoeffs::new(vec![F::ONE, F::ZERO, F::TWO, F::ONE]),
        ];
        let a = E::from_basefield_array([F::ONE, F::TWO]);
        let b = a * E::primitive_root_of_unity(LOG_N);
        let eval = |p| columns.each_ref().map(|f| f.to_extension::<2>().eval(p));
        let (y, shifted) = (eval(a), eval(b));
        let (local, next) = (Point::new(a)?, Point::new(b)?);
        let dense = PolynomialCoeffs::new((0..8).map(|i| columns[i % 2].coeffs[i / 2]).collect());
        for x in [F::ZERO, F::ONE, F::TWO, F::coset_shift()] {
            let expected = (dense.eval(x), 4);
            assert_eq!(local.group(&columns, &y, 4, x)?, expected);
            assert_eq!(next.group(&columns, &shifted, 4, x)?, expected);
            assert!(local.group(&columns, &shifted, 4, x).is_err());
            assert!(next.group(&columns, &y, 4, x).is_err());
            assert!(local.group(&columns, &[y[1], y[0]], 4, x).is_err());
            // Equal and opposite errors cancel at x = 1 in a simple sum.
            assert!(
                local
                    .group(&columns, &[y[0] + E::ONE, y[1] - E::ONE], 4, x)
                    .is_err()
            );
        }
        assert!(local.group(&columns, &y[..1], 4, F::ONE).is_err());
        assert!(local.group(&columns, &y, 5, F::ONE).is_err());
        assert!(local.group(&[], &[], 4, F::ONE).is_err());
        Ok(())
    }
}
