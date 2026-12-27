//! Reduce the masked two-point equation to one 23-variable evaluation.
//!
//! This module returns an unverified obligation. The independent dense
//! evaluator runs only inside the prover with access to all private columns.
//! TODO: discharge the obligation against the three original commitments in
//! both recursive slots before replacing any part of the FRI verifier.
use super::*;
use endpoint::Terminal;
use linear::{Arithmetic, Coins};
use table::Lane;
mod anchor;
mod fold;

const BITS_ROW: usize = 15;
const WIDTH: usize = BITS_ROW + 8;
const HIGH: usize = BITS_ROW;
const TAG: &[u8] = b"KP/COEFFICIENT-LINE/1";
const _: () = assert!(N == 1 << BITS_ROW);
const _: () = assert!(HIGH * 16 == 240 && 2120 - HIGH * 16 == 1880);

/// Separate from a checked opening or monetary proof. Coordinates are in
/// low-bit order, with the mask face selected by the last bit.
struct Obligation<T> {
    point: [T; WIDTH],
    value: T,
}

/// Each level consumes the next most significant bit of the row number.
/// The number of field operations is linear in the number of coefficients.
fn restrict(rows: &[E], axes: &[(E, E)]) -> [E; HIGH + 1] {
    let Some((&(a, d), rest)) = axes.split_last() else {
        let mut h = [E::ZERO; HIGH + 1];
        h[0] = rows[0];
        return h;
    };
    let (left, right) = rows.split_at(rows.len() / 2);
    let mut h = restrict(left, rest);
    let odd = restrict(right, rest);
    for j in 0..axes.len() {
        h[j] += a * odd[j];
        h[j + 1] += d * odd[j];
    }
    h
}

/// Check the lane layout before doing any arithmetic on private data.
fn sources<'a>(polys: &[&'a [F]]) -> Result<Vec<(usize, usize, &'a [F])>> {
    ensure!(polys.len() == GROUPS);
    let mut used = [false; 256];
    let mut src = Vec::with_capacity(207);
    for (g, &p) in polys.iter().enumerate().skip(12) {
        ensure!(p.len() == D);
        for (l, lane) in lanes(g).into_iter().enumerate() {
            if let Lane::Value(i) = lane {
                ensure!(!used[i]);
                used[i] = true;
                src.push((i, l, p));
            }
        }
    }
    ensure!(
        used.iter()
            .enumerate()
            .all(|(i, &b)| b == ((47..126).contains(&i) || i >= 128))
    );
    Ok(src)
}

/// Compute the projected row once. Fixed-size row blocks have disjoint
/// outputs, in the same lane order for any worker count.
fn message(polys: &[&[F]], t: &Terminal<E>, k: Coins<E>) -> Result<[E; HIGH]> {
    let src = sources(polys)?;
    ensure!(t.coeff.len() == 256);
    let mut rows = vec![E::ZERO; N];
    rows.par_chunks_mut(512)
        .enumerate()
        .for_each(|(block, out)| {
            let start = block * 512;
            for &(i, l, p) in &src {
                let [a, b] = t.coeff[i].0;
                for (dst, r) in out.iter_mut().zip(p[4 * start..].chunks_exact(4)) {
                    dst.0[0] += a * r[l];
                    dst.0[1] += b * r[l];
                }
            }
        });
    let (mut a, mut b) = (k.z, k.next);
    let axes: [_; BITS_ROW] = std::array::from_fn(|_| {
        let pair = (a, b - a);
        a *= a;
        b *= b;
        pair
    });
    let h = restrict(&rows, &axes);
    let end: E = h.iter().copied().sum();
    ensure!(
        t.u * h[0] + t.v * end == t.answer,
        "inconsistent projected endpoints"
    );
    Ok(h[1..].try_into()?)
}

// The parity split in the fixed-challenge mask translation uses
// {1-r[0], r[0]} as a basis over the base field.
trait Projection: Arithmetic {
    fn require_nonbase(&mut self, x: Self::T) -> Result<()>;
}

impl Projection for Fs {
    fn require_nonbase(&mut self, x: E) -> Result<()> {
        ensure!(x.0[1] != F::ZERO, "singular column selector");
        Ok(())
    }
}

impl Projection for linear::Recursive<'_> {
    fn require_nonbase(&mut self, x: Self::T) -> Result<()> {
        let _ = self.0.inverse(x.0[1]);
        Ok(())
    }
}

/// Recover the omitted constant, bind all high coefficients, and only then
/// draw the line challenge. Invert all 15 factors with one product inverse.
fn reduce<A: Projection>(
    a: &mut A,
    k: Coins<A::T>,
    t: &Terminal<A::T>,
    high: &[A::T],
) -> Result<Obligation<A::T>> {
    ensure!(high.len() == HIGH);
    a.require_nonbase(t.axes[0])?;
    let tag = TAG
        .iter()
        .map(|&b| a.constant(F::from_canonical_u8(b)))
        .collect::<Vec<_>>();
    a.absorb(&tag);
    a.absorb(high);
    let rho = a.sample(1)[0];
    let sum = high[1..].iter().fold(high[0], |acc, &x| a.add(acc, x));
    let delta = a.mul(t.v, sum);
    let numerator = a.sub(t.answer, delta);
    let divisor = a.add(t.u, t.v);
    let inv = a.inverse(divisor)?;
    let h0 = a.mul(numerator, inv);
    let tail = a.eval(high, rho);
    let h = a.mac(rho, tail, h0);

    let one = a.constant(F::ONE);
    let distance = a.sub(rho, one);
    let nontrivial = a.mul(rho, distance);
    a.inverse(nontrivial)?;
    let mut point = [one; WIDTH];
    point[BITS_ROW..].copy_from_slice(&t.axes);
    let mut den = [one; BITS_ROW];
    let mut products = [one; BITS_ROW];
    let mut all = one;
    let (mut left, mut right) = (k.z, k.next);
    for j in 0..BITS_ROW {
        let diff = a.sub(right, left);
        let w = a.mac(rho, diff, left);
        den[j] = a.add(one, w);
        products[j] = all;
        all = a.mul(all, den[j]);
        if j + 1 < BITS_ROW {
            left = a.mul(left, left);
            right = a.mul(right, right);
        }
    }
    let mut suffix = a.inverse(all)?;
    let value = a.mul(h, suffix);
    for i in (0..BITS_ROW).rev() {
        let reciprocal = a.mul(suffix, products[i]);
        point[i] = a.sub(one, reciprocal);
        if i > 0 {
            suffix = a.mul(suffix, den[i]);
        }
    }
    Ok(Obligation { point, value })
}

fn equality(point: &[E]) -> Vec<E> {
    let mut weights = vec![E::ONE; 1 << point.len()];
    for (j, &x) in point.iter().enumerate() {
        let len = 1 << j;
        for i in 0..len {
            let b = weights[i] * x;
            weights[i] -= b;
            weights[len + i] = b;
        }
    }
    weights
}

/// Independent dot product over the original table in a different order.
/// No projected coefficients or powers from the line calculation are reused.
fn direct(polys: &[&[F]], q: &Obligation<E>) -> Result<[E; 3]> {
    let src = sources(polys)?;
    let rows = equality(&q.point[..BITS_ROW]);
    let cols = equality(&q.point[BITS_ROW..]);
    let terms = src
        .par_iter()
        .map(|&(i, l, p)| {
            let mut v = E::ZERO;
            for (w, r) in rows.iter().zip(p.chunks_exact(4)) {
                v.0[0] += w.0[0] * r[l];
                v.0[1] += w.0[1] * r[l];
            }
            let phase = match i % 128 {
                47..100 => 0,
                100..110 => 1,
                _ => 2,
            };
            (phase, v * cols[i])
        })
        .collect::<Vec<_>>();
    let mut answers = [E::ZERO; 3];
    for (phase, value) in terms {
        answers[phase] += value;
    }
    ensure!(
        answers.iter().copied().sum::<E>() == q.value,
        "coefficient MLE differs"
    );
    Ok(answers)
}

/// Private differential check. Branch only a clone of the actual transcript.
/// No opening messages, private columns, coordinates or answers are exported.
pub(super) fn audit(
    c: &Fs,
    k: Coins<E>,
    t: &Terminal<E>,
    polys: &[&[F]],
    private: [&Panel; 3],
    roots: [Digest; 3],
) -> Result<()> {
    let start = Instant::now();
    let high = message(polys, t, k)?;
    let mut branch = c.clone();
    let q = reduce(&mut branch, k, t, &high)?;
    let phases = direct(polys, &q)?;
    eprintln!(
        "line_reduction=ok slots=207 coefficients=6782976 axes=23 raw_bytes=240 authentication_pending=true elapsed_us={}",
        start.elapsed().as_micros()
    );
    anchor::check(&branch, private, roots, &q, polys, phases)
}
#[cfg(test)]
mod tests;
