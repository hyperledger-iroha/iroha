//! Degree-eleven sumcheck over votes. Local equations carry a random vote
//! weight. Shared-path equations must cancel across votes, so they carry
//! only the real-vote selector. Both selectors exclude the padded suffix.

use super::{Circuit, F, decode};
#[cfg(feature = "prover")]
use super::{LOCAL, Layout, State};
use fastpq_xmss_kernel::{Transcript, VerifierError};
#[cfg(feature = "prover")]
use fiat_shamir_prover::ProverState;
#[cfg(feature = "prover")]
use primitives::{
    field::F64,
    multilinear::{eq_table_serial, interp},
};
#[cfg(feature = "prover")]
use rayon::prelude::*;

/// Evaluate sum_{v<count} eq(alpha,v) eq(point,v) with two accumulators.
/// After each bit, "below" covers the strict prefix in the low bits and
/// "all" covers every assignment of those bits.
fn prefix_weight(alpha: &[F], point: &[F], count: usize) -> F {
    let (mut below, mut all) = (F::ZERO, F::ONE);
    for (bit, (&a, &r)) in alpha.iter().zip(point).enumerate() {
        let zero = (F::ONE + a) * (F::ONE + r);
        let one = a * r;
        below = if count >> bit & 1 == 0 {
            below * zero
        } else {
            all * zero + below * one
        };
        all *= zero + one;
    }
    if count == 1 << point.len() {
        all
    } else {
        below
    }
}

/// Multilinear extension of v < count, with the low bit first.
fn active_prefix(point: &[F], count: usize) -> F {
    if count == 1 << point.len() {
        return F::ONE;
    }
    let mut below = F::ZERO;
    for (bit, &r) in point.iter().enumerate() {
        below = if count >> bit & 1 == 0 {
            (F::ONE + r) * below
        } else {
            F::ONE + r + r * below
        };
    }
    below
}

#[cfg(feature = "prover")]
fn rows(circuit: &Circuit, alpha: &[F], layout: &Layout, x: &[State], y: &[State]) -> Vec<Vec<F>> {
    let count = layout.offsets[1];
    eq_table_serial(alpha)
        .into_par_iter()
        .enumerate()
        .map(|(v, weight)| {
            let mut p = if v < count {
                let gather = |states: &[State]| -> [State; LOCAL] {
                    std::array::from_fn(|row| {
                        let run = layout.interval(row);
                        if v < run.len() {
                            states[run.start + v]
                        } else {
                            [0; 25]
                        }
                    })
                };
                circuit.project([&gather(x), &gather(y)])
            } else {
                vec![F::ZERO; circuit.width]
            };
            p.extend((0..alpha.len()).map(|i| F::new(((v >> i) & 1) as u64, 0, 0)));
            p.push(if v < count { F::ONE } else { F::ZERO });
            p.push(if v < count { weight } else { F::ZERO });
            p
        })
        .collect()
}

#[cfg(feature = "prover")]
fn summand(circuit: &Circuit, row: &[F]) -> F {
    let (weight, data) = row.split_last().unwrap();
    let (active, data) = data.split_last().unwrap();
    *weight * circuit.evaluate(data, &data[circuit.width..]) + *active * circuit.merges(data)
}

// Seven chain bits, two step bits, one digest and one vote weight.
// The running sum gives g(1) once g(0) is known.
const DEGREE: usize = 11;
const NODES: [F; DEGREE + 1] = {
    let mut nodes = [F::ZERO; DEGREE + 1];
    let mut i = 0;
    while i <= DEGREE {
        nodes[i] = F::new(i as u64, 0, 0);
        i += 1;
    }
    nodes
};

fn lagrange(values: [F; DEGREE + 1], r: F) -> F {
    values
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            let (mut num, mut den) = (v, F::ONE);
            for (j, &point) in NODES.iter().enumerate() {
                if i != j {
                    num *= r + point;
                    den *= NODES[i] + point;
                }
            }
            num * den.inv()
        })
        .sum()
}

#[cfg(feature = "prover")]
pub(super) fn prove(
    ps: &mut ProverState,
    circuit: &Circuit,
    alpha: &[F],
    layout: &Layout,
    x: &[State],
    y: &[State],
) -> Vec<F> {
    let mut rows = rows(circuit, alpha, layout, x, y);
    let mut point = Vec::with_capacity(alpha.len());
    while rows.len() > 1 {
        let width = rows[0].len();
        let g = rows
            .par_chunks_exact(2)
            .map_init(
                || vec![F::ZERO; width],
                |scratch, pair| {
                    let mut g = [F::ZERO; DEGREE];
                    // Both selectors vanish identically on a padded pair.
                    if pair.iter().all(|p| p[width - 2..] == [F::ZERO; 2]) {
                        return g;
                    }
                    g[0] = summand(circuit, &pair[0]);
                    for (value, &node) in g[1..].iter_mut().zip(&NODES[2..]) {
                        for ((dst, &a), &b) in scratch.iter_mut().zip(&pair[0]).zip(&pair[1]) {
                            *dst = a + (a + b).mul_base(F64(node.c0));
                        }
                        *value = summand(circuit, scratch);
                    }
                    g
                },
            )
            .reduce(
                || [F::ZERO; DEGREE],
                |a, b| std::array::from_fn(|i| a[i] + b[i]),
            );
        ps.add_scalars(&g);
        let r = ps.sample();
        point.push(r);
        rows = rows
            .par_chunks_exact(2)
            .map(|pair| {
                pair[0]
                    .iter()
                    .zip(&pair[1])
                    .map(|(&a, &b)| interp(a, b, r))
                    .collect()
            })
            .collect();
    }
    // Bind all claimed projections before mixing them for a joint opening.
    ps.add_scalars(&rows[0][..circuit.width]);
    point
}

pub(super) fn verify(
    tr: &mut Transcript<'_>,
    circuit: &Circuit,
    alpha: &[F],
    count: usize,
) -> Result<(Vec<F>, Vec<F>), VerifierError> {
    let mut claim = F::ZERO;
    let mut point = Vec::with_capacity(alpha.len());
    for _ in alpha {
        let g0 = decode(tr.next_scalar()?);
        let mut values = [F::ZERO; DEGREE + 1];
        values[0] = g0;
        values[1] = g0 + claim;
        for v in &mut values[2..] {
            *v = decode(tr.next_scalar()?);
        }
        let r = decode(tr.sample());
        point.push(r);
        claim = lagrange(values, r);
    }
    let projections = (0..circuit.width)
        .map(|_| tr.next_scalar().map(decode))
        .collect::<Result<Vec<_>, _>>()?;
    if claim
        != prefix_weight(alpha, &point, count) * circuit.evaluate(&projections, &point)
            + active_prefix(&point, count) * circuit.merges(&projections)
    {
        return Err(VerifierError::KeccakOpening);
    }
    Ok((point, projections))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_matches_explicit_padding_for_every_cut() {
        let alpha: Vec<_> = (2..10).map(|v| F::new(v, v + 1, 0)).collect();
        let point: Vec<_> = (3..11).map(|v| F::new(v, 0, v + 2)).collect();
        let a = eq_table_serial(&alpha);
        let b = eq_table_serial(&point);
        let mut expected = F::ZERO;
        let mut active = F::ZERO;
        for count in 0..=a.len() {
            assert_eq!(prefix_weight(&alpha, &point, count), expected);
            assert_eq!(active_prefix(&point, count), active);
            if count < a.len() {
                active += b[count];
                expected += a[count] * b[count];
            }
        }
    }

    #[test]
    fn maximum_degree_round_interpolation() {
        let f = |x: F| x.square().square().square() * x.square() * x + x * F::Y + F::ONE;
        let r = F::new(9, 8, 7);
        assert_eq!(lagrange(NODES.map(f), r), f(r));
    }
}
