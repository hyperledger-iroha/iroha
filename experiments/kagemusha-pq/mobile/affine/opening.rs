//! Two-point opening of one transposed linear functional. Every source keeps
//! its own independent degree coefficient, sampled after the remainders.
//! TODO: establish adaptive hiding, proximity and recursive knowledge soundness.
use super::*;
use linear::{Coins, Functional, LOCAL, SENT};
use plonky2::plonk::vanishing_poly::evaluate_gate_constraints;

pub(super) struct Reduction {
    pub targets: [E; 10],
    pub source: [[E; 4]; 40],
    pub residues: [[E; 4]; 2],
    pub random: Vec<E>,
}

fn evaluate(p: &[F], point: E) -> [E; 4] {
    let mut v = [E::ZERO; 4];
    for block in p.chunks_exact(4).rev() {
        for (dst, &x) in v.iter_mut().zip(block) {
            *dst = *dst * point + E::from(x);
        }
    }
    v
}
fn raw_claims(polys: &[&[F]], k: Coins<E>) -> [E; CLAIMS] {
    assert_eq!(polys.len(), GROUPS);
    let mut raw = [E::ZERO; CLAIMS];
    let values: Vec<_> = polys.par_iter().map(|p| evaluate(p, k.z)).collect();
    for (i, values) in values
        .into_iter()
        .chain([evaluate(polys[Z], k.next)])
        .enumerate()
    {
        let next = i == GROUPS;
        for (lane, y) in lanes(if next { Z } else { i }).into_iter().zip(values) {
            if let Some(j) = slot(lane, next) {
                raw[j] = y;
            } else {
                assert_eq!(y, E::ZERO);
            }
        }
    }
    raw
}

fn validate(k: Coins<E>) -> Result<()> {
    ensure!(
        !k.z.0.contains(&F::ZERO) && k.next != QuadraticExtension([k.z.0[0], -k.z.0[1]]),
        "singular evaluation point"
    );
    Ok(())
}

fn gates(common: &Common, y: &[E], pi: &Digest) -> Vec<E> {
    evaluate_gate_constraints(
        common,
        EvaluationVars {
            local_constants: &y[..7],
            local_wires: &y[47..100],
            public_inputs_hash: pi,
        },
    )
}
fn finish(c: &mut Fs, functional: Functional<E>, sent: &[E]) -> Result<Reduction> {
    ensure!(sent.len() == linear::OPEN);
    c.observe_extension_elements::<2>(&sent[SENT..]);
    let random = c.get_n_extension_challenges::<2>(GROUPS + 1);
    let [a, b] = [random[40].0, random[41].0];
    ensure!(
        random.iter().all(|&r| r != E::ZERO) && a[0] * b[1] != a[1] * b[0],
        "singular degree guard"
    );
    Ok(Reduction {
        targets: functional.targets,
        source: functional.transpose(E::ZERO),
        residues: [
            [sent[106], sent[107], sent[108], functional.rhs],
            [sent[109], sent[100], sent[101], E::ZERO],
        ],
        random,
    })
}
pub(super) fn bind(
    c: &mut Fs,
    common: &Common,
    k: Coins<E>,
    pi: &Digest,
    sent: &[E],
) -> Result<Reduction> {
    ensure!(sent.len() == linear::OPEN);
    validate(k)?;
    let basis = linear::basis(c, k, sent)?;
    let f = basis.functional(c, common, k, &sent[..SENT], &gates(common, sent, pi))?;
    finish(c, f, sent)
}

/// In-place long division by X^4-z. This includes terms up to X^(D+2).
fn divide(mut p: Vec<E>, z: E) -> ([E; 4], Vec<E>) {
    for i in (4..p.len()).rev() {
        let v = p[i];
        p[i - 4] += v * z;
    }
    let residue = p[..4].try_into().expect("degree");
    p.copy_within(4.., 0);
    p.truncate(p.len() - 4);
    (residue, p)
}

pub(super) fn quotients(
    polys: &[&[F]],
    k: Coins<E>,
    source: &[[E; 4]; 40],
) -> ([[E; 4]; 2], Vec<E>, Vec<E>) {
    // Independent blocks avoid parallel reductions and retain three words
    // of input overlap. Each output coefficient is written exactly once.
    let mut aggregate = vec![E::ZERO; D + 3];
    aggregate
        .par_chunks_mut(2048)
        .enumerate()
        .for_each(|(i, out)| {
            let start = 2048 * i;
            for (p, w) in polys.iter().zip(source) {
                for (j, &r) in w.iter().enumerate() {
                    if r == E::ZERO {
                        continue;
                    }
                    let lo = j.saturating_sub(start);
                    let hi = out.len().min(D + j - start);
                    if lo >= hi {
                        continue;
                    }
                    for (dst, &v) in out[lo..hi]
                        .iter_mut()
                        .zip(&p[start + lo - j..start + hi - j])
                    {
                        dst.0[0] += r.0[0] * v;
                        dst.0[1] += r.0[1] * v;
                    }
                }
            }
        });
    let (here, q) = divide(aggregate, k.z);
    let (there, s) = divide(polys[Z].iter().copied().map(E::from).collect(), k.next);
    ([here, there], q, s)
}

pub(super) fn protect(polys: &[&[F]], mut q: Vec<E>, s: &[E], random: &[E]) -> Vec<E> {
    assert_eq!((q.len(), s.len(), random.len()), (D - 1, D - 4, GROUPS + 1));
    q.push(E::ZERO);
    for (d, &x) in q.iter_mut().zip(s) {
        *d += random[GROUPS] * x;
    }
    q.par_chunks_mut(2048).enumerate().for_each(|(i, out)| {
        for (p, w) in polys.iter().zip(random) {
            for (d, &v) in out.iter_mut().zip(&p[2048 * i..]) {
                d.0[0] += w.0[0] * v;
                d.0[1] += w.0[1] * v;
            }
        }
    });
    q
}

/// The prover also evaluates the original unfused equations as an independent
/// arithmetic cross-check. The verifier receives no inputs from this reference.
pub(super) fn prove(
    c: &mut Fs,
    common: &Common,
    k: Coins<E>,
    pi: &Digest,
    tables: [&Panel; 4],
) -> Result<(Vec<E>, Vec<E>)> {
    validate(k)?;
    let polys: Vec<&[F]> = tables
        .into_iter()
        .flat_map(|t| t.polynomials.iter().map(Vec::as_slice))
        .collect();
    let raw = raw_claims(&polys, k);
    let vars = EvaluationVars {
        local_constants: &raw[..7],
        local_wires: &raw[47..100],
        public_inputs_hash: pi,
    };
    let base = |x: E| x.0[0];
    let vanishing = eval_vanishing_poly(
        common,
        k.z,
        vars,
        &raw[100..102],
        &raw[126..128],
        &[],
        &[],
        &raw[102..110],
        &raw[7..47],
        &k.beta.map(base),
        &k.gamma.map(base),
        &k.alpha.map(base),
        &[],
    );
    ensure!(vanishing.len() == 2);
    for (i, chunk) in raw[110..126].chunks_exact(8).enumerate() {
        let q = chunk.iter().rev().fold(E::ZERO, |a, &x| a * k.zn + x);
        ensure!(
            vanishing[i] == (k.zn - E::ONE) * q,
            "reference PLONK quotient"
        );
    }
    let mut y = raw[..100].to_vec();
    y.extend_from_slice(&raw[126..128]);
    let basis = linear::basis(c, k, &y)?;
    let targets = basis.project(&raw);
    y.extend([1, 2, 6, 7].map(|i| targets[i]));
    let f = basis.functional(c, common, k, &y, &gates(common, &raw, pi))?;
    ensure!(f.targets == targets, "reference tensor claims");
    let direct: E = f
        .weights
        .iter()
        .zip(&raw[..LOCAL])
        .map(|(&u, &v)| u * v)
        .sum();
    ensure!(direct == f.rhs, "PLONK linearization");
    let (residues, q, s) = quotients(&polys, k, &f.transpose(E::ZERO));
    y.extend_from_slice(&residues[0][..3]);
    y.push(raw[164]);
    let v = finish(c, f, &y)?;
    ensure!(v.residues == residues, "transposed polynomial remainders");
    eprintln!(
        "affine_check=ok tensor=10 plonk=2 raw={} sent={} degrees=42",
        CLAIMS,
        y.len()
    );
    Ok((y, protect(&polys, q, &s, &v.random)))
}

impl Reduction {
    pub fn value(&self, k: Coins<E>, x: E, row: &[F]) -> E {
        let eval = |p: &[E; 4]| p.iter().rev().fold(E::ZERO, |v, &c| v * x + c);
        let a: E = self
            .source
            .iter()
            .zip(row)
            .map(|(p, &y)| eval(p) * E::from(y))
            .sum();
        let b = E::from(row[Z]);
        let random: E = row
            .iter()
            .zip(&self.random)
            .map(|(&v, &r)| E::from(v) * r)
            .sum();
        let t = x.exp_power_of_2(2);
        random
            + (a - eval(&self.residues[0])) / (t - k.z)
            + self.random[GROUPS] * (b - eval(&self.residues[1])) / (t - k.next)
    }
}
