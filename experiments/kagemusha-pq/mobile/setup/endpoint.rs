//! Prover-only arithmetic audit of a quotient reduction to one masked MLE.
//! The audit forks the affine transcript. It does not alter any wallet field.
//! TODO: authenticate the single resulting MLE against all phase commitments.
//! A salted digest supplies the fourth transcript deadline only. It is not an
//! opening. All coefficient checks take place inside the honest prover.
use super::*;
use plonky2::field::types::Sample;
use rand::{
    SeedableRng,
    rngs::{ChaCha20Rng, SysRng},
};

mod symbolic;
const COLS: usize = 128;
const EXTRA: usize = 2 + COLS;
const WORDS: usize = 14;
const DOMAIN_TAG: &[u8] = b"KP/QUOTIENT/MASK/ENDPOINT/AUDIT/1";

fn dot(a: &[E], b: &[E]) -> E {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).map(|(&x, &y)| x * y).sum()
}

fn lerp(x: E, y: E, t: E) -> E {
    x + t * (y - x)
}

fn fold(v: &mut Vec<E>, x: E) {
    let n = v.len() / 2;
    for j in 0..n {
        v[j] = lerp(v[2 * j], v[2 * j + 1], x);
    }
    v.truncate(n);
}

/// Convert a table of 42 interleaved groups to the exact first 126 columns.
/// The original private masks remain part of the wallet's full FRI control.
fn extract(polys: &[&[F]]) -> Result<Vec<Vec<F>>> {
    ensure!(polys.len() == GROUPS && polys.iter().all(|p| p.len() == D));
    let mut columns = vec![vec![]; linear::LOCAL];
    for (g, p) in polys.iter().enumerate() {
        for (j, lane) in lanes(g).into_iter().enumerate() {
            if let table::Lane::Value(i) = lane {
                ensure!(i < columns.len() && columns[i].is_empty());
                columns[i] = p[j..].iter().step_by(4).copied().collect();
            }
        }
    }
    ensure!(columns.iter().all(|p| p.len() == N));
    Ok(columns)
}

/// Coefficients ascend. Return the degree-below-N quotient with a zero
/// high coefficient. Check the remainder without exposing either value.
fn divide(p: &mut [E], point: E, claimed: E) -> Result<()> {
    let mut t = E::ZERO;
    for x in p.iter_mut().rev() {
        let value = *x;
        *x = t;
        t = t * point + value;
    }
    ensure!(t == claimed, "quotient remainder");
    Ok(())
}

struct Instance<'a> {
    point: [E; 2],
    weights: &'a [E; linear::LOCAL],
    eta: [E; 2],
    rhs: [E; 2],
}

impl Instance<'_> {
    fn quotients(&self, columns: &[Vec<F>]) -> Result<[Vec<F>; 2]> {
        let mut a = vec![E::ZERO; N];
        let mut b = vec![E::ZERO; N];
        for (&w, f) in self.weights.iter().zip(columns) {
            for (v, &c) in a.iter_mut().zip(f) {
                *v += w * E::from(c);
            }
        }
        for (&w, f) in self.eta.iter().zip(&columns[100..102]) {
            for (v, &c) in b.iter_mut().zip(f) {
                *v += w * E::from(c);
            }
        }
        divide(&mut a, self.point[0], self.rhs[0])?;
        divide(&mut b, self.point[1], self.rhs[1])?;
        Ok(std::array::from_fn(|j| {
            a.iter().zip(&b).map(|(x, y)| x.0[j] + y.0[j]).collect()
        }))
    }

    fn normalized(&self, r: E) -> Result<(Vec<E>, E)> {
        ensure!(r.0[1] != F::ZERO && !self.point.contains(&r));
        let inv = self.point.map(|z| (r - z).inverse());
        let mut w = self.weights.iter().map(|&v| v * inv[0]).collect::<Vec<_>>();
        for (dst, eta) in w[100..102].iter_mut().zip(self.eta) {
            *dst += eta * inv[1];
        }
        w.extend([-E::ONE, QuadraticExtension([F::ZERO, -F::ONE])]);
        Ok((w, dot(&self.rhs, &inv)))
    }
}

/// Use fresh private randomness per audit. The masks are entire base-field
/// polynomials and are independent of the original packed wallet masks.
fn pad(columns: &mut Vec<Vec<F>>) -> Result<Digest> {
    ensure!(columns.len() == COLS);
    let mut stream = ChaCha20Rng::try_from_rng(&mut SysRng)
        .map_err(|_| anyhow::anyhow!("audit randomness unavailable"))?;
    columns.extend((0..COLS).map(|_| (0..N).map(|_| F::sample(&mut stream)).collect::<Vec<F>>()));
    let salt: Vec<[F; 4]> = (0..EXTRA)
        .map(|_| std::array::from_fn(|_| F::sample(&mut stream)))
        .collect();
    let hashes: Vec<_> = columns[linear::LOCAL..]
        .par_iter()
        .zip(salt.par_iter())
        .enumerate()
        .map(|(i, (p, s))| {
            let mut words = Vec::with_capacity(5 + N);
            words.push(F::from_canonical_usize(i));
            words.extend_from_slice(s);
            words.extend_from_slice(p);
            H::hash_leaf(&words)
        })
        .collect();
    let mut row: Vec<_> = DOMAIN_TAG
        .iter()
        .map(|&v| F::from_canonical_u8(v))
        .collect();
    row.extend(hashes.iter().flat_map(|h| h.elements));
    Ok(H::hash_leaf(&row))
}

fn start_endpoint(mut c: Fs, digest: Digest) -> (Fs, E) {
    c.observe_hash::<H>(digest);
    let r = c.get_extension_challenge::<2>();
    (c, r)
}

/// Two transmitted coefficients fix a quadratic with sum of endpoints s.
fn update(s: E, a: E, q: E, t: E) -> E {
    let b = s - a - a - q;
    a + t * (b + t * q)
}

fn challenge(c: &mut Fs, messages: &[E]) -> E {
    c.observe_extension_elements::<2>(messages);
    c.get_extension_challenge::<2>()
}

/// Honest prover on the 2x128 evaluations at r. The last round transmits
/// just one left value. Its right mate follows from the running sum.
fn reduce(mut c: Fs, mut w: Vec<E>, expected: E, evals: &[E]) -> Result<[E; WORDS]> {
    ensure!(evals.len() == 2 * COLS && w.len() == COLS);
    let (y, m) = evals.split_at(COLS);
    ensure!(dot(&w, y) == expected, "two-point identity");
    let mut messages = [E::ZERO; WORDS];
    messages[0] = dot(&w, m);
    let tau = challenge(&mut c, &messages[..1]);
    ensure!(tau != E::ZERO && tau != E::ONE);
    let mut v = y
        .iter()
        .zip(m)
        .map(|(&x, &z)| lerp(x, z, tau))
        .collect::<Vec<_>>();
    for round in 0..6 {
        let i = 1 + round * 2;
        for (p, q) in v.chunks_exact(2).zip(w.chunks_exact(2)) {
            messages[i] += p[0] * q[0];
            messages[i + 1] += (p[1] - p[0]) * (q[1] - q[0]);
        }
        let t = challenge(&mut c, &messages[i..i + 2]);
        fold(&mut w, t);
        fold(&mut v, t);
    }
    ensure!(w.len() == 2 && w[1] != E::ZERO && v.len() == 2);
    messages[WORDS - 1] = v[0];
    Ok(messages)
}

struct Terminal {
    row: [E; 15],
    col: [E; 8],
    value: E,
}

/// Replay from the public transcript fork and proposed reduction messages
/// only. This produces an obligation, never an acceptance decision.
fn obligation(prefix: &Fs, job: &Instance<'_>, digest: Digest, m: &[E; WORDS]) -> Result<Terminal> {
    let (mut c, r) = start_endpoint(prefix.clone(), digest);
    let (mut weights, mut s) = job.normalized(r)?;
    let mut col = [E::ZERO; 8];
    let tau = challenge(&mut c, &m[..1]);
    ensure!(tau != E::ZERO && tau != E::ONE);
    col[7] = tau;
    s = lerp(s, m[0], tau);
    for (i, t) in col[..6].iter_mut().enumerate() {
        let j = 1 + 2 * i;
        *t = challenge(&mut c, &m[j..j + 2]);
        s = update(s, m[j], m[j + 1], *t);
        fold(&mut weights, *t);
    }
    ensure!(weights[1] != E::ZERO);
    let left = m[WORDS - 1];
    let right = (s - left * weights[0]) * weights[1].inverse();
    col[6] = challenge(&mut c, &m[WORDS - 1..]);
    let value = lerp(left, right, col[6]);
    let mut power = r;
    let mut normal = E::ONE;
    let mut row = [E::ZERO; 15];
    for dst in &mut row {
        let d = E::ONE + power;
        ensure!(d != E::ZERO);
        *dst = power * d.inverse();
        normal *= d;
        power *= power;
    }
    Ok(Terminal {
        row,
        col,
        value: value * normal.inverse(),
    })
}

/// Independent direct multilinear evaluation over the Boolean coefficient
/// table. No geometric Horner evaluation or sumcheck message enters here.
fn evaluate_table(columns: &[Vec<F>], t: &Terminal) -> E {
    let mut v: Vec<E> = columns
        .par_iter()
        .map(|p| {
            let mut a: Vec<_> = p.iter().copied().map(E::from).collect();
            for &x in &t.row {
                fold(&mut a, x);
            }
            a[0]
        })
        .collect();
    for &x in &t.col {
        fold(&mut v, x);
    }
    v[0]
}

pub(super) fn check(
    c: &Fs,
    polys: &[&[F]],
    z: E,
    gz: E,
    weights: &[E; linear::LOCAL],
    rhs: E,
    shifted_y: [E; 2],
) -> Result<()> {
    let start = Instant::now();
    ensure!(z != gz);
    let mut prefix = c.clone();
    for &b in DOMAIN_TAG {
        prefix.observe_element(F::from_canonical_u8(b));
    }
    let eta = std::array::from_fn(|_| prefix.get_extension_challenge::<2>());
    ensure!(!eta.contains(&E::ZERO));
    let job = Instance {
        point: [z, gz],
        weights,
        eta,
        rhs: [rhs, dot(&eta, &shifted_y)],
    };
    let mut columns = extract(polys)?;
    let h = job.quotients(&columns)?;
    columns.extend(h);
    let digest = pad(&mut columns)?;
    let (fork, r) = start_endpoint(prefix.clone(), digest);
    let (w, s) = job.normalized(r)?;
    let evals: Vec<_> = columns
        .par_iter()
        .map(|p| p.iter().rev().fold(E::ZERO, |t, &x| t * r + E::from(x)))
        .collect();
    let m = reduce(fork, w, s, &evals)?;
    let t = obligation(&prefix, &job, digest, &m)?;
    ensure!(
        evaluate_table(&columns, &t) == t.value,
        "full coefficient table MLE"
    );
    symbolic::compare(c, &job, shifted_y, digest, &m, &t)?;
    eprintln!(
        "endpoint_audit=ok quotient=2 mask_columns=128 rounds=8 messages=14 message_bytes=224 digest_bytes=32 targets=10 mle_bits=23 coefficients=8388608 authenticated=false elapsed_us={}",
        start.elapsed().as_micros()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn elem(i: usize) -> E {
        QuadraticExtension([
            F::from_canonical_usize(i + 1),
            F::from_canonical_usize(i * i + 13),
        ])
    }

    #[test]
    fn exact_division_and_mismatch() {
        let (x, z) = (elem(5), elem(9));
        let mut p = [elem(2), elem(8), elem(17)];
        let eval = |p: &[E], t| p.iter().rev().fold(E::ZERO, |v, &a| v * t + a);
        let y = eval(&p, z);
        let original = eval(&p, x);
        let mut copy = p;
        assert!(divide(&mut copy, z, y + E::ONE).is_err());
        divide(&mut p, z, y).unwrap();
        assert_eq!(original - y, (x - z) * eval(&p, x));
        assert_eq!(p[2], E::ZERO);
    }

    #[test]
    fn fixed_challenge_blind_translation() {
        let w: Vec<_> = (0..COLS).map(elem).collect();
        let mut p: Vec<_> = (0..2 * COLS).map(|j| elem(j + 18)).collect();
        let c = Fs::new();
        let s = dot(&w, &p[..COLS]);
        let msg = reduce(c.clone(), w.clone(), s, &p).unwrap();
        let t = challenge(&mut c.clone(), &msg[..1]);
        let original = p.clone();
        let mut delta: Vec<_> = (0..COLS).map(|j| elem(700 + j)).collect();
        delta[0] = -dot(&w[1..], &delta[1..]) / w[0];
        assert_eq!(dot(&w, &delta), E::ZERO);
        let r = elem(12);
        for (i, d) in delta.iter().enumerate() {
            p[i] += *d;
            let change = (t - E::ONE) * *d / t;
            let slope = change.0[1] / r.0[1];
            let offset = change.0[0] - slope * r.0[0];
            p[COLS + i] += E::from(offset) + E::from(slope) * r;
            assert_eq!(
                lerp(original[i], original[COLS + i], t),
                lerp(p[i], p[COLS + i], t)
            );
        }
        assert_eq!(msg, reduce(c, w, s, &p).unwrap());
    }

    #[test]
    fn final_obligation_and_message_binding() {
        let prefix = Fs::new();
        let digest = H::hash_leaf(&[F::ONE; 4]);
        let (c, r) = start_endpoint(prefix.clone(), digest);
        let weights = std::array::from_fn(elem);
        let mut job = Instance {
            point: [elem(37), elem(88)],
            weights: &weights,
            eta: [elem(8), elem(77)],
            rhs: [E::ZERO, elem(777)],
        };
        let (w, s) = job.normalized(r).unwrap();
        let p: Vec<_> = (0..2 * COLS).map(|j| elem(j + 31)).collect();
        job.rhs[0] = (dot(&w, &p[..COLS]) - s) * (r - job.point[0]);
        let (_, s) = job.normalized(r).unwrap();
        let msg = reduce(c, w, s, &p).unwrap();
        let matches = |m: &[E; WORDS]| {
            let Ok(t) = obligation(&prefix, &job, digest, m) else {
                return false;
            };
            let mut v = p.clone();
            for x in t.col {
                fold(&mut v, x);
            }
            let geometric = (r.exp_power_of_2(15) - E::ONE) / (r - E::ONE);
            t.value * geometric == v[0]
        };
        assert!(matches(&msg));
        for i in 0..WORDS {
            for j in 0..2 {
                let mut altered = msg;
                altered[i].0[j] += F::ONE;
                assert!(!matches(&altered));
            }
        }
    }

    #[test]
    fn full_degree_arithmetic_only() {
        // Polynomial identity test, no signed or synthetic monetary proof.
        let mut packed = vec![vec![F::ZERO; D]; GROUPS];
        let z = elem(47);
        let gz = z * E::from(F::primitive_root_of_unity(15));
        let mut y = [E::ZERO; linear::LOCAL];
        let mut shifted_y = [E::ZERO; 2];
        for (i, p) in packed.iter_mut().enumerate() {
            for (lane, which) in lanes(i).into_iter().enumerate() {
                if let table::Lane::Value(j) = which {
                    let a = F::from_canonical_usize(j + 3);
                    let b = F::from_canonical_usize(j * j + 2);
                    p[lane] = a;
                    p[4 * (N - 1) + lane] = b;
                    let eval = |x: E| E::from(a) + E::from(b) * x.exp_u64((N - 1) as u64);
                    y[j] = eval(z);
                    if (100..102).contains(&j) {
                        shifted_y[j - 100] = eval(gz);
                    }
                }
            }
        }
        let p: Vec<_> = packed.iter().map(Vec::as_slice).collect();
        let weights = std::array::from_fn(elem);
        let c = Fs::new();
        let rhs = dot(&weights, &y);
        check(&c, &p, z, gz, &weights, rhs, shifted_y).unwrap();
        assert!(check(&c, &p, z, gz, &weights, rhs + E::ONE, shifted_y).is_err());
        shifted_y[1] += E::ONE;
        assert!(check(&c, &p, z, gz, &weights, rhs, shifted_y).is_err());
    }
}
