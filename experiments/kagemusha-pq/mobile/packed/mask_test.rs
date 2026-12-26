//! Fixed-view additive correction for public polynomial samples.
//! This checks an identity, without modelling any commitment or transcript.
use super::*;
use plonky2::field::types::Sample;
use rand::{SeedableRng, rngs::ChaCha20Rng};
use table::Lane;

fn evaluate(p: &[F], x: F) -> F {
    p.iter().rev().fold(F::ZERO, |y, &a| y * x + a)
}

// Multiply in place by the base polynomial (T-z)(T-conj(z)).
fn protect(p: &mut Vec<F>, z: E) {
    let conjugate = QuadraticExtension([z.0[0], -z.0[1]]);
    let [trace, zero] = (z + conjugate).0;
    assert_eq!(zero, F::ZERO);
    let [norm, zero] = (z * conjugate).0;
    assert_eq!(zero, F::ZERO);
    let n = p.len();
    p.resize(n + 2, F::ZERO);
    for i in (0..n).rev() {
        let a = p[i];
        p[i + 2] += a;
        p[i + 1] -= trace * a;
        p[i] = norm * a;
    }
}

// Interpolate the lane zero residual at T_i = x_i^4 before multiplying
// all four lanes by their common pair (or two pairs) of claim factors.
fn corrected(group: usize, z: E, xs: &[F], rng: &mut ChaCha20Rng) -> Vec<F> {
    let width = N - if group == Z { 4 } else { 2 };
    let mut residual = vec![F::ZERO; 4 * width];
    for (j, lane) in lanes(group).into_iter().enumerate() {
        if matches!(lane, Lane::Value(_)) {
            for c in residual[j..].iter_mut().step_by(4) {
                *c = F::sample(rng);
            }
        }
    }
    let mut correction = vec![F::ZERO; xs.len()];
    let mut basis = vec![F::ONE];
    for &x in xs {
        let t = x.exp_power_of_2(2);
        let scale = -(evaluate(&residual, x) + evaluate(&correction, t)) / evaluate(&basis, t);
        for (c, &b) in correction.iter_mut().zip(&basis) {
            *c += scale * b;
        }
        basis.push(F::ZERO);
        for i in (1..basis.len()).rev() {
            basis[i] = basis[i - 1] - basis[i] * t;
        }
        basis[0] *= -t;
    }
    for (b, c) in residual.chunks_exact_mut(4).zip(correction) {
        b[0] = c;
    }
    let mut p = vec![F::ZERO; D];
    for j in 0..4 {
        let mut lane: Vec<_> = residual[j..].iter().step_by(4).copied().collect();
        protect(&mut lane, z);
        if group == Z {
            protect(&mut lane, shifted(z));
        }
        assert_eq!(lane.len(), N);
        for (b, c) in p.chunks_exact_mut(4).zip(lane) {
            b[j] = c;
        }
    }
    p
}

// Euclidean division by Y^4 - z in interleaved coefficient order.
fn divide(p: &[F], z: E) -> ([E; 4], Vec<E>) {
    assert_eq!(p.len(), D);
    let mut r: Vec<_> = p.iter().copied().map(E::from).collect();
    for i in (4..D).rev() {
        let y = r[i];
        r[i - 4] += z * y;
    }
    (r[..4].try_into().unwrap(), r.split_off(4))
}

fn translation(z: E, xs: &[F], weights: &[E], rng: &mut ChaCha20Rng) -> Vec<Vec<F>> {
    let mut delta = vec![vec![F::ZERO; D]; 12];
    delta.extend((12..40).map(|g| corrected(g, z, xs, rng)));
    let mut h = vec![E::ZERO; D];
    for (p, &nu) in delta.iter().zip(weights) {
        for (c, &v) in h.iter_mut().zip(p) {
            *c -= nu * E::from(v);
        }
    }
    // H = -(T-z)Q includes the same Z polynomial a second time at w.
    let (r, q) = divide(&delta[Z], shifted(z));
    assert_eq!(r, [E::ZERO; 4]);
    assert_ne!(q[D - 8 + 1], E::ZERO);
    for (i, y) in q.into_iter().enumerate() {
        let v = weights[GROUPS] * y;
        h[i] += z * v;
        h[i + 4] -= v;
    }
    let [a, b] = [weights[40], weights[41]];
    let [a0, a1] = a.0;
    let [b0, b1] = b.0;
    let det = a0 * b1 - a1 * b0;
    assert_ne!(det, F::ZERO);
    let inv = det.inverse();
    let mut u = Vec::with_capacity(D);
    let mut v = Vec::with_capacity(D);
    for y in h {
        let [c, d] = y.0;
        let left = (c * b1 - d * b0) * inv;
        let right = (a0 * d - a1 * c) * inv;
        assert_eq!(a * E::from(left) + b * E::from(right), y);
        u.push(left);
        v.push(right);
    }
    delta.extend([u, v]);
    delta
}

#[derive(PartialEq, Eq)]
struct View {
    rows: Vec<F>,
    claims: [E; CLAIMS],
    quotient: Vec<E>,
    guarded: Vec<E>,
}

fn view(polys: &[Vec<F>], z: E, xs: &[F], weights: &[E]) -> View {
    let rows = polys
        .iter()
        .flat_map(|p| xs.iter().map(|&x| evaluate(p, x)))
        .collect();
    let mut claims = [None; CLAIMS];
    let mut qs = Vec::new();
    let mut quotient = vec![E::ZERO; D - 4];
    for (i, &weight) in weights[..=GROUPS].iter().enumerate() {
        let next = i == GROUPS;
        let group = if next { Z } else { i };
        let (r, q) = divide(&polys[group], if next { shifted(z) } else { z });
        for (l, c) in lanes(group).into_iter().zip(r) {
            if let Some(s) = slot(l, next) {
                assert!(claims[s].replace(c).is_none());
            } else {
                assert_eq!(c, E::ZERO);
            }
        }
        for (a, &b) in quotient.iter_mut().zip(&q) {
            *a += weight * b;
        }
        qs.push(q);
    }
    let guarded = reduce(&qs, weights);
    assert_eq!(guarded.len(), D);
    for (i, &y) in guarded.iter().enumerate() {
        let low = quotient.get(i).copied().unwrap_or(E::ZERO);
        let high = if i < 4 { E::ZERO } else { quotient[i - 4] };
        assert_eq!(y, high + weights[GROUPS + 1] * low);
    }
    View {
        rows,
        claims: claims.map(Option::unwrap),
        quotient,
        guarded,
    }
}

#[test]
fn full_degree_fixed_view_mask_translation() {
    assert_eq!(
        (N, D, BITS, GROUPS, QUERIES, CLAIMS),
        (32768, 131072, 23, 42, 22, 165)
    );
    let mut rng = ChaCha20Rng::from_seed([37; 32]);
    let indices: [usize; QUERIES] =
        std::array::from_fn(|_| F::sample(&mut rng).to_canonical_u64() as usize % (1 << BITS));
    let xs = indices.map(point);
    for (i, &x) in xs.iter().enumerate() {
        assert!((0..i).all(|j| indices[j] >> 2 != indices[i] >> 2
            && xs[j].exp_power_of_2(2) != x.exp_power_of_2(2)));
    }
    let z = E::sample(&mut rng);
    assert!(!z.0.contains(&F::ZERO));
    assert_ne!(shifted(z), z);
    assert_ne!(shifted(z), QuadraticExtension([z.0[0], -z.0[1]]));
    let weights: [E; GROUPS + 2] = std::array::from_fn(|_| E::sample(&mut rng));
    assert!(!weights.contains(&E::ZERO));
    assert_ne!(weights[GROUPS + 1].0[1], F::ZERO);
    let delta = translation(z, &xs, &weights, &mut rng);
    assert_eq!(delta.len(), GROUPS);
    let mut polys = vec![vec![F::ZERO; D]; GROUPS];
    let mut changed = (0, 0);
    for (g, p) in polys.iter_mut().enumerate() {
        for (j, lane) in lanes(g).into_iter().enumerate() {
            let active = delta[g][j..].iter().step_by(4).any(|&v| v != F::ZERO);
            assert_eq!(active, g >= 12 && lane != Lane::Pad);
            if lane != Lane::Pad {
                for c in p[j..].iter_mut().step_by(4) {
                    *c = F::sample(&mut rng);
                }
            }
            if active {
                match lane {
                    Lane::Value(_) => changed.0 += 1,
                    Lane::Mask(_) => changed.1 += 1,
                    Lane::Pad => unreachable!(),
                }
            }
        }
    }
    assert_eq!(changed, (79, 36));
    let before = view(&polys, z, &xs, &weights);
    for (p, d) in polys.iter_mut().zip(delta) {
        for (v, u) in p.iter_mut().zip(d) {
            *v += u;
        }
    }
    let after = view(&polys, z, &xs, &weights);
    assert_eq!(before.rows, after.rows);
    assert_eq!(before.claims, after.claims);
    assert!(before.quotient == after.quotient);
    assert!(before.guarded == after.guarded);
}
