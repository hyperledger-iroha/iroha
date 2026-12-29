// Arithmetic fixtures for reference.rs, concatenated by check-masks.sh.
#[cfg(test)]
mod inverse {
    use super::*;
    use std::{array::from_fn, collections::BTreeMap};
    type Sparse = BTreeMap<usize, E>;

    fn split(z: E, u: E) -> Result<[F; 2]> {
        let slope = z.1 * u.1.inv()?;
        let a = z.0 - u.0 * slope;
        Ok([a, a + slope])
    }
    fn endpoints(row: &Sparse, g: &[E]) -> [E; 2] {
        let mut out = [Z; 2];
        for (&i, &x) in row {
            out[i & 1] = out[i & 1] + x * g[i];
        }
        out
    }
    fn adjust(layer: &mut Sparse, g: &[E], r: E, want: [E; 2]) -> Result<()> {
        let [l, h] = endpoints(layer, g);
        let a = -(want[0] - l) * r.inv()?;
        let b = (want[1] - h) * (I - r).inv()?;
        let inv = (g[0] * g[3] - g[2] * g[1]).inv()?;
        let p = (g[3] * a - g[2] * b) * inv;
        let q = (g[0] * b - g[1] * a) * inv;
        for (i, x) in [p, q].into_iter().enumerate() {
            let s = 2 * i;
            *layer.entry(s).or_default() = layer.get(&s).copied().unwrap_or(Z) - r * x;
            *layer.entry(s + 1).or_default() =
                layer.get(&(s + 1)).copied().unwrap_or(Z) + (I - r) * x;
        }
        assert_eq!(endpoints(layer, g), want);
        Ok(())
    }
    fn inverse(l: &Layers, r: &[E; D], m: &[E; PACK]) -> Result<BTreeMap<usize, F>> {
        let mut y = Z;
        let mut ends = [[Z; 2]; D - 1];
        for i in 0..D - 1 {
            let a = m[2 * i];
            let b = y - a;
            ends[i] = [a, b];
            y = a + r[i] * (b - a + (r[i] - I) * m[2 * i + 1]);
        }
        let g = &l.0[D - 1];
        let x = m[PACK - 1];
        let mut z = Sparse::from([(0, x), (1, (y - g[0] * x) * g[1].inv()?)]);
        for i in (1..D - 1).rev() {
            let scale = (I - r[i]).inv()?;
            let mut layer = z
                .iter()
                .map(|(&j, &a)| (j * 2, a * scale))
                .collect::<Sparse>();
            adjust(&mut layer, &l.0[i], r[i], ends[i])?;
            for (&j, &a) in &layer {
                let other = layer.get(&(j ^ 1)).copied().unwrap_or(Z);
                let f = if j & 1 == 0 {
                    lerp(a, other, r[i])
                } else {
                    lerp(other, a, r[i])
                };
                assert_eq!(f, z.get(&(j / 2)).copied().unwrap_or(Z));
            }
            z = layer;
        }
        let [u, v] = [r[0], r[1]];
        let mut cells = BTreeMap::new();
        for (j, pair) in z {
            let [a, b] = split(pair, u)?;
            cells.insert(2 * j, a);
            cells.insert(2 * j + 1, b);
        }
        let basic = cells
            .iter()
            .map(|(&j, &x)| (j, E(x, ZERO)))
            .collect::<Sparse>();
        let [a0, b0] = endpoints(&basic, &l.0[0]);
        let c_inv = l.0[0][0].inv()?;
        let a = (ends[0][0] - a0) * c_inv;
        let b = (ends[0][1] - b0) * c_inv;
        let x = -((I - u) * (I - u) * a + u * u * b) * (u * (I - u)).inv()?;
        let groups = [[a.0, ZERO], [x.0, b.0], [a.1, ZERO], [x.1, b.1]];
        for (i, [l0, r0]) in groups.into_iter().enumerate() {
            let uv = lerp(E(l0, ZERO), E(r0, ZERO), u);
            let [l1, r1] = split(-(I - v) * uv * v.inv()?, u)?;
            for (j, val) in [l0, r0, l1, r1].into_iter().enumerate() {
                assert_eq!(cells.insert(N - 16 + 4 * i + j, val), None);
            }
        }
        Ok(cells)
    }
    // A separate interpolation replay on occupied support. Recover q2 from
    // q(2), q(0) and q(1), without using the derivative in Layers::basis.
    fn evaluate(cells: &BTreeMap<usize, F>, l: &Layers, r: &[E; D]) -> Result<([E; PACK], E)> {
        let mut f: Sparse = cells.iter().map(|(&j, &a)| (j, E(a, ZERO))).collect();
        let mut messages = [Z; PACK];
        let two = I + I;
        let half = two.inv()?;
        let mut running = Z;
        for i in 0..D - 1 {
            let g = &l.0[i];
            let [a, b] = endpoints(&f, g);
            assert_eq!(a + b, running);
            let mut at2 = Z;
            let mut next = Sparse::new();
            for (&idx, &value) in &f {
                let pair = idx >> 1;
                let step = |z: E| if idx & 1 == 0 { I - z } else { z };
                at2 = at2 + step(two) * value * lerp(g[pair * 2], g[pair * 2 + 1], two);
                let e = next.entry(pair).or_default();
                *e = *e + step(r[i]) * value;
            }
            let high = (at2 + a - b - b) * half;
            messages[2 * i] = a;
            messages[2 * i + 1] = high;
            running = lerp(a, b, r[i]) + high * r[i] * (r[i] - I);
            f = next;
        }
        let end = endpoints(&f, &l.0[D - 1]);
        assert_eq!(end[0] + end[1], running);
        messages[PACK - 1] = f[&0];
        Ok((messages, lerp(f[&0], f[&1], r[D - 1])))
    }

    fn element(seed: usize) -> E {
        let k = F((seed as u64 + 19) % P);
        E(k * k + F(131), k * k * k + F(203))
    }
    fn fixture(mode: usize) -> (Vec<E>, [E; D]) {
        let mut weights = (0..WORDS)
            .map(|i| match mode {
                0 => Z,
                1 => E(F(P - 1), F(P - 1)),
                _ => element(i + mode + 130),
            })
            .collect::<Vec<_>>();
        weights[WORDS - 2] = element(mode);
        weights[WORDS - 1] = W * weights[WORDS - 2];
        let r = from_fn(|i| {
            if mode == 0 && i > 0 {
                E(F(i as u64 + 2), ZERO)
            } else if mode == 1 {
                W
            } else {
                element(i + mode + 25)
            }
        });
        (weights, r)
    }
    #[test]
    fn all_seventy_eight_directions() -> Result<()> {
        for mode in 0..5 {
            let (weights, r) = fixture(mode);
            let spots = pads();
            let (g, idx) = expand(&weights, &spots)?;
            let l = Layers::new(g, &r)?;
            assert_eq!(l.rank(&spots, idx, &r)?, 78);
            for axis in 0..=78 {
                let mut m = [Z; PACK];
                if axis == 78 {
                    m = from_fn(|i| element(i + mode + 579));
                } else {
                    m[axis / 2] = if axis & 1 == 0 { I } else { W };
                }
                let cells = inverse(&l, &r, &m)?;
                assert_eq!(cells.len(), PAD);
                let mut sums = [ZERO; 3];
                for &(j, t) in &spots {
                    sums[t] = sums[t] + cells[&j];
                }
                assert_eq!(sums[1], ZERO);
                assert_eq!(sums[2], ZERO);
                let (sent, output) = evaluate(&cells, &l, &r)?;
                assert_eq!(sent, m);
                assert_eq!(output, l.terminal(&r, &m, Z)?);
            }
        }
        Ok(())
    }
    #[test]
    fn all_guard_minors_have_joint_nonzero_constant() -> Result<()> {
        let (w, _) = fixture(1);
        let (mut g, _) = expand(&w, &pads())?;
        let c = w[WORDS - 2];
        for i in 1..D {
            g = g.chunks_exact(2).map(|pair| pair[0]).collect();
            if i == D - 1 {
                assert_eq!(g, [c, c]);
            } else {
                assert_eq!(g[0] * g[3] - g[1] * g[2], c * c);
            }
        }
        Ok(())
    }
    #[test]
    fn original_decoding_and_length() -> Result<()> {
        let (w, r) = fixture(3);
        let s = pads();
        let (g, idx) = expand(&w, &s)?;
        let (mut x, mut extra, mut pos) = (Z, [ZERO; 3], 0);
        let mut dot = Z;
        for (j, &a) in g.iter().enumerate() {
            let z = element(j + 5).0;
            dot = dot + a * E(z, ZERO);
            if let Ok(i) = s.binary_search_by_key(&j, |k| k.0) {
                extra[s[i].1] = extra[s[i].1] + z;
            } else if pos < WORDS {
                x = x + w[pos] * E(z, ZERO);
                pos += 1;
            }
        }
        for t in 0..2 {
            x = x + g[idx[t]] * E(extra[t + 1], ZERO);
        }
        assert_eq!(x, dot);
        assert_eq!(check(&[]), Err("length"));
        let mut rr = r;
        rr[0] = I + I;
        assert!(Layers::new(g, &rr).is_err());
        let mut bad = vec![0; SIZE];
        bad[0..8].copy_from_slice(&P.to_le_bytes());
        assert_eq!(check(&bad), Err("noncanonical field"));
        Ok(())
    }
}
