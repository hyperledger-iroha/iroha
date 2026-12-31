//! Fixed-challenge masking of all three individual remainder polynomials.
//! No pad, evaluation or inverse is sent. TODO: prove adaptive hiding
//! with the actual commitment and opening before releasing any responses.
use super::super::super::point::{FREE, FRESH as M};
use super::*;

type Matrix<T> = [[T; M]; M];
const LOW: usize = 5;
const _: () = assert!(FREE == LEN - 64 && M == 18 && 1 << LOW == 32);

// The public weights vanish throughout this aligned 32-entry block.
// Its entire influence on the point transcript factors through one
// extension word delta after five folds. For a change p in its first
// M words, the raw X and high-quotient changes at t are respectively
// t^FREE P(t) and prefix(t) P(t) + high H(t), with
// P = sum p_j T^j, H = sum p_j sum_{k<j} chi_k T^(j-1-k).
// high is the basis weight of the upper bits of FREE.
fn matrix(point: &[E; BITS], ends: Pair, t: Q) -> Matrix<F> {
    let w = chi(&point[..LOW]);
    let mut m = [[F::ZERO; M]; M];
    for j in 0..M {
        // Use the explicit monomials here. The circuit uses a recurrence.
        for (offset, z) in [(0, embed(ends[0])), (2, embed(ends[1])), (4, t)] {
            let p = z.exp_u64(j as u64);
            let h: Q = (0..j)
                .map(|k| embed(w[k]) * z.exp_u64((j - 1 - k) as u64))
                .sum();
            for (base, x) in [(offset, p), (offset + 8, h)] {
                if offset == 4 {
                    for (i, v) in x.0.into_iter().enumerate() {
                        m[base + i][j] = v;
                    }
                } else {
                    m[base][j] = x.0[0];
                    m[base + 1][j] = x.0[2];
                }
            }
        }
        m[16][j] = w[j].0[0];
        m[17][j] = w[j].0[1];
    }
    m
}

// Deliberately reject a missing leading pivot even for an invertible
// matrix. This fixes the same elimination order in both verifiers.
fn pivots(mut m: Matrix<F>) -> Result<[F; M]> {
    let mut out = [F::ZERO; M];
    for i in 0..M {
        let row = m[i];
        ensure!(row[i] != F::ZERO, "masking block pivot {i}");
        out[i] = row[i];
        let scale = row[i].inverse();
        for below in &mut m[i + 1..] {
            let factor = below[i] * scale;
            for j in i + 1..M {
                below[j] -= factor * row[j];
            }
        }
    }
    Ok(out)
}

pub(super) fn check(point: &[E; BITS], ends: Pair, t: Q) -> Result<()> {
    let high: E = (LOW..BITS)
        .map(|k| {
            if FREE >> k & 1 == 0 {
                E::ONE - point[k]
            } else {
                point[k]
            }
        })
        .product();
    ensure!(high != E::ZERO, "zero high mask weight");
    pivots(matrix(point, ends, t))?;
    Ok(())
}

fn targets(b: &mut B, point: &[X; BITS], ends: [X; 2], t: Wide) -> Matrix<Target> {
    let one = b.one_extension();
    let zero = b.zero_extension();
    let mut w = [zero; M];
    w[0] = one;
    for (i, &r) in point[..LOW].iter().enumerate() {
        let d = 1 << i;
        for j in 0..d {
            let scaled = b.mul_extension(w[j], r);
            if j + d < M {
                w[j + d] = scaled;
            }
            w[j] = b.sub_extension(w[j], scaled);
        }
    }
    let mut m = [[b.zero(); M]; M];
    for (i, z) in ends.into_iter().enumerate() {
        let (mut p, mut h) = (one, zero);
        for (j, &weight) in w.iter().enumerate() {
            for k in 0..2 {
                m[2 * i + k][j] = p.0[k];
                m[8 + 2 * i + k][j] = h.0[k];
            }
            if j + 1 < M {
                p = b.mul_extension(p, z);
                h = b.mul_add_extension(h, z, weight);
            }
        }
    }
    let (mut p, mut h) = (Wide(one, zero), Wide(zero, zero));
    for (j, &weight) in w.iter().enumerate() {
        for (start, Wide(a, c)) in [(4, p), (12, h)] {
            for (k, v) in [a.0[0], c.0[0], a.0[1], c.0[1]].into_iter().enumerate() {
                m[start + k][j] = v;
            }
        }
        m[16][j] = weight.0[0];
        m[17][j] = weight.0[1];
        if j + 1 < M {
            p = p.mul(b, t);
            h = h.mul(b, t);
            h.0 = b.add_extension(h.0, weight);
        }
    }
    m
}

pub(super) fn constrain(
    b: &mut B,
    point: &[X; BITS],
    ends: [X; 2],
    t: Wide,
    active: BoolTarget,
) -> [Target; M] {
    let one = b.one();
    let unit = b.one_extension();
    let mut high = b.sub_extension(unit, point[LOW]);
    for &r in &point[LOW + 1..] {
        high = b.mul_extension(high, r);
    }
    let high = ExtensionTarget(from_fn(|i| b.select(active, high.0[i], unit.0[i])));
    let inv = b.inverse_extension(high);
    let product = b.mul_extension(high, inv);
    b.connect_extension(product, unit);
    let mut m = targets(b, point, ends, t);
    from_fn(|i| {
        let row = m[i];
        // An inactive slot must never need an inverse of a dummy pivot.
        let pivot = b.select(active, row[i], one);
        let inv = b.inverse(pivot);
        let product = b.mul(pivot, inv);
        b.connect(product, one);
        for below in &mut m[i + 1..] {
            let factor = b.mul(below[i], inv);
            for j in i + 1..M {
                below[j] = b.arithmetic(F::NEG_ONE, F::ONE, factor, row[j], below[j]);
            }
        }
        pivot
    })
}

pub(in crate::recursive::whole::gap) fn test_point() -> [E; BITS] {
    from_fn(|j| E::from_canonical_usize(3 + j * j) + OMEGA * E::from_canonical_usize(19 + 3 * j))
}

#[test]
fn every_mask_pivot_matches_the_circuit() -> Result<()> {
    use plonky2::iop::witness::WitnessWrite;
    let mut b = crate::recursive::builder(2);
    let active = b.add_virtual_bool_target_safe();
    let inputs = from_fn(|_| b.add_virtual_extension_target());
    let z = from_fn(|_| b.add_virtual_extension_target());
    let t = Wide(
        b.add_virtual_extension_target(),
        b.add_virtual_extension_target(),
    );
    let rows = targets(&mut b, &inputs, z, t);
    let diag = constrain(&mut b, &inputs, z, t, active);
    let data = b.build::<Config>();
    let point = test_point();
    let ends = [E::ONE + OMEGA, E::TWO + OMEGA];
    let q = QuarticExtension([F::TWO, F::ONE, F::TWO, F::TWO]);
    check(&point, ends, q)?;
    let assign = |enabled: bool, r: [E; BITS]| -> Result<_> {
        let mut pw = PartialWitness::new();
        pw.set_bool_target(active, enabled)?;
        for (&a, v) in inputs
            .iter()
            .zip(r)
            .chain(z.iter().zip(ends))
            .chain([&t.0, &t.1].into_iter().zip(pair(q)))
        {
            pw.set_extension_target(a, v)?;
        }
        Ok(generate_partial_witness::<F, Config, 2>(
            pw,
            &data.prover_only,
            &data.common,
        )?)
    };
    let w = assign(true, point)?;
    let m = matrix(&point, ends, q);
    for (row, x) in rows.into_iter().zip(m) {
        ensure!(w.get_targets(&row) == x);
    }
    ensure!(w.get_targets(&diag) == pivots(m)?);
    let off = assign(false, [E::ZERO; BITS])?;
    ensure!(off.get_targets(&diag) == [F::ONE; M]);
    for i in LOW..BITS {
        let mut bad = point;
        bad[i] = if i == LOW { E::ONE } else { E::ZERO };
        ensure!(check(&bad, ends, q).is_err());
    }
    ensure!(check(&[E::TWO; BITS], ends, q).is_err());
    ensure!(check(&point, [ends[0]; 2], q).is_err());
    let mut m = m;
    m.swap(0, 1);
    ensure!(pivots(m).is_err());
    Ok(())
}

// Independent derivative of (y, X, U, V) in all 26 mask directions.
// Work from the *low* triangle: the changed X index i is in the final
// 64 words, so k>i takes at most 63 terms even at the full domain size.
// No H recurrence, determinant circuit or private coefficients are used.
const TOTAL: usize = M + 8;
type Joint = [[F; TOTAL]; TOTAL];
fn derivatives(point: &[E; BITS], ends: Pair, t: Q) -> Result<Joint> {
    let weight = |i: usize| -> E {
        point
            .iter()
            .enumerate()
            .map(|(j, &r)| if i >> j & 1 == 1 { r } else { E::ONE - r })
            .product()
    };
    let mut m = [[F::ZERO; TOTAL]; TOTAL];
    for (offset, z) in [(0, embed(ends[0])), (2, embed(ends[1])), (4, t)] {
        ensure!(z != Q::ZERO, "zero evaluation point");
        let n = z.exp_u64(LEN as u64);
        let inverse = (z * n).inverse();
        let g: Q = point
            .iter()
            .enumerate()
            .map(|(j, &r)| embed(r) + embed(E::ONE - r) * z.exp_u64(1 << j))
            .product();
        for j in 0..TOTAL {
            let (x, u, v) = if j < M {
                let i = FREE + j;
                let y = weight(i);
                m[0][j] = y.0[0];
                m[1][j] = y.0[1];
                let x = z.exp_u64(i as u64);
                let u: Q = (i + 1..LEN)
                    .map(|k| embed(weight(k)) * z.exp_u64((LEN + i - k) as u64))
                    .sum();
                (x, u, (z * g * x - u - n * embed(y)) * inverse)
            } else if j < M + 4 {
                (Q::ZERO, z.exp_u64((j - M) as u64), Q::ZERO)
            } else {
                (Q::ZERO, Q::ZERO, z.exp_u64((j - M - 4) as u64))
            };
            for (l, value) in [x, u, v].into_iter().enumerate() {
                let first = 2 + 8 * l + offset;
                if offset == 4 {
                    for (k, c) in value.0.into_iter().enumerate() {
                        m[first + k][j] = c;
                    }
                } else {
                    let [a, b] = pair(value);
                    ensure!(b == E::ZERO, "endpoint coordinates");
                    m[first][j] = a.0[0];
                    m[first + 1][j] = a.0[1];
                }
            }
        }
    }
    Ok(m)
}

pub(super) fn audit(point: &[E; BITS], ends: Pair, t: Q) -> Result<()> {
    let mut m = derivatives(point, ends, t)?;
    // Column pivoting here is independent of the no-pivot 18x18 check.
    for i in 0..TOTAL {
        let k = (i..TOTAL)
            .find(|&k| m[i][k] != F::ZERO)
            .ok_or_else(|| anyhow::anyhow!("joint mask rank {i}"))?;
        for r in &mut m {
            r.swap(i, k);
        }
        let row = m[i];
        let inv = row[i].inverse();
        for r in &mut m[i + 1..] {
            let a = r[i] * inv;
            for j in i..TOTAL {
                r[j] -= a * row[j];
            }
        }
    }
    Ok(())
}

#[test]
fn all_joint_coordinates_match_full_product() -> Result<()> {
    let r = test_point();
    let z = [OMEGA + E::ONE, OMEGA + E::TWO];
    let t = QuarticExtension([F::TWO, F::ONE, F::TWO, F::TWO]);
    audit(&r, z, t)?;
    ensure!(audit(&r, [z[0]; 2], t).is_err());
    ensure!(derivatives(&r, z, Q::ZERO).is_err());
    let m = derivatives(&r, z, t)?;
    let d: [F; TOTAL] = from_fn(|j| F::from_canonical_usize(j * j + 9 * j + 3));
    let mut x = vec![F::ZERO; LEN];
    x[FREE..FREE + M].copy_from_slice(&d[..M]);
    let y: E = chi(&r)[FREE..FREE + M]
        .iter()
        .zip(&d)
        .map(|(&a, &b)| a * E::from(b))
        .sum();
    let p = narrow::masked(&x, &r, y, d[M..].try_into()?)?;
    let residues = Residues::reduce(z, t, &x, &p.0[..LEN], &p.0[LEN + 1..])?;
    let mut actual = y.0.to_vec();
    for row in residues.0 {
        for u in z {
            actual.extend(pair(eval(&row, embed(u)))[0].0);
        }
        actual.extend(eval(&row, t).0);
    }
    ensure!(actual.len() == TOTAL);
    for (a, row) in actual.into_iter().zip(m) {
        ensure!(a == row.into_iter().zip(d).map(|(x, y)| x * y).sum::<F>());
    }
    Ok(())
}
