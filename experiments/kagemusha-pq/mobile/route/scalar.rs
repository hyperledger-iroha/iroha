//! Transpose all seven terms, including the 29 private offsets.
//! The reader can rebuild the linear functional without the source.
//! TODO: prove its value against a hiding, degree-bounded commitment.
//! The dot products here run only on the prover side of the experiment.
use super::*;
use crate::recursive::whole::point::support::{Support, indices};

#[path = "functional.rs"]
pub(in crate::recursive::whole::gap) mod functional;

const SIDE: usize = 1024;
const _: () = assert!(SIDE * SIDE == LEN);
type Four = [Q; 4];

// Seven deterministic scalars test every coefficient of a polynomial of
// degree at most six. They supply no randomness for an opening scheme.
fn scalar(i: usize) -> Q {
    QuarticExtension([F::from_canonical_usize(i), F::ONE, F::ZERO, F::ZERO])
}

struct Form {
    left: Vec<Four>,
    right: Vec<Four>,
    offsets: [Q; 29],
    target: Q,
}

impl Form {
    fn new(query: &narrow::Query, s: &Statement, image: &image::Cubics, rho: Q) -> Self {
        let [u, v] = query.endpoints();
        let roots = [embed(u), embed(v), query.extra.powers[0]];
        let sq = rho * rho;
        let a = [rho, rho * sq, rho * sq * sq];
        let b = a.map(|z| z * rho);
        let mut target = embed(s.y);
        let mut offsets = [Q::ZERO; 29];
        for k in 0..3 {
            let z = roots[k];
            target += a[k] * eval(&image[0], z) + b[k] * eval(&image[2], z);
            for (base, mut p) in [(0, a[k]), (8, b[k])] {
                for j in 0..4 {
                    offsets[base + 2 * j] += p;
                    offsets[base + 2 * j + 1] += p * embed(OMEGA);
                    p *= z;
                }
            }
        }
        for j in 0..13 {
            offsets[16 + j] = (0..16)
                .map(|i| offsets[i] * Q::from(query.seed[i + j]))
                .sum();
        }
        // For each z, P=z^j and H evaluates the reversed strict prefix
        // of the low multilinear weights.
        let mut right = Vec::with_capacity(SIDE);
        let mut power = [Q::ONE; 3];
        let mut high = [Q::ZERO; 3];
        for w in chi(&s.point[..BITS / 2]) {
            let w = embed(w);
            let mut last = w;
            for k in 0..3 {
                last += b[k] * high[k];
            }
            right.push([power[0], power[1], power[2], last]);
            for k in 0..3 {
                power[k] *= roots[k];
                high[k] = roots[k] * high[k] + w;
            }
        }
        // L_z(i) = a_z z^(i*d) + b_z h_(i*d)(z). Advance the three
        // channels by exactly d positions using the same high weight.
        let mut left = Vec::with_capacity(SIDE);
        let mut lane = a;
        for w in chi(&s.point[BITS / 2..]) {
            let w = embed(w);
            left.push([lane[0], lane[1], lane[2], w]);
            for k in 0..3 {
                lane[k] = power[k] * lane[k] + w * b[k] * high[k];
            }
        }
        Self {
            left,
            right,
            offsets,
            target,
        }
    }

    // The commitment contains A, not the public translation D.
    // Subtract the known part from the packet side of the equation.
    fn correct(mut self, shifts: &[F; 29]) -> Self {
        for (&v, &w) in shifts.iter().zip(&self.offsets) {
            self.target -= Q::from(v) * w;
        }
        self
    }

    fn weight(&self, j: usize) -> Q {
        let a = self.left[j / SIDE];
        let b = self.right[j % SIDE];
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3]
    }

    fn evaluate(&self, source: &Support<'_>, occupied: usize, coins: &[F; 29]) -> Result<Q> {
        // A label also changes the ordinary entry at its assigned anchor.
        let mut acc = Q::ZERO;
        let mut count = 0;
        let mut values = source.compact();
        for (i, anchor) in indices(occupied)? {
            let Some(x) = values.next() else {
                anyhow::bail!("short scalar source")
            };
            let mut w = self.weight(i);
            if let Some(k) = anchor {
                w -= self.weight(k);
            }
            for (v, c) in acc.0.iter_mut().zip(w.0) {
                *v += x * c;
            }
            count += 1;
        }
        ensure!(
            values.next().is_none() && count == source.width(),
            "scalar coordinates"
        );
        for (w, &x) in self.offsets.iter().zip(coins) {
            for (v, c) in acc.0.iter_mut().zip(w.0) {
                *v += x * c;
            }
        }
        Ok(acc)
    }
}

pub(in crate::recursive::whole::gap) fn observe(
    h: &mut Sha384,
    occupied: usize,
    query: &narrow::Query,
    s: &Statement,
    image: &image::Cubics,
    shifts: &[F; 29],
) -> Result<()> {
    h.update(b"KP/SCALAR/SHIFT/1");
    h.update((occupied as u64).to_le_bytes());
    for (i, anchor) in indices(occupied)? {
        h.update((i as u32).to_le_bytes());
        h.update((anchor.unwrap_or(LEN) as u32).to_le_bytes());
    }
    for i in 0..7 {
        let rho = scalar(i);
        let f = Form::new(query, s, image, rho).correct(shifts);
        for v in [rho, f.target]
            .iter()
            .chain(f.left.iter().flatten())
            .chain(f.right.iter().flatten())
            .chain(&f.offsets)
        {
            for x in v.0 {
                h.update(x.to_canonical_u64().to_le_bytes());
            }
        }
    }
    Ok(())
}

pub(in crate::recursive::whole::gap) fn check(
    source: &Support<'_>,
    occupied: usize,
    query: &narrow::Query,
    s: &Statement,
    image: &image::Cubics,
    coins: &[F; 29],
    shifts: &[F; 29],
) -> Result<()> {
    let start = Instant::now();
    ensure!(source.width() + coins.len() <= 1 << 19);
    (0..7usize)
        .into_par_iter()
        .try_for_each(|i| -> Result<()> {
            let f = Form::new(query, s, image, scalar(i)).correct(shifts);
            ensure!(
                f.evaluate(source, occupied, coins)? == f.target,
                "scalar source mismatch"
            );
            Ok(())
        })?;
    eprintln!(
        "compact_scalar words={} offsets=29 degree=6 points=7 terms=12 checked_us={} public_opening=false",
        source.width() + coins.len(),
        start.elapsed().as_micros()
    );
    Ok(())
}

#[test]
fn scalar_weights_include_offsets_and_all_three_sites() -> Result<()> {
    let point = block_mask::test_point();
    let s = Statement {
        public: [F::ZERO; P],
        source: [F::ONE; 8],
        point,
        y: OMEGA + E::ONE,
    };
    let seed = from_fn(|i| F::from_canonical_usize(1 + i * i));
    let q = narrow::Query::derive(&[F::ZERO; P + 28], &s, [F::TWO; 8], seed)?;
    let [u, v] = q.endpoints();
    let roots = [embed(u), embed(v), q.extra.powers[0]];
    let image = [[E::ZERO; 4]; 3];
    let rho = scalar(3);
    let f = Form::new(&q, &s, &image, rho);
    // Verify the scalar weights against a sequential Horner recurrence,
    // independent of the split into two ten-bit tables.
    let mut pair = roots.map(|_| (Q::ONE, Q::ZERO));
    let lo = chi(&s.point[..BITS / 2]);
    let hi = chi(&s.point[BITS / 2..]);
    for j in 0..LEN {
        let w = embed(lo[j % SIDE] * hi[j / SIDE]);
        if j % SIDE < 2 || j % SIDE == SIDE - 1 {
            let expected = pair
                .iter()
                .rev()
                .fold(Q::ZERO, |v, &(x, h)| (v * rho + h) * rho + x);
            ensure!(f.weight(j) == expected * rho + w);
        }
        for ((x, h), z) in pair.iter_mut().zip(roots) {
            *x *= z;
            *h = *h * z + w;
        }
    }
    for j in 0..29 {
        let mut coins = [F::ZERO; 29];
        coins[j] = F::ONE;
        let rows = q.make_image(&s, &Residues(image), &[F::ZERO; 8], &coins)?;
        let v = Form::new(&q, &s, &rows, rho);
        ensure!(v.target - f.target == f.offsets[j]);
        ensure!(v.correct(&coins).target == f.target);
    }
    Ok(())
}
