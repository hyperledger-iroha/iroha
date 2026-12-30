//! Fixed-point masking of U(t) + t^(n+1) V(t) at u, v and tau.
//! The map has eight base coordinates. No individual opening is released.
//! TODO: account for pad-dependent transcripts and prove a hiding opening.
use super::*;
use plonky2::field::extension::quartic::QuarticExtension;
type Q = QuarticExtension<F>;
type Matrix<T> = [[T; 8]; 8];

fn product(row: [F; 8], column: [F; 8]) -> F {
    row.into_iter().zip(column).map(|(a, b)| a * b).sum()
}

// Recompute every power from the exponent independently of either
// transcript layout. The first four columns multiply L, the rest R.
fn matrix(ends: Pair, t: Q) -> Matrix<F> {
    let mut rows = [[F::ZERO; 8]; 8];
    for j in 0..8 {
        let d = ((j / 4) * (LEN + 1) + j % 4) as u64;
        let [a, b] = ends.map(|x| x.exp_u64(d));
        let c = t.exp_u64(d);
        for (row, value) in rows.iter_mut().zip(a.0.into_iter().chain(b.0).chain(c.0)) {
            row[j] = value;
        }
    }
    rows
}

fn inverse(m: Matrix<F>) -> Result<Matrix<F>> {
    let mut a = m;
    let id: Matrix<F> = from_fn(|i| from_fn(|j| F::from_bool(i == j)));
    let mut inv = id;
    for k in 0..8 {
        let pivot = (k..8)
            .find(|&i| a[i][k] != F::ZERO)
            .ok_or_else(|| anyhow::anyhow!("joint mask rank"))?;
        a.swap(k, pivot);
        inv.swap(k, pivot);
        let f = a[k][k].inverse();
        for j in 0..8 {
            a[k][j] *= f;
            inv[k][j] *= f;
        }
        for i in 0..8 {
            if i == k {
                continue;
            }
            let f = a[i][k];
            for j in 0..8 {
                a[i][j] -= f * a[k][j];
                inv[i][j] -= f * inv[k][j];
            }
        }
    }
    ensure!(a == id, "joint row reduction");
    for (left, right) in [(&m, &inv), (&inv, &m)] {
        for i in 0..8 {
            for j in 0..8 {
                ensure!(
                    product(left[i], from_fn(|k| right[k][j])) == id[i][j],
                    "joint inverse"
                );
            }
        }
    }
    Ok(inv)
}

pub(super) fn check(ends: Pair, t: Q) -> Result<()> {
    inverse(matrix(ends, t))?;
    Ok(())
}

// Witness-side cross-check. Recover both cubics from the three *combined*
// differences, in a single system. No interpolation input enters the wire.
pub(super) fn recover(ends: Pair, t: Q, expected: &[F; 8], [u, v]: Pair, w: Q) -> Result<()> {
    let m = inverse(matrix(ends, t))?;
    let values = [
        u.0[0], u.0[1], v.0[0], v.0[1], w.0[0], w.0[1], w.0[2], w.0[3],
    ];
    for (row, &word) in m.into_iter().zip(expected) {
        ensure!(product(row, values) == word, "joint pad recovery");
    }
    Ok(())
}

// Expansion by the last row of each minor. Rows are always a prefix.
// This has a fixed circuit shape, no pivot advice or divisions.
pub(super) fn determinant(b: &mut B, matrix: Matrix<Target>) -> Target {
    let mut minor = [b.zero(); 256];
    minor[0] = b.one();
    for subset in 1usize..256 {
        let i = subset.count_ones() as usize - 1;
        let mut remaining = subset;
        let mut sign = F::ONE;
        while remaining != 0 {
            let j = remaining.ilog2() as usize;
            let bit = 1 << j;
            minor[subset] = b.arithmetic(
                sign,
                F::ONE,
                matrix[i][j],
                minor[subset ^ bit],
                minor[subset],
            );
            remaining ^= bit;
            sign = -sign;
        }
    }
    minor[255]
}

#[cfg(test)]
mod tests {
    use super::*;
    use plonky2::iop::witness::WitnessWrite;

    #[test]
    fn joint_rank_and_combined_recovery() -> Result<()> {
        let w = QuadraticExtension([F::ZERO, F::ONE]);
        let ends = [w + E::ONE, w + E::TWO];
        let t = QuarticExtension([F::ONE, F::TWO, F::ONE, F::TWO]);
        check(ends, t)?;
        ensure!(check([ends[0]; 2], t).is_err());
        ensure!(check(ends, Q::ONE).is_err());
        let pads = from_fn(|i| F::from_canonical_usize(11 * i + 2));
        let eval = |z: Q| {
            let run = |c: &[F]| c.iter().rev().fold(Q::ZERO, |a, &x| a * z + Q::from(x));
            run(&pads[..4]) + z.exp_u64((LEN + 1) as u64) * run(&pads[4..])
        };
        let pair = ends.map(|x| {
            let y = eval(QuarticExtension([x.0[0], F::ZERO, x.0[1], F::ZERO]));
            QuadraticExtension([y.0[0], y.0[2]])
        });
        recover(ends, t, &pads, pair, eval(t))?;
        for i in 0..8 {
            let mut altered = pads;
            altered[i] += F::ONE;
            ensure!(recover(ends, t, &altered, pair, eval(t)).is_err());
        }
        let mut b = crate::recursive::builder(2);
        let slots = from_fn(|_| b.add_virtual_target_arr::<8>());
        let d = determinant(&mut b, slots);
        b.register_public_input(d);
        let data = b.build::<Config>();
        let read = |rows: Matrix<F>| -> Result<F> {
            let mut pw = PartialWitness::new();
            for (targets, values) in slots.iter().zip(rows) {
                pw.set_target_arr(targets, &values)?;
            }
            let wit =
                generate_partial_witness::<F, Config, 2>(pw, &data.prover_only, &data.common)?;
            Ok(wit.get_target(d))
        };
        let mut m = matrix(ends, t);
        let a = read(m)?;
        ensure!(a * read(inverse(m)?)? == F::ONE);
        m.swap(0, 5);
        ensure!(read(m)? == -a);
        m[3] = m[7];
        ensure!(inverse(m).is_err() && read(m)? == F::ZERO);
        Ok(())
    }
}
