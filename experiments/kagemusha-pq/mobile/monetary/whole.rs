//! Witness-local reduction of the *entire* active builder, including both
//! recursive verifications. It runs alongside the original proof. No tape,
//! witness or opening is serialized. Only the pinned proof can authorize.
//! TODO: authenticate the final linear functional in zero knowledge and
//! verify that opening in both recursive slots before replacing FRI.
use super::{B, Config, Data, F, PartialWitness};
use crate::suite::H;
use anyhow::{Result, ensure};
use plonky2::{
    field::{
        extension::quadratic::QuadraticExtension,
        types::{Field, PrimeField64, Sample},
    },
    gates::gate::GateRef,
    hash::hash_types::HashOut,
    iop::{
        challenger::Challenger, generator::generate_partial_witness, target::Target,
        witness::Witness,
    },
    plonk::vars::EvaluationVars,
};
use rand::{
    SeedableRng,
    rngs::{ChaCha20Rng, SysRng},
};
use rayon::prelude::*;
use sha2::{Digest, Sha384};
use std::{array::from_fn, time::Instant};
use zeroize::{Zeroize, Zeroizing};
type E = QuadraticExtension<F>;
type Fs = Challenger<F, H>;
const N: usize = 1 << R;
const R: usize = 15;
const D: usize = 8;
const W: usize = 53;
const K: usize = 11;
const P: usize = 155;
const MASKS: usize = D * R + W;
const RAW: usize = 48 + MASKS * 16;
const LIMIT: usize = 41;
const _: () = assert!(RAW == 2816);

fn root(p: &mut [usize], mut x: usize) -> usize {
    while p[x] != x {
        p[x] = p[p[x]];
        x = p[x];
    }
    x
}
fn unite(p: &mut [usize], x: usize, y: usize) {
    let a = root(p, x);
    let b = root(p, y);
    p[a.max(b)] = a.min(b)
}
// Tagged indices into disjoint private, constant and public tables.
const FIX: u32 = 1 << 31;
const PUB: u32 = 1 << 30;
#[derive(Clone, Copy)]
struct Row {
    src: [u32; W],
    k: usize,
    c: [F; 2],
}
pub(super) struct Plan {
    kinds: Vec<GateRef<F, 2>>,
    rows: Vec<Row>,
    fixed: Vec<F>,
    public: Vec<Target>,
    aliases: Vec<(usize, u32)>,
    private: Vec<Target>,
}
impl Plan {
    pub(super) fn compile(b: &B) -> Result<Self> {
        let v = b.formal_export_view();
        ensure!(
            v.lookups.iter().all(|l| l.is_empty())
                && v.gate_instances.len() < N
                && v.public_inputs.len() == P,
            "unexpected monetary geometry"
        );
        let mut p: Vec<_> = (0..N * W + v.num_virtual_targets).collect();
        ensure!(p.len() < PUB as usize);
        let index = |t: Target| t.index(W, N);
        let mut incident = vec![false; p.len()];
        for edge in v.copy_constraints {
            incident[index(edge.pair.0)] = true;
            incident[index(edge.pair.1)] = true;
            unite(&mut p, index(edge.pair.0), index(edge.pair.1));
        }
        let mut classes = vec![None; p.len()];
        let mut fixed = vec![F::ZERO];
        let mut constants: Vec<_> = v.constant_targets.iter().collect();
        constants.sort_unstable_by_key(|(t, _)| index(**t));
        for (&t, &c) in constants {
            let slot = &mut classes[root(&mut p, index(t))];
            if let Some(id) = *slot {
                ensure!(fixed[(id ^ FIX) as usize] == c, "inconsistent constant");
            } else {
                *slot = Some(FIX | fixed.len() as u32);
                fixed.push(c);
            }
        }
        let mut aliases = Vec::new();
        for (j, &t) in v.public_inputs.iter().enumerate() {
            let slot = &mut classes[root(&mut p, index(t))];
            if let Some(id) = *slot {
                aliases.push((j, id));
            } else {
                *slot = Some(PUB | j as u32);
            }
        }
        let mut private = Vec::new();
        let mut kinds = Vec::new();
        let mut rows = Vec::new();
        for (i, inst) in v.gate_instances.iter().enumerate() {
            let g = &inst.gate_ref.0;
            let k = match kinds.iter().position(|e| e == &inst.gate_ref) {
                Some(k) => k,
                None => {
                    // The builder contains no gate reading a public-input
                    // hash. Public classes are substituted directly below.
                    let name = g.id();
                    ensure!(
                        [
                            "WalletPoseidon2Thirds53(",
                            "ArithmeticGate {",
                            "ArithmeticExtensionGate {",
                            "MulExtensionGate {",
                            "CosetInterpolationGate {",
                            "ExponentiationGate {",
                            "ReducingExtensionGate {",
                            "RandomAccessGate {",
                            "BaseSumGate {"
                        ]
                        .iter()
                        .any(|s| name.starts_with(s)),
                        "unsupported monetary gate"
                    );
                    ensure!(
                        g.num_constraints() <= LIMIT
                            && g.degree() < D
                            && g.num_wires() <= W
                            && g.num_constants() <= 2
                    );
                    kinds.push(inst.gate_ref.clone());
                    kinds.len() - 1
                }
            };
            let mut row = Row {
                src: [FIX; W],
                k,
                c: [F::ZERO; 2],
            };
            ensure!(inst.constants.len() >= g.num_constants());
            row.c[..g.num_constants()].copy_from_slice(&inst.constants[..g.num_constants()]);
            // A pre-build RandomAccess gate reserves two scratch positions
            // for constants allocated later by build(). These positions
            // are unconnected in this builder. Evaluate each at its pre-build
            // constant, with its equality still enforced. Already-used
            // classes are never overwritten. The original constant targets
            // were substituted above, including those later materialized.
            for (c, j) in g.extra_constant_wires() {
                ensure!(c < g.num_constants() && j < g.num_wires());
                let pos = index(Target::wire(i, j));
                ensure!(
                    !incident[pos] && classes[pos].is_none(),
                    "reserved constant is connected"
                );
                classes[pos] = Some(FIX | fixed.len() as u32);
                fixed.push(row.c[c]);
            }
            for (j, source) in row.src[..g.num_wires()].iter_mut().enumerate() {
                let t = Target::wire(i, j);
                *source = *classes[root(&mut p, index(t))].get_or_insert_with(|| {
                    let q = private.len() as u32;
                    private.push(t);
                    q
                });
            }
            rows.push(row);
        }
        ensure!(kinds.len() == K);
        // Group equal selectors. Permutation changes only the public row order.
        rows.sort_by_key(|row| row.k);
        Ok(Self {
            kinds,
            rows,
            private,
            fixed,
            aliases,
            public: v.public_inputs.to_vec(),
        })
    }
    fn known(&self, id: u32, public: &[F]) -> F {
        if id & FIX != 0 {
            self.fixed[(id ^ FIX) as usize]
        } else {
            public[(id ^ PUB) as usize]
        }
    }
    fn validate(&self, public: &[F]) -> Result<()> {
        ensure!(
            public.len() == P
                && self
                    .aliases
                    .iter()
                    .all(|&(j, id)| public[j] == self.known(id, public)),
            "public copy constraint"
        );
        Ok(())
    }
}

struct Secret {
    salt: Zeroizing<[u8; 32]>,
    words: Vec<F>,
}
impl Drop for Secret {
    fn drop(&mut self) {
        for w in &mut self.words {
            w.0.zeroize();
        }
    }
}
impl Secret {
    fn new(v: impl ExactSizeIterator<Item = F>) -> Result<Self> {
        let mut secret = Self {
            salt: Zeroizing::new([0; 32]),
            words: Vec::with_capacity(v.len() + 2 * MASKS),
        };
        getrandom::fill(&mut *secret.salt).map_err(|_| anyhow::anyhow!("salt entropy"))?;
        let mut rng =
            ChaCha20Rng::try_from_rng(&mut SysRng).map_err(|_| anyhow::anyhow!("mask entropy"))?;
        secret.words.extend(v);
        for _ in 0..MASKS {
            secret.words.extend(E::sample(&mut rng).0);
        }
        Ok(secret)
    }
    fn mask(&self, i: usize) -> E {
        let j = self.words.len() - 2 * MASKS + 2 * i;
        QuadraticExtension([self.words[j], self.words[j + 1]])
    }
    fn digest(&self) -> [F; 8] {
        let mut h = Sha384::new();
        h.update(b"KP/ALL-GATES/PRIVATE/1");
        h.update(*self.salt);
        h.update((self.words.len() as u64).to_le_bytes());
        for x in &self.words {
            h.update(x.to_canonical_u64().to_le_bytes());
        }
        let bytes = h.finalize();
        from_fn(|i| {
            let mut b = [0; 8];
            b[..6].copy_from_slice(&bytes[i * 6..i * 6 + 6]);
            F::from_canonical_u64(u64::from_le_bytes(b))
        })
    }
}

#[derive(Clone)]
struct Tape {
    digest: [F; 8],
    rounds: [[E; D]; R],
    wires: [E; W],
}
fn draw<const M: usize>(fs: &mut Fs) -> Result<[E; M]> {
    let out = from_fn(|_| fs.get_extension_challenge::<2>());
    ensure!(
        out.iter().all(|&x| x != E::ZERO && x != E::ONE),
        "excluded whole-circuit challenge"
    );
    Ok(out)
}
fn start(p: &[F], digest: &[F; 8]) -> Result<(Fs, E, [E; R])> {
    ensure!(p.len() == P && digest.iter().all(|x| x.to_canonical_u64() < (1 << 48)));
    let mut fs = Fs::new();
    fs.observe_elements(&(*b"KP/ALL-GATES/MASKED/1").map(F::from_canonical_u8));
    fs.observe_elements(p);
    fs.observe_elements(digest);
    let [t] = draw(&mut fs)?;
    let beta = draw(&mut fs)?;
    Ok((fs, t, beta))
}
fn challenge(fs: &mut Fs, m: &[E; D]) -> Result<E> {
    fs.observe_extension_elements::<2>(m);
    let [r] = draw(fs)?;
    Ok(r)
}
fn chi(point: &[E]) -> Vec<E> {
    let mut w = vec![E::ZERO; 1 << point.len()];
    w[0] = E::ONE;
    for (j, &x) in point.iter().enumerate() {
        for i in 0..1 << j {
            let a = w[i] * x;
            w[i] -= a;
            w[i + (1 << j)] = a;
        }
    }
    w
}
fn basis(r: E, beta: E) -> [E; D] {
    let mut p = E::ONE;
    from_fn(|_| {
        p *= r;
        p - beta
    })
}
fn dot<const M: usize>(a: &[E; M], b: &[E; M]) -> E {
    a.iter().zip(b).map(|(&x, &y)| x * y).sum()
}
#[derive(Clone, Copy)]
struct Cell {
    w: [E; W],
    c: [E; 2],
    s: [E; K],
}
impl Cell {
    const EMPTY: Self = Self {
        w: [E::ZERO; W],
        c: [E::ZERO; 2],
        s: [E::ZERO; K],
    };
    fn line(&self, b: &Self, x: E) -> Self {
        let f = |a: E, b: E| a + x * (b - a);
        Self {
            w: from_fn(|i| f(self.w[i], b.w[i])),
            c: from_fn(|i| f(self.c[i], b.c[i])),
            s: from_fn(|i| f(self.s[i], b.s[i])),
        }
    }
    fn eval(&self, g: &GateRef<F, 2>) -> Vec<E> {
        g.0.eval_unfiltered(EvaluationVars {
            local_constants: &self.c,
            local_wires: &self.w,
            public_inputs_hash: &HashOut::ZERO,
        })
    }
    fn residual(&self, plan: &Plan, t: E) -> E {
        let mut acc = E::ZERO;
        for (&s, g) in self.s.iter().zip(&plan.kinds) {
            if s != E::ZERO {
                acc += s * self
                    .eval(g)
                    .into_iter()
                    .rev()
                    .fold(E::ZERO, |a, b| a * t + b);
            }
        }
        acc
    }
}
impl Drop for Table {
    fn drop(&mut self) {
        for cell in &mut self.0 {
            for x in &mut cell.w {
                for y in &mut x.0 {
                    y.0.zeroize()
                }
            }
        }
    }
}
struct Table(Vec<Cell>);
impl Plan {
    fn table(&self, p: &[F], v: &Secret) -> Result<Table> {
        self.validate(p)?;
        ensure!(v.words.len() == self.private.len() + 2 * MASKS);
        let mut table = Table(vec![Cell::EMPTY; N]);
        for (cell, row) in table.0.iter_mut().zip(&self.rows) {
            cell.c = row.c.map(E::from);
            cell.s[row.k] = E::ONE;
            cell.w = row.src.map(|id| {
                E::from(if id < PUB {
                    v.words[id as usize]
                } else {
                    self.known(id, p)
                })
            });
            let g = &self.kinds[row.k];
            let residuals = cell.eval(g);
            ensure!(
                residuals.len() == g.0.num_constraints() && residuals.iter().all(|&x| x == E::ZERO),
                "monetary row constraint failed for gate family {}",
                g.0.id()
            );
        }
        table.0[N - 1].w = from_fn(|j| v.mask(R * D + j));
        Ok(table)
    }
}
// Newton differences at consecutive integers, returned in the power basis.
fn coefficients(mut samples: [E; D + 1]) -> [E; D + 1] {
    let mut out = [E::ZERO; D + 1];
    let mut binomial = [E::ZERO; D + 1];
    binomial[0] = E::ONE;
    for i in 0..=D {
        for j in 0..=i {
            out[j] += samples[0] * binomial[j];
        }
        if i == D {
            break;
        }
        for j in 0..D - i {
            samples[j] = samples[j + 1] - samples[j];
        }
        let x = E::from_canonical_usize(i);
        let scale = (x + E::ONE).inverse();
        for j in (1..=i + 1).rev() {
            binomial[j] = (binomial[j - 1] - x * binomial[j]) * scale;
        }
        binomial[0] *= -x * scale;
    }
    out
}
fn round(plan: &Plan, table: &[Cell], t: E, suffix: &[E]) -> Result<[E; D + 1]> {
    let w = chi(suffix);
    ensure!(w.len() * 2 == table.len());
    let samples = table
        .par_chunks_exact(2)
        .zip(w.into_par_iter())
        .map(|(pair, a)| {
            let values: [E; D + 2] = from_fn(|j| {
                let cell = match j {
                    0 => pair[0],
                    1 => pair[1],
                    _ => pair[0].line(&pair[1], E::from_canonical_usize(j)),
                };
                a * cell.residual(plan, t)
            });
            values
        })
        .reduce(|| [E::ZERO; D + 2], |a, b| from_fn(|i| a[i] + b[i]));
    let c = coefficients(from_fn(|i| samples[i]));
    ensure!(
        c.iter()
            .rev()
            .fold(E::ZERO, |x, &y| x * E::from_canonical_usize(D + 1) + y)
            == samples[D + 1],
        "row polynomial degree check"
    );
    Ok(c)
}
impl Plan {
    fn prove(&self, p: &[F], v: &Secret) -> Result<Tape> {
        let mut table = self.table(p, v)?;
        let digest = v.digest();
        let (mut fs, t, beta) = start(p, &digest)?;
        let mut rounds = [[E::ZERO; D]; R];
        let (mut carry, mut y) = (E::ZERO, E::ZERO);
        for i in 0..R {
            let len = N >> i;
            let q = round(self, &table.0[..len], t, &beta[i + 1..])?;
            ensure!(
                q[0] + beta[i] * q[1..].iter().copied().sum::<E>() + carry == y,
                "weighted endpoint identity"
            );
            // Each mask has zero beta-weighted endpoint average. Previous
            // rounds contribute a constant polynomial on this suffix.
            let masks: [E; D] = from_fn(|j| v.mask(i * D + j));
            rounds[i] = from_fn(|j| q[j + 1] + masks[j]);
            let r = challenge(&mut fs, &rounds[i])?;
            let z = basis(r, beta[i]);
            y += dot(&rounds[i], &z);
            carry += dot(&masks, &z);
            for k in 0..len / 2 {
                table.0[k] = table.0[2 * k].line(&table.0[2 * k + 1], r);
            }
        }
        ensure!(
            table.0[0].residual(self, t) + carry == y,
            "whole-circuit terminal identity"
        );
        Ok(Tape {
            digest,
            rounds,
            wires: table.0[0].w,
        })
    }
    // Pure public transformation. A query is an obligation, never acceptance.
    fn query(&self, p: &[F], tape: &Tape) -> Result<Query> {
        self.validate(p)?;
        let (mut fs, t, beta) = start(p, &tape.digest)?;
        let mut r = [E::ZERO; R];
        let mut y = E::ZERO;
        let omega = QuadraticExtension([F::ZERO, F::ONE]);
        let mut weights = vec![E::ZERO; self.private.len()];
        weights.reserve_exact(2 * MASKS);
        for (i, m) in tape.rounds.iter().enumerate() {
            r[i] = challenge(&mut fs, m)?;
            let z = basis(r[i], beta[i]);
            y += dot(m, &z);
            for x in z {
                weights.extend([x, x * omega]);
            }
        }
        fs.observe_extension_elements::<2>(&tape.wires);
        let gamma: [E; W] = draw(&mut fs)?;
        let w = chi(&r);
        let mut cell = Cell {
            w: tape.wires,
            ..Cell::EMPTY
        };
        let mut known = E::ZERO;
        for (row, &a) in self.rows.iter().zip(&w) {
            cell.s[row.k] += a;
            for (c, &f) in cell.c.iter_mut().zip(&row.c) {
                *c += a * E::from(f);
            }
            for (&id, &g) in row.src.iter().zip(&gamma) {
                let c = a * g;
                if id < PUB {
                    weights[id as usize] += c;
                } else if id != FIX {
                    known += c * E::from(self.known(id, p));
                }
            }
        }
        for g in gamma {
            let x = w[N - 1] * g;
            weights.extend([x, x * omega]);
        }
        Ok(Query {
            weights,
            target: y - cell.residual(self, t) + dot(&gamma, &tape.wires) - known,
        })
    }
    pub(super) fn audit(&self, data: &Data, pw: &PartialWitness<F>) -> Result<Vec<F>> {
        let start = Instant::now();
        ensure!(
            data.prover_only.public_inputs == self.public
                && data.common.degree() == N
                && data.common.config.num_wires == W
        );
        let witness =
            generate_partial_witness::<F, Config, 2>(pw.clone(), &data.prover_only, &data.common)?;
        let public: Vec<_> = self.public.iter().map(|&t| witness.get_target(t)).collect();
        // The backend zero-fills unused slots. Every residual and public
        // equality is checked again on these concrete values.
        let secret = Secret::new(
            self.private
                .iter()
                .map(|&t| witness.try_get_target(t).unwrap_or(F::ZERO)),
        )?;
        drop(witness);
        let assigned = start.elapsed().as_micros();
        let tape = self.prove(&public, &secret)?;
        let proved = start.elapsed().as_micros();
        let q = self.query(&public, &tape)?;
        let read = start.elapsed().as_micros();
        q.check_private(&tape, &secret)?;
        #[cfg(test)]
        {
            // Exercise the full public adjoint on each genuine transition.
            let reject = |other: &Tape| self.query(&public, other)?.check_private(other, &secret);
            let mut bad = tape.clone();
            bad.wires[W - 1] += E::ONE;
            ensure!(reject(&bad).is_err(), "altered masked wire");
            bad = tape.clone();
            bad.rounds[R - 1][D - 1] += E::ONE;
            ensure!(reject(&bad).is_err(), "altered masked round");
            bad = tape.clone();
            bad.digest[0] = F::from_canonical_u64(bad.digest[0].to_canonical_u64() ^ 1);
            ensure!(reject(&bad).is_err(), "altered private seal");
            let mut changed = public.clone();
            changed[P - 1] += F::ONE;
            ensure!(
                self.query(&changed, &tape)
                    .and_then(|q| q.check_private(&tape, &secret))
                    .is_err(),
                "altered key"
            );
        }
        eprintln!(
            "whole_money=ok rows={} kinds={} aliases={} private_words={} rounds={R} degree={D} wires={W} masks={MASKS} raw_bytes={RAW} public_authentication_pending=true witness_us={assigned} prove_us={} reduce_us={} total_us={}",
            self.rows.len(),
            self.kinds.len(),
            self.aliases.len(),
            q.weights.len(),
            proved - assigned,
            read - proved,
            start.elapsed().as_micros()
        );
        Ok(public)
    }
}
struct Query {
    weights: Vec<E>,
    target: E,
}
impl Query {
    fn check_private(&self, tape: &Tape, v: &Secret) -> Result<()> {
        ensure!(
            self.weights.len() == v.words.len() && tape.digest == v.digest(),
            "whole vector mismatch"
        );
        let read: E = self
            .weights
            .iter()
            .zip(&v.words)
            .map(|(&a, &x)| a * E::from(x))
            .sum();
        ensure!(read == self.target, "unauthenticated whole-circuit read");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn endpoint_masks_and_degree_eight_coefficients() {
        let om = QuadraticExtension([F::ZERO, F::ONE]);
        let beta = om + E::TWO;
        let c: [E; D + 1] = from_fn(|i| E::from_canonical_usize(i + 3) * om + E::ONE);
        let val = |x: E| c.iter().rev().fold(E::ZERO, |a, &b| a * x + b);
        assert_eq!(
            coefficients(from_fn(|i| val(E::from_canonical_usize(i)))),
            c
        );
        let r = beta * beta;
        let m = from_fn(|j| c[j + 1]);
        assert_eq!(
            val(r),
            val(E::ZERO) * (E::ONE - beta) + beta * val(E::ONE) + dot(&basis(r, beta), &m)
        );
        let w = chi(&[r, beta, om]);
        assert_eq!(w.iter().copied().sum::<E>(), E::ONE);
        assert_eq!(w[5], r * (E::ONE - beta) * om);
        assert_eq!(w[7], r * beta * om);
    }
    #[test]
    fn connected_classes_and_public_aliases() -> Result<()> {
        let mut p: Vec<_> = (0..7).collect();
        for (x, y) in [(5, 6), (3, 2), (3, 6), (1, 2)] {
            unite(&mut p, x, y);
        }
        assert_eq!(root(&mut p, 5), 1);
        assert_eq!(root(&mut p, 4), 4);
        let plan = Plan {
            kinds: vec![],
            rows: vec![],
            fixed: vec![F::ZERO, F::TWO],
            aliases: vec![(1, PUB), (2, FIX | 1)],
            public: vec![],
            private: vec![],
        };
        let mut public = [F::TWO; P];
        plan.validate(&public)?;
        for j in 0..=2 {
            public[j] = F::ONE;
            assert!(plan.validate(&public).is_err());
            public[j] = F::TWO;
        }
        assert!(plan.validate(&public[..P - 1]).is_err());
        Ok(())
    }
    #[test]
    fn fixed_width_and_challenge_order() -> Result<()> {
        let v = Secret::new([F::TWO].into_iter())?;
        assert_eq!(v.words.len(), 2 * MASKS + 1);
        let p = [F::ZERO; P];
        let digest = v.digest();
        let mut bad = digest;
        bad[0] = F::from_canonical_u64(1 << 48);
        assert!(start(&p, &bad).is_err());
        let (mut a, _, _) = start(&p, &digest)?;
        let (mut b, _, _) = start(&p, &digest)?;
        let mut m = [E::TWO; D];
        let x = challenge(&mut a, &m)?;
        m[D - 1] += E::ONE;
        assert_ne!(x, challenge(&mut b, &m)?);
        Ok(())
    }
}
