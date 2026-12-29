//! Direct two-lane monetary sumcheck. The local checker derives the linear
//! functional from public data only. Its last comparison requires the
//! private preimage and cannot authorize a payment.
//! TODO: give the recipient and each recursive slot a hiding authenticated
//! opening for this read and tie the two parent ports to the same proof.
use super::{
    graph::{Layout, Row},
    *,
};
use plonky2::{
    field::{extension::quadratic::QuadraticExtension, types::Sample},
    iop::challenger::Challenger,
};
use rand::{
    SeedableRng,
    rngs::{ChaCha20Rng, SysRng},
};
use sha2::{Digest as _, Sha384};
use std::{array::from_fn, time::Instant};
use zeroize::Zeroizing;
pub(super) type E = QuadraticExtension<F>;
type Fs = Challenger<F, H>;
pub(super) const R: usize = 16;
const N: usize = 1 << R;
pub(super) const MASKS: usize = 2 * R + 2;
const RAW: usize = 48 + MASKS * 16;

fn equality(point: &[E]) -> Vec<E> {
    let mut w = vec![E::ZERO; 1 << point.len()];
    w[0] = E::ONE;
    for (i, &x) in point.iter().enumerate() {
        for j in 0..1 << i {
            let top = w[j] * x;
            w[j] -= top;
            w[j + (1 << i)] = top;
        }
    }
    w
}

pub(super) struct Seal {
    pub(super) vector: Private,
    salt: Zeroizing<[u8; 32]>,
}
impl Seal {
    fn new(mut vector: Private) -> Result<Self> {
        let mut rng = ChaCha20Rng::try_from_rng(&mut SysRng)
            .map_err(|_| anyhow::anyhow!("monetary entropy"))?;
        let mut salt = Zeroizing::new([0; 32]);
        getrandom::fill(&mut *salt).map_err(|_| anyhow::anyhow!("monetary salt"))?;
        for _ in 0..MASKS {
            vector.0.extend(E::sample(&mut rng).0);
        }
        Ok(Self { vector, salt })
    }
    fn mask(&self, i: usize) -> E {
        let first = self.vector.0.len() - 2 * MASKS + 2 * i;
        QuadraticExtension([self.vector.0[first], self.vector.0[first + 1]])
    }
    fn digest(&self) -> [F; 8] {
        let mut h = Sha384::new();
        h.update(b"KP/MONEY-VECTOR/1");
        h.update(*self.salt);
        h.update((self.vector.0.len() as u64).to_le_bytes());
        for x in &self.vector.0 {
            h.update(x.to_canonical_u64().to_le_bytes());
        }
        let bytes = h.finalize();
        from_fn(|i| {
            let mut v = [0; 8];
            v[..6].copy_from_slice(&bytes[6 * i..6 * i + 6]);
            F::from_canonical_u64(u64::from_le_bytes(v))
        })
    }
}
#[derive(Clone)]
pub(super) struct Tape {
    pub(super) digest: [F; 8],
    pub(super) pairs: [[E; 2]; R],
    pub(super) first: [E; 2],
}
fn start(public: &[F], digest: &[F; 8]) -> Result<(Fs, E, Vec<E>)> {
    ensure!(
        public.len() == WIDTH && digest.iter().all(|x| x.to_canonical_u64() < 1 << 48),
        "monetary input"
    );
    let mut fs = Fs::new();
    fs.observe_elements(&(*b"KP/MONEY-SUM/1").map(F::from_canonical_u8));
    fs.observe_elements(public);
    fs.observe_elements(digest);
    let t = fs.get_extension_challenge::<2>();
    let point: [E; R + 1] = from_fn(|_| fs.get_extension_challenge::<2>());
    ensure!(
        point
            .iter()
            .chain([&t])
            .all(|&x| x != E::ZERO && x != E::ONE),
        "monetary initial guard"
    );
    Ok((fs, t, equality(&point)))
}
fn challenge(fs: &mut Fs, pair: [E; 2]) -> Result<E> {
    fs.observe_extension_elements::<2>(&pair);
    let x = fs.get_extension_challenge::<2>();
    ensure!(x != E::ZERO && x != E::ONE, "monetary challenge guard");
    Ok(x)
}
#[derive(Clone, Copy)]
struct Cell {
    u: [E; 2],
    v: [E; 2],
    out: E,
}
impl Cell {
    const ZERO: Self = Self {
        u: [E::ZERO; 2],
        v: [E::ZERO; 2],
        out: E::ZERO,
    };
    fn value(self) -> E {
        self.u[0] * self.v[0] + self.u[1] * self.v[1] - self.out
    }
    fn high(self, b: Self) -> E {
        (self.u[0] - b.u[0]) * (self.v[0] - b.v[0]) + (self.u[1] - b.u[1]) * (self.v[1] - b.v[1])
    }
    fn interpolate(self, b: Self, x: E) -> Self {
        let f = |v: E, w: E| v + x * (w - v);
        Self {
            u: from_fn(|i| f(self.u[i], b.u[i])),
            v: from_fn(|i| f(self.v[i], b.v[i])),
            out: f(self.out, b.out),
        }
    }
}
struct Table(Vec<Cell>);
impl Drop for Table {
    fn drop(&mut self) {
        for cell in &mut self.0 {
            for x in cell
                .u
                .iter_mut()
                .chain(cell.v.iter_mut())
                .chain([&mut cell.out])
            {
                for limb in &mut x.0 {
                    limb.0.zeroize();
                }
            }
        }
    }
}
fn expand(g: &Layout, v: &[F], seal: &Seal, t: E, weights: &[E]) -> Result<Vec<Cell>> {
    ensure!(
        g.rows.len() <= 2 * (N - 1) && weights.len() == 2 * N,
        "monetary shape"
    );
    let t2 = t * t;
    let t3 = t * t2;
    let twice = t3 + t3;
    let mut table = vec![Cell::ZERO; N];
    for (i, &row) in g.rows.iter().enumerate() {
        let e = weights[i];
        let cell = &mut table[i / 2];
        let lane = i % 2;
        let (u, w, z) = match row {
            Row::Product(a, b, c) => (E::from(v[a]), E::from(v[b]), E::from(v[c])),
            Row::Power(x, p) => {
                let x = E::from(v[x]);
                let [u, y, w, z] = p.map(|k| E::from(v[k]));
                (
                    t2 * x + t * u + y,
                    twice * x - t * y + w,
                    twice * (t2 * u + t * y) + t3 * w + z,
                )
            }
        };
        cell.u[lane] = e * u;
        cell.v[lane] = w;
        cell.out += e * z;
    }
    table[N - 1].u = from_fn(|j| seal.mask(2 * R + j));
    Ok(table)
}
pub(super) fn prove(g: &Layout, p: &Ports<'_, F>) -> Result<(Seal, Tape)> {
    let (v, words) = g.fill(p)?;
    g.exact(&v.0)?;
    let seal = Seal::new(words)?;
    let digest = seal.digest();
    let (mut fs, t, weights) = start(p.child, &digest)?;
    let mut scratch = Table(expand(g, &v.0, &seal, t, &weights)?);
    let mut table = scratch.0.as_mut_slice();
    drop(v);
    let mut value = E::ZERO;
    let mut carry = E::ZERO;
    let mut pairs = [[E::ZERO; 2]; R];
    for (i, pair) in pairs.iter_mut().enumerate() {
        let (mut left, mut right, mut high) = (E::ZERO, E::ZERO, E::ZERO);
        for &[a, b] in table.as_chunks::<2>().0 {
            left += a.value();
            right += b.value();
            high += a.high(b);
        }
        let a = seal.mask(2 * i);
        let b = seal.mask(2 * i + 1);
        let off = (a + b) * E::TWO.inverse();
        let n = E::from_canonical_usize(table.len() / 2);
        left += n * (carry - off);
        right += n * (carry + off);
        high += n * b;
        ensure!(value == left + right, "monetary round sum");
        *pair = [left, high];
        let r = challenge(&mut fs, *pair)?;
        value = left + r * (right - left) + r * (r - E::ONE) * high;
        carry += r * (a + r * b) - off;
        for k in 0..table.len() / 2 {
            table[k] = table[2 * k].interpolate(table[2 * k + 1], r);
        }
        let half = table.len() / 2;
        table = &mut table[..half];
    }
    ensure!(table[0].value() + carry == value, "monetary terminal");
    Ok((
        seal,
        Tape {
            digest,
            pairs,
            first: table[0].u,
        },
    ))
}

pub(super) struct Query {
    pub(super) weights: Vec<E>,
    pub(super) target: E,
}
/// No owner, hidden ports, bits or assignment hints are available here.
/// In particular the transpose has no access to either private parent.
pub(super) fn reduce(g: &Layout, child: &[F], tape: &Tape) -> Result<Query> {
    let (mut fs, t, e) = start(child, &tape.digest)?;
    let mut point = [E::ZERO; R];
    let mut value = E::ZERO;
    for (r, &pair) in point.iter_mut().zip(&tape.pairs) {
        let [c, d] = pair;
        *r = challenge(&mut fs, pair)?;
        value = c + *r * (value - c - c - d + *r * d);
    }
    // Both terminal claims precede either mixing coordinate.
    fs.observe_extension_elements::<2>(&tape.first);
    let mix: [E; 2] = from_fn(|_| fs.get_extension_challenge::<2>());
    ensure!(
        mix.iter().all(|&x| x != E::ZERO && x != E::ONE),
        "monetary mix guard"
    );
    let weights = equality(&point);
    let t2 = t * t;
    let t3 = t2 * t;
    let twice = t3 + t3;
    let mut w = g.empty_weights();
    for (i, &row) in g.rows.iter().enumerate() {
        let m = weights[i / 2];
        let l = m * e[i];
        let a = l * mix[i % 2];
        let b = m * tape.first[i % 2];
        match row {
            Row::Product(x, y, z) => {
                w[x] += a;
                w[y] += b;
                w[z] -= l;
            }
            Row::Power(x, [u, v, h, z]) => {
                w[x] += a * t2 + b * twice;
                w[u] += a * t - l * twice * t2;
                w[v] += a - b * t - l * twice * t;
                w[h] += b - l * t3;
                w[z] -= l;
            }
        }
    }
    let (known, mut coeff) = g.pull(child, w)?;
    let base = QuadraticExtension([F::ZERO, F::ONE]);
    let mut add = |c: E| coeff.extend([c, c * base]);
    let half = E::TWO.inverse();
    for r in point {
        add(r - half);
        add(r * r - half);
    }
    for i in 0..2 {
        add(weights[N - 1] * mix[i]);
        value += mix[i] * tape.first[i];
    }
    Ok(Query {
        weights: coeff,
        target: value - known,
    })
}
/// Private completeness check only. A remote verifier has no access to seal.
pub(super) fn check_private(q: &Query, t: &Tape, seal: &Seal) -> Result<()> {
    ensure!(
        q.weights.len() == seal.vector.0.len() && t.digest == seal.digest(),
        "monetary seal"
    );
    let result: E = q
        .weights
        .iter()
        .zip(&seal.vector.0)
        .map(|(&c, &x)| c * E::from(x))
        .sum();
    ensure!(result == q.target, "monetary linear query");
    Ok(())
}
pub(super) fn audit(p: &Ports<'_, F>) -> Result<()> {
    let timer = Instant::now();
    let g = Layout::build();
    let (seal, t) = prove(&g, p)?;
    let prove_us = timer.elapsed().as_micros();
    let q = reduce(&g, p.child, &t)?;
    let read_us = timer.elapsed().as_micros() - prove_us;
    check_private(&q, &t, &seal)?;
    eprintln!(
        "direct_money=ok rows={} permutations={} private_words={} rounds={R} lanes=2 masks={MASKS} raw_bytes={RAW} public_authentication_pending=true prove_us={prove_us} reduce_us={read_us} total_us={}",
        g.rows.len(),
        g.permutations,
        q.weights.len(),
        timer.elapsed().as_micros()
    );
    Ok(())
}
