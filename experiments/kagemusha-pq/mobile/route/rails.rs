//! Private reference for the split of C = T X G at coefficient n.
//! Two scalar checks and two cubic interpolations use the same witness.
//! This checks the honest mask map at fixed points. It does not authenticate
//! the streams or prove hiding of any larger transcript.
use super::*;

const _: () = assert!(BITS == 20 && LEN == 1 << BITS);

fn horner(t: E, coefficients: impl DoubleEndedIterator<Item = E>) -> E {
    coefficients.rev().fold(E::ZERO, |v, c| v * t + c)
}

fn streams(point: &[E], y: E, z: Pair, x: &[F], pads: &[F; 8], u: &[E], w: &[E]) -> Result<()> {
    ensure!((2..=BITS).contains(&point.len()), "stream dimension");
    let n = 1usize << point.len();
    ensure!(
        x.len() == n && u.len() == n && w.len() == n,
        "stream length"
    );
    ensure!(
        z[0].0[1] != F::ZERO
            && z[1].0[1] != F::ZERO
            && z[0] != z[1]
            && (z[0].0[0] != z[1].0[0] || z[0].0[1] != -z[1].0[1]),
        "stream points"
    );
    // C has zero constant term and degree at most 2n-1. For n=4 the
    // high cubic still reaches the final slot of the padded upper rail.
    let last = if n == 4 { E::from(pads[7]) } else { E::ZERO };
    ensure!(
        u[0] == E::from(pads[0]) && w[n - 1] == last,
        "stream endpoints"
    );

    let weights = chi(point);
    let diagonal: E = x.iter().zip(&weights).map(|(&a, &b)| E::from(a) * b).sum();
    ensure!(diagonal == y, "stream pivot");
    let mut recovered = [[E::ZERO; 2]; 2];
    for (j, t) in z.into_iter().enumerate() {
        let mut g = E::ONE;
        let mut tn = t;
        for &r in point {
            g *= r + (E::ONE - r) * tn;
            tn *= tn;
        }
        ensure!(g != E::ZERO, "stream weight product");

        let source = horner(t, x.iter().copied().map(E::from));
        let low = horner(t, u.iter().copied());
        let high = horner(t, w.iter().copied());
        let l = horner(t, pads[..4].iter().copied().map(E::from));
        let r = horner(t, pads[4..].iter().copied().map(E::from));
        ensure!(
            t * source * g == (low - l) + tn * y + tn * t * (high - r),
            "stream evaluation"
        );

        // X_i chi_k occurs at exponent n+i-k. The triangles independently
        // evaluate i<k with that exponent and i>k after removing T^(n+1).
        // Neither side uses the split coefficients or either pad cubic.
        let (a, b) = triangles(x, &weights, t, tn);
        recovered[0][j] = low - a;
        recovered[1][j] = high - b;
        ensure!(
            recovered[0][j] == l && recovered[1][j] == r,
            "stream pad evaluation"
        );
    }
    // Interpolate the recovered differences, not the original pad values.
    // The separate reader works in canonical base-field coordinates.
    for (values, expected) in recovered.into_iter().zip(pads.chunks_exact(4)) {
        let found = Zeroizing::new(
            reader::pads(z.map(words), values.map(words)).map_err(anyhow::Error::msg)?,
        );
        ensure!(
            found
                .iter()
                .zip(expected)
                .all(|(&a, b)| a == b.to_canonical_u64()),
            "stream pad inverse"
        );
    }
    Ok(())
}

pub(super) fn check(v: &Secret, s: &Statement, z: Pair, u: &[E], w: &[E]) -> Result<()> {
    streams(&s.point, s.y, z, &v.encoded.0, &v.pads, u, w)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points() -> Pair {
        let omega = QuadraticExtension([F::ZERO, F::ONE]);
        [E::TWO + omega, E::ONE + E::TWO * omega]
    }

    // Enumerate the coefficients of G in increasing order, then perform
    // ordinary convolution. The extra highest slot of C is zero.
    fn naive(point: &[E], x: &[F], pads: &[F; 8]) -> (Vec<E>, E, Vec<E>) {
        let n = x.len();
        let mut c = vec![E::ZERO; 2 * n + 1];
        for j in 0..n {
            let g: E = point
                .iter()
                .enumerate()
                .map(|(i, &r)| if j >> i & 1 == 0 { r } else { E::ONE - r })
                .product();
            for (i, &a) in x.iter().enumerate() {
                c[1 + i + j] += E::from(a) * g;
            }
        }
        let mut u = c[..n].to_vec();
        let mut w = c[n + 1..].to_vec();
        for i in 0..4 {
            u[i] += E::from(pads[i]);
            w[i] += E::from(pads[i + 4]);
        }
        (u, c[n], w)
    }

    #[test]
    fn both_cubics_recover_from_naive_splits() -> Result<()> {
        let z = points();
        for bits in 2..=6 {
            let point: Vec<_> = (0..bits).map(|i| E::from_canonical_usize(i + 3)).collect();
            let x: Vec<_> = (0..1usize << bits)
                .map(|i| F::from_canonical_usize(11 + 3 * i))
                .collect();
            for direction in 0..=8 {
                let pads = from_fn(|i| {
                    F::from_canonical_usize(if direction == 8 {
                        i * i + 19
                    } else {
                        usize::from(direction == i)
                    })
                });
                let (u, y, w) = naive(&point, &x, &pads);
                streams(&point, y, z, &x, &pads, &u, &w)?;
                streams(&point, y, [z[1], z[0]], &x, &pads, &u, &w)?;
            }
        }
        Ok(())
    }

    #[test]
    fn both_evaluations_and_separate_masks_are_required() -> Result<()> {
        let z = points();
        let point = [E::ZERO, E::ONE, z[0]];
        let x = [F::TWO; 8];
        let pads = from_fn(|i| F::from_canonical_usize(4 * i + 1));
        let (u, y, w) = naive(&point, &x, &pads);
        let check = |p: Pair, a: &[E], b: &[E]| streams(&point, y, p, &x, &pads, a, b);
        check(z, &u, &w)?;
        assert!(check([z[0]; 2], &u, &w).is_err());
        assert!(check([E::ONE, z[1]], &u, &w).is_err());
        assert!(check([z[0], E::TWO + E::TWO - z[0]], &u, &w).is_err());
        assert!(check(z, &u[..7], &w).is_err());
        assert!(check(z, &u, &w[..7]).is_err());
        assert!(streams(&point, y + E::ONE, z, &x, &pads, &u, &w).is_err());
        for t in z {
            // T(T-t) leaves the endpoints and one evaluation unchanged.
            let mut low = u.clone();
            low[1] -= t;
            low[2] += E::ONE;
            assert!(check(z, &low, &w).is_err());
            let mut high = w.clone();
            high[1] -= t;
            high[2] += E::ONE;
            assert!(check(z, &u, &high).is_err());
        }
        // A linear interpolant of T^(n+1) gives equal combined values
        // at the two points. The two separate cubic checks still differ.
        let powers = z.map(|t| t.exp_u64(9));
        let slope = (powers[1] - powers[0]) * (z[1] - z[0]).inverse();
        let intercept = powers[0] - slope * z[0];
        let mut low = u.clone();
        let mut high = w.clone();
        low[1] -= intercept;
        low[2] -= slope;
        high[1] += E::ONE;
        for t in z {
            let delta = |a: &[E], b: &[E]| horner(t, a.iter().zip(b).map(|(&v, &w)| v - w));
            assert_eq!(delta(&low, &u) + t.exp_u64(9) * delta(&high, &w), E::ZERO);
        }
        assert!(check(z, &low, &high).is_err());
        Ok(())
    }
}
