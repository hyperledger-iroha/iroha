//! Private, exact two-point check. No evaluation vector or residue is sent.
//! The quadratic is split and square-free. This is a ring, not a field.
//! TODO: prove this relation for the two previously committed inputs.
use super::*;

/// a + bT modulo T² − sT + p, coefficients in the quadratic extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Line(E, E);
const UNIT: Line = Line(E::ONE, E::ZERO);
const T: Line = Line(E::ZERO, E::ONE);

struct Ring {
    s: E,
    p: E,
}
impl Ring {
    fn new([u, v]: Pair) -> Result<Self> {
        ensure!(u != v, "repeated residue point");
        Ok(Self { s: u + v, p: u * v })
    }
    fn mul(&self, Line(a, b): Line, Line(c, d): Line) -> Line {
        let high = b * d;
        Line(a * c - self.p * high, a * d + b * c + self.s * high)
    }
    fn pow(&self, mut n: usize) -> Line {
        let (mut x, mut out) = (T, UNIT);
        while n > 0 {
            if n & 1 == 1 {
                out = self.mul(out, x);
            }
            n >>= 1;
            x = self.mul(x, x);
        }
        out
    }
    fn horner(&self, coefficients: impl DoubleEndedIterator<Item = E>) -> Line {
        coefficients
            .rev()
            .fold(Line(E::ZERO, E::ZERO), |Line(a, b), next| {
                Line(next - self.p * b, a + self.s * b)
            })
    }
}
impl Line {
    fn plus(self, y: Line) -> Line {
        Line(self.0 + y.0, self.1 + y.1)
    }
    fn scale(self, y: E) -> Line {
        Line(self.0 * y, self.1 * y)
    }
    fn at(self, t: E) -> E {
        self.0 + self.1 * t
    }
}

pub(super) fn check(
    v: &Secret,
    s: &Statement,
    r: &boundary::Boundary,
    a: &[E],
    b: &[E],
    salt: &[u8; 32],
) -> Result<()> {
    let start = Instant::now();
    ensure!(a.len() == MIDDLE && b.len() == MIDDLE && v.encoded.0.len() == LEN);
    let (source, split) = rayon::join(|| v.digest(), || split_digest(a, b, salt));
    ensure!(
        source == s.source && split == r.seal,
        "source or split mismatch"
    );
    let z = r.points.map(|q| q[0]);
    let ring = Ring::new(z)?;
    let (f, (lo, hi)) = rayon::join(
        || {
            ring.horner(
                v.pads[..4]
                    .iter()
                    .chain(&v.encoded.0)
                    .chain(&v.pads[4..])
                    .copied()
                    .map(E::from),
            )
        },
        || {
            rayon::join(
                || ring.horner(a.iter().copied()),
                || ring.horner(b.iter().copied()),
            )
        },
    );
    // The low split has a mandatory zero prefix of length W-m.
    // C is identically zero in this representation, not a free second input.
    let shift = ring.pow(2 * LEN - MIDDLE);
    let mut h = shift;
    let mut power = T;
    for (j, &weight) in s.point.iter().enumerate() {
        for (i, t) in z.into_iter().enumerate() {
            ensure!(power.at(t) == r.points[i][j], "axis disagreement");
        }
        h = ring.mul(h, UNIT.scale(weight).plus(power.scale(E::ONE - weight)));
        power = ring.mul(power, power);
    }
    let pivot = ring.mul(power, power);
    let step = ring.mul(pivot, T);
    let target = pivot.scale(s.y);
    for (i, t) in z.into_iter().enumerate() {
        ensure!(
            power.at(t) == r.points[i][BITS]
                && step.at(t) == r.points[i][BITS + 1]
                && h.at(t) == r.points[i][BITS + 2]
                && target.at(t) == r.targets[i],
            "tensor disagreement"
        );
    }
    let lhs = ring.mul(h, f);
    let rhs = ring.mul(shift, lo).plus(ring.mul(step, hi)).plus(target);
    ensure!(lhs == rhs, "joint remainder identity");
    eprintln!(
        "residue_check=private simultaneous=2 ring_coefficients=2 streamed_words={} additional_table_bytes=0 seal_replay_and_check_us={} authentication_pending=true",
        LEN + 8 + 2 * MIDDLE,
        start.elapsed().as_micros()
    );
    Ok(())
}

#[test]
fn joint_read_is_exact_even_for_zero_divisors() -> Result<()> {
    let w = QuadraticExtension([F::ZERO, F::ONE]);
    let z = [w + E::TWO, w * E::TWO + E::ONE];
    ensure!(Ring::new([z[0]; 2]).is_err());
    let r = Ring::new(z)?;
    let x = Line(-z[0], E::ONE);
    let y = Line(-z[1], E::ONE);
    ensure!(r.mul(x, y) == Line(E::ZERO, E::ZERO));
    ensure!(x.at(z[0]) == E::ZERO && x.at(z[1]) != E::ZERO);
    ensure!(y.at(z[0]) != E::ZERO && y.at(z[1]) == E::ZERO);
    let coeffs = [w, -E::ONE, E::TWO, w * E::TWO, E::ONE];
    let f = r.horner(coeffs.into_iter());
    for t in z {
        for n in [0, 1, 2, 3, LEN - 3, LEN * 2, LEN * 2 + 1] {
            ensure!(r.pow(n).at(t) == t.exp_u64(n as u64));
        }
        let expect = coeffs.iter().rev().fold(E::ZERO, |v, &c| v * t + c);
        ensure!(f.at(t) == expect && r.mul(f, x).at(t) == expect * x.at(t));
    }
    Ok(())
}
