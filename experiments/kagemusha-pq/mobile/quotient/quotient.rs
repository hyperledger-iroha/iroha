//! Shifted two-point division. Only the salted digest leaves the prover.
//! TODO: authenticate the two joint linear reads of all six bounded vectors.
//! The independent reader and circuit produce obligations, never a verdict.
use super::*;

pub(super) const DOMAIN_BATCH: &[u8] = b"KP/DIVISION/READS/1";
const CAPS: [usize; 3] = [LEN + 8, MIDDLE, MIDDLE];
const WIDTH: usize = LEN * 2;
const _: () = assert!(WIDTH + 2 - CAPS[0] == LEN - 6 && WIDTH + 2 - CAPS[1] == LEN - 1);

/// Recover the unshifted quotient and require both remainder coordinates.
/// In the committed vector the first WIDTH + 2 - cap entries are implicit zeros.
fn divide(cap: usize, coefficient: impl Fn(usize) -> E, z: Pair, claimed: Pair) -> Result<Product> {
    ensure!(
        (3..=WIDTH).contains(&cap) && z[0] != z[1] && !z.contains(&E::ZERO),
        "division shape"
    );
    let sum = z[0] + z[1];
    let prod = z[0] * z[1];
    let mut q = Product(vec![E::ZERO; cap - 2]);
    let (mut next, mut after) = (E::ZERO, E::ZERO);
    for i in (2..cap).rev() {
        let value = coefficient(i) + sum * next - prod * after;
        q.0[i - 2] = value;
        after = next;
        next = value;
    }
    let c = coefficient(0) - prod * next;
    let slope = coefficient(1) + sum * next - prod * after;
    ensure!(z.map(|x| c + x * slope) == claimed, "division remainder");
    Ok(q)
}

fn digest(q: &[Product; 3], salt: &[u8; 32]) -> Result<[F; 8]> {
    let mut h = Sha384::new();
    h.update(b"KP/DIVISION/SHIFTED/1");
    h.update(salt);
    h.update((WIDTH as u64).to_le_bytes());
    for (k, (p, d)) in q.iter().zip(CAPS).enumerate() {
        ensure!(p.0.len() == d - 2, "quotient length");
        h.update([k as u8]);
        h.update(((WIDTH + 2 - d) as u64).to_le_bytes());
        for &x in &p.0 {
            for w in words(x) {
                h.update(w.to_le_bytes());
            }
        }
    }
    Ok(limbs(h))
}

struct Inputs<'a> {
    v: &'a Secret,
    a: &'a [E],
    b: &'a [E],
}
impl Inputs<'_> {
    fn at(&self, k: usize, i: usize) -> E {
        match k {
            0 => E::from(if i < 4 {
                self.v.pads[i]
            } else if i < LEN + 4 {
                self.v.encoded.0[i - 4]
            } else {
                self.v.pads[i - LEN]
            }),
            1 => self.a[i],
            _ => self.b[i],
        }
    }
}

pub(super) struct Private([Product; 3]);
impl Private {
    pub(super) fn build(
        v: &Secret,
        a: &[E],
        b: &[E],
        z: Pair,
        values: [Pair; 3],
    ) -> Result<(Self, [F; 8])> {
        ensure!(
            v.encoded.0.len() == LEN && a.len() == MIDDLE && b.len() == MIDDLE,
            "coefficient widths"
        );
        let src = Inputs { v, a, b };
        let run = |k| divide(CAPS[k], |i| src.at(k, i), z, values[k]);
        let (f, (a, b)) = rayon::join(|| run(0), || rayon::join(|| run(1), || run(2)));
        let q = [f?, a?, b?];
        let mut salt = Zeroizing::new([0; 32]);
        getrandom::fill(&mut *salt).map_err(|_| anyhow::anyhow!("quotient entropy"))?;
        let seal = digest(&q, &salt)?;
        Ok((Self(q), seal))
    }

    // Evaluate all six polynomials directly in the prover. No per-polynomial
    // read or combined response at either fresh point is returned or encoded.
    pub(super) fn check(&self, v: &Secret, a: &[E], b: &[E], reads: &Reads) -> Result<()> {
        let src = Inputs { v, a, b };
        let t = reads.0.map(|x| x[2]);
        let total = (0..3)
            .into_par_iter()
            .map(|k| {
                let d = CAPS[k];
                let (u, q) = rayon::join(
                    || eval((0..d).map(|i| src.at(k, i)), t),
                    || eval(self.0[k].0.iter().copied(), t),
                );
                let mut partial = [E::ZERO; 2];
                for (i, x) in reads.0.iter().enumerate() {
                    let shifted = q[i] * t[i].exp_u64((WIDTH + 2 - d) as u64);
                    partial[i] = x[3 + k] * u[i] + x[6 + k] * shifted;
                }
                partial
            })
            .reduce(|| [E::ZERO; 2], |x, y| [x[0] + y[0], x[1] + y[1]]);
        ensure!(total == reads.0.map(|x| x[9]), "joint private reads");
        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Reads(pub(super) [[E; 10]; 2]);

impl Reads {
    pub(super) fn derive(mut fs: Fs, p: &Packet, z: Pair, b: Pair) -> Result<Self> {
        for &c in DOMAIN_BATCH {
            fs.observe_element(F::from_canonical_u8(c));
        }
        for i in 0..2 {
            fs.observe_extension_elements::<2>(&[z[i], p.f[i], p.a[i], b[i]]);
        }
        fs.observe_elements(&p.quotient);
        let coins: [[E; 3]; 2] = from_fn(|_| from_fn(|_| fs.get_extension_challenge::<2>()));
        let data = reader::joint(
            z.map(words),
            [p.f, p.a, b].map(|x| x.map(words)),
            coins.map(|x| x.map(words)),
        )
        .map_err(anyhow::Error::msg)?;
        Ok(Self(data.map(|row| {
            row.map(|x| QuadraticExtension(x.map(F::from_canonical_u64)))
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_remainders_and_highest_power() -> Result<()> {
        let z = [E::from_canonical_u64(3), E::from_canonical_u64(8)];
        for d in 3..38 {
            let c = |i: usize| E::from_canonical_usize(5 * i + 2);
            let values = eval((0..d).map(c), z);
            let q = divide(d, c, z, values)?;
            ensure!(q.0.len() == d - 2 && q.0[d - 3] == c(d - 1));
            for i in 0..2 {
                let mut bad = values;
                bad[i] += E::ONE;
                ensure!(divide(d, c, z, bad).is_err());
            }
            let lifted = eval((0..=d).map(c), z);
            ensure!(divide(d, c, z, lifted).is_err());
            let overflow = divide(d + 1, c, z, lifted)?;
            ensure!(overflow.0.len() + WIDTH + 2 - d == WIDTH + 1 && overflow.0[d - 2] != E::ZERO);
        }
        ensure!(divide(3, |_| E::ZERO, [z[0]; 2], [E::ZERO; 2]).is_err());
        ensure!(digest(&from_fn(|_| Product(Vec::new())), &[0; 32]).is_err());
        Ok(())
    }
}
