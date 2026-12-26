//! Four committed vectors, one linear sumcheck. Only slot 00 of each
//! quartet carries a witness value. The other slots use independent q64
//! masks. See the fixed-coin coupling in the accompanying notes.
//! TODO: enforce all private range constraints in the proof and justify
//! adaptive composition before releasing any proof outside the host lab.
use super::*;
const N: usize = 32768;
const MIX: usize = 81 * 2 * 8;
const B: u64 = 65536;
const PREFIX: &[u8] = b"kagemusha/host/original-coefficients/q64/masked-1";
fn sample(reader: &mut impl XofReader) -> E {
    let mut draw = || loop {
        let mut b = [0; 8];
        XofReader::read(reader, &mut b);
        let n = u64::from_le_bytes(b);
        if n < Q64 {
            break F::from_u64(n);
        }
    };
    let pair = [draw(), draw()];
    E::from_base_fn(|i| pair[i])
}
fn digit(x: u64, d: usize) -> F {
    F::from_u64((x >> (16 * d)) & 65535)
}
fn absorb(raw: &Raw, cm: &[Vec<u8>]) -> (Vec<u8>, Vec<E>) {
    assert_eq!(cm.len(), 4);
    let mut buf = PREFIX.to_vec();
    buf.extend(raw);
    for c in cm {
        buf.extend((c.len() as u64).to_le_bytes());
        buf.extend(c);
    }
    let mut xof = Shake256::default();
    xof.update(&buf);
    xof.update(b"/lift");
    let mut stream = xof.finalize_xof();
    (buf, (0..MIX).map(|_| sample(&mut stream)).collect())
}
fn challenge(buf: &mut Vec<u8>, msg: [E; 2]) -> E {
    for x in msg {
        x.serialize_with_mode(&mut *buf, Compress::Yes).unwrap();
    }
    let mut state = Shake256::default();
    state.update(buf);
    state.update(b"/variable");
    let mut stream = state.finalize_xof();
    loop {
        let c = sample(&mut stream);
        if <E as ExtField<F>>::base_coefficient(&c, 1) != F::zero() {
            return c;
        }
    }
}
fn location(c: usize) -> (usize, usize, usize) {
    match c {
        0..=52 => (0, c, 0),
        53..=62 => (1, c - 53, 0),
        63..=78 => (2, c - 63, 0),
        79..=80 => (1, c - 79, 1),
        _ => unreachable!(),
    }
}
fn helpers(ys: &[[u64; 2]; 81], coins: &[E]) -> (Vec<E>, E) {
    let mut h = vec![E::zero(); 1 << (DIMS[3] - 2)];
    let mut y = E::zero();
    for (i, coin) in coins.chunks_exact(8).enumerate() {
        let a = &mut h[i * 12..][..12];
        for d in 0..4 {
            y += coin[d].mul_base(digit(ys[i / 2][i % 2], d));
            for j in 0..5 {
                a[j] -= coin[d + j].mul_base(digit(GOLDILOCKS, d));
            }
        }
        for j in 0..7 {
            a[j + 5] = coin[j + 1] - coin[j].mul_base(F::from_u64(B));
        }
    }
    (h, y)
}
fn weights(raw: &Raw, coins: &[E]) -> ([Vec<E>; 4], E) {
    let (z, ys) = public(raw);
    let p = coeff::powers(z);
    let (h, y) = helpers(&ys, coins);
    let mut w = DIMS.map(|d| vec![E::zero(); 1 << (d - 2)]);
    w[3] = h;
    for c in 0..81 {
        let (g, col, pt) = location(c);
        let a = &mut w[g][col * N * 4..][..N * 4];
        for (row, pair) in a.chunks_exact_mut(4).zip(&p[pt]) {
            for j in 0..2 {
                let coin = &coins[16 * c + 8 * j..][..8];
                for d in 0..4 {
                    let scalar = digit(pair[j], d);
                    for k in 0..4 {
                        row[k] += coin[d + k].mul_base(scalar);
                    }
                }
            }
        }
    }
    (w, y)
}
fn fold(v: &mut Vec<E>, r: E) {
    for j in 0..v.len() / 2 {
        let a = v[2 * j];
        v[j] = a + r * (v[2 * j + 1] - a);
    }
    v.truncate(v.len() / 2);
}
fn dot(a: &[E], b: &[E]) -> E {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).fold(E::zero(), |v, (&x, &w)| v + x * w)
}
fn step(total: E, [a, b]: [E; 2], r: E) -> E {
    a + r * (total - a - a - b + r * b)
}
pub(super) fn prove(raw: &Raw, cm: &[Vec<u8>], tables: Vec<Vec<F>>) -> (Vec<u8>, Vec<E>) {
    let (mut buf, coins) = absorb(raw, cm);
    let start = buf.len();
    let (mut w, mut y) = weights(raw, &coins);
    // Two sparse mask axes. Avoid materializing 4x extension tables.
    let mut m = [E::zero(); 3];
    for (t, weights) in tables.iter().zip(&w) {
        assert_eq!(t.len(), 4 * weights.len());
        for (cells, &v) in t.chunks_exact(4).zip(weights) {
            for k in 0..3 {
                m[k] += v.mul_base(cells[k]);
            }
        }
    }
    assert!(m[0] == y, "lift identity");
    let a = [y, y - m[1]];
    let r = challenge(&mut buf, a);
    y = step(y, a, r);
    let u = E::one() - r;
    let mut b = E::zero();
    for (t, weights) in tables.iter().zip(&w) {
        for (cells, &v) in t.chunks_exact(4).zip(weights) {
            b += v.mul_base(cells[3]);
        }
    }
    let a = [y, y - u * (u * m[2] + r * b)];
    let s = challenge(&mut buf, a);
    y = step(y, a, s);
    let v = E::one() - s;
    let mut x: Vec<Vec<E>> = tables
        .into_iter()
        .map(|t| {
            t.chunks_exact(4)
                .map(|c| {
                    v * (u.mul_base(c[0]) + r.mul_base(c[1]))
                        + s * (u.mul_base(c[2]) + r.mul_base(c[3]))
                })
                .collect()
        })
        .collect();
    for wi in &mut w {
        for j in wi {
            *j *= u * v;
        }
    }
    let mut scales = [E::one(); 4];
    for _ in 2..DIMS[0] {
        let mut msg = [E::zero(); 2];
        for i in 0..4 {
            if x[i].len() == 1 {
                let a = x[i][0] * w[i][0] * scales[i];
                msg[0] += a;
                msg[1] += a;
            } else {
                for (t, z) in x[i].chunks_exact(2).zip(w[i].chunks_exact(2)) {
                    msg[0] += t[0] * z[0];
                    msg[1] += (t[1] - t[0]) * (z[1] - z[0]);
                }
            }
        }
        let c = challenge(&mut buf, msg);
        y = step(y, msg, c);
        for i in 0..4 {
            if x[i].len() > 1 {
                fold(&mut x[i], c);
                fold(&mut w[i], c);
            } else {
                scales[i] *= (E::one() - c) * (E::one() - c);
            }
        }
    }
    assert!((0..4).fold(E::zero(), |a, i| a + x[i][0] * w[i][0] * scales[i]) == y);
    (buf.split_off(start), x.iter().map(|t| t[0]).collect())
}
/// Reconstruct the terminal factors via a separate tensor contraction.
/// Only 2^15 powers and a 2^11 carry vector are needed on the verifier.
fn factors(z: [[u64; 2]; 2], h: &[E], coins: &[E], p: &[E]) -> Vec<E> {
    let powers = coeff::powers(z);
    let digits = akita_params::lagrange_weights(&p[2..4]).unwrap();
    let positions = akita_params::lagrange_weights(&p[4..19]).unwrap();
    let mut contracted = [[[E::zero(); 4]; 2]; 2];
    for (pt, a) in contracted.iter_mut().enumerate() {
        for (&weight, pair) in positions.iter().zip(&powers[pt]) {
            for j in 0..2 {
                for d in 0..4 {
                    a[j][d] += weight.mul_base(digit(pair[j], d));
                }
            }
        }
    }
    let mut out = vec![E::zero(); 4];
    let columns: Vec<_> = DIMS[..3]
        .iter()
        .map(|&n| akita_params::lagrange_weights(&p[19..n]).unwrap())
        .collect();
    for c in 0..81 {
        let (g, col, pt) = location(c);
        for j in 0..2 {
            for d in 0..4 {
                for k in 0..4 {
                    out[g] += coins[16 * c + 8 * j + d + k]
                        * contracted[pt][j][d]
                        * digits[k]
                        * columns[g][col];
                }
            }
        }
    }
    out[3] = dot(h, &akita_params::lagrange_weights(&p[2..DIMS[3]]).unwrap());
    for i in 0..4 {
        out[i] *= (E::one() - p[0]) * (E::one() - p[1]);
        for &r in &p[DIMS[i]..] {
            out[i] *= (E::one() - r) * (E::one() - r);
        }
    }
    out
}
pub(super) fn replay(
    raw: &Raw,
    cm: &[Vec<u8>],
    messages: &[u8],
) -> (Vec<Vec<E>>, Vec<E>, E, [u8; 32]) {
    assert_eq!(messages.len(), 32 * DIMS[0]);
    let (mut buf, coins) = absorb(raw, cm);
    let (z, ys) = public(raw);
    let (h, mut y) = helpers(&ys, &coins);
    let mut point = Vec::new();
    let mut slice = messages;
    for _ in 0..DIMS[0] {
        let m = std::array::from_fn(|_| {
            E::deserialize_with_mode(&mut slice, Compress::Yes, Validate::Yes, &()).unwrap()
        });
        let r = challenge(&mut buf, m);
        point.push(r);
        y = step(y, m, r);
    }
    assert!(slice.is_empty() && buf.ends_with(messages));
    let values = factors(z, &h, &coins, &point);
    let points = DIMS.iter().map(|&n| point[..n].to_vec()).collect();
    let mut digest = [0; 32];
    let mut state = Shake256::default();
    state.update(&buf);
    state.update(b"/whiteout");
    XofReader::read(&mut state.finalize_xof(), &mut digest);
    (points, values, y, digest)
}
