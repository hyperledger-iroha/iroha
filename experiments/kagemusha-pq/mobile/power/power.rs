//! Private trace reduction for a genuine Send, with no recipient entry
//! point. The authentication of a linear functional on the SHA-384
//! commitment remains an open obligation. Do not put the tape on the wire.
use super::*;
use plonky2::field::types::Sample;
use rand::{
    SeedableRng,
    rngs::{ChaCha20Rng, SysRng},
};
use sha2::{Digest as _, Sha384};
use sumcheck::{Cell, Gram, Prover};
use transcript::{Coins, Query};
mod matrix;
mod sumcheck;
mod transcript;
mod tree;

const ROUNDS: usize = 33;
const EARLY: usize = 10;
const LATE: usize = ROUNDS - EARLY;
const PAGE: usize = 64;
const BATCH: usize = 16;
const TILE: usize = PAGE * BATCH;
const BOXES: usize = 118;
const FINGERPRINT: usize = 48;
const RAW: usize = FINGERPRINT + 16 * transcript::FIELDS;
const _: () =
    assert!(TILE == 1 << EARLY && (1 << LATE) == SIZE && RAW == 1136 && 1816 - RAW == 680);

struct Blind {
    mask: [[E; 2]; ROUNDS],
    pad: [E; 2],
    cross: [[E; 2]; 4],
    salt: [u8; 32],
}
impl Blind {
    fn fresh() -> Result<Self> {
        let mut rng = ChaCha20Rng::try_from_rng(&mut SysRng)
            .map_err(|_| anyhow::anyhow!("trace RNG unavailable"))?;
        let mut salt = [0; 32];
        getrandom::fill(&mut salt).map_err(|_| anyhow::anyhow!("trace salt unavailable"))?;
        Ok(Self {
            mask: std::array::from_fn(|_| [E::sample(&mut rng), E::sample(&mut rng)]),
            pad: [E::sample(&mut rng), E::sample(&mut rng)],
            cross: std::array::from_fn(|_| [E::sample(&mut rng), E::sample(&mut rng)]),
            salt,
        })
    }
    fn commit(&self, trace: &[u8; FINGERPRINT]) -> [F; 8] {
        let mut h = Sha384::new();
        h.update(b"KP/PRIVATE-POWER/1");
        h.update(self.salt);
        // The inner digest fixes the eight fresh off-diagonal pads and
        // the ordered power trace before any matrix challenges are known.
        let mut inner = Sha384::new();
        inner.update(b"KP/MATRIX-TRACE/1");
        inner.update(trace);
        for x in self.cross.iter().flatten() {
            for v in x.0 {
                inner.update(v.to_canonical_u64().to_le_bytes());
            }
        }
        h.update(inner.finalize());
        for x in self.mask.iter().flatten().chain(&self.pad) {
            for v in x.0 {
                h.update(v.to_canonical_u64().to_le_bytes());
            }
        }
        let d = h.finalize();
        std::array::from_fn(|i| {
            let mut b = [0; 8];
            b[..6].copy_from_slice(&d[6 * i..6 * i + 6]);
            F::from_canonical_u64(u64::from_le_bytes(b))
        })
    }
    fn mask_at(&self, point: &[E; ROUNDS]) -> E {
        let half = E::TWO.inverse();
        self.mask
            .iter()
            .zip(point)
            .map(|(&[a, b], &x)| a * (x - half) + b * (x * x - half))
            .sum()
    }
}

fn scale(a: E, x: F) -> E {
    QuadraticExtension(a.0.map(|y| y * x))
}

/// A row of coefficients for one of the two S-boxes in a cell.
/// The fixed address weight occurs on U and T only. The prefix
/// equality coefficient multiplies all three linear forms.
#[derive(Clone, Copy)]
struct Factors {
    u: [E; 3],
    v: [E; 3],
    t: [E; 4],
}
impl Factors {
    fn new(theta: E, e: E, prefix: E) -> Self {
        let s = theta * theta;
        let c = s * theta;
        let a = e * prefix;
        Self {
            u: [s * a, theta * a, a],
            v: [(c + c) * prefix, -theta * prefix, prefix],
            t: [(c + c) * s * a, (s * s + s * s) * a, c * a, a],
        }
    }
    #[inline(always)]
    fn apply(self, x: F, [u, v, w, z]: [F; 4]) -> [E; 3] {
        [
            scale(self.u[0], x) + scale(self.u[1], u) + scale(self.u[2], v),
            scale(self.v[0], x) + scale(self.v[1], v) + scale(self.v[2], w),
            scale(self.t[0], u) + scale(self.t[1], v) + scale(self.t[2], w) + scale(self.t[3], z),
        ]
    }
}

/// Low address: parity, six S-box-pair bits, four bits of the leaf or
/// heap index. High address: remaining index bits and four class bits.
struct Projection {
    factors: Vec<Factors>,
    address: [Vec<E>; 2],
    terminal: Option<[Vec<E>; 2]>,
    shift: usize,
}
fn split(x: &[E]) -> [Vec<E>; 2] {
    [equality(&x[..11]), equality(&x[11..])]
}
fn select(v: &[Vec<E>; 2], index: usize) -> E {
    v[0][index & 2047] * v[1][index >> 11]
}
impl Projection {
    fn new(coins: &Coins<E>, point: &[E]) -> Self {
        assert!(point.len() <= EARLY || point.len() == ROUNDS);
        let e = equality(&coins.address[..1 + EARLY]);
        let head = &point[..point.len().min(EARLY)];
        let p = equality(head);
        let factors = e
            .iter()
            .enumerate()
            .map(|(i, &a)| Factors::new(coins.theta, a, p[(i / 2) % p.len()]))
            .collect();
        Self {
            factors,
            address: split(&coins.address[1 + EARLY..]),
            terminal: (point.len() == ROUNDS).then(|| split(&point[EARLY..])),
            shift: head.len(),
        }
    }
    fn weigh(&self, cells: &mut [Cell], index: usize) {
        let a = select(&self.address, index);
        let p = self.terminal.as_ref().map(|w| select(w, index));
        for v in cells {
            for x in &mut v.u {
                *x *= a;
            }
            v.t *= a;
            if let Some(t) = p {
                *v = v.scaled(t);
            }
        }
    }
}

/// Direct query on the leaf words. Only the last blind group also
/// participates in the sparse mask term. Salts have weight zero.
struct Readout<'a> {
    row: &'a [E],
    q: &'a fold::Claim<E>,
}
impl Readout<'_> {
    fn weights(&self, b: usize) -> Result<Vec<E>> {
        let chi = equality(&self.q.axes);
        Ok(dual(b, self.row, &self.q.degree)?
            .into_par_iter()
            .map(|a| a.into_iter().zip(&chi).map(|(x, &y)| x * y).sum())
            .collect())
    }
    fn coefficient(&self, j: usize) -> E {
        if j >= 112 {
            return E::ZERO;
        }
        let k = (j / 4) % 8;
        let x = self.q.axes[k / 4];
        let d = if k % 4 < 2 { x } else { x * x };
        let mut e = d - E::TWO.inverse();
        if k % 2 == 1 {
            e *= QuadraticExtension([F::ZERO, F::ONE]);
        }
        scale(e, F::from_canonical_u8(4).inverse())
    }
    fn eval(&self, phase: usize, j: usize, row: &[F], weight: E) -> E {
        let base = OFFSETS[phase] - OFFSETS[1];
        let mut sum = E::ZERO;
        for (&x, &w) in row.iter().zip(&self.q.weights[base..base + WIDTHS[phase]]) {
            sum += scale(w, x);
        }
        sum *= weight;
        if phase == 3 && j < 112 {
            sum += scale(self.coefficient(j), row[WIDTHS[3] - 1]);
        }
        sum
    }
}

/// An *opening obligation*. Even this equality needs a proof when the
/// verifier has no private power table. All coefficients on the left
/// are fixed by the replay before any private value is read.
fn compare(q: &Query<E>, blind: &Blind, mut cell: Cell, roots: [Digest; 3], leaf: E) -> Result<()> {
    let weight = q.point.iter().copied().product::<E>();
    for i in 0..2 {
        cell.u[i] += blind.pad[i] * weight;
    }
    let mut z = blind.mask_at(&q.point) - cell.t;
    for i in 0..2 {
        z += cell.u[i] * q.mix[i] + cell.v[i] * q.u[i];
    }
    for (root, coef) in roots.iter().flat_map(|h| h.elements).zip(&q.mix[2..14]) {
        z += scale(*coef, root);
    }
    z += leaf * q.mix[14];
    ensure!(z == q.answer, "joint trace query");
    // The differential audit knows the private columns and can check
    // these two equalities separately as well as their random combination.
    ensure!(cell.u == q.u, "terminal trace evaluation");
    Ok(())
}

pub(super) fn audit(
    c: &Fs,
    private: [&Panel; 3],
    roots: [Digest; 3],
    row: &[E],
    q: &fold::Claim<E>,
) -> Result<()> {
    let timer = Instant::now();
    let words = std::array::from_fn(|i| E::from(roots[i / 4].elements[i % 4]));
    let blind = Blind::fresh()?;
    let seal = tree::sweep(private, roots, None, None, None, None, None)?;
    let digest = blind.commit(&seal.hash).map(E::from);
    eprintln!(
        "power_commit=ok permutations={} sboxes={} trace_bytes={} elapsed_ms={}",
        tree::PERMUTATIONS,
        tree::SBOXES,
        tree::TRACE_BYTES,
        timer.elapsed().as_millis()
    );
    let mut fs = c.clone();
    let coins = transcript::start(&mut fs, &words, row, q, &digest)?;
    let mut p = Prover::new(fs, &blind);
    for n in [4, 8, 32] {
        let proj = Projection::new(&coins, &p.point);
        let mut gram = Gram::new(n);
        tree::sweep(
            private,
            roots,
            Some(&proj),
            Some(&mut gram),
            None,
            None,
            None,
        )?;
        gram.run(&mut p)?;
        eprintln!(
            "power_prefix={} elapsed_ms={}",
            p.point.len(),
            timer.elapsed().as_millis()
        );
    }
    ensure!(p.point.len() == EARLY);
    let mut table = vec![Cell::ZERO; 1 << LATE];
    let proj = Projection::new(&coins, &p.point);
    tree::sweep(
        private,
        roots,
        Some(&proj),
        None,
        Some(&mut table),
        None,
        None,
    )?;
    let tape = p.finish(table)?;
    let mut branch = c.clone();
    let query = transcript::read(&mut branch, &words, row, q, &digest, &tape)?;
    eprintln!(
        "power_sumcheck=ok rounds={ROUNDS} elapsed_ms={}",
        timer.elapsed().as_millis()
    );
    let proj = Projection::new(&query.coins, &query.point);
    let reader = Readout { row, q };
    let mut plan = matrix::Plan::new(&query, &reader);
    let mut r = tree::sweep(
        private,
        roots,
        Some(&proj),
        None,
        None,
        Some(&reader),
        Some(&plan),
    )?;
    ensure!(
        blind.commit(&r.hash).map(E::from) == digest,
        "power commitment"
    );
    compare(&query, &blind, r.cell, r.roots, r.leaf)?;
    ensure!(r.leaf == q.value, "leaf readout");
    eprintln!(
        "power_query=ok roots=3 paths=0 rounds={ROUNDS} digest_bytes={FINGERPRINT} raw_bytes={RAW} remaining={} public_authentication_pending=true elapsed_ms={}",
        1816 - RAW,
        timer.elapsed().as_millis()
    );
    plan.extra(&mut r.acc, &blind);
    ensure!(r.acc.rows == 2 * tree::PERMUTATIONS + 46, "matrix rows");
    let target = plan.fold(&branch, &r.acc)?;
    eprintln!(
        "rank_fold=ok terms=16 rounds=4 elapsed_ms={}",
        timer.elapsed().as_millis()
    );
    let mut final_read = tree::sweep(private, roots, None, None, None, Some(&reader), Some(&plan))?;
    ensure!(
        blind.commit(&final_read.hash).map(E::from) == digest,
        "matrix read commitment"
    );
    plan.extra(&mut final_read.acc, &blind);
    ensure!(
        final_read.acc.rows == r.acc.rows && final_read.acc.single == target,
        "single matrix query"
    );
    matrix::report(timer, final_read.acc.rows);
    Ok(())
}

#[cfg(test)]
mod tests;
