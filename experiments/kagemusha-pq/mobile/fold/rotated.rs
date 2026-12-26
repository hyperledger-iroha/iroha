//! Check the column sumcheck against the four original commitments.
//! The two rotated columns are evaluations of Z at g*z. Both linear
//! forms enter FRI before any query is sampled.
use super::*;
const ROW_BITS: usize = 15;
const COLUMNS: usize = 128;
const GROUPS: usize = 10;

// Fold products W(X) Y(X) in little-endian column order. The verifier
// knows both factors from the PLONK opening prefix and the ten functionals.
// Thus neither the round polynomial nor the terminal answer goes on the wire
// as a separate sumcheck message.
fn reduce<F: RichField + Extendable<D>, H: Hasher<F>, const D: usize>(
    fs: &mut Challenger<F, H>,
    mut w: Vec<F::Extension>,
    mut y: Vec<F::Extension>,
    mut sum: F::Extension,
) -> Result<(Vec<F::Extension>, F::Extension)> {
    ensure!(w.len() == COLUMNS && y.len() == COLUMNS);
    let mut point = Vec::with_capacity(7);
    while w.len() > 1 {
        let mut c = [F::Extension::ZERO; 3];
        for (a, b) in w.chunks_exact(2).zip(y.chunks_exact(2)) {
            let dw = a[1] - a[0];
            let dy = b[1] - b[0];
            c[0] += a[0] * b[0];
            c[1] += a[0] * dy + dw * b[0];
            c[2] += dw * dy;
        }
        ensure!(
            sum == c[0].double() + c[1] + c[2],
            "joint sumcheck mismatch"
        );
        fs.observe_extension_elements::<D>(&c);
        let r = fs.get_extension_challenge::<D>();
        sum = c[0] + r * (c[1] + r * c[2]);
        point.push(r);
        for v in [&mut w, &mut y] {
            for j in 0..v.len() / 2 {
                v[j] = v[2 * j] + r * (v[2 * j + 1] - v[2 * j]);
            }
            v.truncate(v.len() / 2);
        }
    }
    ensure!(
        w[0] != F::Extension::ZERO && sum == w[0] * y[0],
        "degenerate joint terminal"
    );
    Ok((point, y[0]))
}

/// Continue the same transcript after the ten projections.
pub(super) fn statement<F: RichField + Extendable<D>, H: Hasher<F>, const D: usize>(
    fs: &mut Challenger<F, H>,
    z: F::Extension,
    plan: &Plan<F::Extension>,
    claims: &FriOpenings<F, D>,
) -> Result<Terminal<F::Extension>> {
    ensure!(
        D == 2
            && claims.batches.len() == 2
            && claims.batches[0].values.len() == 126
            && claims.batches[1].values.len() == 2,
        "joint claims"
    );
    for &byte in b"KP/ROTATED/FRI/1" {
        fs.observe_element(F::from_canonical_u8(byte));
    }
    let lambda = fs.get_n_extension_challenges::<D>(GROUPS);
    let y = claims
        .batches
        .iter()
        .flat_map(|b| b.values.iter().copied())
        .collect::<Vec<_>>();
    let mut w = vec![F::Extension::ZERO; COLUMNS];
    let mut sum = F::Extension::ZERO;
    for (i, (a, b)) in lambda.into_iter().zip(plan.values()).enumerate() {
        ensure!(a != F::Extension::ZERO, "zero joint weight");
        let (batch, start, row) = plan.functional(i);
        let offset = if batch == 0 { start } else { 126 + start };
        let source = &y[offset..offset + row.len()];
        ensure!(
            source
                .iter()
                .zip(row)
                .map(|(&v, &r)| v * r)
                .sum::<F::Extension>()
                == b,
            "joint functional"
        );
        sum += a * b;
        for (dst, &coefficient) in w[offset..].iter_mut().zip(row) {
            *dst += a * coefficient;
        }
    }
    let (column, answer) = reduce::<F, H, D>(fs, w, y, sum)?;

    let mut a = z;
    let mut scale = F::Extension::ONE;
    for _ in 0..ROW_BITS {
        let denom = F::Extension::ONE + a;
        ensure!(denom != F::Extension::ZERO);
        scale *= denom;
        fs.observe_elements(&(a / denom).to_basefield_array());
        a *= a;
    }
    ensure!(a != F::Extension::ONE && scale * (z - F::Extension::ONE) == a - F::Extension::ONE);
    fs.observe_extension_elements::<D>(&column);
    let inv = scale.inverse();
    let normalized = answer * inv;
    fs.observe_elements(&normalized.to_basefield_array());
    // The final pair uses 1/S(z), despite being evaluated at g*z.
    let weights = weights(inv, &column, COLUMNS);
    let shifted = claims.batches[1]
        .values
        .iter()
        .zip(&weights[126..])
        .map(|(&v, &w)| w * v)
        .sum::<F::Extension>();
    Ok(Terminal {
        weights,
        values: [normalized - shifted, shifted],
    })
}
