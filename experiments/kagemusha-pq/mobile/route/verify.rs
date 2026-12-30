//! Independent private oracle for a single 22-axis monomial read.
//! This uses the original vectors. It supplies no public authentication.
use super::*;
use plonky2::field::extension::quartic::QuarticExtension;

type Q = QuarticExtension<F>;
const _: () = assert!(BITS == 20 && LEN == 1 << BITS);

// In F[Z]/(Z^4−7) the chosen image of the quadratic generator is Z².
fn embed(x: E) -> Q {
    QuarticExtension([x.0[0], F::ZERO, x.0[1], F::ZERO])
}

// Enumerate products of axes in little-endian subset order.
fn products(axes: &[Q]) -> Vec<Q> {
    let mut out = vec![Q::ONE; 1 << axes.len()];
    for (i, &axis) in axes.iter().enumerate() {
        let (lo, hi) = out.split_at_mut(1 << i);
        for (dest, &src) in hi.iter_mut().zip(lo.iter()) {
            *dest = src * axis;
        }
    }
    out
}

// Contract the first 20 axes in two blocks of 10. Both weight tables
// are public. At full size they occupy 2 × 1,024 quartic elements.
fn contract(point: &[E], y: E, x: &[F], u: &[E], v: &[E], pads: &[F; 8], t: Q) -> Result<[Q; 3]> {
    ensure!((2..=BITS).contains(&point.len()), "quartic dimension");
    let n = 1usize << point.len();
    ensure!(
        x.len() == n && u.len() == n && v.len() == n,
        "quartic support"
    );
    ensure!(
        t.0[1] != F::ZERO || t.0[3] != F::ZERO,
        "quartic point in quadratic subfield"
    );
    let mut axes = [Q::ZERO; BITS];
    let mut power = t;
    let mut g = Q::ONE;
    for (axis, &r) in axes.iter_mut().zip(point) {
        *axis = power;
        let c = embed(r);
        g *= c + (Q::ONE - c) * power;
        power *= power;
    }
    ensure!(g != Q::ZERO, "quartic weight product");
    let (fast, slow) = axes[..point.len()].split_at(point.len() / 2);
    let hot = products(fast);
    let cold = products(slow);
    let mut sum = [Q::ZERO; 3];
    for (i, &outer) in cold.iter().enumerate() {
        let mut part = [Q::ZERO; 3];
        let start = i * hot.len();
        for (j, &inner) in hot.iter().enumerate() {
            let k = start + j;
            part[0] += inner * embed(u[k]);
            part[1] += inner * embed(v[k]);
            part[2] += inner * Q::from(x[k]);
        }
        for (dest, value) in sum.iter_mut().zip(part) {
            *dest += outer * value;
        }
    }
    // The two selector axes b and a contract [L−U, R−V, X, 0].
    let mut low = -sum[0];
    let mut high = -sum[1];
    for (j, &weight) in products(&axes[..2]).iter().enumerate() {
        low += weight * Q::from(pads[j]);
        high += weight * Q::from(pads[4 + j]);
    }
    let b = t * power;
    let a = t * g;
    ensure!(
        low + b * high + a * sum[2] == power * embed(y),
        "quartic tensor read"
    );
    // Return the independent reads in the order of the remainder rows X, U, V.
    Ok([sum[2], sum[0], sum[1]])
}

pub(super) fn check(
    point: &[E; BITS],
    y: E,
    x: &[F],
    u: &[E],
    v: &[E],
    pads: &[F; 8],
    t: Q,
) -> Result<[Q; 3]> {
    contract(point, y, x, u, v, pads, t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quartic_embedding_and_subset_products() {
        let z = QuarticExtension([F::ZERO, F::ONE, F::ZERO, F::ZERO]);
        let w = QuadraticExtension([F::ZERO, F::ONE]);
        assert_eq!(z * z, embed(w));
        assert_eq!(embed(w * w), Q::from_canonical_u64(7));
        assert_eq!(
            embed((w + E::ONE) * (w + E::TWO)),
            embed(w + E::ONE) * embed(w + E::TWO)
        );
        let t = z + Q::TWO;
        let weights = products(&[t, t * t, t.exp_u64(4)]);
        for (j, &weight) in weights.iter().enumerate() {
            assert_eq!(weight, t.exp_u64(j as u64));
        }
    }

    #[test]
    fn quartic_direct_convolution_and_rejections() -> Result<()> {
        let w = QuadraticExtension([F::TWO, F::ONE]);
        let pads = from_fn(|j| F::from_canonical_usize(13 * j + 3));
        let t = QuarticExtension([F::ONE, F::TWO, F::ONE, F::ONE]);
        for bits in 2..=6 {
            let point: Vec<E> = (0..bits)
                .map(|i| {
                    if i == 0 {
                        E::ONE
                    } else {
                        w + E::from_canonical_usize(i)
                    }
                })
                .collect();
            let n = 1usize << bits;
            let mut x: Vec<F> = (0..n)
                .map(|i| F::from_canonical_usize(11 * i + 7))
                .collect();
            let mut c = vec![E::ZERO; 2 * n + 1];
            for j in 0..n {
                let weight: E = point
                    .iter()
                    .enumerate()
                    .map(|(bit, &r)| if (j >> bit) & 1 == 0 { r } else { E::ONE - r })
                    .product();
                for (i, &a) in x.iter().enumerate() {
                    c[i + j + 1] += E::from(a) * weight;
                }
            }
            let y = c[n];
            let mut u = c[..n].to_vec();
            let mut v = c[n + 1..].to_vec();
            for i in 0..4 {
                u[i] += E::from(pads[i]);
                v[i] += E::from(pads[4 + i]);
            }
            let reads = contract(&point, y, &x, &u, &v, &pads, t)?;
            let expected = [
                x.iter().rev().fold(Q::ZERO, |a, &c| a * t + Q::from(c)),
                u.iter().rev().fold(Q::ZERO, |a, &c| a * t + embed(c)),
                v.iter().rev().fold(Q::ZERO, |a, &c| a * t + embed(c)),
            ];
            assert_eq!(reads, expected);
            assert!(contract(&point, y, &x, &u, &v, &pads, embed(w)).is_err());
            assert!(contract(&point, y + E::ONE, &x, &u, &v, &pads, t).is_err());
            for j in 0..8 {
                let mut changed = pads;
                changed[j] += F::ONE;
                assert!(contract(&point, y, &x, &u, &v, &changed, t).is_err());
            }
            u[n - 1] += E::ONE;
            assert!(contract(&point, y, &x, &u, &v, &pads, t).is_err());
            u[n - 1] -= E::ONE;
            v[n - 1] += E::ONE;
            assert!(contract(&point, y, &x, &u, &v, &pads, t).is_err());
            v[n - 1] -= E::ONE;
            x[n / 2] += F::ONE;
            assert!(contract(&point, y, &x, &u, &v, &pads, t).is_err());
        }
        assert!(check(&[E::ONE; BITS], E::ZERO, &[], &[], &[], &pads, t).is_err());
        Ok(())
    }
}
