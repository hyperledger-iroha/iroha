//! All twelve remainders from one base matrix. Arithmetic is in E[T]/M.
//! At each root, the two free reads share one low power vector, with
//! one further high weight vector shared across every root and y.
//! TODO: authenticate the matrix and the offset words to a recipient.
//! Replaying these public weights is not a proof of the matrix contents.
use super::*;
use crate::recursive::whole::point::support::Support;
use middle::Map;

type Row = [E; 4];
const ZERO: Row = [E::ZERO; 4];
const ONE: Row = [E::ONE, E::ZERO, E::ZERO, E::ZERO];
const T: Row = [E::ZERO, E::ONE, E::ZERO, E::ZERO];
const HALF: usize = 10;
const D1: usize = 1 << HALF;
const _: () = assert!(D1 * D1 == LEN);

#[derive(Clone, Copy)]
struct Weight {
    power: Row,
    high: Row,
    mid: E,
}

fn mac(dst: &mut Row, a: Row, v: E) {
    for (x, y) in dst.iter_mut().zip(a) {
        *x += y * v;
    }
}

// h_0=0 and h_{j+1}=T h_j + chi[j]. At a block boundary advance
// by T^d instead and add chi_high[i]*h_d. No division by a query.
fn axis(chi: &[E], stride: Row, tail: Row, m: Row) -> (Vec<Weight>, Row, Row) {
    let step = Map::new(stride, m);
    let mut w = ONE;
    let mut h = ZERO;
    let mut out = Vec::with_capacity(chi.len());
    for &mid in chi {
        out.push(Weight {
            power: w,
            high: h,
            mid,
        });
        w = step.apply(w);
        h = step.apply(h);
        mac(&mut h, tail, mid);
    }
    (out, w, h)
}

pub(in crate::recursive::whole::gap) struct Tables {
    lo: Vec<Weight>,
    hi: Vec<Weight>,
    m: Row,
    pivot: Row,
    scale: Map,
    step: Map,
}

// Only temporary private contractions, never written to the reader.
#[derive(Default)]
struct Partial {
    x: Row,
    high: Row,
    y: E,
}
impl Drop for Partial {
    fn drop(&mut self) {
        for v in self.x.iter_mut().chain(&mut self.high).chain([&mut self.y]) {
            for f in &mut v.0 {
                f.0.zeroize();
            }
        }
    }
}
impl Partial {
    fn merge(mut self, rhs: Self) -> Self {
        for j in 0..4 {
            self.x[j] += rhs.x[j];
            self.high[j] += rhs.high[j];
        }
        self.y += rhs.y;
        self
    }
}

impl Tables {
    pub(in crate::recursive::whole::gap) fn new(
        ends: Pair,
        tower: &Query,
        r: &[E; BITS],
    ) -> Result<Self> {
        let m = modulus(ends, tower.powers[0])?;
        let (lo, w, h) = axis(&chi(&r[..HALF]), T, ONE, m);
        let (hi, pivot, g) = axis(&chi(&r[HALF..]), w, h, m);
        let t = Map::new(T, m);
        Ok(Self {
            lo,
            hi,
            m,
            pivot,
            scale: Map::new(t.apply(g), m),
            step: Map::new(t.apply(pivot), m),
        })
    }

    pub(in crate::recursive::whole::gap) fn observe(&self, h: &mut Sha384) {
        // O(sqrt(n)) diagnostic fingerprint of the public query including
        // the two derived multipliers. This is never a vector commitment.
        h.update(b"KP/TILED/WEIGHTS/1");
        h.update((D1 as u64).to_le_bytes());
        let mut put = |v: E| {
            for x in words(v) {
                h.update(x.to_le_bytes());
            }
        };
        for x in self
            .m
            .into_iter()
            .chain(self.pivot)
            .chain(self.scale.apply(ONE))
            .chain(self.step.apply(ONE))
        {
            put(x);
        }
        for row in self.lo.iter().chain(&self.hi) {
            for x in row.power.into_iter().chain(row.high).chain([row.mid]) {
                put(x);
            }
        }
    }

    fn block(&self, i: usize, x: &[F]) -> Partial {
        assert_eq!(x.len(), self.lo.len());
        // Contract one physical matrix row along the three low weights.
        let mut c = Partial::default();
        for (w, &a) in self.lo.iter().zip(x) {
            let a = E::from(a);
            mac(&mut c.x, w.power, a);
            mac(&mut c.high, w.high, a);
            c.y += w.mid * a;
        }
        let row = self.hi[i];
        let mut high = Map::new(row.high, self.m).apply(c.x);
        mac(&mut high, c.high, row.mid);
        Partial {
            x: Map::new(row.power, self.m).apply(c.x),
            high,
            y: row.mid * c.y,
        }
    }

    fn low(&self, x: Row, h: Row, y: E) -> Row {
        let mut a = self.scale.apply(x);
        let mut b = self.step.apply(h);
        for i in 0..4 {
            a[i] -= b[i] + self.pivot[i] * y;
            for f in &mut b[i].0 {
                f.0.zeroize();
            }
        }
        a
    }

    pub(in crate::recursive::whole::gap) fn evaluate(
        &self,
        raw: &Support<'_>,
        pads: &[F; 8],
    ) -> Result<Answers<'_>> {
        // A skipped block contains only public layout padding. Reduction
        // uses exact field addition with no output dependent on scheduling.
        ensure!(self.lo.len() == D1 && self.hi.len() == D1);
        let result = (0..D1)
            .into_par_iter()
            .map(|i| {
                let mut input = [F::ZERO; D1];
                let active = raw.fill(i * D1, &mut input);
                let p = if active {
                    self.block(i, &input)
                } else {
                    Partial::default()
                };
                for x in &mut input {
                    x.0.zeroize();
                }
                p
            })
            .reduce(Partial::default, Partial::merge);
        let low = self.low(result.x, result.high, result.y);
        let rows = Residues([
            result.x,
            from_fn(|j| low[j] + E::from(pads[j])),
            from_fn(|j| result.high[j] + E::from(pads[4 + j])),
        ]);
        Ok(Answers {
            rows,
            y: result.y,
            table: self,
        })
    }
}
pub(in crate::recursive::whole::gap) struct Answers<'a> {
    pub(in crate::recursive::whole::gap) rows: Residues,
    pub(in crate::recursive::whole::gap) y: E,
    table: &'a Tables,
}
impl Answers<'_> {
    pub(in crate::recursive::whole::gap) fn check(
        &self,
        image: &image::Cubics,
        coins: &[F; 29],
        seed: &[F; 28],
        pads: &[F; 8],
    ) -> Result<()> {
        // Column expansion, independent of the offset circuit's row loop.
        let mut d = Residues(self.rows.0);
        for j in 0..4 {
            d.0[2][j] -= E::from(pads[j + 4]);
        }
        for (i, c) in coins[..16].iter().enumerate() {
            d.0[2 * (i / 8)][(i / 2) % 4].0[i % 2] += *c;
        }
        for (j, &c) in coins[16..].iter().enumerate() {
            for (i, &s) in seed[j..j + 16].iter().enumerate() {
                d.0[2 * (i / 8)][(i / 2) % 4].0[i % 2] += c * s;
            }
        }
        // Uniquely forced by the two translated reads and middle term.
        d.0[1] = self.table.low(d.0[0], d.0[2], self.y);
        ensure!(&d.0 == image, "tiled masked coefficients");
        Ok(())
    }
}

#[test]
fn weight_recursion_matches_dense_stream_at_boundaries() -> Result<()> {
    let s = Statement {
        public: [F::ZERO; P],
        source: [F::ONE; 8],
        point: block_mask::test_point(),
        y: E::ZERO,
    };
    let q = narrow::Query::derive(&[F::ZERO; P + 28], &s, [F::TWO; 8], [F::ONE; 28])?;
    let mut point = s.point;
    for pass in 0..3 {
        if pass != 0 {
            point = from_fn(|i| if (i + pass) % 2 == 0 { E::ONE } else { E::ZERO });
        }
        let table = Tables::new(q.endpoints(), &q.extra, &point)?;
        let mut a = Sha384::new();
        table.observe(&mut a);
        let mut b = Sha384::new();
        Tables::new(q.endpoints(), &q.extra, &point)?.observe(&mut b);
        ensure!(a.finalize() == b.finalize());
        let t = q.extra.powers[0];
        let mut x = Q::ONE;
        let mut h = Q::ZERO;
        let mut got = Partial::default();
        let mut expected = [Q::ZERO; 3];
        let mut row = [F::ZERO; D1];
        // Walk the whole physical stream, irrespective of its support.
        for i in 0..D1 {
            for (j, v) in row.iter_mut().enumerate() {
                let k = i * D1 + j;
                *v = F::from_canonical_usize(k + 7);
                let y = embed(table.hi[i].mid * table.lo[j].mid);
                if k == 0 || j == 0 || j == D1 - 1 {
                    let hi = table.hi[i];
                    let lo = table.lo[j];
                    ensure!(eval(&hi.power, t) * eval(&lo.power, t) == x);
                    ensure!(
                        eval(&hi.high, t) * eval(&lo.power, t) + embed(hi.mid) * eval(&lo.high, t)
                            == h
                    );
                }
                for (v0, w) in expected.iter_mut().zip([x, h, y]) {
                    *v0 += w * embed(E::from(*v));
                }
                x *= t;
                h = t * h + y;
            }
            got = got.merge(table.block(i, &row));
        }
        ensure!([eval(&got.x, t), eval(&got.high, t), embed(got.y)] == expected);
        let low = table.low(got.x, got.high, got.y);
        ensure!(eval(&low, t) == t * h * expected[0] - x * (expected[2] + t * expected[1]));
    }
    Ok(())
}
