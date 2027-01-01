//! Test-only accumulation of the public wiring relation of the next step.
//! Neither the routing polynomial nor its two sets of evaluation coordinates
//! authenticate the separate, secret source and masked product vectors.
//! TODO: require a reviewed hiding opening for both tensor evaluations.
use super::super::draw as sample;
use super::*;
use crate::relation::{Inputs, WIDTH};
use plonky2::field::polynomial::{PolynomialCoeffs, PolynomialValues};
#[path = "address.rs"]
mod address;
#[path = "contract.rs"]
mod contract;
#[path = "layout.rs"]
mod layout;
#[path = "sha_gates.rs"]
mod sha_gates;
#[path = "source.rs"]
mod source;
// Test-only prover. Keep all 53 wire polynomials, 22 queries, rate,
// blinding policy and grinding. Route 49 wires for the byte-wide sigma
// gate. Four octary folds leave eight final coefficients at 2^15 rows.
fn route_builder() -> B {
    let mut cfg = crate::suite::config();
    cfg.num_routed_wires = 49;
    cfg.fri_config.reduction_strategy = plonky2::fri::FriReductionStrategy::ConstantArityBits(3, 3);
    let mut b = B::new(cfg);
    b.set_domain_separator(
        b"KP/ROUTE/SCOPE/1/ZK-22-6-1-CAP0-R49-W53-FRI3333"
            .iter()
            .copied()
            .map(F::from_canonical_u8)
            .collect(),
    );
    b
}
type Routed = Capture<gap::narrow::Frame>;

const SIZES: [usize; 6] = [128, 128, 128, 256, 64, 64];
const SOURCE: usize = 983_704;
const PRIVATE: usize = SOURCE - 2 * MASKS;
const SIZE: usize = 1 << 20;
const BASE: usize = SIZE - 512;
const TAG: &[u8] = b"KP/ROUTE/PAIR-SCOPE/1";
// End the common prefix on a full sponge rate. Both independent
// suffixes start at the same compacted state.
const _: () = assert!(
    (TAG.len() + P + 2 * (P + 28 + 1 + 8 + 2 * (MASKS + 39) + gap::narrow::REGISTERS + 108))
        .is_multiple_of(8)
);
const MSG: usize = 1_524;
const _: () = assert!(W < 63 && P + 29 < 192 && 192 + K + 2 <= 256);
type Carry = [E; 7];

#[derive(PartialEq, Eq)]
struct Edge {
    row_wire: usize,
    address: usize,
    value: F,
}
struct Routing(Vec<Edge>);

// A sparse 41-bit tensor of PUBLIC copy-class assignments. The address
// digit also indexes one constant channel, public inputs, 11 selectors
// and 2 gate constants in an otherwise unused subcube.
impl Routing {
    fn compile(plan: &Plan) -> Result<Self> {
        let map = point::source_map()?;
        ensure!(map[BASE..BASE + 256].iter().all(|&x| x == SOURCE));
        let mut inverse = vec![SIZE; PRIVATE];
        for (a, id) in map.into_iter().enumerate() {
            if id < PRIVATE {
                ensure!(inverse[id] == SIZE && a != 0);
                inverse[id] = a;
            }
        }
        ensure!(inverse.iter().all(|&a| a < SIZE));
        let mut edges = Vec::new();
        for (i, row) in plan.rows.iter().enumerate() {
            let mut push = |j: usize, address: usize, value: F| {
                if value != F::ZERO {
                    edges.push(Edge {
                        row_wire: i * 64 + j,
                        address,
                        value,
                    });
                }
            };
            for (j, &id) in row.src.iter().enumerate() {
                if (PUB..FIX).contains(&id) {
                    push(j, BASE + 1 + (id ^ PUB) as usize, F::ONE);
                } else if id < FIX {
                    push(j, inverse[id as usize], F::ONE);
                } else {
                    push(j, BASE, plan.known(id, &[]));
                }
            }
            push(63, BASE + 192 + row.k, F::ONE);
            for (j, c) in row.c.into_iter().enumerate() {
                push(63, BASE + 192 + K + j, c);
            }
        }
        Ok(Self(edges))
    }
    // The external verifier receives just six coordinates per batch, re-evaluates
    // the fixed graph and restores the seventh word before hashing the tape.
    fn read(&self, t: [E; 6]) -> E {
        let p = from_fn::<_, 6, _>(|j| powers(t[j], SIZES[j]));
        self.0
            .par_iter()
            .map(|e| {
                E::from(e.value)
                    * p[0][e.row_wire % 128]
                    * p[1][e.row_wire / 128 % 128]
                    * p[2][e.row_wire / 16384]
                    * p[3][e.address % 256]
                    * p[4][e.address / 256 % 64]
                    * p[5][e.address / 16384]
            })
            .sum()
    }
}

fn powers(x: E, n: usize) -> Vec<E> {
    let mut p = vec![E::ONE; n];
    for i in 1..n {
        p[i] = p[i - 1] * x;
    }
    p
}
fn channel(a: usize) -> (usize, usize, usize) {
    let depth = (a.max(4).ilog2() - 1) as usize;
    (2 * (depth - 1) + (a >> depth), depth, a % (1 << depth))
}
struct Read<'a> {
    capture: Option<&'a Routed>,
    incoming: [Carry; 2],
    prefix: [F; P],
    roots: [E; 38],
    fixed: [E; K + 3],
    r: [E; R],
    beta: [E; R],
    gamma: [E; W],
    point: point::Claim,
}
impl<'a> Read<'a> {
    fn new(g: &Plan, capture: Option<&'a Routed>, child: &[F]) -> Result<Self> {
        // Absent parents have no proof or carry. They contribute only
        // the identity D(0)=0, fixed by the empty address at 0.
        let mut s = Self {
            capture,
            incoming: [[E::ZERO; 7]; 2],
            prefix: [F::ZERO; P],
            roots: [E::ZERO; 38],
            fixed: [E::ZERO; K + 3],
            r: [E::ZERO; R],
            beta: [E::ZERO; R],
            gamma: [E::ZERO; W],
            point: point::Claim {
                weights: [E::ONE; 2],
                point: [E::ZERO; 20],
                value: E::ZERO,
            },
        };
        s.prefix[WIDTH..].copy_from_slice(&child[WIDTH..]);
        let Some(c) = capture else { return Ok(s) };
        ensure!(c.public.len() == P + 28 && c.public[WIDTH..P] == child[WIDTH..]);
        s.prefix.copy_from_slice(&c.public[..P]);
        s.incoming = from_fn(|k| {
            from_fn(|i| {
                let j = P + 14 * k + 2 * i;
                QuadraticExtension([c.public[j], c.public[j + 1]])
            })
        });
        ensure!(
            s.incoming
                .iter()
                .all(|r| r[..6].iter().all(|&x| x != E::ZERO && x != E::ONE))
                && s.incoming[0][..6] != s.incoming[1][..6],
            "incoming route domain"
        );
        let q = g.query(&c.public, &c.tape)?;
        ensure!(q.target == c.target && q.weights.len() == SOURCE);
        s.point = point::reduce(&s.prefix, &c.tape, &q, &c.messages)?;
        let (mut fs, _, beta) = start(&c.public, &c.tape.digest)?;
        s.beta = beta;
        for (x, m) in s.r.iter_mut().zip(&c.tape.rounds) {
            *x = challenge(&mut fs, m)?;
        }
        fs.observe_extension_elements::<2>(&c.tape.wires);
        s.gamma = sample(&mut fs)?;
        for (row, x) in g.rows.iter().zip(chi(&s.r)) {
            s.fixed[row.k] += x;
            for (j, &c) in row.c.iter().enumerate() {
                s.fixed[K + j] += x * E::from(c);
            }
            for (&id, &gamma) in row.src.iter().zip(&s.gamma) {
                if id >= PUB && id != FIX {
                    s.fixed[K + 2] += x * gamma * E::from(g.known(id, &c.public));
                }
            }
        }
        let tables: Vec<_> = (0..=18).map(|n| chi(&s.point.point[..n])).collect();
        for (a, id) in point::source_map()?.into_iter().enumerate() {
            if id < SOURCE {
                let (j, h, k) = channel(a);
                s.roots[j] += tables[h][k] * q.weights[id];
            }
        }
        Ok(s)
    }

    fn public(&self) -> Vec<F> {
        self.prefix
            .iter()
            .copied()
            .chain(self.incoming.into_iter().flatten().flat_map(|x| x.0))
            .collect()
    }
    fn transcript(&self) -> Vec<F> {
        let mut v = self.public();
        v.push(F::from_bool(self.capture.is_some()));
        if let Some(c) = self.capture {
            v.extend(c.tape.digest);
            v.extend(
                c.tape
                    .rounds
                    .iter()
                    .flatten()
                    .chain(&c.tape.wires)
                    .chain(&c.messages.0)
                    .flat_map(|x| x.0),
            );
            v.extend(c.gap.registers());
        } else {
            v.extend([F::ZERO; 8 + gap::narrow::REGISTERS + 2 * (MASKS + 39)]);
        }
        v.extend(
            self.point
                .weights
                .iter()
                .chain(&self.roots)
                .chain(&self.fixed)
                .flat_map(|x| x.0),
        );
        v
    }

    fn claim(&self, m: &[E; 54]) -> Result<E> {
        let mut y = self.incoming[0][6] * m[52] + self.incoming[1][6] * m[53];
        let tail = address::native_tail(&self.r, &self.beta, &self.gamma, &self.point.point)?;
        for j in 0..38 {
            y += m[j] * (self.roots[j] - tail[j]);
        }
        y += m[38] * self.fixed[K + 2];
        for i in 0..K + 2 {
            y += m[39 + i] * self.fixed[i];
        }
        Ok(y)
    }
    fn coefficient(&self, m: &[E; 54], t: [E; 6]) -> E {
        contract::native(
            &self.r,
            &self.gamma,
            &self.point.point,
            &self.incoming,
            &self.public(),
            m,
            t,
        )
    }
}
struct Term {
    left: [Vec<E>; 3],
    right: Vec<E>,
}
impl Term {
    fn group(s: &Read<'_>, m: &[E; 54]) -> [Self; 3] {
        let r = chi(&s.r[..1]);
        let low = (0..128)
            .map(|i| {
                r[i >> 6]
                    * match i % 64 {
                        63 => E::ONE,
                        j if j < W => s.gamma[j],
                        _ => E::ZERO,
                    }
            })
            .collect();
        let left = [low, chi(&s.r[1..8]), chi(&s.r[8..])];
        let tables: Vec<_> = (0..=18).map(|n| chi(&s.point.point[..n])).collect();
        let mut right: Vec<_> = (0..SIZE)
            .map(|a| {
                let (j, h, k) = channel(a);
                m[j] * tables[h][k]
            })
            .collect();
        right[BASE..BASE + 256].fill(E::ZERO);
        right[BASE] = m[38];
        for (j, x) in s.public().into_iter().enumerate() {
            right[BASE + 1 + j] = m[38] * E::from(x);
        }
        right[BASE + 192..BASE + 205].copy_from_slice(&m[39..52]);
        let prior = |j: usize| {
            let p = from_fn::<_, 6, _>(|i| powers(s.incoming[j][i], SIZES[i]));
            let right = (0..SIZE)
                .map(|a| m[52 + j] * p[3][a % 256] * p[4][a / 256 % 64] * p[5][a / 16384])
                .collect();
            let [a, b, c, _, _, _] = p;
            Self {
                left: [a, b, c],
                right,
            }
        };
        [Self { left, right }, prior(0), prior(1)]
    }
}
fn start_batch(
    child: &[F],
    slots: &[Read<'_>; 2],
    salt: &[F; 8],
    index: usize,
) -> Result<(Fs, [[E; 54]; 2], E)> {
    let mut fs = Fs::new();
    fs.observe_elements(
        &TAG.iter()
            .copied()
            .map(F::from_canonical_u8)
            .collect::<Vec<_>>(),
    );
    fs.observe_elements(child);
    for s in slots {
        fs.observe_elements(&s.transcript());
    }
    fs.compact();
    fs.observe_element(F::from_canonical_usize(index));
    fs.observe_elements(salt);
    let mut mix = [sample(&mut fs)?, sample(&mut fs)?];
    let mut y = E::ZERO;
    for (s, m) in slots.iter().zip(&mut mix) {
        if s.capture.is_none() {
            m[..52].fill(E::ZERO);
        }
        y += s.claim(m)?;
    }
    Ok((fs, mix, y))
}

// Sum products without cyclic wrap. D coefficients are forward, weight
// coefficients reversed. Summing in Fourier space needs just one inverse.
fn spectrum(a: &[E], v: &[E]) -> Vec<E> {
    let n = a.len();
    assert_eq!(v.len(), n);
    let mut x = a.to_vec();
    let mut y: Vec<_> = v.iter().copied().rev().collect();
    x.resize(2 * n, E::ZERO);
    y.resize(2 * n, E::ZERO);
    let mut l = PolynomialCoeffs::new(x).fft().values;
    let r = PolynomialCoeffs::new(y).fft().values;
    for (x, y) in l.iter_mut().zip(r) {
        *x *= y;
    }
    l
}
fn add(mut a: Vec<E>, b: Vec<E>) -> Vec<E> {
    assert_eq!(a.len(), b.len());
    for (x, y) in a.iter_mut().zip(b) {
        *x += y;
    }
    a
}
fn product(a: &[E], v: &[E], n: usize) -> Vec<E> {
    assert_eq!(a.len(), v.len());
    let freq = a
        .par_chunks_exact(n)
        .zip(v.par_chunks_exact(n))
        .map(|(x, y)| spectrum(x, y))
        .reduce(|| vec![E::ZERO; 2 * n], add);
    PolynomialValues::new(freq).ifft().coeffs
}
fn eval(a: &[E], t: E) -> E {
    a.iter().rev().fold(E::ZERO, |out, &c| out * t + c)
}
fn reversed(v: &[E], t: E) -> E {
    v.iter().fold(E::ZERO, |out, &c| out * t + c)
}
fn send(fs: &mut Fs, y: &mut E, mut poly: Vec<E>, messages: &mut Vec<E>) -> Result<E> {
    ensure!(poly.pop() == Some(E::ZERO));
    let n = poly.len() / 2;
    ensure!(
        poly[n] == *y,
        "wrong middle coefficient in routing round {}",
        messages.len()
    );
    let pos = messages.len();
    messages.extend_from_slice(&poly[..n]);
    messages.extend_from_slice(&poly[n + 1..]);
    fs.observe_extension_elements::<2>(&messages[pos..]);
    let [t] = sample(fs)?;
    *y = eval(&poly, t);
    Ok(t)
}
struct Batch {
    salt: [F; 8],
    messages: Vec<E>,
    carry: Carry,
}
impl Routing {
    fn prove(&self, child: &[F], slots: &[Read<'_>; 2], index: usize) -> Result<Batch> {
        let mut salt = [F::ZERO; 8];
        sample_words(&mut salt)?;
        let (mut fs, mix, mut y) = start_batch(child, slots, &salt, index)?;
        let mut messages = Vec::with_capacity(MSG);
        let terms: Vec<_> = slots
            .iter()
            .zip(&mix)
            .flat_map(|(s, m)| Term::group(s, m))
            .collect();
        // Each left digit varies while earlier digits use the
        // sampled powers and later digits retain their original weights.
        // Iterate sparse edges, never the nominal 2^41 tensor.
        let mut carry = [E::ZERO; 7];
        let mut prefix: [Vec<E>; 3] = from_fn(|_| vec![E::ONE; 128]);
        let mut scales = vec![E::ONE; terms.len()];
        for k in 0..3 {
            let p = terms
                .par_iter()
                .zip(&scales)
                .map(|(v, &scale)| {
                    let mut partial = vec![E::ZERO; 128];
                    let factors: [&[E]; 3] = from_fn(|i| {
                        if i < k {
                            prefix[i].as_slice()
                        } else {
                            v.left[i].as_slice()
                        }
                    });
                    let j = (k + 1) % 3;
                    let l = (k + 2) % 3;
                    for e in &self.0 {
                        let d = [e.row_wire % 128, e.row_wire / 128 % 128, e.row_wire / 16384];
                        partial[d[k]] += E::from(e.value)
                            * v.right[e.address]
                            * factors[j][d[j]]
                            * factors[l][d[l]];
                    }
                    for x in &mut partial {
                        *x *= scale;
                    }
                    product(&partial, &v.left[k], 128)
                })
                .reduce(|| vec![E::ZERO; 256], add);
            carry[k] = send(&mut fs, &mut y, p, &mut messages)?;
            prefix[k] = powers(carry[k], 128);
            for (scale, v) in scales.iter_mut().zip(&terms) {
                *scale *= reversed(&v.left[k], carry[k]);
            }
        }
        let mut data = vec![E::ZERO; SIZE];
        for e in &self.0 {
            data[e.address] += E::from(e.value)
                * prefix[0][e.row_wire % 128]
                * prefix[1][e.row_wire / 128 % 128]
                * prefix[2][e.row_wire / 16384];
        }
        let mut w = vec![E::ZERO; SIZE];
        for (v, scale) in terms.into_iter().zip(scales) {
            for (k, c) in w.iter_mut().zip(v.right) {
                *k += scale * c;
            }
        }
        for k in 3..6 {
            let n = SIZES[k];
            carry[k] = send(&mut fs, &mut y, product(&data, &w, n), &mut messages)?;
            data = data
                .par_chunks_exact(n)
                .map(|d| eval(d, carry[k]))
                .collect();
            w = w
                .par_chunks_exact(n)
                .map(|d| reversed(d, carry[k]))
                .collect();
        }
        ensure!(data.len() == 1 && w.len() == 1 && messages.len() == MSG && y == data[0] * w[0]);
        carry[6] = data[0];
        Ok(Batch {
            salt,
            messages,
            carry,
        })
    }
    fn verify(
        &self,
        child: &[F],
        slots: &[Read<'_>; 2],
        batch: &Batch,
        index: usize,
    ) -> Result<()> {
        ensure!(batch.messages.len() == MSG);
        let (mut fs, mix, mut y) = start_batch(child, slots, &batch.salt, index)?;
        let mut messages = batch.messages.as_slice();
        let mut t = [E::ZERO; 6];
        for (i, n) in SIZES.into_iter().enumerate() {
            let (m, next) = messages.split_at(2 * n - 2);
            messages = next;
            fs.observe_extension_elements::<2>(m);
            [t[i]] = sample(&mut fs)?;
            ensure!(t[i] == batch.carry[i], "route challenge mismatch");
            let (lo, hi) = m.split_at(n - 1);
            y = lo
                .iter()
                .rev()
                .fold(eval(hi, t[i]) * t[i] + y, |v, &x| v * t[i] + x);
        }
        let a = slots[0].coefficient(&mix[0], t) + slots[1].coefficient(&mix[1], t);
        ensure!(
            a != E::ZERO && y == a * batch.carry[6] && self.read(t) == batch.carry[6],
            "terminal routing check"
        );
        Ok(())
    }
}

#[test]
fn convolution_and_middle_omission() -> Result<()> {
    let v: Vec<_> = (0..96)
        .map(|i| QuadraticExtension([F::from_canonical_usize(i + 2), F::ONE]))
        .collect();
    let a: Vec<_> = v.iter().rev().copied().collect();
    let p = product(&a, &v, 32);
    let mut want = vec![E::ZERO; 64];
    for (x, y) in a.chunks_exact(32).zip(v.chunks_exact(32)) {
        for i in 0..32 {
            for j in 0..32 {
                want[i + 31 - j] += x[i] * y[j];
            }
        }
    }
    ensure!(p == want);
    let mut fs = Fs::new();
    let mut y = p[31];
    let mut msg = Vec::new();
    let t = send(&mut fs, &mut y, p.clone(), &mut msg)?;
    ensure!(msg.len() == 62 && y == eval(&p, t));
    y = p[31] + E::ONE;
    ensure!(send(&mut fs, &mut y, p, &mut msg).is_err());
    Ok(())
}

#[derive(Default)]
struct History {
    circuit: Option<layout::Circuit>,
    // Only bytes remain after each step. The FRI proof is the key
    // used to select the corresponding public diagnostic in this test.
    seen: Vec<(Vec<u8>, Vec<u8>)>,
}
thread_local! {static ROUTED:RefCell<History>=RefCell::new(History::default());}

// Pair each auxiliary transcript with the exact verified wallet proof.
// No auxiliary result can substitute for a missing or invalid parent.
pub(super) fn advance(
    child: &crate::recursive::Proof,
    parents: [Option<&crate::recursive::Proof>; 2],
    assign: impl Fn(&Inputs, &mut PartialWitness<F>, &[F], &[F]) -> Result<()>,
) -> Result<()> {
    ROUTED.with(|state| {
        let mut state = state.borrow_mut();
        if state.circuit.is_none() {
            state.circuit = Some(layout::Circuit::build()?);
        }
        let circuit = state.circuit.as_ref().unwrap();
        let find = |parent: &crate::recursive::Proof| -> Result<Routed> {
            let bytes = parent.to_bytes();
            let mut it = state.seen.iter().filter(|(p, _)| *p == bytes);
            let (_, wire) = it
                .next()
                .ok_or_else(|| anyhow::anyhow!("missing routed parent"))?;
            ensure!(it.next().is_none(), "ambiguous routed parent");
            circuit.restore(&parent.public_inputs, wire)
        };
        let a = parents[0].map(find).transpose()?;
        let b = parents[1].map(find).transpose()?;
        let c = circuit.run(&child.public_inputs, [a.as_ref(), b.as_ref()], assign)?;
        ensure!(state.seen.len() < 128);
        state.seen.push((child.to_bytes(), c));
        Ok(())
    })
}
