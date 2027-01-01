//! Recover X, U and V modulo the common quartic from the early source
//! and both pad cubics alone. This uses no FFT or late coefficients.
//! TODO: prove this map on hidden committed inputs to the offline reader.
use super::*;
use crate::recursive::whole::point::support::Support;

const CHUNK_BITS: usize = 10;
const CHUNK: usize = 1 << CHUNK_BITS;
const _: () = assert!(LEN == CHUNK * CHUNK);

type Cubic = [E; 4];
const ZERO: Cubic = [E::ZERO; 4];
fn add(x: Cubic, y: Cubic) -> Cubic {
    from_fn(|i| x[i] + y[i])
}
fn scaled(x: Cubic, a: E) -> Cubic {
    x.map(|v| v * a)
}

// Columns are the coefficients of f, Tf, T²f, T³f in E[T]/M.
// Only public query data enters the multiplication tables.
pub(super) struct Map([Cubic; 4]);
impl Map {
    pub(super) fn new(mut f: Cubic, m: Cubic) -> Self {
        Self(from_fn(|_| {
            let [a, b, c, d] = f;
            f = [-d * m[0], a - d * m[1], b - d * m[2], c - d * m[3]];
            [a, b, c, d]
        }))
    }
    pub(super) fn apply(&self, x: Cubic) -> Cubic {
        self.0
            .iter()
            .zip(x)
            .fold(ZERO, |v, (&c, a)| add(v, scaled(c, a)))
    }
}

struct Layer {
    r: E,
    w: Map,
    low: Map,
    high: Map,
}
fn layers(m: Cubic, point: &[E; BITS]) -> [Layer; BITS] {
    let t = [E::ZERO, E::ONE, E::ZERO, E::ZERO];
    let shift = Map::new(t, m);
    let mut power = t;
    let mut g = [E::ONE, E::ZERO, E::ZERO, E::ZERO];
    from_fn(|i| {
        let r = point[i];
        let w = Map::new(power, m);
        let low = Map::new(scaled(shift.apply(g), r), m);
        let tail = scaled(g, E::ONE - r);
        let high = Map::new(tail, m);
        g = add(scaled(g, r), w.apply(tail));
        power = w.apply(power);
        Layer { r, w, low, high }
    })
}

// T X G = L + T^m y + T^(m+1) H for a subproblem of length m.
// The separator y is an actual coefficient, never inferred by division
// in the quotient algebra. The two pad cubics are added only at the root.
struct Split {
    x: Cubic,
    l: Cubic,
    h: Cubic,
    y: E,
}
impl Drop for Split {
    fn drop(&mut self) {
        for v in self
            .x
            .iter_mut()
            .chain(&mut self.l)
            .chain(&mut self.h)
            .chain([&mut self.y])
        {
            for w in &mut v.0 {
                w.0.zeroize();
            }
        }
    }
}
impl Split {
    fn leaf(x: F) -> Self {
        let y = E::from(x);
        Self {
            x: [y, E::ZERO, E::ZERO, E::ZERO],
            l: ZERO,
            h: ZERO,
            y,
        }
    }
    fn join(self, b: Self, layer: &Layer) -> Self {
        let r = layer.r;
        let q = E::ONE - r;
        let mix = |a, b| add(scaled(a, q), scaled(b, r));
        Self {
            x: add(self.x, layer.w.apply(b.x)),
            l: add(layer.low.apply(self.x), layer.w.apply(mix(self.l, b.l))),
            h: add(layer.high.apply(b.x), mix(self.h, b.h)),
            y: q * self.y + r * b.y,
        }
    }
    fn read(xs: &[F], stack: &[Layer]) -> Self {
        if let Some((layer, rest)) = stack.split_last() {
            let (lo, hi) = xs.split_at(xs.len() / 2);
            Self::read(lo, rest).join(Self::read(hi, rest), layer)
        } else {
            debug_assert_eq!(xs.len(), 1);
            Self::leaf(xs[0])
        }
    }
}

// Only fixed, all-padding chunks are skipped. Parallel splits are always
// recombined in physical left/right order, including all-zero halves.
fn visit(raw: &Support<'_>, start: usize, stack: &[Layer]) -> Split {
    if stack.len() == CHUNK_BITS {
        let mut chunk = [F::ZERO; CHUNK];
        if !raw.fill(start, &mut chunk) {
            return Split::leaf(F::ZERO);
        }
        let result = Split::read(&chunk, stack);
        for x in &mut chunk {
            x.0.zeroize();
        }
        result
    } else {
        let (layer, rest) = stack.split_last().expect("nonempty public layer");
        let (a, b) = rayon::join(
            || visit(raw, start, rest),
            || visit(raw, start + (1 << rest.len()), rest),
        );
        a.join(b, layer)
    }
}

pub(in crate::recursive::whole::gap) fn derive(
    raw: &Support<'_>,
    point: &[E; BITS],
    y: E,
    pads: &[F; 8],
    ends: Pair,
    tower: &Query,
) -> Result<Residues> {
    let m = modulus(ends, tower.powers[0])?;
    let stack = layers(m, point);
    let folded = visit(raw, 0, &stack);
    ensure!(folded.y == y, "early middle coefficient");
    Ok(Residues([
        folded.x,
        from_fn(|j| folded.l[j] + E::from(pads[j])),
        from_fn(|j| folded.h[j] + E::from(pads[4 + j])),
    ]))
}

#[test]
fn all_splits_match_exact_convolution() -> Result<()> {
    let ends = [OMEGA + E::ONE, OMEGA + E::TWO];
    let t = QuarticExtension([F::ONE, F::TWO, F::ZERO, F::ONE]);
    let m = modulus(ends, t)?;
    for r in [E::ZERO, E::ONE, OMEGA + E::TWO] {
        let point = from_fn(|j| {
            if j % 2 == 0 {
                r
            } else {
                E::from(F::from_canonical_usize(j + 2))
            }
        });
        let stack = layers(m, &point);
        let mut g = vec![E::ONE];
        for d in 0..=8 {
            let n = g.len();
            let x: Vec<_> = (0..n).map(|i| F::from_canonical_usize(i * i + 1)).collect();
            let folded = Split::read(&x, &stack[..d]);
            let mut p = vec![E::ZERO; 2 * n + 1];
            for (i, &a) in x.iter().enumerate() {
                for (j, &b) in g.iter().enumerate() {
                    p[i + j + 1] += E::from(a) * b;
                }
            }
            let expected = Residues::reduce(ends, t, &x, &p[..n], &p[n + 1..])?;
            ensure!(folded.y == p[n] && [folded.x, folded.l, folded.h] == expected.0);
            let tail: Vec<_> = g.iter().map(|&x| x * (E::ONE - point[d])).collect();
            for c in &mut g {
                *c *= point[d];
            }
            g.extend(tail);
        }
    }
    Ok(())
}
