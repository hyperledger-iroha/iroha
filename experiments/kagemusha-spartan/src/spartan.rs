//! Zero-knowledge Spartan with Hyrax row commitments and committed
//! k-variable sumcheck rounds.
//!
//! Wire: row commitments `T_r`; per outer round one hiding commitment to the
//! eq-factored round polynomial's grid values; `v_A, v_B, v_C` (masked by two
//! random multiplication gates); per inner round one commitment; one IPA.
//! Every round-consistency check, both final checks and the hidden witness
//! evaluation `w~(r_y)` are batched with powers of `alpha` into one linear
//! relation over `(sum_r eq(r_row, r) W_r || round values)`, which the single
//! opening IPA proves. No round polynomial, witness evaluation or blinding
//! value appears in the clear.

use std::time::Instant;

use ff::{Field, PrimeField};
use group::GroupEncoding;
use iroha_pasta::msm::{
    BoundedSecretScalars, MemoryBudget, MsmError, SharedMemoryBudget, msm_public,
    msm_secret_bounded_cancellable, msm_secret_bounded_columns_cancellable,
};
use iroha_pasta::{CancellationToken, PastaCurve};
use rayon::prelude::*;
use zeroize::Zeroizing;

use crate::fs::{Scalar, SpikeRng, Transcript};
use crate::grid::{
    Extender, boolean_positions, eq_table, grid_vars, grid_weights, lagrange3, pow3, pow4,
    slot_positions,
};
use crate::ipa::{self, Aff, Claim, F, Gens, IpaProof};
use crate::r1cs::{self, Circuit, Instance, Rel, Shape, ToyCircuit, Witness};

#[cfg(test)]
#[path = "phase1_tests.rs"]
pub(crate) mod phase1_tests;

#[cfg(test)]
#[path = "commitment_budget_tests.rs"]
mod commitment_budget_tests;

#[derive(Clone)]
pub struct Proof<C: PastaCurve> {
    pub rows: Vec<Aff<C>>,
    /// Late io values (the circuit's `late_slots`, in order).
    pub late: Vec<F<C>>,
    pub outer: Vec<Aff<C>>,
    pub v: [F<C>; 3],
    pub inner: Vec<Aff<C>>,
    pub ipa: IpaProof<C>,
}

impl<C: PastaCurve> Proof<C> {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.rows
            .iter()
            .for_each(|p| out.extend_from_slice(&p.to_bytes()));
        self.late
            .iter()
            .for_each(|s| out.extend_from_slice(&s.to_repr()));
        self.outer
            .iter()
            .for_each(|p| out.extend_from_slice(&p.to_bytes()));
        self.v
            .iter()
            .for_each(|s| out.extend_from_slice(&s.to_repr()));
        self.inner
            .iter()
            .for_each(|p| out.extend_from_slice(&p.to_bytes()));
        for (l, r) in &self.ipa.lr {
            out.extend_from_slice(&l.to_bytes());
            out.extend_from_slice(&r.to_bytes());
        }
        out.extend_from_slice(&self.ipa.g_final.to_bytes());
        out.extend_from_slice(&self.ipa.a.to_bytes());
        out.extend_from_slice(&self.ipa.z1.to_repr());
        out.extend_from_slice(&self.ipa.z2.to_repr());
        out
    }

    /// Canonical decoding of exactly `shape.proof_bytes()` bytes.
    #[cfg(test)]
    pub fn from_bytes(shape: &Shape, bytes: &[u8]) -> Option<Self> {
        Self::from_bytes_rows(shape, shape.rows(), 0, bytes)
    }

    /// Decoding with `rows` committed rows (the shape's rows less its fixed
    /// rows, whose commitments come from the verification key) and `late`
    /// late io values.
    pub fn from_bytes_rows(shape: &Shape, rows: usize, late: usize, bytes: &[u8]) -> Option<Self> {
        if bytes.len() + 32 * (shape.rows() - rows) != shape.proof_bytes() + 32 * late {
            return None;
        }
        let mut reader = Reader(bytes.chunks_exact(32));
        let rows = reader.points::<C>(rows)?;
        let late = (0..late)
            .map(|_| reader.scalar::<C>())
            .collect::<Option<Vec<_>>>()?;
        let outer = reader.points::<C>(shape.outer_blocks().len())?;
        let v = [
            reader.scalar::<C>()?,
            reader.scalar::<C>()?,
            reader.scalar::<C>()?,
        ];
        let inner = reader.points::<C>(shape.inner_blocks().len())?;
        let lr = (0..shape.col_bits)
            .map(|_| Some((reader.point::<C>()?, reader.point::<C>()?)))
            .collect::<Option<Vec<_>>>()?;
        let g_final = reader.point::<C>()?;
        let a = reader.point::<C>()?;
        let z1 = reader.scalar::<C>()?;
        let z2 = reader.scalar::<C>()?;
        Some(Self {
            rows,
            late,
            outer,
            v,
            inner,
            ipa: IpaProof {
                lr,
                g_final,
                a,
                z1,
                z2,
            },
        })
    }
}

struct Reader<'a>(std::slice::ChunksExact<'a, u8>);

impl Reader<'_> {
    fn chunk(&mut self) -> Option<[u8; 32]> {
        self.0
            .next()
            .map(|c| <[u8; 32]>::try_from(c).expect("32-byte chunk"))
    }
    fn point<C: PastaCurve>(&mut self) -> Option<Aff<C>> {
        Option::from(<Aff<C> as GroupEncoding>::from_bytes(&self.chunk()?))
    }
    fn points<C: PastaCurve>(&mut self, count: usize) -> Option<Vec<Aff<C>>> {
        (0..count).map(|_| self.point::<C>()).collect()
    }
    fn scalar<C: PastaCurve>(&mut self) -> Option<F<C>> {
        Option::from(F::<C>::from_repr(self.chunk()?))
    }
}

#[derive(Default, Debug, Clone, Copy)]
pub struct Timings {
    /// Hyrax row commitments (both phases).
    pub commit: f64,
    /// Of which the first phase.
    pub phase1: f64,
    /// Relation instantiation after the phase-2 challenges (sparse matrices
    /// and LogUp helpers).
    pub instantiate: f64,
    /// Of which the LogUp helpers (per proof) and the sparse matrices (a
    /// one-time preprocessing in a deployed prover); general circuits only.
    pub helpers: f64,
    pub matrices: f64,
    pub outer: f64,
    pub inner: f64,
    pub open: f64,
    /// Of `open`: the batched relation (weights, including the matrix
    /// evaluation `A~, B~, C~` at `(r_x, r_y)`), before the IPA.
    pub relation: f64,
    /// The commits' split (lane commits only): public-bound checks, the
    /// column MSMs, blinding plus affine conversion.
    pub split: [f64; 3],
}

impl Timings {
    pub fn total(&self) -> f64 {
        self.commit + self.instantiate + self.outer + self.inner + self.open
    }
    /// Per-proof work: everything except building the sparse matrices.
    pub fn core(&self) -> f64 {
        self.total() - self.matrices
    }
}

pub(crate) struct Challenges<S> {
    pub tau: Vec<S>,
    pub rx: Vec<Vec<S>>,
    pub v: [S; 3],
    pub rabc: [S; 3],
    pub ry: Vec<Vec<S>>,
    pub alpha: S,
    pub gamma: S,
}

/// Pairing of a P-proof and an S-proof: the cross-circuit binding's challenge
/// schedule (gate 1f). After its rows (phase 1), the first proof squeezes its
/// phase-1 digest d, then absorbs rho and R. The second proof, after its rows,
/// absorbs d, squeezes rho, then absorbs R = rlc(rho). So rho follows both
/// proofs' phase-1 commitments, and one R must satisfy both transcripts.
pub enum Link<'a> {
    None,
    First {
        rho: [u8; 32],
        r: [u8; 32],
    },
    Second {
        d: [u8; 32],
        rlc: &'a dyn Fn(&[u8; 32]) -> [u8; 32],
    },
}

/// The link's word, right after the first phase's rows: the first proof
/// squeezes d and absorbs rho, the second absorbs d and squeezes rho. Returns
/// (the squeezed word, rho). A circuit's link phase follows it. (A proof whose
/// rows are all first-phase rows, as the toy's, takes the word after all of
/// them, as before the link phase existed.)
fn link_word<C: PastaCurve>(t: &mut Transcript<C>, link: &Link) -> Option<([u8; 32], [u8; 32])> {
    match link {
        Link::None => None,
        Link::First { rho, .. } => {
            let _ = t.challenge_full(b"pair/d");
            let d = t.last_word().to_repr();
            t.word_limbs(b"pair/rho", rho);
            Some((d, *rho))
        }
        Link::Second { d, .. } => {
            t.word_limbs(b"pair/d", d);
            let _ = t.challenge_full(b"pair/rho");
            let rho = t.last_word().to_repr();
            Some((rho, rho))
        }
    }
}

/// The link's R: the first proof is given R; the second takes its circuit's
/// binding value when its prover has one (`binding`), `rlc` of rho otherwise
/// (a verifier's `rlc` returns the R it was given). Both proofs read R as io
/// (`Circuit::link_io`), so a circuit whose chain does not end at R fails.
fn link_value(link: &Link, rho: &[u8; 32], binding: Option<[u8; 32]>) -> [u8; 32] {
    match link {
        Link::None => unreachable!("a link value without a link"),
        Link::First { r, .. } => *r,
        Link::Second { rlc, .. } => binding.unwrap_or_else(|| rlc(rho)),
    }
}

/// Absorbs the link's R after every row. Returns (the squeezed word, R).
fn link_r<C: PastaCurve>(
    t: &mut Transcript<C>,
    word: Option<([u8; 32], [u8; 32])>,
    r: Option<[u8; 32]>,
) -> Option<([u8; 32], [u8; 32])> {
    let (squeezed, _) = word?;
    let r = r.expect("a link word has its R");
    t.word_limbs(b"pair/R", &r);
    Some((squeezed, r))
}

/// The first proof's phase-1 digest d (header and rows), as its verifier
/// recomputes it before replaying the second proof.
pub fn phase1_digest<C: PastaCurve>(
    shape: &Shape,
    inst: &Instance<F<C>>,
    proof: &Proof<C>,
) -> [u8; 32] {
    let mut t = Transcript::<C>::new(shape.label.as_bytes());
    header(&mut t, shape, &inst.io);
    for row in &proof.rows {
        t.point(b"row", row);
    }
    let _ = t.challenge_full(b"pair/d");
    t.last_word().to_repr()
}

/// Malicious provers for the regression suite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cheat {
    Honest,
    /// Consult 6(b): round-0 commitment `D_0 = rho H` commits to nothing; after
    /// `r_0` the prover picks `q_0` (false Boolean sum, true value at `r_0`) and
    /// sends `D_1 = Com_0(q_0) + Com_1(t_1) - D_0`.
    CancelRound,
    /// A round commitment carries witness-column terms chosen after `tau`, so
    /// the opened witness differs from the rows committed before `tau`.
    AdaptiveWitness,
}

/// The shape (constants) and one digest of the public inputs, computed in
/// their own field (the scalar circuit hashes them; the transcript absorbs the
/// digest).
/// The io with the late values at their slots.
pub fn io_with_late<S: Scalar>(io: &[S], slots: &[usize], late: &[S]) -> Vec<S> {
    let mut out = io.to_vec();
    for (&s, v) in slots.iter().zip(late) {
        if out.len() <= s {
            out.resize(s + 1, S::ZERO);
        }
        out[s] = *v;
    }
    out
}

pub fn header<C: PastaCurve>(t: &mut Transcript<C>, shape: &Shape, io: &[F<C>]) {
    for value in [shape.sx, shape.row_bits, shape.col_bits, shape.k, io.len()] {
        t.bytes(b"shape", &(value as u64).to_le_bytes());
    }
    t.scalar(b"io", &crate::fs::io_digest(io));
}

/// Inner-round challenges: the row bits ry[1..=row_bits] multiply the row
/// commitments in the verifier, so they are endoscalars.
fn inner_challenges<C: PastaCurve>(
    t: &mut Transcript<C>,
    shape: &Shape,
    start: usize,
    k: usize,
) -> Vec<F<C>> {
    if crate::fs::lean_schedule() && start > shape.row_bits {
        return crate::fs::kron3(t.challenge(b"ry"), k);
    }
    (start..start + k)
        .map(|g| {
            if (1..=shape.row_bits).contains(&g) {
                t.endo_challenge(b"ry")
            } else {
                t.challenge(b"ry")
            }
        })
        .collect()
}

/// Tail offsets (IPA columns) of every committed round, outer then inner:
/// one aligned slot of 4^k columns each, in round order after the active
/// columns.
pub(crate) fn tail_offsets(shape: &Shape) -> (Vec<usize>, Vec<usize>) {
    let size = pow4(shape.k);
    let mo = shape.outer_blocks().len();
    let rounds = mo + shape.inner_blocks().len();
    let offsets: Vec<usize> = (0..rounds)
        .map(|s| shape.active_cols() + s * size)
        .collect();
    assert_eq!(shape.active_cols() % size, 0, "slots aligned");
    (offsets[..mo].to_vec(), offsets[mo..].to_vec())
}

/// A committed round's slot: sumcheck (outer or inner), round index,
/// variables (at most the shape's k: a shorter round takes the slot's low
/// digits), IPA offset, and its first variable (tau index for outer rounds,
/// r_y index for inner ones).
#[derive(Clone, Copy, Debug)]
pub struct Slot {
    pub outer: bool,
    pub round: usize,
    pub k: usize,
    pub offset: usize,
    pub first: usize,
}

/// Every round slot, outer then inner.
pub fn slots(shape: &Shape) -> Vec<Slot> {
    let (outer_off, inner_off) = tail_offsets(shape);
    let mut out = Vec::new();
    for (outer, blocks, offs) in [
        (true, shape.outer_blocks(), outer_off),
        (false, shape.inner_blocks(), inner_off),
    ] {
        let mut first = 0;
        for (round, (&k, &offset)) in blocks.iter().zip(&offs).enumerate() {
            out.push(Slot {
                outer,
                round,
                k,
                offset,
                first,
            });
            first += k;
        }
    }
    out
}

/// Each slot's Boolean and Lagrange weight factors `(fb, fg)` in the batched
/// relation: alpha powers, the slot's `gamma^-(s+1)` scale, and the sign of
/// the round's link (the next round's claim, or the final check).
pub(crate) fn slot_weights<S: Field>(shape: &Shape, alpha: S, gamma: S) -> Vec<(S, S)> {
    let (mo, mi) = (shape.outer_blocks().len(), shape.inner_blocks().len());
    let ginv = gamma.invert().expect("nonzero challenge");
    let mut out = Vec::with_capacity(mo + mi);
    // fb starts at gamma^-1. Each link gains one power of alpha and
    // each successive commitment gains one more inverse power of gamma.
    let mut fb = ginv;
    for s in 0..mo + mi {
        if s == mo {
            // The final outer check occupies an extra power of alpha.
            fb *= alpha;
        }
        let link = fb * alpha;
        let last = s + 1 == mo || s + 1 == mo + mi;
        out.push((fb, if last { link } else { -link }));
        fb = link * ginv;
    }
    out
}

/// `(prod_j (1 - r_j + r_j u_j), sum_{c >= active} s(u)_c eq(r, c))`: the
/// whole eq-weighted s sum and its part over the tail columns, by one pass
/// from the least significant column bit (suffixes of c at or above active's).
pub(crate) fn tail_eq_sums<S: Field>(us: &[S], r: &[S], active: usize) -> (S, S) {
    let l = us.len();
    let (mut f, mut d) = (S::ONE, S::ONE);
    for j in (0..l).rev() {
        let ru = r[j] * us[j];
        d = if (active >> (l - 1 - j)) & 1 == 1 {
            ru * d
        } else {
            ru * f + (S::ONE - r[j]) * d
        };
        f *= S::ONE - r[j] + ru;
    }
    (f, d)
}

/// `<s(u), b>` in closed form. The head `-coefficient eq(r_col, .)` on the
/// active columns is the whole eq sum minus its tail part (tail_eq_sums).
/// A slot's weights factor over its base-4 digits: s(u) on the slot is the
/// product over its offset's high bits times, per digit, 1, u_lo, u_hi on
/// values 0, 1, 2 (u_hi, u_lo the digit's two column bits); the Boolean
/// weights (eq(tau, .) outer, 1 inner) and the Lagrange weights factor the
/// same way. A shorter round's leading digits are 0: factor 1.
pub(crate) fn b_final_slots<S: Scalar>(
    shape: &Shape,
    ch: &Challenges<S>,
    coefficient: S,
    r_col: &[S],
    us: &[S],
) -> S {
    let l = us.len();
    let (full, tail) = tail_eq_sums(us, r_col, shape.active_cols());
    let mut total = -coefficient * (full - tail);
    for (slot, (fb, fg)) in slots(shape)
        .iter()
        .zip(slot_weights(shape, ch.alpha, ch.gamma))
    {
        let high = l - 2 * shape.k;
        let lead = shape.k - slot.k;
        let s_high: S = (0..high)
            .filter(|j| (slot.offset >> (l - 1 - j)) & 1 == 1)
            .map(|j| us[j])
            .product();
        let (mut bp, mut gp) = (S::ONE, S::ONE);
        for j in 0..slot.k {
            let (uh, ul) = (us[high + 2 * (lead + j)], us[high + 2 * (lead + j) + 1]);
            let r = if slot.outer {
                ch.rx[slot.round][j]
            } else {
                ch.ry[slot.round][j]
            };
            bp *= if slot.outer {
                let t = ch.tau[slot.first + j];
                S::ONE - t + ul * t
            } else {
                S::ONE + ul
            };
            let [l0, l1, l2] = lagrange3(r);
            gp *= l0 + ul * l1 + uh * l2;
        }
        total += s_high * (fb * bp + fg * gp);
    }
    total
}

/// Public scalar side of the batched opening. The prover uses dense weights for
/// round cross terms. Inherited claims use the same factored evaluation on both sides.
pub(crate) struct OpeningRelation<S> {
    pub(crate) kappa: S,
    pub(crate) eq_row: Vec<S>,
    pub(crate) coefficient: S,
    pub(crate) r_col: Vec<S>,
}
impl<S: Scalar> OpeningRelation<S> {
    pub(crate) fn folded_weight(&self, shape: &Shape, ch: &Challenges<S>, us: &[S]) -> S {
        assert_eq!(us.len(), shape.col_bits, "generator claim dimension");
        b_final_slots(shape, ch, self.coefficient, &self.r_col, us)
    }
}

/// Evaluate the verifier's matrix at its transcript point before constructing
/// the batched opening.
pub(crate) fn relation<S: Scalar>(
    shape: &Shape,
    ch: &Challenges<S>,
    io: &[S],
    rel: &dyn Rel<S>,
) -> OpeningRelation<S> {
    let rx = ch.rx.concat();
    let ry = ch.ry.concat();
    let (ma, mb, mc) = rel.matrix_evals(shape, &rx, &ry);
    relation_at(
        shape,
        ch,
        io,
        &ry,
        ch.rabc[0] * ma + ch.rabc[1] * mb + ch.rabc[2] * mc,
    )
}

/// Form the three constant terms in the batched relation: the last outer
/// check, the first inner claim and the last inner check. The prover obtains
/// the same matrix evaluation from the last entry of its folded table.
fn relation_at<S: Scalar>(
    shape: &Shape,
    ch: &Challenges<S>,
    io: &[S],
    ry: &[S],
    m_value: S,
) -> OpeningRelation<S> {
    let outer = ch.alpha.pow_vartime([ch.rx.len() as u64]);
    let inner = outer * ch.alpha;
    let matrix = inner * ch.alpha.pow_vartime([ch.ry.len() as u64]) * m_value;
    let claim = ch.rabc[0] * ch.v[0] + ch.rabc[1] * ch.v[1] + ch.rabc[2] * ch.v[2];
    let r_sel = ry[0];
    let kappa = outer * (ch.v[0] * ch.v[1] - ch.v[2])
        + inner * claim
        + matrix * r_sel * r1cs::io_eval(shape, io, &ry[1..]);
    OpeningRelation {
        kappa,
        eq_row: eq_table(&ry[1..1 + shape.row_bits]),
        coefficient: matrix * (S::ONE - r_sel),
        r_col: ry[1 + shape.row_bits..].to_vec(),
    }
}

/// Dense column weights for the prover's cross terms at each IPA round.
fn dense_weights<S: Scalar>(
    shape: &Shape,
    ch: &Challenges<S>,
    relation: &OpeningRelation<S>,
) -> Vec<S> {
    let (outer_off, inner_off) = tail_offsets(shape);
    let (ob, ib) = (shape.outer_blocks(), shape.inner_blocks());
    let mut b = vec![S::ZERO; shape.cols()];
    let mut apow = S::ONE;

    // Outer: sum_{y in {0,1}^k} eq(tau_i, y) t_i(y) = t_{i-1}(r_{i-1}), t_0 := 0.
    let mut position = 0;
    for (i, &k) in ob.iter().enumerate() {
        let eq_tau = eq_table(&ch.tau[position..position + k]);
        let at = slot_positions(k);
        for (index, &grid) in boolean_positions(k).iter().enumerate() {
            b[outer_off[i] + at[grid]] += apow * eq_tau[index];
        }
        if i > 0 {
            let at = slot_positions(ob[i - 1]);
            for (grid, weight) in grid_weights(&ch.rx[i - 1]).iter().enumerate() {
                b[outer_off[i - 1] + at[grid]] -= apow * weight;
            }
        }
        apow *= ch.alpha;
        position += k;
    }
    // Outer final: t_last(r_last) = v_A v_B - v_C.
    let last = ob.len() - 1;
    let at = slot_positions(ob[last]);
    for (grid, weight) in grid_weights(&ch.rx[last]).iter().enumerate() {
        b[outer_off[last] + at[grid]] += apow * weight;
    }
    apow *= ch.alpha;

    // Inner: sum_{y in {0,1}^k} q_i(y) = q_{i-1}(r'_{i-1}), q_0 := claim.
    for (i, &k) in ib.iter().enumerate() {
        let at = slot_positions(k);
        for &grid in &boolean_positions(k) {
            b[inner_off[i] + at[grid]] += apow;
        }
        if i > 0 {
            let at = slot_positions(ib[i - 1]);
            for (grid, weight) in grid_weights(&ch.ry[i - 1]).iter().enumerate() {
                b[inner_off[i - 1] + at[grid]] -= apow * weight;
            }
        }
        apow *= ch.alpha;
    }
    // Inner final: q_last(r'_last) = M(rx, ry) ((1 - r_sel) w~(r_yw) + r_sel io~(r_yw)).
    let last = ib.len() - 1;
    let at = slot_positions(ib[last]);
    for (grid, weight) in grid_weights(&ch.ry[last]).iter().enumerate() {
        b[inner_off[last] + at[grid]] += apow * weight;
    }
    // The active prefix has no round slots. Its equality weights factor over
    // the high and low column bits, so scale once per block of low indices.
    let (high, low) = relation.r_col.split_at(relation.r_col.len() / 2);
    let (high, low) = (eq_table(high), eq_table(low));
    let coefficient = -relation.coefficient;
    b[..shape.active_cols()]
        .par_chunks_mut(low.len())
        .zip(high.par_iter())
        .for_each(|(chunk, high_weight)| {
            let scale = coefficient * high_weight;
            for (weight, low_weight) in chunk.iter_mut().zip(&low) {
                *weight = scale * low_weight;
            }
        });
    // Round slot i is opened as gamma^(i+1) times its values (separation of
    // every commitment by a challenge drawn after all of them).
    let gamma_inv = ch.gamma.invert().expect("nonzero challenge");
    let mut scale = S::ONE;
    for (offset, &k) in outer_off.iter().chain(&inner_off).zip(ob.iter().chain(&ib)) {
        scale *= gamma_inv;
        b[*offset..*offset + pow4(k)]
            .iter_mut()
            .for_each(|w| *w *= scale);
    }
    b
}

fn fold_top<S: Field>(table: &[S], r: &[S]) -> Vec<S> {
    let low = table.len() >> r.len();
    let eq_r = eq_table(r);
    (0..low)
        .into_par_iter()
        .map(|j| {
            eq_r.iter()
                .enumerate()
                .map(|(hi, e)| *e * table[hi * low + j])
                .sum()
        })
        .collect()
}

fn add_into<S: Field>(mut a: Vec<S>, b: Vec<S>) -> Vec<S> {
    a.iter_mut().zip(b).for_each(|(x, y)| *x += y);
    a
}

/// Grid values of `t(Y) = sum_low e(low) (A B - C)(Y, low)` (outer, `e` given)
/// or `sum_low (A B)(Y, low)` (inner, `c` and `e` absent).
fn round_values<S: Field>(
    extender: &Extender,
    a: &[S],
    b: &[S],
    c: Option<&[S]>,
    e: Option<&[S]>,
) -> Vec<S> {
    let k = extender.k;
    let (cube, grid) = (1 << k, pow3(k));
    let low = a.len() >> k;
    (0..low)
        .into_par_iter()
        .with_min_len(64)
        .fold(
            || {
                (
                    vec![S::ZERO; grid],
                    vec![S::ZERO; 3 * cube],
                    vec![S::ZERO; 3 * grid],
                )
            },
            |(mut acc, mut input, mut ext), j| {
                for hi in 0..cube {
                    input[hi] = a[hi * low + j];
                    input[cube + hi] = b[hi * low + j];
                    if let Some(c) = c {
                        input[2 * cube + hi] = c[hi * low + j];
                    }
                }
                let (ga, rest) = ext.split_at_mut(grid);
                let (gb, gc) = rest.split_at_mut(grid);
                extender.extend(&input[..cube], ga);
                extender.extend(&input[cube..2 * cube], gb);
                match (c, e) {
                    (Some(_), Some(e)) => {
                        extender.extend(&input[2 * cube..], gc);
                        let weight = e[j];
                        for g in 0..grid {
                            acc[g] += weight * (ga[g] * gb[g] - gc[g]);
                        }
                    }
                    _ => {
                        for g in 0..grid {
                            acc[g] += ga[g] * gb[g];
                        }
                    }
                }
                (acc, input, ext)
            },
        )
        .map(|(acc, _, _)| acc)
        .reduce(|| vec![S::ZERO; grid], add_into)
}

/// A round's grid values committed at its slot's base-4 positions, with the
/// blind on `H`: one secret MSM over the slot's grid generators then `H`.
/// The round values and the blind are private; the secret MSM is variable
/// time in them (TODO.md G8).
fn commit_values<C: PastaCurve>(gens: &Gens<C>, offset: usize, values: &[F<C>], blind: F<C>) -> C {
    let mut bases: Vec<Aff<C>> = slot_positions(grid_vars(values.len()))
        .iter()
        .map(|p| gens.g[offset + p])
        .collect();
    bases.push(gens.h);
    let mut scalars = Zeroizing::new(Vec::with_capacity(values.len() + 1));
    scalars.extend_from_slice(values);
    scalars.push(blind);
    ipa::secret_msm::<C>(&scalars, &bases)
}

fn commit_row<C: PastaCurve>(
    gens: &Gens<C>,
    shape: &Shape,
    row: usize,
    values: &[F<C>],
    blind: F<C>,
) -> C {
    let split = values.len() - shape.row_full_tail(row);
    // The public width class bounds the head; the masking tail is full width.
    // Both go through the secret MSM (see `bounded_row` for a head outside its
    // class). The unblinded sum is wiped once blinded.
    let head = bounded_row::<C>(&values[..split], shape.row_bits_class(row));
    let mut sum = Zeroizing::new(
        msm_secret_bounded_cancellable::<C>(
            &head,
            &gens.g[..split],
            MemoryBudget::DEFAULT,
            &SharedMemoryBudget::process_default(),
            None,
        )
        .expect("row commitment"),
    );
    if split < values.len() {
        *sum += ipa::secret_msm::<C>(&values[split..], &gens.g[split..values.len()]);
    }
    *sum + C::from(gens.h) * blind
}

/// Seconds the row commits spent since the prover's last reset: checking each
/// row against its public bound, in the column MSM, and blinding plus the
/// affine conversion.
pub static COMMIT_SPLIT: std::sync::Mutex<[f64; 3]> = std::sync::Mutex::new([0.0; 3]);

/// The prover's private commitment kernels, for measurement lines. Every
/// private commitment (witness rows, round values, the opening's L and R)
/// runs the secret Pippenger MSM over public bases, variable time in the
/// private scalars (TODO.md G8); no fixed-base table is built or read, so a
/// shape has no commitment setup to warm or account.
pub const COMMIT_KERNELS: &str = "commits: variable-time secret Pippenger MSMs (bounded columns for rows, full width for rounds and the opening), no fixed-base table";

/// `sum_j col[j] G_j` per bounded column through the secret column MSM: each
/// column is planned for its public bound and the columns share admitted
/// batches within the default per-kernel budget. Bucket choice and zero-digit
/// skips follow the private digits, so zero cells (structural holes included)
/// cost no additions.
pub(crate) fn column_sums<C: PastaCurve>(
    gens: &Gens<C>,
    active: usize,
    columns: &[BoundedSecretScalars<F<C>>],
) -> Vec<C> {
    column_sums_with_budget(gens, active, columns, MemoryBudget::DEFAULT, None)
        .expect("bounded row commitment")
}

/// Caller ceiling on one call's row-commitment scratch, inside the process
/// MSM allowance (`PROCESS_MSM_SCRATCH_BYTES`, which stage admission
/// charges). The column kernel batches columns by the shared budget's free
/// bytes, so without it a batch of full-width rows holds most of the 64 MiB
/// in recoded digits at once.
const ROW_COMMIT_SCRATCH_BYTES: usize = 16 << 20;

/// [`column_sums`] within an explicit per-kernel `budget`, cancellable.
///
/// A budget below the kernel's single-base plan is [`MsmError::Budget`];
/// shared contention (the process allowance under
/// [`ROW_COMMIT_SCRATCH_BYTES`]) only changes the plan.
fn column_sums_with_budget<C: PastaCurve>(
    gens: &Gens<C>,
    active: usize,
    columns: &[BoundedSecretScalars<F<C>>],
    budget: MemoryBudget,
    cancellation: Option<&CancellationToken>,
) -> Result<Vec<C>, MsmError> {
    msm_secret_bounded_columns_cancellable::<C>(
        columns,
        &gens.g[..active],
        budget,
        &SharedMemoryBudget::new(ROW_COMMIT_SCRATCH_BYTES),
        cancellation,
    )
}

/// A row at its public bit bound, checked without branches and without a
/// value-derived width. The bound is a prover-side speedup: a row outside it
/// (a cheating prover in the refusal tests) commits at full width; an honest
/// witness always passes. The commitment MSM that follows is variable time in
/// the row's digits (TODO.md G8).
fn bounded_row<'a, C: PastaCurve>(row: &'a [F<C>], bits: usize) -> BoundedSecretScalars<'a, F<C>> {
    BoundedSecretScalars::new(row, bits.clamp(1, 255), None)
        .or_else(|_| BoundedSecretScalars::new(row, 255, None))
        .expect("full width holds every scalar")
}

pub(crate) fn commit_rows_lanes<C: PastaCurve>(
    gens: &Gens<C>,
    shape: &Shape,
    w: &[F<C>],
    range: std::ops::Range<usize>,
    bounds: &[usize],
    blinds: &[F<C>],
    helpers: bool,
) -> Vec<Aff<C>> {
    let rows: Vec<&[F<C>]> = w.chunks_exact(shape.cols()).collect();
    let mut committed = commit_row_slices(gens, shape, &rows, range, bounds, blinds, helpers);
    std::mem::take(&mut *committed)
}

/// [`commit_row_slices`] of the prover's row views. Dense rows keep the
/// shared-table column commitment. A layout-indexed row commits its placed
/// values against its placed columns' generators through the same bounded
/// secret MSM at the row's public bound: an unplaced column is zero
/// and adds the identity, so the blinded commitment is the dense row's group
/// element. Which bases are read follows only from the public placement.
fn commit_row_views<C: PastaCurve>(
    gens: &Gens<C>,
    shape: &Shape,
    w: &[crate::kern::RowView<'_, F<C>>],
    range: std::ops::Range<usize>,
    bounds: &[usize],
    blinds: &[F<C>],
    helpers: bool,
) -> Vec<Aff<C>> {
    use crate::kern::RowView;
    let slices: Vec<&[F<C>]> = w
        .iter()
        .map(|view| match view {
            RowView::Dense(row) => *row,
            RowView::Empty | RowView::Packed(_) => &[][..],
        })
        .collect();
    // A packed row initially holds its bare H * blind. Keep the allocation
    // under its wiping guard until all entries are complete commitments.
    let mut committed =
        commit_row_slices(gens, shape, &slices, range.clone(), bounds, blinds, helpers);
    let active = shape.active_cols();
    for (r, point) in range.zip(committed.iter_mut()) {
        if let RowView::Packed(row) = w[r] {
            *point = commit_packed_row::<C>(gens, active, row, bounds[r], point);
        }
    }
    std::mem::take(&mut *committed)
}

/// Add a packed row's commitment to its blind. A contiguous public placement
/// borrows its generator slice. A scattered placement gathers only its bases.
fn commit_packed_row<C: PastaCurve>(
    gens: &Gens<C>,
    active: usize,
    row: &crate::layout_rows::PackedRow<F<C>>,
    bits: usize,
    blind_point: &Aff<C>,
) -> Aff<C> {
    if row.values().is_empty() {
        return *blind_point;
    }
    let placed = row.presence();
    let end = placed.end();
    assert!(end <= active, "placed cells lie in the committed columns");
    let mut columns = placed.columns();
    let first = columns.next().expect("a nonempty row has a placed column");
    let mut gathered;
    let bases = if end - first == row.values().len() {
        &gens.g[first..end]
    } else {
        gathered = Vec::with_capacity(row.values().len());
        gathered.push(gens.g[first]);
        gathered.extend(columns.map(|col| gens.g[col]));
        &gathered
    };
    let column = bounded_row::<C>(row.values(), bits);
    let sum = Zeroizing::new(
        msm_secret_bounded_cancellable::<C>(
            &column,
            bases,
            MemoryBudget::DEFAULT,
            &SharedMemoryBudget::process_default(),
            None,
        )
        .expect("bounded row commitment"),
    );
    let blind = Zeroizing::new(C::from(*blind_point));
    (*blind + *sum).to_affine()
}

/// [`commit_rows_lanes`] of the witness given as its rows.
fn commit_row_slices<C: PastaCurve>(
    gens: &Gens<C>,
    shape: &Shape,
    w: &[&[F<C>]],
    range: std::ops::Range<usize>,
    bounds: &[usize],
    blinds: &[F<C>],
    _helpers: bool,
) -> Zeroizing<Vec<Aff<C>>> {
    let active = shape.active_cols();
    let clock = Instant::now();
    // A row given empty is one the caller never wrote (`kern::Rows`, public
    // build structure): zero, its sum the identity. Every other row, LogUp
    // helper rows included, is a bounded secret column.
    let lanes: Vec<(usize, &[F<C>])> = range
        .clone()
        .filter(|&r| !w[r].is_empty())
        .map(|r| (r, &w[r][..active]))
        .collect();
    let old = ipa::old_kernels();
    // The new kernels check the rows' bounds, and blind and normalise the
    // sums, one row per task instead of one row after another.
    let columns: Vec<BoundedSecretScalars<F<C>>> = if old {
        lanes
            .iter()
            .map(|(r, row)| bounded_row::<C>(row, bounds[*r]))
            .collect()
    } else {
        lanes
            .par_iter()
            .with_max_len(1)
            .map(|(r, row)| bounded_row::<C>(row, bounds[*r]))
            .collect()
    };
    let checked = clock.elapsed().as_secs_f64();
    // Unblinded sums are private until blinded: wiped on every exit.
    let lane_sums = Zeroizing::new(column_sums(gens, active, &columns));
    assert_eq!(lane_sums.len(), lanes.len(), "one sum per committed row");
    let mut lane_sum = lane_sums.iter();
    let sums: Zeroizing<Vec<C>> = Zeroizing::new(
        range
            .clone()
            .map(|r| {
                if w[r].is_empty() {
                    C::identity()
                } else {
                    *lane_sum.next().expect("one sum per committed row")
                }
            })
            .collect(),
    );
    let summed = clock.elapsed().as_secs_f64();
    let blinded = |(sum, r): (&C, usize)| (*sum + C::from(gens.h) * blinds[r]).to_affine();
    let mut out = Zeroizing::new(vec![Aff::<C>::default(); range.len()]);
    if old {
        for (point, pair) in out.iter_mut().zip(sums.iter().zip(range)) {
            *point = blinded(pair);
        }
    } else {
        out.par_iter_mut()
            .zip(sums.par_iter().zip(range.into_par_iter()))
            .with_max_len(1)
            .for_each(|(point, pair)| *point = blinded(pair));
    }
    let done = clock.elapsed().as_secs_f64();
    let mut split = COMMIT_SPLIT.lock().unwrap();
    split[0] += checked;
    split[1] += summed - checked;
    split[2] += done - summed;
    out
}

fn gamma_powers<S: Field>(gamma: S, count: usize) -> Vec<S> {
    let mut power = S::ONE;
    (0..count)
        .map(|_| {
            power *= gamma;
            power
        })
        .collect()
}

/// The IPA commitment: `sum_r eq(r_row, r) T_r + sum_i gamma^(i+1) D_i`.
pub(crate) fn combined_commitment<C: PastaCurve>(
    rows: &[Aff<C>],
    rounds: &[Aff<C>],
    eq_row: &[F<C>],
    gamma: F<C>,
) -> C {
    let mut scalars = eq_row.to_vec();
    scalars.extend(gamma_powers(gamma, rounds.len()));
    let bases: Vec<Aff<C>> = rows.iter().chain(rounds).copied().collect();
    msm_public::<C>(&scalars, &bases, MemoryBudget::DEFAULT).expect("msm")
}

pub fn prove<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    wit: &Witness<F<C>>,
    rng: &mut SpikeRng,
) -> (Proof<C>, Timings) {
    prove_with(shape, gens, inst, wit, rng, Cheat::Honest)
}

pub fn prove_with<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    wit: &Witness<F<C>>,
    rng: &mut SpikeRng,
    cheat: Cheat,
) -> (Proof<C>, Timings) {
    let (proof, timings, _) = prove_inner(
        shape,
        gens,
        inst,
        wit,
        rng,
        cheat,
        true,
        &[],
        &Link::None,
        &ToyCircuit,
        &[],
    );
    (proof, timings)
}

/// An honest proof that also folds inherited generator claims into its opening.
pub fn prove_with_claims<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    wit: &Witness<F<C>>,
    rng: &mut SpikeRng,
    claims: &[Claim<C>],
) -> Proof<C> {
    prove_inner(
        shape,
        gens,
        inst,
        wit,
        rng,
        Cheat::Honest,
        true,
        claims,
        &Link::None,
        &ToyCircuit,
        &[],
    )
    .0
}

/// An honest proof with inherited claims and a pairing link; also returns the
/// link's squeezed word (d for the first proof, rho for the second) and R.
#[allow(clippy::too_many_arguments)]
pub fn prove_linked<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    wit: &Witness<F<C>>,
    rng: &mut SpikeRng,
    claims: &[Claim<C>],
    link: &Link,
) -> (Proof<C>, [u8; 32], [u8; 32]) {
    let (proof, _, out) = prove_inner(
        shape,
        gens,
        inst,
        wit,
        rng,
        Cheat::Honest,
        true,
        claims,
        link,
        &ToyCircuit,
        &[],
    );
    let (word, r) = out.expect("linked proof");
    (proof, word, r)
}

/// Proves a general circuit (sparse relation, optional LogUp phase).
pub fn prove_circuit<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    wit: &Witness<F<C>>,
    rng: &mut SpikeRng,
    circuit: &dyn Circuit<F<C>>,
) -> (Proof<C>, Timings) {
    let fixed = fixed_for(shape, gens, circuit, &inst.io);
    let _ = crate::prof::take();
    let (proof, timings, _) = prove_inner(
        shape,
        gens,
        inst,
        wit,
        rng,
        Cheat::Honest,
        true,
        &[],
        &Link::None,
        circuit,
        &fixed,
    );
    if crate::prof::enabled() {
        println!(
            "    proof blake3 {}",
            blake3::hash(&proof.to_bytes()).to_hex()
        );
    }
    (proof, timings)
}

/// The verification key's part for constant columns: one unblinded
/// commitment per trailing fixed row that holds the key's constants
/// (computed once per circuit; the wallet rows, first of the fixed rows, are
/// the instance's: `fixed_for`).
pub fn fixed_commitments<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    circuit: &dyn Circuit<F<C>>,
) -> Vec<Aff<C>> {
    let nf = circuit.fixed_rows(shape) - circuit.wallet_rows();
    if nf == 0 {
        return Vec::new();
    }
    // Only public fixed rows may omit zero suffixes. A padding row is the
    // first generator itself, including when the other columns are absent.
    (0..nf)
        .map(|k| {
            let row = circuit.fixed_commitment_prefix(shape, k);
            assert!(row.len() <= shape.active_cols());
            if row.is_empty() {
                return C::identity().to_affine();
            }
            if row.len() == 1 && row[0] == F::<C>::ONE {
                return gens.g[0];
            }
            iroha_pasta::msm::msm_public::<C>(&row, &gens.g[..row.len()], MemoryBudget::DEFAULT)
                .expect("msm")
                .to_affine()
        })
        .collect()
}

pub fn verify_circuit<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    bytes: &[u8],
    circuit: &dyn Circuit<F<C>>,
) -> Result<(), String> {
    let fixed = fixed_for_instance(shape, gens, circuit, &inst.io, None)?;
    verify_inner(
        shape,
        gens,
        inst,
        bytes,
        true,
        &[],
        &Link::None,
        circuit,
        &fixed,
    )
    .map(|_| ())
}

/// Every fixed row's commitment for one instance, in row order: the wallet
/// rows' from the instance's io (`Circuit::wallet_io`), then the key's
/// (`fixed_commitments`). This is the trusted prover/builder convenience;
/// verification uses fallible decoding of externally supplied instance io.
pub fn fixed_for<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    circuit: &dyn Circuit<F<C>>,
    io: &[F<C>],
) -> Vec<Aff<C>> {
    fixed_for_instance(shape, gens, circuit, io, None)
        .expect("a trusted instance has a valid fixed-row layout and wallet commitments")
}

/// Decode this instance's wallet rows and append the ordinary circuit constants.
/// A mounted key must be the circuit's key on these exact generators.
pub(crate) fn fixed_for_instance<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    circuit: &dyn Circuit<F<C>>,
    io: &[F<C>],
    mounted_key: Option<&[Aff<C>]>,
) -> Result<Vec<Aff<C>>, String> {
    let nf = circuit.fixed_rows(shape);
    if nf > shape.rows() || circuit.wallet_rows() > nf {
        return Err("invalid fixed-row layout".into());
    }
    let mut fixed = wallet_commitments::<C>(circuit, io)?;
    if let Some(key) = mounted_key {
        if key.len() != nf - fixed.len() {
            return Err("invalid fixed-row verification key".into());
        }
        fixed.extend_from_slice(key);
    } else {
        fixed.extend(fixed_commitments(shape, gens, circuit));
    }
    Ok(fixed)
}

/// The wallet rows' commitments an instance names (four io limbs per row).
/// Malformed, truncated or noncanonical inputs are rejected without indexing
/// beyond the supplied io or accepting a non-point commitment.
pub fn wallet_commitments<C: PastaCurve>(
    circuit: &dyn Circuit<F<C>>,
    io: &[F<C>],
) -> Result<Vec<Aff<C>>, String> {
    let n = circuit.wallet_rows();
    if n == 0 {
        return Ok(Vec::new());
    }
    let at = circuit.wallet_io().ok_or("missing wallet commitment io")?;
    let end = n
        .checked_mul(4)
        .and_then(|length| at.checked_add(length))
        .ok_or("wallet commitment io span overflow")?;
    let limbs = io.get(at..end).ok_or("truncated wallet commitment io")?;
    limbs
        .chunks_exact(4)
        .map(|limbs| {
            point_from_limbs::<C>(limbs).ok_or_else(|| "invalid wallet commitment point".into())
        })
        .collect()
}

/// A point from its coordinates' 128-bit limbs (x low, x high, y low, y
/// high), each a scalar below 2^128; `None` unless there are exactly four
/// limbs and they encode a canonical finite curve point.
pub fn point_from_limbs<C: PastaCurve>(limbs: &[F<C>]) -> Option<Aff<C>> {
    if limbs.len() != 4 {
        return None;
    }
    let base = |lo: &F<C>, hi: &F<C>| -> Option<C::Base> {
        let mut bytes = [0u8; 32];
        for (half, v) in [lo, hi].into_iter().enumerate() {
            let r = v.to_repr();
            let r = r.as_ref();
            if r[16..].iter().any(|b| *b != 0) {
                return None;
            }
            bytes[16 * half..16 * half + 16].copy_from_slice(&r[..16]);
        }
        let mut repr = <C::Base as ff::PrimeField>::Repr::default();
        repr.as_mut().copy_from_slice(&bytes);
        Option::from(<C::Base as ff::PrimeField>::from_repr(repr))
    };
    let x = base(&limbs[0], &limbs[1])?;
    let y = base(&limbs[2], &limbs[3])?;
    let point: Aff<C> = Option::from(<Aff<C> as iroha_pasta::PastaAffine>::from_xy(x, y))?;
    bool::from(iroha_pasta::PastaAffine::coordinates(&point).is_some()).then_some(point)
}

/// A point's coordinates as four 128-bit limbs (x low, x high, y low, y
/// high) in the scalar field.
pub fn limbs_of_point<C: PastaCurve>(p: &Aff<C>) -> [F<C>; 4] {
    let (x, y): (C::Base, C::Base) =
        Option::from(iroha_pasta::PastaAffine::coordinates(p)).expect("a finite point");
    let mut out = [F::<C>::ZERO; 4];
    for (k, c) in [x, y].into_iter().enumerate() {
        let r = ff::PrimeField::to_repr(&c);
        let r = r.as_ref();
        let lo = u128::from_le_bytes(r[..16].try_into().unwrap());
        let hi = u128::from_le_bytes(r[16..32].try_into().unwrap());
        out[2 * k] = F::<C>::from_u128(lo);
        out[2 * k + 1] = F::<C>::from_u128(hi);
    }
    out
}

/// The unblinded commitment of `values` on the first generators (a row's
/// leading columns; the rest zero).
pub fn commit_public<C: PastaCurve>(gens: &Gens<C>, values: &[F<C>]) -> Aff<C> {
    iroha_pasta::msm::msm_public::<C>(values, &gens.g[..values.len()], MemoryBudget::DEFAULT)
        .expect("msm")
        .to_affine()
}

/// One row's unblinded commitment, as the key's and the wallet rows' are.
#[cfg(test)]
pub fn row_commitment<C: PastaCurve>(shape: &Shape, gens: &Gens<C>, row: &[F<C>]) -> Aff<C> {
    let active = shape.active_cols();
    iroha_pasta::msm::msm_public::<C>(&row[..active], &gens.g[..active], MemoryBudget::DEFAULT)
        .expect("msm")
        .to_affine()
}

/// Verification with precomputed fixed-row commitments, including the
/// wallet prefix. The wallet prefix must agree with this instance's io;
/// cached commitments from another wallet are rejected.
#[cfg(test)]
pub fn verify_circuit_with<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    bytes: &[u8],
    circuit: &dyn Circuit<F<C>>,
    fixed: &[Aff<C>],
) -> Result<(), String> {
    verify_inner(
        shape,
        gens,
        inst,
        bytes,
        true,
        &[],
        &Link::None,
        circuit,
        fixed,
    )
    .map(|_| ())
}

/// The construction without per-commitment separation (`gamma = 1`), kept
/// only to show that the regression attacks succeed against it.
pub fn prove_unseparated<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    wit: &Witness<F<C>>,
    rng: &mut SpikeRng,
    cheat: Cheat,
) -> Proof<C> {
    prove_inner(
        shape,
        gens,
        inst,
        wit,
        rng,
        cheat,
        false,
        &[],
        &Link::None,
        &ToyCircuit,
        &[],
    )
    .0
}

/// tau: per variable, or powers of one full-width challenge (lean schedule).
pub(crate) fn tau_challenges<C: PastaCurve>(t: &mut Transcript<C>, shape: &Shape) -> Vec<F<C>> {
    if crate::fs::lean_schedule() {
        crate::fs::powers2(t.challenge_full(b"tau"), shape.sx)
    } else {
        t.challenges(b"tau", shape.sx)
    }
}

/// An outer round's challenges: per variable, or Kronecker powers.
pub(crate) fn round_challenges<C: PastaCurve>(t: &mut Transcript<C>, k: usize) -> Vec<F<C>> {
    if crate::fs::lean_schedule() {
        crate::fs::kron3(t.challenge(b"rx"), k)
    } else {
        t.challenges(b"rx", k)
    }
}

pub(crate) fn rabc_challenges<C: PastaCurve>(t: &mut Transcript<C>) -> [F<C>; 3] {
    if crate::fs::lean_schedule() {
        let r = t.challenge(b"rABC");
        [r, r * r, r * r * r]
    } else {
        [t.challenge(b"rA"), t.challenge(b"rB"), t.challenge(b"rC")]
    }
}

fn gamma_challenge<C: PastaCurve>(t: &mut Transcript<C>, separated: bool) -> F<C> {
    let gamma = t.endo_challenge(b"gamma");
    if separated { gamma } else { F::<C>::ONE }
}

/// The first phase's row blinds, in row order: one draw per non-fixed row and
/// zero for the fixed tail. Mask randomization precedes it. This is the first
/// phase's whole draw from `rng`, whether or not the rows are committed by the
/// caller, so a proof that reuses its own commitments draws exactly the same.
fn first_phase_blinds<C: PastaCurve>(
    shape: &Shape,
    rng: &mut SpikeRng,
    circuit: &dyn Circuit<F<C>>,
) -> Zeroizing<Vec<F<C>>> {
    let rows_c = shape.rows() - circuit.fixed_rows(shape);
    let mut blinds = Zeroizing::new(Vec::with_capacity(shape.rows()));
    blinds.extend((0..rows_c).map(|_| rng.scalar::<F<C>>()));
    blinds.resize(shape.rows(), F::<C>::ZERO);
    blinds
}

/// Shared first-phase schedule. Mask randomization precedes this function; every
/// non-fixed row's blind is drawn even when only the first rows are committed.
fn commit_first_phase<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    w: &[crate::kern::RowView<'_, F<C>>],
    rng: &mut SpikeRng,
    circuit: &dyn Circuit<F<C>>,
) -> (Zeroizing<Vec<F<C>>>, Option<Vec<usize>>, Vec<Aff<C>>) {
    let rows_c = shape.rows() - circuit.fixed_rows(shape);
    let blinds = first_phase_blinds::<C>(shape, rng, circuit);
    let bounds = circuit.row_bounds(shape);
    let p1 = circuit.phase1_rows(shape);
    assert!(p1 <= rows_c, "first-phase rows precede the fixed tail");
    let rows = match &bounds {
        Some(b) => commit_row_views(gens, shape, w, 0..p1, b, &blinds, false),
        None => (0..p1)
            .map(|r| {
                let crate::kern::RowView::Dense(row) = w[r] else {
                    panic!("an unbounded first-phase row has dense values");
                };
                commit_row(gens, shape, r, &row[..shape.active_cols()], blinds[r]).to_affine()
            })
            .collect(),
    };
    (blinds, bounds, rows)
}

/// Compute the first linked proof's digest before its link/lookup phases.
/// Replay the same entropy stream for the final proof. This performs real
/// masked row commitments, without allocating matrix plans or proving a result
/// that would be discarded solely to learn this digest.
pub fn prepare_linked_phase1<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    wit: &Witness<F<C>>,
    rng: &mut SpikeRng,
    circuit: &dyn Circuit<F<C>>,
) -> [u8; 32] {
    let fill = vec![r1cs::RowFill::Values; shape.rows()];
    prepare_linked_phase1_built(shape, gens, inst, wit, &fill, rng, circuit)
}

/// [`prepare_linked_phase1`] of a witness exactly as its build wrote it:
/// `fill` ([`crate::uniform::UniformCircuit::build_rows`]) names the rows the
/// build never wrote, which are never read.
pub fn prepare_linked_phase1_built<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    wit: &Witness<F<C>>,
    fill: &[r1cs::RowFill],
    rng: &mut SpikeRng,
    circuit: &dyn Circuit<F<C>>,
) -> [u8; 32] {
    let rows = crate::kern::Rows::with_fill(&wit.w, shape.cols(), fill);
    linked_phase1_rows(shape, gens, inst, rows, rng, circuit).1
}

/// The first linked proof's first phase over a witness as its build wrote
/// it: the masked, blinded first-phase row commitments and the digest d they
/// give. The prover's copies of the mask rows and the row blinds are wiped
/// before the transcript is touched; the commitments are public (a proof
/// carries them unchanged).
fn linked_phase1_rows<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    w: crate::kern::Rows<'_, F<C>>,
    rng: &mut SpikeRng,
    circuit: &dyn Circuit<F<C>>,
) -> (Vec<Aff<C>>, [u8; 32]) {
    shape.check();
    // Only the rows holding product masks are copied (and zeroized).
    let mut w = Zeroizing::new(w);
    circuit.randomize_masks_rows(&mut w, rng);
    let (blinds, _, rows) = commit_first_phase(shape, gens, &w.views(), rng, circuit);
    drop(w);
    drop(blinds);
    let mut transcript = Transcript::<C>::new(shape.label.as_bytes());
    header(&mut transcript, shape, &inst.io);
    for row in &rows {
        transcript.point(b"row", row);
    }
    let _ = transcript.challenge_full(b"pair/d");
    let d = transcript.last_word().to_repr();
    (rows, d)
}

/// A caller can lend a witness for repeated proofs or hand over its wiping
/// guard when the opening is the last consumer of the private rows.
pub(crate) enum ProverWitness<'a, S: Scalar + zeroize::Zeroize> {
    Borrowed(&'a Witness<S>, &'a [r1cs::RowFill]),
    Owned(r1cs::WrittenWitness<S>),
    /// An owned witness kept as its layout-indexed rows after its first-phase
    /// commitments ([`retain_linked_witness`]).
    Packed(r1cs::PackedWitness<S>),
}

impl<S: Scalar + zeroize::Zeroize> ProverWitness<'_, S> {
    fn fill(&self) -> &[r1cs::RowFill] {
        match self {
            Self::Borrowed(_, rows) => rows,
            Self::Owned(witness) => witness.rows(),
            Self::Packed(witness) => witness.fill(),
        }
    }

    /// Cells of the witness half.
    fn cells(&self) -> usize {
        match self {
            Self::Borrowed(witness, _) => witness.w.len(),
            Self::Owned(witness) => witness.w.len(),
            Self::Packed(witness) => witness.cells(),
        }
    }

    fn prover_rows(&mut self, cols: usize) -> crate::kern::Rows<'_, S> {
        match self {
            Self::Borrowed(witness, fill) => crate::kern::Rows::with_fill(&witness.w, cols, fill),
            Self::Owned(witness) => {
                let (witness, fill) = witness.parts_mut();
                crate::kern::Rows::with_mutable_values(&mut witness.w, cols, fill)
            }
            Self::Packed(witness) => {
                let (packed_cols, fill, rows, presence) = witness.parts_mut();
                assert_eq!(packed_cols, cols, "the shape's columns");
                crate::kern::Rows::with_packed(cols, fill, rows, presence)
            }
        }
    }

    fn owned_bytes(&self) -> usize {
        match self {
            Self::Borrowed(..) => 0,
            Self::Owned(witness) => witness.allocation_bytes(),
            Self::Packed(witness) => witness.allocation_bytes(),
        }
    }
}

/// Commitments and transcript state for a single first linked proof. The
/// generators, instance, and circuit remain borrowed. The witness and its
/// public row layout stay coupled to the commitments, either borrowed or
/// owned. [`LinkedPhase1::prove_first`] consumes the preparation.
///
/// The saved entropy reader replays the same masks and row blinds as the
/// original preparation and is wiped on drop or unwind. The preparation wipes
/// its temporary masked rows and blinds before returning. An owned witness
/// retains its original wiping guard until the opening has consumed its rows.
#[must_use = "a retained first phase is only useful to the proof it prepares"]
pub struct LinkedPhase1<'a, C: PastaCurve> {
    shape: Shape,
    gens: &'a Gens<C>,
    inst: &'a Instance<F<C>>,
    witness: ProverWitness<'a, F<C>>,
    circuit: &'a dyn Circuit<F<C>>,
    /// The entropy stream at the position the preparation started from. Boxed:
    /// it stays at one address from the preparation to its wipe, and moving
    /// this value moves only the pointer.
    replay: Box<SpikeRng>,
    /// The first-phase row commitments, in row order.
    rows: Vec<Aff<C>>,
    d: [u8; 32],
}

/// [`prepare_linked_phase1_built`] that keeps its row commitments for the
/// proof: the same digest and the same draw from `rng`, which the caller's
/// stream is advanced by as before. The returned value proves once, over the
/// same arguments and the stream as it stood on entry, without committing the
/// first-phase rows again.
#[cfg(test)]
pub fn prepare_linked_phase1_retained<'a, C: PastaCurve>(
    shape: &Shape,
    gens: &'a Gens<C>,
    inst: &'a Instance<F<C>>,
    wit: &'a Witness<F<C>>,
    fill: &'a [r1cs::RowFill],
    rng: &mut SpikeRng,
    circuit: &'a dyn Circuit<F<C>>,
) -> LinkedPhase1<'a, C> {
    retain_linked_witness(
        shape,
        gens,
        inst,
        ProverWitness::Borrowed(wit, fill),
        rng,
        circuit,
    )
}

pub(crate) fn retain_linked_witness<'a, C: PastaCurve>(
    shape: &Shape,
    gens: &'a Gens<C>,
    inst: &'a Instance<F<C>>,
    mut witness: ProverWitness<'a, F<C>>,
    rng: &mut SpikeRng,
    circuit: &'a dyn Circuit<F<C>>,
) -> LinkedPhase1<'a, C> {
    // The proof replays the stream from its position before the commitments.
    let replay = Box::new(rng.clone());
    let (rows, d) = {
        let original = witness.prover_rows(shape.cols());
        linked_phase1_rows(shape, gens, inst, original.preview(), rng, circuit)
    };
    // The first phase is committed. An owned witness of a circuit that records
    // its public placement is kept from here to its opening as only its placed
    // cells (the same field elements); its dense rows are wiped and released.
    let witness = match (witness, circuit.row_presence()) {
        (ProverWitness::Owned(written), Some(presence)) => ProverWitness::Packed(
            r1cs::PackedWitness::from_written(written, presence, shape.active_cols())
                .expect("the built witness holds values only at its public layout's cells"),
        ),
        (witness, _) => witness,
    };
    LinkedPhase1 {
        shape: *shape,
        gens,
        inst,
        witness,
        circuit,
        replay,
        rows,
        d,
    }
}

impl<C: PastaCurve> LinkedPhase1<'_, C> {
    /// The first proof's phase-1 digest d, exactly
    /// [`prepare_linked_phase1_built`]'s.
    pub fn digest(&self) -> [u8; 32] {
        self.d
    }

    /// Bytes held from the preparation to the proof: this value, its stream
    /// reader, its commitments, and any witness storage the caller handed over.
    pub fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + std::mem::size_of::<SpikeRng>()
            + self.rows.capacity() * std::mem::size_of::<Aff<C>>()
            + self.witness.owned_bytes()
    }

    /// The first linked proof, given the second proof's `rho` and `R`: byte
    /// for byte [`prove_linked_built`]'s over the prepared arguments, the
    /// replayed stream and `Link::First { rho, r }`, with the first-phase
    /// rows committed once. Returns the proof, the squeezed d and R.
    #[cfg(test)]
    pub fn prove_first(self, rho: [u8; 32], r: [u8; 32]) -> (Proof<C>, [u8; 32], [u8; 32]) {
        let fixed = fixed_for(&self.shape, self.gens, self.circuit, &self.inst.io);
        self.prove_first_with_fixed(rho, r, &fixed)
    }

    /// Finish after the caller has assembled all fixed rows for this instance.
    pub(crate) fn prove_first_with_fixed(
        mut self,
        rho: [u8; 32],
        r: [u8; 32],
        fixed: &[Aff<C>],
    ) -> (Proof<C>, [u8; 32], [u8; 32]) {
        if crate::prof::memory_enabled() {
            println!(
                "prover retained first phase {}: {} row commitments, {} B held since its preparation",
                self.shape.label,
                self.rows.len(),
                self.retained_bytes()
            );
        }
        let rows = std::mem::take(&mut self.rows);
        let (proof, _, out) = prove_rows(
            &self.shape,
            self.gens,
            self.inst,
            self.witness,
            &mut self.replay,
            Cheat::Honest,
            true,
            &[],
            &Link::First { rho, r },
            self.circuit,
            fixed,
            Some(rows),
        );
        let (word, r) = out.expect("linked proof");
        (proof, word, r)
    }
}

#[allow(clippy::too_many_arguments)]
fn prove_inner<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    wit: &Witness<F<C>>,
    rng: &mut SpikeRng,
    cheat: Cheat,
    separated: bool,
    claims: &[Claim<C>],
    link: &Link,
    circuit: &dyn Circuit<F<C>>,
    fixed: &[Aff<C>],
) -> (Proof<C>, Timings, Option<([u8; 32], [u8; 32])>) {
    let rows = vec![r1cs::RowFill::Values; shape.rows()];
    prove_rows(
        shape,
        gens,
        inst,
        ProverWitness::Borrowed(wit, &rows),
        rng,
        cheat,
        separated,
        claims,
        link,
        circuit,
        fixed,
        None,
    )
}

/// Prove over the supplied witness and row layout. A caller with an
/// unrestricted witness supplies [`r1cs::RowFill::Values`] for each row.
///
/// `phase1` (only [`LinkedPhase1::prove_first`] gives it) holds this proof's
/// own first-phase row commitments, made by its preparation over this
/// witness, row account, generators and circuit from `rng`'s stream at this
/// position. The masks and blinds are then regenerated in the same order and
/// the first-phase rows are not committed again.
#[allow(clippy::too_many_arguments)]
fn prove_rows<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    mut witness: ProverWitness<'_, F<C>>,
    rng: &mut SpikeRng,
    cheat: Cheat,
    separated: bool,
    claims: &[Claim<C>],
    link: &Link,
    circuit: &dyn Circuit<F<C>>,
    fixed: &[Aff<C>],
    phase1: Option<Vec<Aff<C>>>,
) -> (Proof<C>, Timings, Option<([u8; 32], [u8; 32])>) {
    shape.check();
    let (cells, fill) = (witness.cells(), witness.fill());
    if crate::prof::memory_enabled() {
        // The witness rows by the build's public account only; no private
        // value is read or counted.
        let rows_of = |kind: r1cs::RowFill| fill.iter().filter(|f| **f == kind).count();
        println!(
            "prover accounting {} sx {} sw {}: {}; witness rows: values {}, never written {}, padding {}, of {}",
            shape.label,
            shape.sx,
            shape.sw(),
            circuit.memory_note(),
            rows_of(r1cs::RowFill::Values),
            rows_of(r1cs::RowFill::Zero),
            rows_of(r1cs::RowFill::Unit),
            fill.len()
        );
    }
    let mem = crate::prof::MemTrace::start();
    let prove_clock = Instant::now();
    let mark = |name: &'static str| {
        if let Some(m) = &mem {
            m.mark(name);
        }
    };
    let (rows_n, cols, active) = (shape.rows(), shape.cols(), shape.active_cols());
    // Trailing fixed rows: committed in the key, blind 0, not in the proof.
    let rows_c = rows_n - fixed.len();
    let (outer_off, inner_off) = tail_offsets(shape);
    let mut timings = Timings::default();
    let mut t = Transcript::<C>::new(shape.label.as_bytes());
    header(&mut t, shape, &inst.io);
    // The witness half of z = (w || io) as Hyrax rows: the caller's, except
    // the rows the prover writes (masks, the link phase, the second phase),
    // which it copies. The public half is the io, zero beyond it.
    let half = 1usize << shape.sw();
    assert_eq!(cells, half, "witness length");
    assert!(
        fill.iter()
            .enumerate()
            .all(|(r, f)| *f != r1cs::RowFill::Unit || r >= rows_c),
        "only fixed rows are padding rows"
    );
    let mut zw = witness.prover_rows(cols);
    crate::prof::time("c.masks", || circuit.randomize_masks_rows(&mut zw, rng));
    mark("z");

    // Hyrax rows: phase 1, then (after its challenges) phase 2.
    let clock = Instant::now();
    *COMMIT_SPLIT.lock().unwrap() = [0.0; 3];
    assert_eq!(fixed.len(), circuit.fixed_rows(shape));
    let (row_blinds, bounds, mut rows) = match phase1 {
        // This proof's preparation committed these rows over the same masked
        // witness and blinds: the blinds are drawn again in order (the masks
        // were, just above) and the commitments are not recomputed.
        Some(rows) => {
            let blinds = first_phase_blinds::<C>(shape, rng, circuit);
            assert_eq!(
                rows.len(),
                circuit.phase1_rows(shape),
                "one retained commitment per first-phase row"
            );
            (blinds, circuit.row_bounds(shape), rows)
        }
        None => commit_first_phase(shape, gens, &zw.views(), rng, circuit),
    };
    mark("phase1");
    let commit = |w: &[crate::kern::RowView<'_, F<C>>],
                  range: std::ops::Range<usize>,
                  helpers: bool|
     -> Vec<Aff<C>> {
        match &bounds {
            Some(b) => commit_row_views(gens, shape, w, range, b, &row_blinds, helpers),
            None => range
                .map(|r| {
                    let row = match w[r] {
                        crate::kern::RowView::Dense(row) => row,
                        crate::kern::RowView::Empty => &[][..],
                        crate::kern::RowView::Packed(_) => {
                            panic!("a layout-indexed row commits at its public bound")
                        }
                    };
                    commit_row(gens, shape, r, &row[..active], row_blinds[r]).to_affine()
                })
                .collect(),
        }
    };
    let p1 = circuit.phase1_rows(shape);
    timings.phase1 = clock.elapsed().as_secs_f64();
    crate::prof::add("c.phase1", timings.phase1);
    for row in &rows {
        t.point(b"row", row);
    }
    // The link's word, then the link phase (values that follow rho), R and
    // the link's io (rho and R).
    let word = link_word(&mut t, link);
    let pl = circuit.link_rows(shape);
    let mut r_link = None;
    let link_io = match word {
        None => Vec::new(),
        Some((_, rho)) => {
            if pl > 0 {
                circuit.fill_link_rows(&rho, &mut zw);
            }
            let r = link_value(link, &rho, circuit.binding_r_rows(&zw));
            r_link = Some(r);
            circuit.link_io(&rho, &r)
        }
    };
    if pl > 0 {
        assert!(word.is_some(), "a link phase needs a link");
        let rows_l = commit(&zw.views(), p1..p1 + pl, false);
        for row in &rows_l {
            t.point(b"row", row);
        }
        rows.extend(rows_l);
    }
    mark("link");
    let ch2: Vec<F<C>> = (0..circuit.phase2_challenges())
        .map(|_| t.challenge_full(b"phase2"))
        .collect();
    *crate::sparse::LAST_BUILD.lock().unwrap() = (0.0, 0.0);
    let clock_rel = Instant::now();
    let mut rel = circuit.instantiate_rows(shape, &ch2, &mut zw);
    timings.instantiate = clock_rel.elapsed().as_secs_f64();
    mark("instantiate");
    // Late io: fixed by the second phase, absorbed before its rows.
    let late = circuit.late_values_rows(&zw);
    if !late.is_empty() {
        t.scalar(b"late", &crate::fs::io_digest(&late));
    }
    let inst_full = Instance {
        io: io_with_late(
            &r1cs::io_with_link(&inst.io, &link_io),
            &circuit.late_slots(),
            &late,
        ),
    };
    let inst = &inst_full;
    (timings.helpers, timings.matrices) = *crate::sparse::LAST_BUILD.lock().unwrap();
    let rows2 = crate::prof::time("c.phase2", || {
        commit(
            &zw.views(),
            p1 + pl..rows_c,
            circuit.phase2_challenges() > 0,
        )
    });
    for row in rows2.iter().chain(fixed) {
        t.point(b"row", row);
    }
    rows.extend(rows2);
    rows.extend(fixed.iter().copied());
    mark("phase2");
    let link_out = link_r(&mut t, word, r_link);
    timings.commit = clock.elapsed().as_secs_f64() - timings.instantiate;
    timings.split = *COMMIT_SPLIT.lock().unwrap();

    // Outer sumcheck, eq-factored, committed rounds.
    let clock = Instant::now();
    let tau: Vec<F<C>> = tau_challenges(&mut t, shape);
    // AdaptiveWitness: after tau, shift one witness column in every row by J
    // so that the tau-weighted error vanishes; carry J G[col] in round 0.
    let mut adaptive: Option<(usize, F<C>)> = None;
    if cheat == Cheat::AdaptiveWitness {
        let full = zw.to_vec();
        let (col, shift) = adaptive_shift(shape, &full, &tau);
        adaptive = Some((col, shift));
        zw.write_back(&shifted(shape, &full, col, shift));
    }
    let z_tail = inst.io.clone();
    let zv = crate::kern::ZView {
        rows: &zw,
        tail: &z_tail,
    };
    let old_kernels = ipa::old_kernels();
    // An honest prover's first outer round has zero Boolean points (the
    // relation holds on every row); `ZKS_OUTER=exact` computes them anyway.
    let assume_satisfied = cheat == Cheat::Honest;
    // A satisfied relation that computes rows on demand never holds its
    // unfolded Az, Bz, Cz: the first round and its fold stream them a chunk
    // of rows at a time.
    let stream = assume_satisfied
        && !old_kernels
        && rel.abc_ranges(shape, &zv, &[], [false; 3], &mut Default::default());
    let (mut a, mut b, mut c) = if stream {
        (Vec::new(), Vec::new(), Vec::new())
    } else {
        crate::prof::time("o.abc", || rel.abc_rows(shape, &zv))
    };
    mark("abc");
    let mut cancel_d0: Option<C> = None;
    // Each hiding commitment keeps its opening only until the batched IPA
    // witness is formed. Size the blinds before writing any secret scalars.
    let round_count = outer_off.len() + inner_off.len();
    let mut tail_values: Vec<Zeroizing<Vec<F<C>>>> = Vec::with_capacity(round_count);
    let mut round_blinds = Zeroizing::new(Vec::with_capacity(round_count));
    let mut outer = Vec::new();
    let mut rx: Vec<Vec<F<C>>> = Vec::new();
    let mut position = 0;
    let extent = rel.constraint_extent(shape);
    for (i, &k) in shape.outer_blocks().iter().enumerate() {
        let extender = Extender::new(k);
        let basis = crate::kern::Basis::new(k);
        let e_low = crate::prof::time("o.eq", || eq_table(&tau[position + k..]));
        let streamed = stream && i == 0;
        let low = (1usize << shape.sx) >> k;
        let covered = crate::kern::OuterRows::new(low, k, extent);
        let corners = |js: std::ops::Range<usize>, mats: [bool; 3], out: &mut [Vec<F<C>>; 3]| {
            let ranges: Vec<std::ops::Range<usize>> = (0..covered.corners(js.start))
                .map(|hi| hi * low + js.start..hi * low + js.end)
                .collect();
            rel.abc_ranges(shape, &zv, &ranges, mats, out);
        };
        let values = crate::prof::time("o.round", || {
            Zeroizing::new(if old_kernels {
                round_values(&extender, &a, &b, Some(&c), Some(&e_low))
            } else if streamed {
                crate::kern::outer_round_streamed(&basis, covered, &e_low, &corners)
            } else {
                crate::kern::outer_round(&basis, &a, &b, &c, &e_low, i == 0 && assume_satisfied)
            })
        });
        let mut blind = Zeroizing::new(rng.scalar::<F<C>>());
        let mut commitment = crate::prof::time("o.commit", || {
            commit_values(gens, outer_off[i], &values, *blind)
        });
        match (cheat, i) {
            (Cheat::CancelRound, 0) => {
                commitment = C::from(gens.h) * *blind;
                cancel_d0 = Some(commitment);
            }
            (Cheat::CancelRound, 1) => {
                // Retroactive q_0 = t_0 + J: Boolean sum 0, q_0(r_0) = t_0(r_0).
                let q0 = Zeroizing::new(forged_round(
                    &tail_values[0],
                    &tau[..shape.outer_blocks()[0]],
                    &rx[0],
                ));
                let d0 = cancel_d0.expect("round 0 sent");
                commitment = commitment + commit_values(gens, outer_off[0], &q0, F::<C>::ZERO) - d0;
                *blind -= round_blinds[0];
                tail_values[0] = q0;
            }
            (Cheat::AdaptiveWitness, 0) => {
                let (col, shift) = adaptive.expect("shift chosen");
                commitment += C::from(gens.g[col]) * shift;
            }
            _ => {}
        }
        let commitment = commitment.to_affine();
        t.point(b"outer", &commitment);
        let r: Vec<F<C>> = round_challenges(&mut t, k);
        let fold_clock = Instant::now();
        if old_kernels {
            a = fold_top(&a, &r);
            b = fold_top(&b, &r);
            c = fold_top(&c, &r);
        } else if streamed {
            [a, b, c] = crate::kern::fold_top_streamed(covered, &r, &corners);
        } else {
            a = crate::kern::fold_top(&a, &r, None);
            b = crate::kern::fold_top(&b, &r, None);
            c = crate::kern::fold_top(&c, &r, None);
        }
        crate::prof::add("o.fold", fold_clock.elapsed().as_secs_f64());
        outer.push(commitment);
        tail_values.push(values);
        round_blinds.push(*blind);
        rx.push(r);
        position += k;
    }
    let v = [a[0], b[0], c[0]];
    for value in &v {
        t.scalar(b"v", value);
    }
    let rabc: [F<C>; 3] = rabc_challenges(&mut t);
    // The gather's plan and index served only the outer rounds.
    rel.outer_done();
    timings.outer = clock.elapsed().as_secs_f64();
    mark("outer");

    // Inner sumcheck over z, committed rounds.
    let clock = Instant::now();
    let rx_all = rx.concat();
    let mut rel = Some(rel);
    let (mut m, mut z): (Vec<F<C>>, Vec<F<C>>) = (Vec::new(), Vec::new());
    if old_kernels {
        let rel = rel.take().expect("the relation");
        m = crate::prof::time("i.mtable", || {
            rel.m_table_split_at(shape, &rx_all, rabc[0], rabc[1], rabc[2])
        })
        .to_full();
        z = (0..2 * half).map(|i| zv.get(i)).collect();
        mark("mtable");
    }
    // After a fold: which runs of the folded z may hold anything, by its
    // public layout (rows the build never wrote, the public half beyond the
    // io). The folded M is public; a private value is never tested for zero.
    let mut z_live: Option<crate::kern::Live> = None;
    let mut first_z = None;
    let mut inner = Vec::new();
    let mut ry = Vec::new();
    let mut start = 0;
    for (i, &k) in shape.inner_blocks().iter().enumerate() {
        let extender = Extender::new(k);
        let basis = crate::kern::Basis::new(k);
        // Commits a round's values and draws its challenges.
        let mut round = |values: Zeroizing<Vec<F<C>>>| -> Vec<F<C>> {
            let blind = Zeroizing::new(rng.scalar::<F<C>>());
            let commitment = crate::prof::time("i.commit", || {
                commit_values(gens, inner_off[i], &values, *blind).to_affine()
            });
            t.point(b"inner", &commitment);
            let r: Vec<F<C>> = inner_challenges(&mut t, shape, start, k);
            inner.push(commitment);
            tail_values.push(values);
            round_blinds.push(*blind);
            ry.push(r.clone());
            r
        };
        let support = if old_kernels {
            let values = crate::prof::time("i.round", || {
                Zeroizing::new(round_values(&extender, &m, &z, None, None))
            });
            let r = round(values);
            let fold_clock = Instant::now();
            m = fold_top(&m, &r);
            z = fold_top(&z, &r);
            crate::prof::add("i.fold", fold_clock.elapsed().as_secs_f64());
            None
        } else if let Some(rel) = rel.take() {
            // The first round: the relation gives its values over z's dense
            // (masked witness) and public halves and M(r_x, .) folded by the
            // round's challenges; the uniform relation never holds M whole.
            // The opening uses the folded matrix value from here on.
            let first = rel.m_first_inner(shape, &rx_all, rabc, &basis, &zv, &mut round);
            mark("mtable");
            m = first.m;
            let fold_clock = Instant::now();
            // Large first folds need not coexist as two dense field arrays.
            // The next round reads the private fold twice over its public
            // support, then materializes only its smaller second fold.
            if let Some(support) = first.support.as_ref()
                && crate::kern::large_private_fold::<F<C>>(m.len())
            {
                first_z = Some(crate::kern::FoldedWitness::new(&zv, &first.r, support));
            } else {
                z = crate::kern::fold_top(&zv, &first.r, first.support.as_ref());
            }
            crate::prof::add("i.fold", fold_clock.elapsed().as_secs_f64());
            first.support
        } else {
            let (next_z, support) = if let Some(folded) = first_z.take() {
                advance_inner_round(&basis, k, &mut m, &folded, &mut round)
            } else {
                let live = z_live.as_ref().expect("the folded witness's live runs");
                advance_inner_round(
                    &basis,
                    k,
                    &mut m,
                    &crate::kern::Masked::new(&z, live),
                    &mut round,
                )
            };
            z = next_z;
            support
        };
        if !old_kernels {
            z_live = Some(support.as_ref().map_or_else(
                || crate::kern::Live::dense(z.len()),
                crate::kern::Support::folded_live,
            ));
        }
        start += k;
    }
    drop(first_z);
    let alpha: F<C> = t.challenge(b"alpha");
    let gamma: F<C> = gamma_challenge(&mut t, separated);
    timings.inner = clock.elapsed().as_secs_f64();
    mark("inner");

    // One opening IPA for the batched relation.
    let clock = Instant::now();
    let ch = Challenges {
        tau,
        rx,
        v,
        rabc,
        ry,
        alpha,
        gamma,
    };
    let clock_rel = Instant::now();
    // M(r_x, r_y): the folded table's one value (no matrix program run).
    assert_eq!(m.len(), 1, "the inner rounds bind every variable");
    let relation = relation_at(shape, &ch, &inst.io, &ch.ry.concat(), m[0]);
    let weights = dense_weights(shape, &ch, &relation);
    let eq_row = &relation.eq_row;
    timings.relation = clock_rel.elapsed().as_secs_f64();
    let powers = gamma_powers(gamma, tail_values.len());
    let x_clock = Instant::now();
    let mut x = Zeroizing::new(vec![F::<C>::ZERO; cols]);
    // Rows the caller never wrote: a zero row adds nothing, a padding row its
    // weight at column 0. A layout-indexed row adds its placed cells.
    let views = zw.views();
    let read: Vec<(F<C>, &[F<C>])> = (0..rows_n)
        .filter_map(|r| match views[r] {
            crate::kern::RowView::Dense(row) => Some((eq_row[r], row)),
            crate::kern::RowView::Empty | crate::kern::RowView::Packed(_) => None,
        })
        .collect();
    let unit: F<C> = (0..rows_n)
        .filter(|r| zw.is_unit_row(*r))
        .map(|r| eq_row[r])
        .sum();
    x[..active]
        .par_iter_mut()
        .enumerate()
        .for_each(|(col, value)| {
            *value = read.iter().map(|(e, row)| *e * row[col]).sum();
        });
    for (r, view) in views.iter().enumerate() {
        if let crate::kern::RowView::Packed(row) = view {
            row.add_scaled_into(eq_row[r], &mut x[..active]);
        }
    }
    drop(read);
    drop(views);
    // The opening scalar vector now holds the last contribution from the
    // masked witness rows. Erase owned rows before allocating IPA scratch.
    let owned_rows = zw.owned();
    zw.zeroize_owned();
    drop(zw);
    // x now contains the last contribution of the private witness.
    // Consuming the guard wipes its written rows before IPA creates its scratch.
    drop(witness);
    x[0] += unit;
    crate::prof::add("p.xrow", x_clock.elapsed().as_secs_f64());
    for ((offset, values), power) in outer_off
        .iter()
        .chain(&inner_off)
        .zip(tail_values)
        .zip(&powers)
    {
        for (p, value) in slot_positions(grid_vars(values.len()))
            .iter()
            .zip(values.iter())
        {
            x[offset + p] = *power * value;
        }
    }
    let blind = Zeroizing::new(
        eq_row
            .iter()
            .zip(row_blinds.iter())
            .map(|(e, r)| *e * r)
            .sum::<F<C>>()
            + round_blinds
                .iter()
                .zip(&powers)
                .map(|(b, p)| *b * p)
                .sum::<F<C>>(),
    );
    drop(row_blinds);
    drop(round_blinds);
    let rounds: Vec<Aff<C>> = outer.iter().chain(&inner).copied().collect();
    let p = crate::prof::time("p.combined", || {
        combined_commitment::<C>(&rows, &rounds, eq_row, gamma)
    });
    let ipa = crate::prof::time("p.ipa", || {
        ipa::prove(
            gens,
            &mut t,
            &p,
            std::mem::take(&mut *x),
            weights,
            relation.kappa,
            *blind,
            rng,
            claims,
            |us| relation.folded_weight(shape, &ch, us),
        )
    });
    timings.open = clock.elapsed().as_secs_f64();
    mark("open");
    if crate::prof::enabled() {
        println!(
            "prover time {} sx {} rows {}: {:.3} s",
            shape.label,
            shape.sx,
            shape.rows(),
            prove_clock.elapsed().as_secs_f64()
        );
    }
    if let Some(m) = mem {
        println!(
            "{}",
            m.finish(&format!(
                "{} sx {} sw {} rows {}",
                shape.label,
                shape.sx,
                shape.sw(),
                shape.rows()
            ))
        );
        println!("    prof ms: {}", crate::prof::line());
        println!(
            "prover accounting after {} sx {}: {}; prover-owned witness rows {} of {}",
            shape.label,
            shape.sx,
            circuit.memory_note(),
            owned_rows,
            rows_n
        );
    }

    rows.truncate(rows_c);
    (
        Proof {
            rows,
            late,
            outer,
            v,
            inner,
            ipa,
        },
        timings,
        link_out,
    )
}

/// One inner round over `(m, z)`: its values, and the support (which corners
/// of the round's variables may hold anything, from public information only)
/// its fold reuses. The public half of z is zero beyond the public inputs,
/// rows the build never wrote are empty, and M is public; the witness's
/// values never decide the schedule.
fn inner_values<
    S: Field + zeroize::Zeroize,
    M: crate::kern::Table<S> + ?Sized,
    Z: crate::kern::Table<S> + ?Sized,
>(
    basis: &crate::kern::Basis,
    k: usize,
    m: &M,
    z: &Z,
) -> (Zeroizing<Vec<S>>, Option<crate::kern::Support>) {
    let support = (m.len() >> k >= crate::kern::SEGMENT)
        .then(|| crate::prof::time("i.support", || crate::kern::support(k, m, z)));
    let values = crate::prof::time("i.round", || {
        Zeroizing::new(crate::kern::inner_round(basis, m, z, support.as_ref()))
    });
    (values, support)
}

/// Commit an inner round and replace both folded tables. The first private
/// table can be recomputed on read, and subsequent ones are materialized.
fn advance_inner_round<S: Field + zeroize::Zeroize, Z: crate::kern::Table<S>>(
    basis: &crate::kern::Basis,
    k: usize,
    matrix: &mut Vec<S>,
    witness: &Z,
    round: &mut impl FnMut(Zeroizing<Vec<S>>) -> Vec<S>,
) -> (Vec<S>, Option<crate::kern::Support>) {
    let (values, support) = inner_values(basis, k, &crate::kern::Public(matrix), witness);
    let r = round(values);
    let clock = Instant::now();
    *matrix = crate::kern::fold_top(matrix, &r, support.as_ref());
    let z = crate::kern::fold_top(witness, &r, support.as_ref());
    crate::prof::add("i.fold", clock.elapsed().as_secs_f64());
    (z, support)
}

/// Honest-prover sanity check of the batched relation (used by tests).
pub fn relation_holds<C: PastaCurve>(
    shape: &Shape,
    inst: &Instance<F<C>>,
    wit: &Witness<F<C>>,
) -> bool {
    let (a, b, c) = r1cs::abc(shape, &wit.w);
    let _ = inst;
    a.iter().zip(&b).zip(&c).all(|((a, b), c)| *a * b == *c)
}

pub fn verify<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    bytes: &[u8],
) -> Result<(), String> {
    verify_inner(
        shape,
        gens,
        inst,
        bytes,
        true,
        &[],
        &Link::None,
        &ToyCircuit,
        &[],
    )
    .map(|_| ())
}

pub fn verify_with_claims<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    bytes: &[u8],
    claims: &[Claim<C>],
) -> Result<(), String> {
    verify_inner(
        shape,
        gens,
        inst,
        bytes,
        true,
        claims,
        &Link::None,
        &ToyCircuit,
        &[],
    )
    .map(|_| ())
}

/// [`prove_linked_circuit`] of a witness exactly as its build wrote it:
/// `fill` ([`crate::uniform::UniformCircuit::build_rows`]) names the rows the
/// build never wrote, which the prover never reads. The proof is the same as
/// [`prove_linked_circuit`]'s of that witness.
#[allow(clippy::too_many_arguments)]
#[cfg(test)]
pub fn prove_linked_built<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    wit: &Witness<F<C>>,
    fill: &[r1cs::RowFill],
    rng: &mut SpikeRng,
    link: &Link,
    circuit: &dyn Circuit<F<C>>,
) -> (Proof<C>, [u8; 32], [u8; 32]) {
    let fixed = fixed_for(shape, gens, circuit, &inst.io);
    prove_linked_witness(
        shape,
        gens,
        inst,
        ProverWitness::Borrowed(wit, fill),
        rng,
        link,
        circuit,
        &fixed,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn prove_linked_witness<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    witness: ProverWitness<'_, F<C>>,
    rng: &mut SpikeRng,
    link: &Link,
    circuit: &dyn Circuit<F<C>>,
    fixed: &[Aff<C>],
) -> (Proof<C>, [u8; 32], [u8; 32]) {
    let (proof, _, out) = prove_rows(
        shape,
        gens,
        inst,
        witness,
        rng,
        Cheat::Honest,
        true,
        &[],
        link,
        circuit,
        fixed,
        None,
    );
    let (word, r) = out.expect("linked proof");
    (proof, word, r)
}

/// Verifies a linked proof; returns the link's squeezed word (d or rho).
/// A linked circuit proof (`Link::First` or `Second`): the proof and the
/// link's squeezed word (d or rho) and R.
pub fn prove_linked_circuit<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    wit: &Witness<F<C>>,
    rng: &mut SpikeRng,
    link: &Link,
    circuit: &dyn Circuit<F<C>>,
) -> (Proof<C>, [u8; 32], [u8; 32]) {
    let fixed = fixed_for(shape, gens, circuit, &inst.io);
    let (proof, _, out) = prove_inner(
        shape,
        gens,
        inst,
        wit,
        rng,
        Cheat::Honest,
        true,
        &[],
        link,
        circuit,
        &fixed,
    );
    let (word, r) = out.expect("linked proof");
    (proof, word, r)
}

/// Verifies a linked circuit proof; returns the link's squeezed word.
pub fn verify_linked_circuit<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    bytes: &[u8],
    link: &Link,
    circuit: &dyn Circuit<F<C>>,
) -> Result<[u8; 32], String> {
    verify_linked_circuit_with_io(shape, gens, inst, bytes, link, circuit, None)
        .map(|verified| verified.word)
}

/// Link word and complete public inputs from one successfully verified proof.
pub(crate) struct VerifiedLink<S> {
    /// The transcript word bound to the other proof of the pair.
    pub word: [u8; 32],
    /// Public inputs used for the final relation, including link and late slots.
    pub io: Vec<S>,
}

/// Also retain the exact early, link and late inputs used in the verified relation.
pub(crate) fn verify_linked_circuit_with_io<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    bytes: &[u8],
    link: &Link,
    circuit: &dyn Circuit<F<C>>,
    mounted_key: Option<&[Aff<C>]>,
) -> Result<VerifiedLink<F<C>>, String> {
    verify_linked_circuit_deciding::<C, ()>(shape, gens, inst, bytes, link, circuit, mounted_key)
        .map(|(verified, ())| verified)
}

/// Verify a linked circuit proof. The wallet may retain the checked generator
/// blocks for its subsequent predecessor fold.
pub(crate) fn verify_linked_circuit_deciding<
    C: PastaCurve,
    D: crate::generator_claim::GeneratorDecision<C>,
>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    bytes: &[u8],
    link: &Link,
    circuit: &dyn Circuit<F<C>>,
    mounted_key: Option<&[Aff<C>]>,
) -> Result<(VerifiedLink<F<C>>, D), String> {
    let fixed = fixed_for_instance(shape, gens, circuit, &inst.io, mounted_key)?;
    verify_inner_deciding::<C, D>(shape, gens, inst, bytes, true, &[], link, circuit, &fixed)
        .map(|(o, decision)| (o.expect("linked"), decision))
}

pub fn verify_linked<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    bytes: &[u8],
    claims: &[Claim<C>],
    link: &Link,
) -> Result<[u8; 32], String> {
    verify_inner(
        shape,
        gens,
        inst,
        bytes,
        true,
        claims,
        link,
        &ToyCircuit,
        &[],
    )
    .map(|o| o.expect("linked").word)
}

pub fn verify_unseparated<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    bytes: &[u8],
) -> Result<(), String> {
    verify_inner(
        shape,
        gens,
        inst,
        bytes,
        false,
        &[],
        &Link::None,
        &ToyCircuit,
        &[],
    )
    .map(|_| ())
}

fn verify_inner<C: PastaCurve>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    bytes: &[u8],
    separated: bool,
    claims: &[Claim<C>],
    link: &Link,
    circuit: &dyn Circuit<F<C>>,
    fixed: &[Aff<C>],
) -> Result<Option<VerifiedLink<F<C>>>, String> {
    verify_inner_deciding::<C, ()>(
        shape, gens, inst, bytes, separated, claims, link, circuit, fixed,
    )
    .map(|(result, ())| result)
}

fn verify_inner_deciding<C: PastaCurve, D: crate::generator_claim::GeneratorDecision<C>>(
    shape: &Shape,
    gens: &Gens<C>,
    inst: &Instance<F<C>>,
    bytes: &[u8],
    separated: bool,
    claims: &[Claim<C>],
    link: &Link,
    circuit: &dyn Circuit<F<C>>,
    fixed: &[Aff<C>],
) -> Result<(Option<VerifiedLink<F<C>>>, D), String> {
    shape.check();
    let nf = circuit.fixed_rows(shape);
    if nf > shape.rows() || fixed.len() != nf || circuit.wallet_rows() > nf {
        return Err("invalid fixed-row commitments".into());
    }
    let wallet = wallet_commitments::<C>(circuit, &inst.io)?;
    if fixed.get(..wallet.len()) != Some(wallet.as_slice()) {
        return Err("cached wallet commitments do not match instance io".into());
    }
    let slots = circuit.late_slots();
    let mut proof =
        Proof::<C>::from_bytes_rows(shape, shape.rows() - fixed.len(), slots.len(), bytes)
            .ok_or("encoding")?;
    proof.rows.extend(fixed.iter().copied());
    let mut t = Transcript::<C>::new(shape.label.as_bytes());
    header(&mut t, shape, &inst.io);
    let p1 = circuit.phase1_rows(shape);
    for row in &proof.rows[..p1] {
        t.point(b"row", row);
    }
    let word = link_word(&mut t, link);
    let r_link = word.map(|(_, rho)| link_value(link, &rho, None));
    let link_io = match (word, r_link) {
        (Some((_, rho)), Some(r)) => circuit.link_io(&rho, &r),
        _ => Vec::new(),
    };
    let pl = circuit.link_rows(shape);
    if pl > 0 && word.is_none() {
        return Err("a link phase needs a link".into());
    }
    for row in &proof.rows[p1..p1 + pl] {
        t.point(b"row", row);
    }
    let ch2: Vec<F<C>> = (0..circuit.phase2_challenges())
        .map(|_| t.challenge_full(b"phase2"))
        .collect();
    let rel = circuit.instantiate(shape, &ch2, None);
    if !proof.late.is_empty() {
        t.scalar(b"late", &crate::fs::io_digest(&proof.late));
    }
    let io_full = io_with_late(&r1cs::io_with_link(&inst.io, &link_io), &slots, &proof.late);
    for row in &proof.rows[p1 + pl..] {
        t.point(b"row", row);
    }
    let link_out = link_r(&mut t, word, r_link);
    let tau: Vec<F<C>> = tau_challenges(&mut t, shape);
    let mut rx = Vec::new();
    for (commitment, &k) in proof.outer.iter().zip(&shape.outer_blocks()) {
        t.point(b"outer", commitment);
        rx.push(round_challenges(&mut t, k));
    }
    for value in &proof.v {
        t.scalar(b"v", value);
    }
    let rabc: [F<C>; 3] = rabc_challenges(&mut t);
    let mut ry = Vec::new();
    let mut start = 0;
    for (commitment, &k) in proof.inner.iter().zip(&shape.inner_blocks()) {
        t.point(b"inner", commitment);
        ry.push(inner_challenges(&mut t, shape, start, k));
        start += k;
    }
    let alpha: F<C> = t.challenge(b"alpha");
    let gamma: F<C> = gamma_challenge(&mut t, separated);
    let ch = Challenges {
        tau,
        rx,
        v: proof.v,
        rabc,
        ry,
        alpha,
        gamma,
    };
    let opening = relation(shape, &ch, &io_full, rel.as_ref());
    let rounds: Vec<Aff<C>> = proof.outer.iter().chain(&proof.inner).copied().collect();
    let p = combined_commitment::<C>(&proof.rows, &rounds, &opening.eq_row, gamma);
    let decision = ipa::verify::<C, D>(
        gens,
        &mut t,
        &p,
        shape.cols(),
        opening.kappa,
        &proof.ipa,
        claims,
        |us| opening.folded_weight(shape, &ch, us),
    )?;
    Ok((
        link_out.map(|(word, _)| VerifiedLink { word, io: io_full }),
        decision,
    ))
}

/// `q_0 = t_0 + J` with `sum_y eq(tau_0, y) q_0(y) = 0` and `q_0(r_0) = t_0(r_0)`:
/// `J` sits on the all-zero and all-two grid points.
fn forged_round<S: ff::PrimeField>(t0: &[S], tau0: &[S], r0: &[S]) -> Vec<S> {
    let k = tau0.len();
    let eq_tau = eq_table(tau0);
    let sum: S = boolean_positions(k)
        .iter()
        .zip(&eq_tau)
        .map(|(&g, e)| *e * t0[g])
        .sum();
    let weights = grid_weights(r0);
    let (zero, two) = (0, pow3(k) - 1);
    let j_zero = -sum * eq_tau[0].invert().expect("eq weight");
    let j_two = -weights[zero] * j_zero * weights[two].invert().expect("lagrange weight");
    let mut q0 = t0.to_vec();
    q0[zero] += j_zero;
    q0[two] += j_two;
    q0
}

fn shifted<S: Scalar>(shape: &Shape, w: &[S], col: usize, shift: S) -> Vec<S> {
    let mut out = w.to_vec();
    for r in 0..shape.rows() {
        out[r * shape.cols() + col] += shift;
    }
    out
}

fn weighted_error<S: Scalar>(shape: &Shape, w: &[S], eq_tau: &[S]) -> S {
    let (a, b, c) = r1cs::abc(shape, w);
    a.iter()
        .zip(&b)
        .zip(&c)
        .zip(eq_tau)
        .map(|(((a, b), c), e)| *e * (*a * b - c))
        .sum()
}

/// A column and shift `J` making `sum_x eq(tau, x) (Az Bz - Cz)(x) = 0`.
fn adaptive_shift<S: Scalar>(shape: &Shape, w: &[S], tau: &[S]) -> (usize, S) {
    let eq_tau = eq_table(tau);
    let two = S::from(2);
    for col in 0..shape.active_cols() {
        let e: Vec<S> = (0..3)
            .map(|j| weighted_error(shape, &shifted(shape, w, col, S::from(j)), &eq_tau))
            .collect();
        let quadratic = (e[2] - e[1].double() + e[0]) * two.invert().unwrap();
        let linear = e[1] - e[0] - quadratic;
        let root = if bool::from(quadratic.is_zero()) {
            linear.invert().into_option().map(|inv| -e[0] * inv)
        } else {
            let disc = linear.square() - quadratic * e[0] * S::from(4);
            disc.sqrt()
                .into_option()
                .map(|s| (s - linear) * (quadratic.double()).invert().unwrap())
        };
        if let Some(shift) = root {
            let check = weighted_error(shape, &shifted(shape, w, col, shift), &eq_tau);
            assert!(bool::from(check.is_zero()), "shift solves the quadratic");
            return (col, shift);
        }
    }
    panic!("no adaptive shift found");
}

#[cfg(test)]
mod wallet_input_tests {
    use super::*;
    use iroha_pasta::{Ep as Pallas, Eq as Vesta};

    /// A small real proof relation whose final witness row is supplied by
    /// the instance as a wallet commitment. No lookup/certificate fixture
    /// is needed to exercise the verifier's public-input boundary.
    struct WalletToy;

    impl<S: Scalar> Circuit<S> for WalletToy {
        fn phase1_rows(&self, shape: &Shape) -> usize {
            shape.rows() - 1
        }

        fn fixed_rows(&self, _shape: &Shape) -> usize {
            1
        }

        fn wallet_rows(&self) -> usize {
            1
        }

        fn wallet_io(&self) -> Option<usize> {
            Some(r1cs::NUM_PUBLIC)
        }

        fn instantiate<'a>(
            &'a self,
            _shape: &Shape,
            _ch: &[S],
            _w: Option<&mut [S]>,
        ) -> Box<dyn Rel<S> + 'a> {
            Box::new(r1cs::Toy)
        }
    }

    fn malformed_limbs<C: PastaCurve>(point: &Aff<C>) -> Vec<(&'static str, Vec<F<C>>)> {
        let good = limbs_of_point::<C>(point);
        let mut noncanonical = good;
        let mut modulus = (-C::Base::ONE).to_repr();
        for byte in modulus.as_mut() {
            let (sum, carry) = byte.overflowing_add(1);
            *byte = sum;
            if !carry {
                break;
            }
        }
        let bytes = modulus.as_ref();
        noncanonical[0] = F::<C>::from_u128(u128::from_le_bytes(bytes[..16].try_into().unwrap()));
        noncanonical[1] = F::<C>::from_u128(u128::from_le_bytes(bytes[16..].try_into().unwrap()));
        let mut wide = good;
        wide[0] = F::<C>::from_u128(u128::MAX) + F::<C>::ONE;
        vec![
            ("noncanonical coordinate", noncanonical.to_vec()),
            ("wide limb", wide.to_vec()),
            ("identity", vec![F::<C>::ZERO; 4]),
            (
                "off-curve coordinate",
                vec![F::<C>::ZERO, F::<C>::ZERO, F::<C>::ONE, F::<C>::ZERO],
            ),
        ]
    }

    fn check_point_inputs<C: PastaCurve>() {
        let point = Gens::<C>::new(2).g[0];
        let limbs = limbs_of_point::<C>(&point);
        assert_eq!(point_from_limbs::<C>(&limbs), Some(point));
        for length in 0..4 {
            assert!(point_from_limbs::<C>(&limbs[..length]).is_none());
        }
        let mut extra = limbs.to_vec();
        extra.push(F::<C>::ZERO);
        assert!(point_from_limbs::<C>(&extra).is_none(), "excess limb");
        for (label, malformed) in malformed_limbs::<C>(&point) {
            assert!(point_from_limbs::<C>(&malformed).is_none(), "{label}");
        }
    }

    #[test]
    fn wallet_point_decoder_rejects_malformed_limbs() {
        check_point_inputs::<Pallas>();
        check_point_inputs::<Vesta>();
    }

    #[test]
    fn wallet_verifiers_reject_malformed_io_and_stale_caches() {
        let shape = Shape {
            label: "wallet-input-boundary",
            sx: 10,
            row_bits: 2,
            col_bits: 8,
            k: 2,
        };
        let gens = Gens::<Vesta>::new(shape.cols());
        let mut rng = SpikeRng::new(b"wallet input boundary");
        let (mut inst, wit) = r1cs::sample(&shape, &mut rng);
        let last = (shape.rows() - 1) * shape.cols();
        let commitment = row_commitment(&shape, &gens, &wit.w[last..]);
        inst.io.extend(limbs_of_point::<Vesta>(&commitment));
        let fixed = fixed_for(&shape, &gens, &WalletToy, &inst.io);
        let mounted =
            |io: &[F<Vesta>]| fixed_for_instance(&shape, &gens, &WalletToy, io, Some(&[]));
        assert_eq!(mounted(&inst.io).unwrap(), fixed);
        assert!(fixed_for_instance(&shape, &gens, &WalletToy, &inst.io, Some(&fixed)).is_err());
        let (proof, _) = prove_circuit(&shape, &gens, &inst, &wit, &mut rng, &WalletToy);
        let bytes = proof.to_bytes();
        assert!(verify_circuit(&shape, &gens, &inst, &bytes, &WalletToy).is_ok());
        assert!(verify_circuit_with(&shape, &gens, &inst, &bytes, &WalletToy, &fixed).is_ok());
        let link = Link::First {
            rho: [1; 32],
            r: [2; 32],
        };
        let (linked, expected_d, _) =
            prove_linked_circuit(&shape, &gens, &inst, &wit, &mut rng, &link, &WalletToy);
        let linked_bytes = linked.to_bytes();
        assert_eq!(
            verify_linked_circuit(&shape, &gens, &inst, &linked_bytes, &link, &WalletToy),
            Ok(expected_d)
        );

        let rejected = |bad: &Instance<F<Vesta>>, label: &str| {
            assert!(mounted(&bad.io).is_err(), "{label}");
            assert!(
                verify_circuit(&shape, &gens, bad, &bytes, &WalletToy).is_err(),
                "uncached verifier: {label}"
            );
            assert!(
                verify_circuit_with(&shape, &gens, bad, &bytes, &WalletToy, &fixed).is_err(),
                "cached verifier: {label}"
            );
            assert!(
                verify_linked_circuit(&shape, &gens, bad, &linked_bytes, &link, &WalletToy)
                    .is_err(),
                "linked verifier: {label}"
            );
        };
        for length in 0..inst.io.len() {
            rejected(
                &Instance {
                    io: inst.io[..length].to_vec(),
                },
                "truncated io",
            );
        }
        for (label, malformed) in malformed_limbs::<Vesta>(&commitment) {
            let mut bad = inst.clone();
            bad.io[r1cs::NUM_PUBLIC..].copy_from_slice(&malformed);
            rejected(&bad, label);
        }

        let other = gens.g[0];
        assert_ne!(other, commitment);
        let stale = [other];
        assert_eq!(
            verify_circuit_with(&shape, &gens, &inst, &bytes, &WalletToy, &stale),
            Err("cached wallet commitments do not match instance io".into())
        );
        let mut other_inst = inst.clone();
        other_inst.io[r1cs::NUM_PUBLIC..].copy_from_slice(&limbs_of_point::<Vesta>(&other));
        assert_eq!(mounted(&other_inst.io).unwrap(), vec![other]);
        assert_eq!(
            verify_circuit_with(&shape, &gens, &other_inst, &bytes, &WalletToy, &fixed),
            Err("cached wallet commitments do not match instance io".into())
        );
        for bad_cache in [Vec::new(), vec![commitment; shape.rows() + 1]] {
            assert!(
                verify_circuit_with(&shape, &gens, &inst, &bytes, &WalletToy, &bad_cache).is_err()
            );
        }
    }
}

#[cfg(test)]
mod table_tests {
    use super::*;
    use iroha_pasta::{Ep as Pallas, Eq as Vesta};

    /// A shape with four width classes and full-width masking tails.
    fn small_shape(label: &'static str) -> Shape {
        let shape = Shape {
            label,
            sx: 8,
            row_bits: 2,
            col_bits: 10,
            k: 2,
        };
        shape.check();
        shape
    }

    #[test]
    fn slot_weight_recurrence_matches_independent_powers() {
        fn check<S: Scalar>() {
            let shape = Shape {
                label: "slot weights",
                sx: 7,
                row_bits: 2,
                col_bits: 8,
                k: 2,
            };
            let outer = shape.outer_blocks().len();
            let total = outer + shape.inner_blocks().len();
            for alpha in [S::ZERO, S::ONE, S::from(17)] {
                let gamma = S::from(23);
                let inverse = gamma.invert().unwrap();
                let got = slot_weights(&shape, alpha, gamma);
                assert_eq!(got.len(), total);
                for (s, (fb, fg)) in got.into_iter().enumerate() {
                    let exponent = s + usize::from(s >= outer);
                    let scale = inverse.pow_vartime([(s + 1) as u64]);
                    let last = s + 1 == outer || s + 1 == total;
                    assert_eq!(fb, alpha.pow_vartime([exponent as u64]) * scale);
                    let link = alpha.pow_vartime([(exponent + 1) as u64]) * scale;
                    assert_eq!(fg, if last { link } else { -link });
                }
            }
        }
        check::<iroha_pasta::Fp>();
        check::<iroha_pasta::Fq>();
    }

    #[test]
    fn factored_opening_weights_match_dense_restrictions_on_both_fields() {
        fn check<S: Scalar>() {
            let mut rng = SpikeRng::new(b"opening weights");
            for (sx, col_bits, k) in [
                (3, 6, 1),
                (7, 8, 2),
                (8, 10, 3),
                (10, 13, 2), // partially filled final block of low indices
                (18, 15, 4), // full equality table uses the parallel path
            ] {
                let shape = Shape {
                    label: "opening weights",
                    sx,
                    row_bits: 2,
                    col_bits,
                    k,
                };
                shape.check();
                let mut blocks = |lengths: Vec<usize>| {
                    lengths
                        .into_iter()
                        .map(|n| (0..n).map(|_| rng.scalar::<S>()).collect())
                        .collect()
                };
                let mut ch = Challenges {
                    rx: blocks(shape.outer_blocks()),
                    ry: blocks(shape.inner_blocks()),
                    tau: (0..sx).map(|_| rng.scalar()).collect(),
                    v: std::array::from_fn(|_| rng.scalar()),
                    rabc: std::array::from_fn(|_| rng.scalar()),
                    alpha: rng.scalar(),
                    gamma: S::from(13),
                };
                let io: Vec<S> = (0..7).map(|_| rng.scalar()).collect();
                let matrix = rng.scalar();
                for case in 0..3 {
                    if case > 0 {
                        // Boolean points immediately before and at the reserved slot boundary.
                        let column = shape.active_cols() - usize::from(case == 1);
                        let mut bits = (0..col_bits)
                            .rev()
                            .map(|j| S::from(((column >> j) & 1) as u64));
                        for r in ch.ry.iter_mut().flatten().skip(1 + shape.row_bits) {
                            *r = bits.next().unwrap();
                        }
                        ch.alpha = if case == 1 { S::ONE } else { S::from(2) };
                        ch.gamma = S::ONE;
                    }
                    let opening = relation_at(&shape, &ch, &io, &ch.ry.concat(), matrix);
                    let weights = dense_weights(&shape, &ch, &opening);
                    let direct = eq_table(&opening.r_col);
                    assert!(
                        weights[..shape.active_cols()]
                            .iter()
                            .zip(direct)
                            .all(|(weight, eq)| *weight == -opening.coefficient * eq)
                    );
                    for us in [
                        vec![S::ZERO; col_bits],
                        vec![S::ONE; col_bits],
                        (0..col_bits).map(|_| rng.scalar()).collect(),
                    ] {
                        let mut dense = weights.clone();
                        for &u in &us {
                            let half = dense.len() / 2;
                            let (lo, hi) = dense.split_at_mut(half);
                            lo.iter_mut().zip(hi).for_each(|(l, h)| *l += u * *h);
                            dense.truncate(half);
                        }
                        assert_eq!(opening.folded_weight(&shape, &ch, &us), dense[0]);
                    }
                }
            }
        }
        check::<iroha_pasta::Fp>();
        check::<iroha_pasta::Fq>();
    }

    #[test]
    fn linked_verification_and_trace_use_the_provers_opening_weights() {
        fn check<C: PastaCurve>() {
            use crate::generator_claim::VerifiedBlocks;
            let shape = Shape {
                label: "linked opening weights",
                sx: 10,
                row_bits: 2,
                col_bits: 7,
                k: 1,
            };
            let gens = Gens::<C>::new(shape.cols());
            let link = Link::First {
                rho: [2; 32],
                r: [3; 32],
            };
            for count in [0, 2] {
                let (instance, witness, claims) =
                    crate::verifier::instance::<C>(shape, &gens, count, 8, b"linked opening");
                let (proof, word, _) = prove_linked(
                    &shape,
                    &gens,
                    &instance,
                    &witness,
                    &mut SpikeRng::new(b"prove linked opening"),
                    &claims,
                    &link,
                );
                let bytes = proof.to_bytes();
                let verify = |bytes: &[u8], claims: &[Claim<C>]| {
                    verify_linked(&shape, &gens, &instance, bytes, claims, &link)
                };
                let trace = |proof: &Proof<C>, claims: &[Claim<C>]| {
                    crate::verifier::trace(&shape, &gens, &instance, proof, claims, &link)
                };
                assert_eq!(verify(&bytes, &claims), Ok(word));
                let valid = trace(&proof, &claims);
                assert!(valid.accepts);
                let ch = Challenges {
                    tau: valid.tau,
                    rx: valid.rx,
                    v: proof.v,
                    rabc: valid.rabc,
                    ry: valid.ry,
                    alpha: valid.alpha,
                    gamma: valid.gamma,
                };
                let opening = relation(&shape, &ch, &instance.io, &crate::r1cs::Toy);
                let weights = dense_weights(&shape, &ch, &opening);
                let dense = |us: &[F<C>]| -> F<C> {
                    ipa::s_vector(us)
                        .into_iter()
                        .zip(&weights)
                        .map(|(a, b)| a * b)
                        .sum()
                };
                assert_eq!(valid.b_final, dense(&valid.us));
                assert_eq!(
                    valid.claim_values,
                    claims.iter().map(|c| dense(&c.us)).collect::<Vec<_>>()
                );
                let mut bad = proof.clone();
                bad.ipa.g_final = C::identity().to_affine();
                assert!(verify(&bad.to_bytes(), &claims).is_err());
                let mut bad_response = proof.clone();
                bad_response.ipa.z1 += F::<C>::ONE;
                assert!(verify(&bad_response.to_bytes(), &claims).is_err());
                if count == 0 {
                    let collect = |bytes: &[u8]| {
                        verify_linked_circuit_deciding::<C, VerifiedBlocks<C>>(
                            &shape,
                            &gens,
                            &instance,
                            bytes,
                            &link,
                            &ToyCircuit,
                            None,
                        )
                    };
                    assert_eq!(collect(&bytes).unwrap().0.word, word);
                    assert!(collect(&bad.to_bytes()).is_err());
                    assert!(collect(&bad_response.to_bytes()).is_err());
                    let mut short = proof;
                    short.ipa.lr.pop();
                    assert!(verify(&short.to_bytes(), &claims).is_err());
                    assert!(!trace(&short, &claims).accepts);
                } else {
                    for length in [shape.col_bits - 1, shape.col_bits + 1] {
                        let mut wrong = claims.clone();
                        wrong[0].us.resize(length, F::<C>::ONE);
                        assert!(verify(&bytes, &wrong).is_err());
                        assert!(!trace(&proof, &wrong).accepts);
                    }
                }
            }
        }
        check::<Pallas>();
        check::<Vesta>();
    }

    /// The fixed-base table window the retired bucket-table commits used
    /// (Pixel 6, b04a57 11-09: c14 for P on Vesta, c13 for S on Pallas); a
    /// reference for the algebra only.
    fn reference_window<C: PastaCurve>() -> usize {
        let p = std::any::type_name::<C>() == std::any::type_name::<iroha_pasta::Eq>();
        if p { 14 } else { 13 }
    }

    /// Secret column sums equal the public MSM and the bucket table
    /// they replaced, on rows of every width class, including full-width and
    /// all-zero rows.
    fn same<C: PastaCurve>(cols: usize, label: &[u8]) {
        let gens = Gens::<C>::new(cols);
        let active = cols - 37;
        let mut rng = SpikeRng::new(label);
        let bounds = [255usize, 88, 11, 1, 0, 255, 32, 255];
        let rows: Vec<Vec<F<C>>> = bounds
            .iter()
            .map(|b| {
                (0..active)
                    .map(|_| match b {
                        0 => F::<C>::ZERO,
                        255 => rng.scalar(),
                        b => rng.below::<F<C>>(*b as u32),
                    })
                    .collect()
            })
            .collect();
        let columns: Vec<BoundedSecretScalars<F<C>>> = rows
            .iter()
            .zip(&bounds)
            .map(|(r, b)| BoundedSecretScalars::new(r, *b, None).unwrap())
            .collect();
        let sums = column_sums(&gens, active, &columns);
        let table = iroha_pasta::msm::FixedBaseTable::<C>::with_window(
            &gens.g[..active],
            reference_window::<C>(),
            MemoryBudget::DEFAULT,
        )
        .unwrap();
        let buckets = table
            .msm_secret_bounded_columns_cancellable(
                &columns,
                MemoryBudget::DEFAULT,
                &SharedMemoryBudget::process_default(),
                None,
            )
            .unwrap();
        assert_eq!(sums.len(), rows.len());
        for ((sum, bucket), row) in sums.iter().zip(&buckets).zip(&rows) {
            let public = msm_public::<C>(row, &gens.g[..active], MemoryBudget::DEFAULT).unwrap();
            assert_eq!(sum.to_affine(), public.to_affine(), "public MSM agrees");
            assert_eq!(*sum, *bucket, "bucket table agrees");
        }
    }

    #[test]
    fn secret_column_sums_equal_public_and_table_sums() {
        same::<Vesta>(1 << 12, b"table vesta");
        same::<Pallas>(1 << 11, b"table pallas");
    }

    /// Round commitments over the slot's grid generators and `H` equal the
    /// retired round-slot table's public MSM (window 9) and the plain public
    /// MSM over the same bases.
    fn rounds<C: PastaCurve>(label: &[u8]) {
        let shape = small_shape("secret rounds");
        let gens = Gens::<C>::new(shape.cols());
        let mut rng = SpikeRng::new(label);
        for slot in slots(&shape) {
            let values: Vec<F<C>> = (0..pow3(slot.k)).map(|_| rng.scalar()).collect();
            let blind: F<C> = rng.scalar();
            let actual = commit_values(&gens, slot.offset, &values, blind);
            let mut scalars = values.clone();
            scalars.push(blind);
            let mut bases: Vec<Aff<C>> = slot_positions(grid_vars(values.len()))
                .iter()
                .map(|p| gens.g[slot.offset + p])
                .collect();
            bases.push(gens.h);
            let table = iroha_pasta::msm::FixedBaseTable::<C>::with_window(
                &bases,
                9,
                MemoryBudget::DEFAULT,
            )
            .unwrap();
            assert_eq!(
                actual,
                table.msm_public(&scalars, MemoryBudget::DEFAULT).unwrap()
            );
            assert_eq!(
                actual,
                msm_public::<C>(&scalars, &bases, MemoryBudget::DEFAULT).unwrap()
            );
        }
    }

    #[test]
    fn secret_round_commitments_equal_the_table_algebra() {
        rounds::<Vesta>(b"rounds vesta");
        rounds::<Pallas>(b"rounds pallas");
    }

    /// Single-row commitments (circuits without row bounds): the class-bounded
    /// head, the full-width masking tail and the blind, for honest rows and for
    /// a row with a value outside its class, which commits at full width.
    fn rows_without_bounds<C: PastaCurve>(label: &[u8]) {
        let shape = small_shape("secret single rows");
        let gens = Gens::<C>::new(shape.cols());
        let active = shape.active_cols();
        let mut rng = SpikeRng::new(label);
        for row in 0..shape.rows() {
            let bits = shape.row_bits_class(row) as u32;
            let honest: Vec<F<C>> = (0..active).map(|_| rng.below::<F<C>>(bits)).collect();
            let mut cheating = honest.clone();
            cheating[0] = -F::<C>::ONE;
            for values in [honest, cheating] {
                let blind: F<C> = rng.scalar();
                let expected = msm_public::<C>(&values, &gens.g[..active], MemoryBudget::DEFAULT)
                    .unwrap()
                    + C::from(gens.h) * blind;
                assert_eq!(
                    commit_row(&gens, &shape, row, &values, blind),
                    expected,
                    "row {row}"
                );
            }
        }
    }

    #[test]
    fn secret_single_row_commitments_on_both_curves() {
        rows_without_bounds::<Vesta>(b"single rows vesta");
        rows_without_bounds::<Pallas>(b"single rows pallas");
    }

    /// Bounded row lanes: every written row gets exactly its own sum and an
    /// unwritten row the blinded identity.
    fn lanes<C: PastaCurve>(label: &[u8]) {
        let shape = small_shape("secret lanes");
        let gens = Gens::<C>::new(shape.cols());
        let (cols, active) = (shape.cols(), shape.active_cols());
        let mut rng = SpikeRng::new(label);
        let bounds: Vec<usize> = (0..shape.rows()).map(|r| shape.row_bits_class(r)).collect();
        let written: Vec<Vec<F<C>>> = bounds
            .iter()
            .map(|&bits| {
                (0..cols)
                    .map(|c| {
                        if c < active {
                            rng.below::<F<C>>(bits as u32)
                        } else {
                            F::<C>::ZERO
                        }
                    })
                    .collect()
            })
            .collect();
        let unwritten: &[F<C>] = &[];
        let rows: Vec<&[F<C>]> = written
            .iter()
            .enumerate()
            .map(|(r, row)| if r == 1 { unwritten } else { row.as_slice() })
            .collect();
        let blinds: Vec<F<C>> = (0..shape.rows()).map(|_| rng.scalar()).collect();
        let actual = commit_row_slices(
            &gens,
            &shape,
            &rows,
            0..shape.rows(),
            &bounds,
            &blinds,
            false,
        );
        assert_eq!(actual.len(), shape.rows());
        for (r, point) in actual.iter().enumerate() {
            let sum = if r == 1 {
                C::identity()
            } else {
                msm_public::<C>(
                    &written[r][..active],
                    &gens.g[..active],
                    MemoryBudget::DEFAULT,
                )
                .unwrap()
            };
            assert_eq!(
                *point,
                (sum + C::from(gens.h) * blinds[r]).to_affine(),
                "row {r}"
            );
        }
    }

    #[test]
    fn a_partial_packed_commit_can_retry_with_its_original_witness_and_blinds() {
        fn check<C: PastaCurve>() {
            use crate::kern::RowView;
            use crate::layout_rows::{PackedRow, Presence};
            let shape = small_shape("packed row guard");
            let gens = Gens::<C>::new(shape.cols());
            let packed = |col: usize| {
                let mut words = vec![0; shape.cols() / 64];
                words[col / 64] = 1 << (col % 64);
                let mut row = PackedRow::zeros(Presence::from_words(shape.cols(), &words).unwrap());
                row.set(col, F::<C>::from(9)).unwrap();
                row
            };
            let first = packed(3);
            let outside = packed(shape.active_cols());
            let blinds = [F::<C>::from(17), F::<C>::from(19)];
            let bounds = [8; 2];
            let commit = |second| {
                commit_row_views(
                    &gens,
                    &shape,
                    &[RowView::Packed(&first), RowView::Packed(second)],
                    0..2,
                    &bounds,
                    &blinds,
                    false,
                )
            };
            assert!(
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| commit(&outside)))
                    .is_err()
            );
            let valid = packed(7);
            let retried = commit(&valid);
            for ((actual, col), blind) in retried.iter().zip([3, 7]).zip(blinds) {
                let expected = C::from(gens.g[col]) * F::<C>::from(9) + C::from(gens.h) * blind;
                assert_eq!(*actual, expected.to_affine());
            }
        }
        check::<Vesta>();
        check::<Pallas>();
    }

    #[test]
    fn secret_row_lanes_on_both_curves() {
        lanes::<Vesta>(b"lanes vesta");
        lanes::<Pallas>(b"lanes pallas");
    }

    /// The opening's private sums equal the public MSM.
    #[test]
    fn secret_opening_sums_equal_the_public_msm() {
        let gens = Gens::<Vesta>::new(64);
        let mut rng = SpikeRng::new(b"secret opening");
        let scalars: Vec<F<Vesta>> = (0..64).map(|_| rng.scalar()).collect();
        assert_eq!(
            ipa::secret_msm::<Vesta>(&scalars, &gens.g),
            msm_public::<Vesta>(&scalars, &gens.g, MemoryBudget::DEFAULT).unwrap()
        );
    }

    /// Budget refusal, cancellation and malformed lengths are errors, never
    /// identity sums.
    fn refusals<C: PastaCurve>() {
        let gens = Gens::<C>::new(64);
        let zeros = vec![F::<C>::ZERO; 64];
        let ones = vec![F::<C>::ONE; 64];
        let columns = [
            BoundedSecretScalars::new(&ones, 1, None).unwrap(),
            BoundedSecretScalars::new(&zeros, 0, None).unwrap(),
        ];
        assert!(matches!(
            column_sums_with_budget(&gens, 64, &columns, MemoryBudget::new(0), None),
            Err(MsmError::Budget(_))
        ));
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert!(matches!(
            column_sums_with_budget(&gens, 64, &columns, MemoryBudget::DEFAULT, Some(&cancelled)),
            Err(MsmError::Cancelled)
        ));
        assert!(matches!(
            column_sums_with_budget(&gens, 63, &columns, MemoryBudget::DEFAULT, None),
            Err(MsmError::LengthMismatch(_))
        ));
        assert_eq!(
            column_sums(&gens, 64, &columns),
            vec![
                msm_public::<C>(&ones, &gens.g, MemoryBudget::DEFAULT).unwrap(),
                C::identity()
            ]
        );
    }

    #[test]
    fn secret_commitment_refusals_on_both_curves() {
        refusals::<Vesta>();
        refusals::<Pallas>();
    }
}

#[cfg(test)]
mod retained_phase1_tests {
    use super::*;

    #[test]
    fn row_blinds_cover_only_the_nonfixed_prefix_on_both_curves() {
        fn check<C: PastaCurve>() {
            let (circuit, _, _) = phase1_tests::phased_fixture::<F<C>>(15);
            let shape = circuit.shape;
            let fixed = circuit.fixed_rows(&shape);
            assert!(fixed > 0 && fixed < shape.rows());
            let mut rng = SpikeRng::new(b"row blind order");
            let mut reference = rng.clone();
            let blinds = first_phase_blinds::<C>(&shape, &mut rng, &circuit);
            let (hidden, public) = blinds.split_at(shape.rows() - fixed);
            assert!(hidden.iter().all(|blind| *blind == reference.scalar()));
            assert_eq!(public, vec![F::<C>::ZERO; fixed]);
            assert_eq!(rng.scalar::<F<C>>(), reference.scalar::<F<C>>());
        }
        check::<iroha_pasta::Ep>();
        check::<iroha_pasta::Eq>();
    }

    /// A witness's rows as their content shows them: all zero, or (in the
    /// fixed tail) a padding row's single 1 in column 0. A prover told so
    /// never reads those rows.
    pub(super) fn content_fill<S: Scalar>(
        shape: &Shape,
        fixed_rows: usize,
        w: &[S],
    ) -> Vec<r1cs::RowFill> {
        let first_fixed = shape.rows() - fixed_rows;
        w.chunks(shape.cols())
            .enumerate()
            .map(|(r, row)| {
                if row.iter().all(|v| *v == S::ZERO) {
                    r1cs::RowFill::Zero
                } else if r >= first_fixed
                    && row[0] == S::ONE
                    && row[1..].iter().all(|v| *v == S::ZERO)
                {
                    r1cs::RowFill::Unit
                } else {
                    r1cs::RowFill::Values
                }
            })
            .collect()
    }

    /// The retained first phase against the two-pass prover it replaces, on a
    /// relation with product masks, a link phase, lookups (second-phase rows)
    /// and a fixed tail. Every later draw (round blinds, the opening's blinds)
    /// enters the proof bytes, so equal bytes also show the stream was
    /// consumed in the same order to its end.
    fn check<C: PastaCurve>(account: bool) {
        let (c, inst, wit) = phase1_tests::phased_fixture::<F<C>>(15);
        let shape = c.shape;
        let gens = Gens::<C>::new(shape.cols());
        let fill = if account {
            content_fill(&shape, c.fixed_rows(&shape), &wit.w)
        } else {
            vec![r1cs::RowFill::Values; shape.rows()]
        };
        let seed: &[u8] = b"retained first phase";
        let original = wit.w.clone();

        // The digest-only preparation, as the engine used it before.
        let mut two_pass = SpikeRng::new(seed);
        let d = prepare_linked_phase1_built(&shape, &gens, &inst, &wit, &fill, &mut two_pass, &c);
        let mut rng = SpikeRng::new(seed);
        let retained =
            prepare_linked_phase1_retained(&shape, &gens, &inst, &wit, &fill, &mut rng, &c);
        assert_eq!(retained.digest(), d, "the same first-phase digest");
        assert_eq!(
            rng.scalar::<F<C>>(),
            two_pass.scalar::<F<C>>(),
            "the caller's stream advances by the same prefix"
        );
        assert_eq!(wit.w, original, "the preparation leaves the witness");
        assert!(
            retained.retained_bytes() < shape.cols() * std::mem::size_of::<F<C>>(),
            "commitments and a stream reader, never a witness row"
        );

        // The second proof's rho and R, as the first proof is given them.
        let fallback = |_: &[u8; 32]| panic!("the actual link circuit supplies R");
        let (secondary, rho, r) = prove_linked_circuit(
            &shape,
            &gens,
            &inst,
            &wit,
            &mut SpikeRng::new(b"retained first phase, secondary"),
            &Link::Second { d, rlc: &fallback },
            &c,
        );
        let owned = || {
            ProverWitness::Owned(r1cs::WrittenWitness::new(
                Witness {
                    w: original.clone(),
                },
                fill.clone(),
            ))
        };
        let key = fixed_commitments(&shape, &gens, &c);
        let mounted = fixed_for_instance(&shape, &gens, &c, &inst.io, Some(&key)).unwrap();
        let (owned_secondary, owned_rho, owned_r) = prove_linked_witness(
            &shape,
            &gens,
            &inst,
            owned(),
            &mut SpikeRng::new(b"retained first phase, secondary"),
            &Link::Second { d, rlc: &fallback },
            &c,
            &mounted,
        );
        assert_eq!(owned_secondary.to_bytes(), secondary.to_bytes());
        assert_eq!((owned_rho, owned_r), (rho, r));
        let link = Link::First { rho, r };

        // Two passes over the first-phase rows, then one.
        let (reference, reference_d, reference_r) = prove_linked_built(
            &shape,
            &gens,
            &inst,
            &wit,
            &fill,
            &mut SpikeRng::new(seed),
            &link,
            &c,
        );
        let (proof, actual_d, actual_r) = retained.prove_first(rho, r);
        let bytes = proof.to_bytes();
        assert_eq!(bytes, reference.to_bytes(), "byte-identical proof");
        let first =
            retain_linked_witness(&shape, &gens, &inst, owned(), &mut SpikeRng::new(seed), &c);
        assert_eq!(first.digest(), d);
        // The owned witness is retained as its layout-indexed rows: every
        // placed cell of the circuit's public placement.
        let placed: usize = c
            .row_presence()
            .expect("a uniform circuit records its placement")
            .iter()
            .map(|word| word.count_ones() as usize)
            .sum();
        assert!(first.retained_bytes() >= placed * std::mem::size_of::<F<C>>());
        let ProverWitness::Packed(packed) = &first.witness else {
            panic!("a circuit with public row placement retains a packed witness");
        };
        assert!(packed.allocation_bytes() as u64 <= c.packed_witness_bytes());
        let (owned_first, owned_d, owned_r) = first.prove_first_with_fixed(rho, r, &mounted);
        assert_eq!(
            owned_first.to_bytes(),
            bytes,
            "consuming the witness preserves the opening"
        );
        assert_eq!((owned_d, owned_r), (actual_d, actual_r));
        assert_eq!((actual_d, actual_r), (reference_d, reference_r));
        assert_eq!((actual_d, actual_r), (d, r), "the prepared digest and R");
        assert_eq!(wit.w, original, "the proof leaves the witness");
        assert_eq!(
            verify_linked_circuit(&shape, &gens, &inst, &bytes, &link, &c).unwrap(),
            d
        );

        // Other entropy gives other commitments, and a preparation that is
        // never proved is simply dropped (its stream reader wiped).
        let other = prepare_linked_phase1_retained(
            &shape,
            &gens,
            &inst,
            &wit,
            &fill,
            &mut SpikeRng::new(b"retained first phase, other entropy"),
            &c,
        );
        assert_ne!(other.digest(), d, "fresh hiding masks and blinds");
        drop(other);
    }

    #[test]
    fn retained_first_phase_proves_the_same_bytes_on_both_curves() {
        for account in [false, true] {
            check::<iroha_pasta::Ep>(account);
            check::<iroha_pasta::Eq>(account);
        }
    }
}

#[cfg(test)]
mod streamed_first_inner_tests {
    use super::*;
    use crate::uniform::{UniformCircuit, rp57};

    /// A relation taking the default first inner round (the whole split
    /// table), everything else its own.
    struct DenseFirst<'a, S: Scalar>(Box<dyn Rel<S> + 'a>);

    impl<S: Scalar> Rel<S> for DenseFirst<'_, S> {
        fn abc(&self, shape: &Shape, z: &[S]) -> (Vec<S>, Vec<S>, Vec<S>) {
            self.0.abc(shape, z)
        }
        fn outer_done(&mut self) {
            self.0.outer_done()
        }
        fn m_table(&self, shape: &Shape, ex: &[S], ra: S, rb: S, rc: S) -> Vec<S> {
            self.0.m_table(shape, ex, ra, rb, rc)
        }
        fn m_table_split(
            &self,
            shape: &Shape,
            ex: &[S],
            ra: S,
            rb: S,
            rc: S,
        ) -> crate::kern::Split<S> {
            self.0.m_table_split(shape, ex, ra, rb, rc)
        }
        fn m_table_split_at(
            &self,
            shape: &Shape,
            rx: &[S],
            ra: S,
            rb: S,
            rc: S,
        ) -> crate::kern::Split<S> {
            self.0.m_table_split_at(shape, rx, ra, rb, rc)
        }
        fn matrix_evals(&self, shape: &Shape, rx: &[S], ry: &[S]) -> (S, S, S) {
            self.0.matrix_evals(shape, rx, ry)
        }
        fn nnz(&self) -> [usize; 3] {
            self.0.nnz()
        }
        fn abc_ranges(
            &self,
            shape: &Shape,
            z: &crate::kern::ZView<'_, '_, S>,
            ranges: &[std::ops::Range<usize>],
            mats: [bool; 3],
            out: &mut [Vec<S>; 3],
        ) -> bool {
            self.0.abc_ranges(shape, z, ranges, mats, out)
        }
        fn abc_rows(
            &self,
            shape: &Shape,
            z: &crate::kern::ZView<'_, '_, S>,
        ) -> (Vec<S>, Vec<S>, Vec<S>) {
            self.0.abc_rows(shape, z)
        }
    }

    /// A circuit whose relations take the default first inner round.
    struct Dense<'c, S: Scalar>(&'c dyn Circuit<S>);

    impl<S: Scalar> Circuit<S> for Dense<'_, S> {
        fn randomize_masks(&self, w: &mut [S], rng: &mut SpikeRng) {
            self.0.randomize_masks(w, rng)
        }
        fn phase1_rows(&self, shape: &Shape) -> usize {
            self.0.phase1_rows(shape)
        }
        fn phase2_challenges(&self) -> usize {
            self.0.phase2_challenges()
        }
        fn instantiate<'a>(
            &'a self,
            shape: &Shape,
            ch: &[S],
            w: Option<&mut [S]>,
        ) -> Box<dyn Rel<S> + 'a> {
            Box::new(DenseFirst(self.0.instantiate(shape, ch, w)))
        }
        fn row_bounds(&self, shape: &Shape) -> Option<Vec<usize>> {
            self.0.row_bounds(shape)
        }
        fn fixed_rows(&self, shape: &Shape) -> usize {
            self.0.fixed_rows(shape)
        }
        fn fixed_values(&self, shape: &Shape) -> Vec<S> {
            self.0.fixed_values(shape)
        }
        fn fixed_row(&self, shape: &Shape, k: usize) -> Vec<S> {
            self.0.fixed_row(shape, k)
        }
        fn fixed_commitment_prefix(&self, shape: &Shape, k: usize) -> Vec<S> {
            self.0.fixed_commitment_prefix(shape, k)
        }
        fn wallet_rows(&self) -> usize {
            self.0.wallet_rows()
        }
        fn wallet_io(&self) -> Option<usize> {
            self.0.wallet_io()
        }
        fn late_slots(&self) -> Vec<usize> {
            self.0.late_slots()
        }
        fn late_values(&self, w: &[S]) -> Vec<S> {
            self.0.late_values(w)
        }
        fn link_rows(&self, shape: &Shape) -> usize {
            self.0.link_rows(shape)
        }
        fn link_io(&self, rho: &[u8; 32], r: &[u8; 32]) -> Vec<(usize, S)> {
            self.0.link_io(rho, r)
        }
        fn fill_link(&self, rho: &[u8; 32], w: &mut [S]) {
            self.0.fill_link(rho, w)
        }
        fn binding_r(&self, w: &[S]) -> Option<[u8; 32]> {
            self.0.binding_r(w)
        }
        fn memory_note(&self) -> String {
            self.0.memory_note()
        }
        fn randomize_masks_rows(&self, w: &mut crate::kern::Rows<'_, S>, rng: &mut SpikeRng) {
            self.0.randomize_masks_rows(w, rng)
        }
        fn fill_link_rows(&self, rho: &[u8; 32], w: &mut crate::kern::Rows<'_, S>) {
            self.0.fill_link_rows(rho, w)
        }
        fn instantiate_rows<'a>(
            &'a self,
            shape: &Shape,
            ch: &[S],
            w: &mut crate::kern::Rows<'_, S>,
        ) -> Box<dyn Rel<S> + 'a> {
            Box::new(DenseFirst(self.0.instantiate_rows(shape, ch, w)))
        }
        fn late_values_rows(&self, w: &crate::kern::Rows<'_, S>) -> Vec<S> {
            self.0.late_values_rows(w)
        }
        fn binding_r_rows(&self, w: &crate::kern::Rows<'_, S>) -> Option<[u8; 32]> {
            self.0.binding_r_rows(w)
        }
    }

    /// Ordinary calls of the signed uniform prover: the streamed first inner
    /// round (two passes over the matrix plans) against the whole split table
    /// on the same circuit, witness, link and entropy. Every later draw and
    /// challenge enters the bytes, so equal bytes show the same transcript.
    /// The phased fixture (product masks, link phase, lookups, fixed tail;
    /// its first round below a support) is proved with and without the
    /// witness's row account (never-written and padding rows); the rp57
    /// circuit's first round has a support over 2^11-column rows.
    fn check<C: PastaCurve>() {
        let (c, inst, wit) = phase1_tests::phased_fixture::<F<C>>(15);
        let shape = c.shape;
        let gens = Gens::<C>::new(shape.cols());
        let dense = Dense(&c);
        let fallback = |_: &[u8; 32]| panic!("the actual link circuit supplies R");
        for account in [false, true] {
            let fill = if account {
                super::retained_phase1_tests::content_fill(&shape, c.fixed_rows(&shape), &wit.w)
            } else {
                vec![r1cs::RowFill::Values; shape.rows()]
            };
            let seed: &[u8] = b"streamed first inner";
            let mut rng = SpikeRng::new(seed);
            let d = prepare_linked_phase1_built(&shape, &gens, &inst, &wit, &fill, &mut rng, &c);
            let (_, rho, r) = prove_linked_circuit(
                &shape,
                &gens,
                &inst,
                &wit,
                &mut SpikeRng::new(b"streamed first inner, secondary"),
                &Link::Second { d, rlc: &fallback },
                &c,
            );
            let link = Link::First { rho, r };
            let prove = |circuit: &dyn Circuit<F<C>>| {
                let mut rng = SpikeRng::new(seed);
                prove_linked_built(&shape, &gens, &inst, &wit, &fill, &mut rng, &link, circuit)
            };
            let (streamed, sd, sr) = prove(&c);
            let (split, dd, dr) = prove(&dense);
            let bytes = streamed.to_bytes();
            assert_eq!(
                bytes,
                split.to_bytes(),
                "byte-identical linked proof (account {account})"
            );
            assert_eq!((sd, sr), (dd, dr));
            assert_eq!(
                verify_linked_circuit(&shape, &gens, &inst, &bytes, &link, &c).unwrap(),
                d
            );
        }

        let (arrays, pi, _) = rp57::<F<C>>(2, b"streamed first inner circuit");
        let counts = pi.iter().map(|p| 1 << p).collect();
        let (c, inst, wit) = UniformCircuit::build(
            "streamed first inner",
            arrays,
            pi,
            counts,
            Vec::new(),
            11,
            4,
            b"streamed first inner witness",
        );
        let shape = c.shape;
        assert!(
            (2usize << shape.sw()) >> shape.inner_blocks()[0] >= crate::kern::SEGMENT,
            "a first round with a support"
        );
        let gens = Gens::<C>::new(shape.cols());
        let prove = |circuit: &dyn Circuit<F<C>>| {
            let mut rng = SpikeRng::new(b"streamed rp57");
            prove_circuit(&shape, &gens, &inst, &wit, &mut rng, circuit).0
        };
        let bytes = prove(&c).to_bytes();
        assert_eq!(
            bytes,
            prove(&Dense(&c)).to_bytes(),
            "byte-identical proof with a support"
        );
        verify_circuit(&shape, &gens, &inst, &bytes, &c).unwrap();
    }

    #[test]
    fn streamed_first_inner_round_proves_the_split_table_bytes_on_both_curves() {
        check::<iroha_pasta::Ep>();
        check::<iroha_pasta::Eq>();
    }
}
