//! Prover-local conversion of the PLONK claims to multilinear evaluations.
//!
//! The source and verifier paths deliberately compute the targets differently.
//! No coefficients, mask values or extra claims are sent to a counterparty.
//! TODO: this is an algebra check. It still needs a hiding commitment with
//! authenticated openings of the four tables under the causal PLONK transcript.

use super::*;
use crate::{B, suite::config};
use plonky2::{
    field::polynomial::PolynomialCoeffs,
    iop::{ext_target::ExtensionTarget, witness::WitnessWrite},
};
use rayon::prelude::*;

type Ext = ExtensionTarget<2>;
const REPEATS: usize = 2;
const DOMAIN: &[u8] = b"KP/TENSOR/N15/W53-Z10-Q16-F46/2";

// Adjacent entries vary in the lowest bit. The multilinear equality
// weights at x_i = a^(2^i)/(1+a^(2^i)) are exactly a^j / scale.
fn coordinates(mut a: E) -> Result<([E; LOG_N], E)> {
    let mut point = [E::ZERO; LOG_N];
    let mut scale = E::ONE;
    for x in &mut point {
        let factor = E::ONE + a;
        ensure!(factor != E::ZERO, "singular tensor coordinate");
        *x = a / factor;
        scale *= factor;
        a *= a;
    }
    ensure!(a != E::ONE, "subgroup evaluation");
    Ok((point, scale))
}

fn equality(point: &[E]) -> Vec<E> {
    let mut values = Vec::with_capacity(1 << point.len());
    values.push(E::ONE);
    for &x in point {
        for i in 0..values.len() {
            let high = values[i] * x;
            values[i] -= high;
            values.push(high);
        }
    }
    values
}

// Evaluate the actual coefficient matrix, column by column. The low half
// of a private column is selected by a zero coordinate on the tail bit.
// The quotient's two extra pad columns are likewise outside its low half.
// Unused columns of a non-power-of-two width have prescribed value zero.
fn project(table: &[PolynomialCoeffs<F>], row: &[E], column: &[E]) -> Result<E> {
    ensure!(
        !table.is_empty()
            && row.len() == LOG_N
            && column.len() == table.len().next_power_of_two().ilog2() as usize
            && table.iter().all(|p| p.len() == N || p.len() == 2 * N),
        "invalid coefficient table"
    );
    let weights = equality(row);
    let columns = equality(column);
    let values: Vec<E> = table
        .par_iter()
        .map(|p| {
            p.coeffs[..N]
                .iter()
                .zip(&weights)
                .map(|(&c, w)| FieldExtension::<2>::scalar_mul(w, c))
                .sum()
        })
        .collect();
    Ok(values.into_iter().zip(columns).map(|(v, w)| v * w).sum())
}

// Independent verifier computation on claims only. In particular the
// shifted evaluation selects columns 0 and 1 in the original Z table.
fn fold_claims(values: &[E], point: &[E]) -> E {
    let mut layer = values.to_vec();
    layer.resize(1 << point.len(), E::ZERO);
    for &x in point {
        for j in 0..layer.len() / 2 {
            let a = layer[2 * j];
            layer[j] = a + x * (layer[2 * j + 1] - a);
        }
        layer.truncate(layer.len() / 2);
    }
    layer[0]
}

fn circuit_point(b: &mut B, mut a: Ext) -> ([Ext; LOG_N], Ext) {
    let one = b.one_extension();
    let mut scale = one;
    let point = std::array::from_fn(|_| {
        let denom = b.add_extension(one, a);
        let x = b.div_extension(a, denom);
        scale = b.mul_extension(scale, denom);
        a = b.square_extension(a);
        x
    });
    let vanishing = b.sub_extension(a, one);
    let _ = b.inverse_extension(vanishing);
    (point, scale)
}

fn circuit_fold(b: &mut B, values: &[Ext], point: &[Ext]) -> Ext {
    let mut layer = values.to_vec();
    layer.resize(1 << point.len(), b.zero_extension());
    for &x in point {
        for j in 0..layer.len() / 2 {
            let a = layer[2 * j];
            let diff = b.sub_extension(layer[2 * j + 1], a);
            layer[j] = b.mul_add_extension(x, diff, a);
        }
        layer.truncate(layer.len() / 2);
    }
    layer[0]
}

// Run after all commitments and claims are bound, on a fork of the
// challenger. The ordinary batched opening uses the original challenger.
pub(super) fn audit(
    v: &Verifier,
    batches: &[Batch; 3],
    inputs: &[F],
    claims: &[E],
    fixed: &[E],
    mut sponge: Sponge,
    z: E,
) -> Result<()> {
    let start = Instant::now();
    ensure!(claims.len() == COLUMNS + NEXT && fixed.len() == 46);
    let public = v.public_oracle()?;
    ensure!(public.polynomials.len() == fixed.len());
    let mut b = B::new(config());
    let domain: Vec<_> = DOMAIN.iter().copied().map(F::from_canonical_u8).collect();
    b.set_domain_separator(domain.clone());
    let mut pw = PartialWitness::new();
    let statement = b.add_virtual_public_input_arr::<WIDTH>();
    pw.set_target_arr(&statement, inputs)?;
    let roots = batches.each_ref().map(|source| source.merkle_tree.cap.0[0]);
    let [w, p, q] = roots.map(|digest| -> Result<_> {
        let root = b.add_virtual_hash();
        pw.set_hash_target(root, digest)?;
        Ok(root)
    });
    let ys = b.add_virtual_extension_targets(claims.len());
    let fs = b.add_virtual_extension_targets(fixed.len());
    pw.set_extension_targets(&ys, claims)?;
    pw.set_extension_targets(&fs, fixed)?;
    let (mut fs_circuit, zt) = prefix::constrain(&mut b, v, &statement, &[w?, p?, q?], &ys, &fs);
    let prefix = b.num_gates();
    sponge.observe_elements(&domain);
    fs_circuit.observe_elements(&b.constants(&domain));
    let g = F::primitive_root_of_unity(LOG_N);
    let shifted = z * E::from(g);
    let shifted_t = b.mul_const_extension(g, zt);
    let points = [coordinates(z)?, coordinates(shifted)?];
    let targets = [circuit_point(&mut b, zt), circuit_point(&mut b, shifted_t)];
    for ((row, _), (coords, _)) in points.iter().zip(&targets) {
        pw.set_extension_targets(coords, row)?;
    }
    let begin_z = WIDTHS[0];
    let products = &batches[1].polynomials;
    let tables = [
        (
            &batches[0].polynomials[..],
            &claims[..begin_z],
            &ys[..begin_z],
            0,
        ),
        (
            &products[..],
            &claims[begin_z..QUOTIENT],
            &ys[begin_z..QUOTIENT],
            0,
        ),
        (
            &batches[2].polynomials[..WIDTHS[2]],
            &claims[QUOTIENT..COLUMNS],
            &ys[QUOTIENT..COLUMNS],
            0,
        ),
        (&products[..], &claims[COLUMNS..], &ys[COLUMNS..], 1),
        (&public.polynomials[..], fixed, fs.as_slice(), 0),
    ];
    for _ in 0..REPEATS {
        for (table, values, vars, which) in tables {
            let (row, scale) = &points[which];
            let (_, scale_t) = targets[which];
            let bits = values.len().next_power_of_two().ilog2() as usize;
            let mut challenge = sponge.get_n_extension_challenges::<2>(bits);
            let coord = fs_circuit.get_n_extension_challenges(&mut b, bits);
            pw.set_extension_targets(&coord, &challenge)?;
            let expected = fold_claims(values, &challenge);
            let folded = circuit_fold(&mut b, vars, &coord);
            // At gz, the higher product-column bits must be zero, even
            // though the other eight columns in this table need not be.
            let width = table.len().next_power_of_two().ilog2() as usize;
            ensure!(values.len() == table.len() || (which == 1 && values.len() == NEXT));
            challenge.resize(width, E::ZERO);
            let actual = project(table, row, &challenge)?;
            ensure!(actual * *scale == expected, "tensor projection mismatch");
            let target = b.div_extension(folded, scale_t);
            pw.set_extension_target(target, actual)?;
        }
    }
    let gates = b.num_gates() - prefix;
    let data = b.build::<Config>();
    let proof = data.prove(pw)?;
    ensure!(proof.public_inputs == inputs);
    data.verify(proof)?;
    println!(
        "tensor_conversion local={COLUMNS} shifted={NEXT} fixed={} tables=4 points={} prefix_rows={prefix} conversion_rows={gates} elapsed_us={} terminal_pcs=false",
        fixed.len(),
        REPEATS * tables.len(),
        start.elapsed().as_micros()
    );
    Ok(())
}

#[test]
fn row_weights_and_shifted_column_selection() -> Result<()> {
    ensure!(coordinates(E::ONE).is_err());
    ensure!(coordinates(-E::ONE).is_err());
    ensure!(coordinates(E::primitive_root_of_unity(LOG_N)).is_err());
    let z = E::from_basefield_array([F::TWO, F::ONE]);
    let (row, scale) = coordinates(z)?;
    for (weight, power) in equality(&row).into_iter().zip(z.powers()) {
        ensure!(weight * scale == power);
    }
    let table: Vec<_> = (0..10)
        .map(|i| {
            let mut f = vec![F::ZERO; 2 * N];
            f[i] = F::ONE;
            f[N + i] = F::NEG_ONE;
            PolynomialCoeffs::new(f)
        })
        .collect();
    let mut point = [z, E::ZERO, E::ZERO, E::ZERO];
    let y = project(&table, &row, &point)? * scale;
    ensure!(y == fold_claims(&[E::ONE, z], &point[..1]));
    point[1] = E::ONE;
    ensure!(project(&table, &row, &point)? * scale != y);
    ensure!(project(&table, &row[..LOG_N - 1], &point).is_err());
    ensure!(project(&table, &row, &point[..1]).is_err());
    ensure!(project(&[], &row, &[]).is_err());
    Ok(())
}
