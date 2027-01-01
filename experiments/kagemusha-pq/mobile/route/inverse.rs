//! Recover the private remainders from their masked images inside a slot.
//! The verifier still needs the precommitted private offsets. No claim of
//! knowledge of the early vector follows from this invertible translation.
use super::*;

// Given the values at u, v and tau, first remove the line through u,v.
// Divide the tower residual by (tau-u)(tau-v) using its conjugate.
// All three inversions are checked in E. The query guards imply their
// denominators are nonzero, including the canonical disabled transcript.
fn interpolate(b: &mut B, [u, v]: [X; 2], t: Wide, [x, y]: [X; 2], z: Wide) -> [X; 4] {
    let zero = b.zero_extension();
    let dy = b.sub_extension(y, x);
    let du = b.sub_extension(v, u);
    let slope = b.div_extension(dy, du);
    let at = b.mul_extension(u, slope);
    let origin = b.sub_extension(x, at);

    let line = t.scale(b, slope);
    let d = b.sub_extension(z.0, line.0);
    let residual = Wide(b.sub_extension(d, origin), b.sub_extension(z.1, line.1));
    let left = Wide(b.sub_extension(t.0, u), t.1);
    let right = Wide(b.sub_extension(t.0, v), t.1);
    let factor = left.mul(b, right);
    let norm = factor.norm(b);
    let inv = b.inverse_extension(norm);
    let bar = Wide(factor.0, b.sub_extension(zero, factor.1));
    let q = residual.mul(b, bar).scale(b, inv);
    let k1 = b.div_extension(q.1, t.1);
    let shift = b.mul_extension(k1, t.0);
    let k0 = b.sub_extension(q.0, shift);

    let uv = b.mul_extension(u, v);
    let sum = b.add_extension(u, v);
    let a = b.mul_add_extension(uv, k0, origin);
    let d = b.mul_add_extension(uv, k1, slope);
    let tmp = b.mul_extension(sum, k0);
    let linear = b.sub_extension(d, tmp);
    let tmp = b.mul_extension(sum, k1);
    let square = b.sub_extension(k0, tmp);
    [a, linear, square, k1]
}

pub(super) fn recover(
    b: &mut B,
    packet: &image::Targets,
    pads: &[Target; 8],
    ends: [X; 2],
    lanes: [[X; 3]; 2],
    t: Wide,
    [scale, step]: [Wide; 2],
) -> Rows {
    let zero = b.zero_extension();
    // Form offsets by columns. The forward check uses the original
    // independently wired row order and starts from recovered values.
    let mut d = from_fn::<_, 16, _>(|i| packet.coins[i]);
    for (j, &coin) in packet.coins[16..].iter().enumerate() {
        for (word, &s) in d.iter_mut().zip(&packet.seed[j..]) {
            *word = b.mul_add(coin, s, *word);
        }
    }
    let dx: [X; 4] = from_fn(|j| ExtensionTarget([d[2 * j], d[2 * j + 1]]));
    let dv: [X; 4] = from_fn(|j| ExtensionTarget([d[8 + 2 * j], d[9 + 2 * j]]));
    // dU = (T G) dX - T^(n+1) dV. Evaluate using the weights
    // already computed in the three independent equation checks.
    let mut value = [zero; 2];
    let mut tower = Wide(zero, zero);
    for j in (0..4).rev() {
        for i in 0..2 {
            let [a, c, _] = lanes[i];
            let ax = b.mul_extension(a, dx[j]);
            let cv = b.mul_extension(c, dv[j]);
            let term = b.sub_extension(ax, cv);
            value[i] = b.mul_add_extension(ends[i], value[i], term);
        }
        let ax = scale.scale(b, dx[j]);
        let cv = step.scale(b, dv[j]);
        let term = Wide(b.sub_extension(ax.0, cv.0), b.sub_extension(ax.1, cv.1));
        tower = tower.mul(b, t).plus(b, term);
    }
    let du = interpolate(b, ends, t, value, tower);
    let mut raw = packet.image;
    for j in 0..4 {
        raw[0][j] = b.sub_extension(raw[0][j], dx[j]);
        raw[1][j] = b.sub_extension(raw[1][j], du[j]);
        raw[2][j] = b.sub_extension(raw[2][j], dv[j]);
        raw[1][j].0[0] = b.add(raw[1][j].0[0], pads[j]);
        raw[2][j].0[0] = b.add(raw[2][j].0[0], pads[j + 4]);
    }
    raw
}

#[test]
fn recover_distinct_nonzero_cubics_without_private_rows() -> Result<()> {
    use plonky2::iop::witness::WitnessWrite;
    let mut b = crate::recursive::builder(2);
    let point = block_mask::test_point();
    let s = Statement {
        public: [F::ZERO; P],
        source: [F::ONE; 8],
        point,
        y: OMEGA + E::ONE,
    };
    let boot = [F::ZERO; P + 28];
    let seed = from_fn(|i| F::from_canonical_usize(3 * i + 7));
    let coins = from_fn(|i| F::from_canonical_usize(3 * i + 6));
    let pads = from_fn(|i| F::from_canonical_usize(i + 13));
    let q = narrow::Query::derive(&boot, &s, [F::TWO; 8], seed)?;
    let expected = Residues(from_fn(|k| {
        from_fn(|j| E::from(coins[4 * k + j]) + OMEGA * E::from(coins[15 + k + j]))
    }));
    let view = q.make_image(&s, &expected, &pads, &coins)?;
    let ta = q.extra.powers[0];
    let en = q.endpoints();
    let ends = en.map(|v| b.constant_extension(v));
    let lanes = en.map(|z| {
        let g = s.point.iter().enumerate().fold(E::ONE, |g, (j, &r)| {
            g * (r + (E::ONE - r) * z.exp_u64(1 << j))
        });
        [
            z * g,
            z.exp_u64(LEN as u64 + 1),
            z.exp_u64(LEN as u64) * s.y,
        ]
        .map(|v| b.constant_extension(v))
    });
    let [t, a, c] = [ta, q.extra.scale, q.extra.step].map(|v| {
        let [x, y] = pair(v);
        Wide(b.constant_extension(x), b.constant_extension(y))
    });
    let packet = image::Targets {
        seed: seed.map(|x| b.constant(x)),
        coins: b.add_virtual_target_arr(),
        image: from_fn(|_| from_fn(|_| b.add_virtual_extension_target())),
    };
    let pads = pads.map(|x| b.constant(x));
    let rows = recover(&mut b, &packet, &pads, ends, lanes, t, [a, c]);
    let data = b.build::<Config>();
    let mut pw = PartialWitness::new();
    pw.set_target_arr(&packet.coins, &coins)?;
    for (&w, x) in packet
        .image
        .iter()
        .flatten()
        .zip(view.into_iter().flatten())
    {
        pw.set_extension_target(w, x)?;
    }
    let w = generate_partial_witness::<F, Config, 2>(pw, &data.prover_only, &data.common)?;
    for (&target, &answer) in rows.iter().flatten().zip(expected.0.iter().flatten()) {
        ensure!(w.get_extension_target(target) == answer);
    }
    Ok(())
}
