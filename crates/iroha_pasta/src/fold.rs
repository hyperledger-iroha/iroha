//! Lockstep batch-affine GLV generator folding for the IPA prover.
//!
//! One IPA round replaces the generator vector `G` of length `2h` by
//! `G'[i] = G[i] + u * G[i + h]` for the round challenge `u`. The vendored
//! prover (`parallel_generator_collapse`) does this with an independent
//! constant-time double-and-add per point. The challenge is a public
//! Fiat-Shamir value, so variable time is acceptable, and the same scalar
//! multiplies every point:
//!
//! - the challenge is split once with GLV and recoded into width-5 wNAF, or
//!   width 4 when the public wallet schedule saves at least 2% of modeled work;
//! - an ordinary fold with at least 8192 output points also considers joint
//!   digits across the two wallet-sized GLV components. It uses three to five
//!   endomorphism orbits when they cost less than the selected wNAF schedule;
//! - points are processed in blocks of up to 2048 lanes that run the same
//!   doubling/addition sequence in lockstep, so each step costs one shared
//!   field inversion for the whole block (batch-affine arithmetic);
//! - several workers share a large fold in about eight blocks each, taken one
//!   at a time, so cores of unequal speed fold in proportion to their speed
//!   ([`block_lanes`]);
//! - the endomorphism half reuses the odd-multiple table with `x` scaled by
//!   `beta`.
//!
//! The batch-affine formulas are incomplete. When any lane of a block hits an
//! exceptional case (a zero denominator: equal or opposite points, the
//! identity), that block is recomputed with the complete projective formulas.
//! The output is therefore exactly `G[i] + u * G[i + h]`, normalised to affine,
//! for every input, identical to the vendored collapse.

use crate::{CancellationToken, Cancelled};
use ff::Field;
use group::CurveAffine;
use rayon::prelude::*;

use crate::curve::endo::wnaf_u128;
use crate::curve::{GlvDecomposition, PastaAffine, PastaCurve};
use crate::field::PastaField;

mod fixed;
mod four;
mod ordinary;
mod straus;
pub use fixed::{FixedGeneratorBasis, fixed_fold_cache_bytes};
pub use four::folded_generators_four_vartime;

/// Lanes per lockstep block.
pub const FOLD_BLOCK: usize = 2048;
/// Fewest lanes per block when several workers share a fold. A block's steps
/// share one inversion each, which costs about 6% of the block's work at 128
/// lanes (13% at 64, 3% at 256 and under 1% at 2048; one worker, `2^13`
/// lanes).
const SHARED_BLOCK_MIN: usize = 128;
/// Blocks per worker when several workers share a fold.
const BLOCKS_PER_WORKER: usize = 8;

/// Lanes per block for a fold of `half` lanes on `threads` workers.
///
/// With one equal block per worker a fold lasts as long as its slowest core's
/// block, and the cores of one phone differ about six-fold in speed. A large
/// fold therefore gives each worker about [`BLOCKS_PER_WORKER`] blocks, taken
/// one at a time, so a fast core folds more of them. A block is never smaller
/// than [`SHARED_BLOCK_MIN`] lanes and never larger than the one-per-worker
/// block, so small folds keep that split. On a Pixel 6 the folds of a
/// `2^16`-point IPA with full-width challenges took 9% less time under this
/// rule (834 to 760 ms); on eight equal cores they take about 2% more, because
/// the shared inversions cover fewer lanes.
fn block_lanes(half: usize, threads: usize) -> usize {
    let whole = FOLD_BLOCK.min(half.div_ceil(threads).max(64));
    if threads <= 1 {
        return whole;
    }
    (half / (threads * BLOCKS_PER_WORKER))
        .max(SHARED_BLOCK_MIN)
        .min(whole)
}
/// Default width of the wNAF recoding.
const WIDTH: u32 = 5;
/// Odd multiples `1, 3, ..., 15` held per lane.
const TABLE: usize = 1 << (WIDTH - 2);
const NARROW_WIDTH: u32 = 4;
const NARROW_TABLE: usize = 1 << (NARROW_WIDTH - 2);

/// Cost per lane of the actual lockstep schedule, including its full odd table.
/// A batch reciprocal costs 3 multiplications per lane. With multiplication
/// weighted at 10 and squaring at 9, a double costs 5M+2S, an add costs 5M+S
/// and a fused double/add costs 9M+2S. Each endomorphism x row adds 1M.
fn window_cost(d1: &[i8], d2: &[i8], rows: usize) -> usize {
    let len = d1.len().max(d2.len());
    // Both wallet components are nonzero. The initial column copies its first
    // term; every later occupied column fuses its first term with the double.
    let terms = d1.iter().chain(d2).filter(|&&d| d != 0).count();
    let overlap = d1
        .iter()
        .zip(d2)
        .filter(|(a, b)| **a != 0 && **b != 0)
        .count();
    let fused = terms - overlap - 1;
    let doubles = len - fused; // len - 1 in the loop, plus the table double
    let adds = overlap + rows; // rows - 1 table adds and the final low generator
    68 * doubles + 59 * adds + 108 * fused + 10 * rows
}

fn signed_digits(d: &GlvDecomposition, width: u32) -> (Vec<i8>, Vec<i8>) {
    let recode = |value, negative| {
        let mut digits = wnaf_u128(value, width);
        if negative {
            for digit in &mut digits {
                *digit = -*digit;
            }
        }
        digits
    };
    (recode(d.k1, d.k1_neg), recode(d.k2, d.k2_neg))
}

/// A fold challenge recoded once for all blocks.
#[derive(Clone, Debug)]
pub struct FoldChallenge<F> {
    scalar: F,
    narrow_table: bool,
    /// Signed decomposition when both public magnitudes fit the wallet range.
    wallet_components: Option<(i128, i128)>,
    /// wNAF digits of the first GLV half, sign folded in, least significant first.
    d1: Vec<i8>,
    /// wNAF digits of the second GLV half (applied through the endomorphism).
    d2: Vec<i8>,
}

impl<F: PastaField> FoldChallenge<F> {
    /// Recodes `scalar` for curve `C`. Returns `None` if the GLV split fails
    /// (impossible for the Pasta constants; callers then use the reference
    /// path).
    pub fn new<C: PastaCurve<ScalarExt = F>>(scalar: &F) -> Option<Self> {
        let d = C::glv_decompose(scalar)?;
        // A wallet half starts at 2 and consumes 63 signed binary steps.
        // Only that public magnitude range is eligible for the smaller table.
        let wallet_components = ordinary::wallet_components(&d);
        let narrow_table = if wallet_components.is_some() {
            // Each candidate schedule is dropped before allocating the next.
            let cost =
                |width, rows| window_cost(&wnaf_u128(d.k1, width), &wnaf_u128(d.k2, width), rows);
            100 * cost(NARROW_WIDTH, NARROW_TABLE) <= 98 * cost(WIDTH, TABLE)
        } else {
            false
        };
        let (d1, d2) = signed_digits(&d, if narrow_table { NARROW_WIDTH } else { WIDTH });
        Some(Self {
            scalar: *scalar,
            narrow_table,
            wallet_components,
            d1,
            d2,
        })
    }

    /// The challenge scalar.
    pub fn scalar(&self) -> F {
        self.scalar
    }
}

/// Reusable per-block buffers.
struct Scratch<F> {
    den: Vec<F>,
    prefix: Vec<F>,
}

/// Inverts the public denominators, returning false for an exceptional lane.
fn invert_all<F: PastaField>(den: &mut [F], prefix: &mut [F]) -> bool {
    crate::field::batch_invert_nonzero(den, prefix, F::invert_vartime)
}

/// `acc <- 2 acc` on every lane. Returns false on a zero denominator.
fn ba_double<F: PastaField>(ax: &mut [F], ay: &mut [F], s: &mut Scratch<F>) -> bool {
    let m = ax.len();
    s.den[..m].copy_from_slice(ay);
    // Montgomery's trick distributes the final reciprocal to every lane.
    // Apply 3/2 there once so each slope is x² times 3/(2y).
    if !crate::field::batch_invert_nonzero(&mut s.den[..m], &mut s.prefix[..m], |p| {
        p.invert_vartime().map(|v| v * (F::ONE + F::TWO_INV))
    }) {
        return false;
    }
    for ((x, y), inv) in ax.iter_mut().zip(ay.iter_mut()).zip(s.den.iter()) {
        let x1 = *x;
        let lambda = x1.square() * inv;
        let x3 = lambda.square() - x1.double();
        *y = lambda * (x1 - x3) - *y;
        *x = x3;
    }
    true
}

/// `acc <- acc + (+-)(px, py)` on every lane. Returns false on a zero
/// denominator.
fn ba_add<F: PastaField>(
    ax: &mut [F],
    ay: &mut [F],
    px: &[F],
    py: &[F],
    neg: bool,
    s: &mut Scratch<F>,
) -> bool {
    let m = ax.len();
    for k in 0..m {
        s.den[k] = if neg { ax[k] - px[k] } else { px[k] - ax[k] };
    }
    if !invert_all(&mut s.den[..m], &mut s.prefix[..m]) {
        return false;
    }
    for k in 0..m {
        let (x1, y1) = (ax[k], ay[k]);
        let numerator = if neg { py[k] + y1 } else { py[k] - y1 };
        let lambda = numerator * s.den[k];
        let x3 = lambda.square() - x1 - px[k];
        ay[k] = lambda * (x1 - x3) - y1;
        ax[k] = x3;
    }
    true
}

/// Folds an affine double and its first signed add into 2P + Q.
/// For T = P + Q with slope `s`, the slope of T + P is
/// `-s - 2 * yP / (xT - xP)`. This skips the square for doubling P and the
/// multiplication for yT. Either zero denominator retries the original operations
/// from P. The two work slices held odd-table coordinates earlier in this block.
fn ba_double_add<F: PastaField>(
    ax: &mut [F],
    ay: &mut [F],
    px: &[F],
    py: &[F],
    negative: bool,
    scratch: &mut Scratch<F>,
    (slope, sum_x): (&mut [F], &mut [F]),
) -> bool {
    let m = ax.len();
    for i in 0..m {
        scratch.den[i] = if negative {
            ax[i] - px[i]
        } else {
            px[i] - ax[i]
        };
    }
    if !invert_all(&mut scratch.den[..m], &mut scratch.prefix[..m]) {
        return ba_double(ax, ay, scratch) && ba_add(ax, ay, px, py, negative, scratch);
    }
    for i in 0..m {
        let numerator = if negative {
            py[i] + ay[i]
        } else {
            py[i] - ay[i]
        };
        let first = numerator * scratch.den[i];
        let xt = first.square() - ax[i] - px[i];
        slope[i] = first;
        sum_x[i] = xt;
        scratch.den[i] = ax[i] - xt;
    }
    // The second slope is 2*yP/(xP-xT) - first. Scale the common
    // reciprocal once before it is distributed across the batch.
    if !crate::field::batch_invert_nonzero(&mut scratch.den[..m], &mut scratch.prefix[..m], |p| {
        p.invert_vartime().map(|v| v.double())
    }) {
        return ba_double(ax, ay, scratch) && ba_add(ax, ay, px, py, negative, scratch);
    }
    for i in 0..m {
        let second = ay[i] * scratch.den[i] - slope[i];
        let xr = second.square() - ax[i] - sum_x[i];
        ay[i] = second * (ax[i] - xr) - ay[i];
        ax[i] = xr;
    }
    true
}

/// Folds one block in lockstep: `lo[i] <- lo[i] + u * hi[i]`. Returns false
/// (leaving `lo` untouched) on any exceptional case.
fn fold_block<C: PastaCurve, const ROWS: usize>(
    lo: &mut [C::AffineExt],
    hi: &[C::AffineExt],
    ch: &FoldChallenge<C::ScalarExt>,
) -> bool {
    let m = lo.len();
    if lo
        .iter()
        .chain(hi.iter())
        .any(|p| bool::from(p.is_identity()))
    {
        return false;
    }
    let mut s = Scratch {
        den: vec![C::Base::ZERO; m],
        prefix: vec![C::Base::ZERO; m],
    };
    // Odd multiples of every high generator, up to 7P or 15P.
    let mut tx = vec![vec![C::Base::ZERO; m]; ROWS];
    let mut ty = vec![vec![C::Base::ZERO; m]; ROWS];
    for (k, p) in hi.iter().enumerate() {
        tx[0][k] = p.x();
        ty[0][k] = p.y();
    }
    let mut dx = tx[0].clone();
    let mut dy = ty[0].clone();
    if !ba_double(&mut dx, &mut dy, &mut s) {
        return false;
    }
    for j in 1..ROWS {
        let (done_x, rest_x) = tx.split_at_mut(j);
        let (done_y, rest_y) = ty.split_at_mut(j);
        rest_x[0].copy_from_slice(&done_x[j - 1]);
        rest_y[0].copy_from_slice(&done_y[j - 1]);
        if !ba_add(&mut rest_x[0], &mut rest_y[0], &dx, &dy, false, &mut s) {
            return false;
        }
    }
    let beta = C::AffineExt::endo_beta();
    let tzx: Vec<Vec<C::Base>> = tx
        .iter()
        .map(|v| v.iter().map(|x| *x * beta).collect())
        .collect();

    let len = ch.d1.len().max(ch.d2.len());
    let mut ax = vec![C::Base::ZERO; m];
    let mut ay = vec![C::Base::ZERO; m];
    let mut started = false;
    for pos in (0..len).rev() {
        let mut additions = [
            (ch.d1.get(pos).copied().unwrap_or(0), &tx),
            (ch.d2.get(pos).copied().unwrap_or(0), &tzx),
        ]
        .into_iter()
        .filter(|(digit, _)| *digit != 0);
        if started {
            if let Some((digit, xs)) = additions.next() {
                let j = (usize::from(digit.unsigned_abs()) - 1) / 2;
                if !ba_double_add(
                    &mut ax,
                    &mut ay,
                    &xs[j],
                    &ty[j],
                    digit < 0,
                    &mut s,
                    (&mut dx, &mut dy),
                ) {
                    return false;
                }
            } else if !ba_double(&mut ax, &mut ay, &mut s) {
                return false;
            }
        }
        for (digit, xs) in additions {
            let j = (usize::from(digit.unsigned_abs()) - 1) / 2;
            if started {
                if !ba_add(&mut ax, &mut ay, &xs[j], &ty[j], digit < 0, &mut s) {
                    return false;
                }
            } else {
                ax.copy_from_slice(&xs[j]);
                if digit < 0 {
                    for (a, y) in ay.iter_mut().zip(ty[j].iter()) {
                        *a = -*y;
                    }
                } else {
                    ay.copy_from_slice(&ty[j]);
                }
                started = true;
            }
        }
    }
    if !started {
        // u * hi = identity for every lane; lo is unchanged.
        return true;
    }
    let lx: Vec<C::Base> = lo.iter().map(PastaAffine::x).collect();
    let ly: Vec<C::Base> = lo.iter().map(PastaAffine::y).collect();
    if !ba_add(&mut ax, &mut ay, &lx, &ly, false, &mut s) {
        return false;
    }
    for (k, out) in lo.iter_mut().enumerate() {
        *out = crate::curve::affine_unchecked::<C::AffineExt>(ax[k], ay[k]);
    }
    true
}

/// Reference fold of one block with the complete formulas.
fn fold_block_reference<C: PastaCurve>(
    lo: &mut [C::AffineExt],
    hi: &[C::AffineExt],
    u: &C::ScalarExt,
) {
    let tmp: Vec<C> = lo
        .iter()
        .zip(hi.iter())
        .map(|(l, h)| l.to_curve() + h.to_curve().mul_vartime(u))
        .collect();
    C::batch_normalize(&tmp, lo);
}

/// Folds the generator vector in place: for `h = g.len() / 2`,
/// `g[i] <- g[i] + u * g[i + h]` for `i < h`. Returns `h`; the caller
/// truncates (as the vendored collapse does).
///
/// Runs blocks on the caller's Rayon pool. Public challenges only.
pub fn fold_generators_vartime<C: PastaCurve>(g: &mut [C::AffineExt], u: &C::ScalarExt) -> usize {
    match FoldChallenge::new::<C>(u) {
        Some(challenge) => fold_generators_with::<C>(g, &challenge),
        None => fold_generators_reference::<C>(g, u),
    }
}

/// Folds the public generator pairs of a borrowed input into a new half-length
/// vector, preserving the installed bases. Each output is
/// `g[i] + u * g[i + g.len()/2]`, as in [`fold_generators_vartime`].
///
/// Public challenges only.
#[must_use]
pub fn folded_generators_vartime<C: PastaCurve>(
    g: &[C::AffineExt],
    u: &C::ScalarExt,
) -> Vec<C::AffineExt> {
    let half = g.len() / 2;
    let (lo, rest) = g.split_at(half);
    let mut output = lo.to_vec();
    let challenge = FoldChallenge::new::<C>(u);
    fold_halves::<C>(&mut output, &rest[..half], u, challenge.as_ref(), None)
        .expect("no cancellation signal");
    output
}

/// [`fold_generators_vartime`] with a precomputed recoding of the challenge.
///
/// The challenge scalar is `challenge.scalar()`, used both by the lockstep
/// blocks and by the complete-formula fallback of exceptional blocks, so the
/// result cannot mix two challenges.
pub fn fold_generators_with<C: PastaCurve>(
    g: &mut [C::AffineExt],
    challenge: &FoldChallenge<C::ScalarExt>,
) -> usize {
    fold_blocks::<C>(g, &challenge.scalar(), Some(challenge), None).expect("no cancellation signal")
}

/// The fold with the complete projective formulas only (the fallback path of
/// [`fold_generators_vartime`]); the result is identical.
pub fn fold_generators_reference<C: PastaCurve>(g: &mut [C::AffineExt], u: &C::ScalarExt) -> usize {
    fold_blocks::<C>(g, u, None, None).expect("no cancellation signal")
}

/// Folds generators with an explicit operation signal.
///
/// # Errors
/// Returns [`Cancelled`] only after all Rayon tasks have joined. The caller
/// must discard the partially folded buffer after cancellation.
pub fn fold_generators_cancellable<C: PastaCurve>(
    g: &mut [C::AffineExt],
    u: &C::ScalarExt,
    cancellation: Option<&CancellationToken>,
) -> Result<usize, Cancelled> {
    CancellationToken::checkpoint(cancellation)?;
    let challenge = FoldChallenge::new::<C>(u);
    fold_blocks::<C>(g, u, challenge.as_ref(), cancellation)
}

/// Folds every block in lockstep when `challenge` (the recoding of `u`) is
/// given, else, and for exceptional blocks, with the complete formulas.
fn fold_blocks<C: PastaCurve>(
    g: &mut [C::AffineExt],
    u: &C::ScalarExt,
    challenge: Option<&FoldChallenge<C::ScalarExt>>,
    cancellation: Option<&CancellationToken>,
) -> Result<usize, Cancelled> {
    let half = g.len() / 2;
    let (lo, rest) = g.split_at_mut(half);
    fold_halves::<C>(lo, &rest[..half], u, challenge, cancellation)
}

fn fold_halves<C: PastaCurve>(
    lo: &mut [C::AffineExt],
    hi: &[C::AffineExt],
    u: &C::ScalarExt,
    challenge: Option<&FoldChallenge<C::ScalarExt>>,
    cancellation: Option<&CancellationToken>,
) -> Result<usize, Cancelled> {
    CancellationToken::checkpoint(cancellation)?;
    debug_assert!(challenge.is_none_or(|ch| ch.scalar() == *u));
    let half = lo.len();
    if half == 0 {
        return Ok(0);
    }
    let block = block_lanes(half, rayon::current_num_threads().max(1));
    // The joint schedule amortizes its carry search over large ordinary folds.
    let joint = challenge.and_then(|ch| ordinary::Schedule::select(ch, half));
    // Every block is its own task: an idle worker takes the next block
    // instead of a share of the blocks fixed when the fold starts.
    lo.par_chunks_mut(block)
        .zip(hi.par_chunks(block))
        .with_max_len(1)
        .for_each(|(l, h)| {
            if CancellationToken::checkpoint(cancellation).is_err() {
                return;
            }
            let done = challenge.is_some_and(|ch| {
                if let Some(plan) = &joint {
                    plan.fold::<C>(l, h)
                } else if ch.narrow_table {
                    fold_block::<C, NARROW_TABLE>(l, h, ch)
                } else {
                    fold_block::<C, TABLE>(l, h, ch)
                }
            });
            if !done {
                fold_block_reference::<C>(l, h, u);
            }
        });
    CancellationToken::checkpoint(cancellation)?;
    Ok(half)
}

#[cfg(test)]
#[path = "fold/window_tests.rs"]
mod window_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curve::{Ep, EpAffine, Eq, EqAffine};
    use crate::field::{Fp, Fq};
    use group::{Curve, Group};
    use rand_chacha::ChaCha20Rng;
    use rand_core::SeedableRng;

    fn reference<C: PastaCurve>(g: &[C::AffineExt], u: &C::ScalarExt) -> Vec<C::AffineExt> {
        let h = g.len() / 2;
        let tmp: Vec<C> = (0..h)
            .map(|i| g[i].to_curve() + g[i + h].to_curve() * *u)
            .collect();
        crate::curve::batch_normalize(&tmp)
    }

    #[test]
    fn fold_matches_reference_random() {
        let mut rng = ChaCha20Rng::seed_from_u64(12);
        let g: Vec<EqAffine> = (0..300).map(|_| Eq::random(&mut rng).to_affine()).collect();
        for u in [
            Fp::random(&mut rng),
            Fp::ONE,
            -Fp::ONE,
            Fp::ZERO,
            Fp::from(3u64),
        ] {
            let mut ours = g.clone();
            let h = fold_generators_vartime::<Eq>(&mut ours, &u);
            assert_eq!(h, 150);
            assert_eq!(&ours[..h], &reference::<Eq>(&g, &u)[..]);
        }
    }

    #[test]
    fn scaled_batch_slopes_match_complete_points_across_partial_inverse_chains() {
        fn check<C: PastaCurve>() {
            let generator = C::generator();
            let p: Vec<_> = (1..=11)
                .map(|i| generator * C::ScalarExt::from(i))
                .collect();
            let q: Vec<_> = (17..28)
                .map(|i| generator * C::ScalarExt::from(i))
                .collect();
            let (pa, qa) = (
                crate::curve::batch_normalize(&p),
                crate::curve::batch_normalize(&q),
            );
            let px: Vec<_> = pa.iter().map(PastaAffine::x).collect();
            let py: Vec<_> = pa.iter().map(PastaAffine::y).collect();
            let qx: Vec<_> = qa.iter().map(PastaAffine::x).collect();
            let qy: Vec<_> = qa.iter().map(PastaAffine::y).collect();
            let mut scratch = Scratch {
                den: vec![C::Base::ZERO; p.len()],
                prefix: vec![C::Base::ZERO; p.len()],
            };
            for negative in [false, true] {
                let (mut x, mut y) = (px.clone(), py.clone());
                assert!(ba_double(&mut x, &mut y, &mut scratch));
                assert!(ba_add(&mut x, &mut y, &qx, &qy, negative, &mut scratch));
                let (mut fused_x, mut fused_y) = (px.clone(), py.clone());
                let mut slopes = vec![C::Base::ZERO; p.len()];
                let mut sums = slopes.clone();
                assert!(ba_double_add(
                    &mut fused_x,
                    &mut fused_y,
                    &qx,
                    &qy,
                    negative,
                    &mut scratch,
                    (&mut slopes, &mut sums)
                ));
                assert_eq!((&x, &y), (&fused_x, &fused_y));
                for i in 0..p.len() {
                    let expected =
                        (p[i].double() + if negative { -q[i] } else { q[i] }).to_affine();
                    assert_eq!((x[i], y[i]), (expected.x(), expected.y()));
                }
            }
        }
        check::<Ep>();
        check::<Eq>();
    }

    #[test]
    fn double_and_add_matches_complete_group_operations_on_both_curves() {
        fn check<C: PastaCurve>() {
            let generator = C::generator();
            let p = [generator, generator.double(), -generator];
            // Exercise both exceptional denominators in the middle of a batch.
            for q_mid in [generator, p[1], -p[1], p[1].double(), -p[1].double()] {
                let q = [p[1] + generator, q_mid, p[1].double()];
                let pa = crate::curve::batch_normalize(&p);
                let qa = crate::curve::batch_normalize(&q);
                let qx: Vec<_> = qa.iter().map(PastaAffine::x).collect();
                let qy: Vec<_> = qa.iter().map(PastaAffine::y).collect();
                for negative in [false, true] {
                    let mut x: Vec<_> = pa.iter().map(PastaAffine::x).collect();
                    let mut y: Vec<_> = pa.iter().map(PastaAffine::y).collect();
                    let mut slope = [C::Base::ZERO; 3];
                    let mut sum_x = [C::Base::ZERO; 3];
                    let mut scratch = Scratch {
                        den: vec![C::Base::ZERO; 3],
                        prefix: vec![C::Base::ZERO; 3],
                    };
                    let expected = std::array::from_fn::<_, 3, _>(|i| {
                        (p[i].double() + if negative { -q[i] } else { q[i] }).to_affine()
                    });
                    let finite = ba_double_add(
                        &mut x,
                        &mut y,
                        &qx,
                        &qy,
                        negative,
                        &mut scratch,
                        (&mut slope, &mut sum_x),
                    );
                    assert_eq!(
                        finite,
                        expected.iter().all(|q| !bool::from(q.is_identity()))
                    );
                    if finite {
                        for (i, point) in expected.iter().enumerate() {
                            assert_eq!((x[i], y[i]), (point.x(), point.y()));
                        }
                    }
                }
            }
        }
        check::<Ep>();
        check::<Eq>();
    }

    #[test]
    fn exceptional_lanes_fall_back() {
        let p = Ep::generator().to_affine();
        // lo = hi = P and u = 1: P + P needs a doubling; lo = -hi and u = 1 gives the identity.
        let mut g = vec![p, -p, p, p];
        let r = reference::<Ep>(&g, &Fq::ONE);
        fold_generators_vartime::<Ep>(&mut g, &Fq::ONE);
        assert_eq!(&g[..2], &r[..]);
        assert!(bool::from(g[1].is_identity()) || g[1] == r[1]);
        let mut with_identity = vec![EpAffine::default(), p];
        fold_generators_vartime::<Ep>(&mut with_identity, &Fq::from(5u64));
        assert_eq!(
            with_identity[0],
            (Ep::generator() * Fq::from(5u64)).to_affine()
        );
        let mut empty: Vec<EpAffine> = vec![p];
        assert_eq!(fold_generators_vartime::<Ep>(&mut empty, &Fq::ONE), 0);
    }

    #[test]
    fn precomputed_and_reference_entry_points_agree() {
        let mut rng = ChaCha20Rng::seed_from_u64(13);
        let mut g: Vec<EpAffine> = (0..200).map(|_| Ep::random(&mut rng).to_affine()).collect();
        // An exceptional lane forces one block onto the fallback, which must
        // use the challenge's own scalar.
        g[100 + 7] = g[7];
        let u = Fq::ONE;
        let expected = reference::<Ep>(&g, &u);
        let challenge = FoldChallenge::new::<Ep>(&u).unwrap();
        let mut with = g.clone();
        assert_eq!(fold_generators_with::<Ep>(&mut with, &challenge), 100);
        assert_eq!(&with[..100], &expected[..]);
        let mut plain = g.clone();
        assert_eq!(fold_generators_reference::<Ep>(&mut plain, &u), 100);
        assert_eq!(&plain[..100], &expected[..]);
        let random = Fq::random(&mut rng);
        let challenge = FoldChallenge::new::<Ep>(&random).unwrap();
        let mut with = g.clone();
        fold_generators_with::<Ep>(&mut with, &challenge);
        assert_eq!(&with[..100], &reference::<Ep>(&g, &random)[..]);
    }

    /// One worker keeps full blocks and small folds keep one block per
    /// worker; a large fold gives several workers about eight blocks each of
    /// at least 128 lanes; and every split folds to the same points, also when
    /// the last block is short.
    #[test]
    fn several_workers_share_blocks_and_fold_to_the_same_points() {
        assert_eq!(block_lanes(8192, 1), FOLD_BLOCK);
        assert_eq!(block_lanes(40, 1), 64);
        assert_eq!(block_lanes(32768, 8), 512);
        assert_eq!(block_lanes(8192, 8), 128);
        assert_eq!(block_lanes(2048, 8), 128);
        assert_eq!(block_lanes(1024, 8), 128);
        assert_eq!(block_lanes(512, 8), 64);
        assert_eq!(block_lanes(1, 8), 64);
        assert_eq!(block_lanes(1 << 20, 8), FOLD_BLOCK);
        let mut rng = ChaCha20Rng::seed_from_u64(14);
        // 2 * 1100 generators: eight blocks of 128 lanes and one of 76 on four
        // and on eight workers, one block on one worker.
        let g: Vec<EqAffine> = (0..2200)
            .map(|_| Eq::random(&mut rng).to_affine())
            .collect();
        let u = Fp::random(&mut rng);
        let expected = reference::<Eq>(&g, &u);
        for threads in [1usize, 2, 3, 4, 8] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .expect("thread pool");
            let mut ours = g.clone();
            assert_eq!(
                pool.install(|| fold_generators_vartime::<Eq>(&mut ours, &u)),
                1100
            );
            assert_eq!(&ours[..1100], &expected[..], "threads = {threads}");
        }
    }

    #[test]
    fn borrowed_fold_owns_only_the_reduced_vector_on_both_curves() {
        fn check<C: PastaCurve>() {
            let mut rng = ChaCha20Rng::seed_from_u64(63);
            let points: Vec<_> = (0..129).map(|_| C::random(&mut rng).to_affine()).collect();
            assert_eq!(std::mem::size_of::<C::AffineExt>(), 64);
            for len in [0, 1, 2, 128, 129] {
                let bases = &points[..len];
                for challenge in [
                    C::ScalarExt::ZERO,
                    C::ScalarExt::ONE,
                    C::ScalarExt::random(&mut rng),
                ] {
                    let result = folded_generators_vartime::<C>(bases, &challenge);
                    assert_eq!(result, reference::<C>(bases, &challenge));
                    assert_eq!(result.capacity(), len / 2);
                }
            }
        }
        check::<Ep>();
        check::<Eq>();
    }

    #[test]
    fn helpers() {
        let ch = FoldChallenge::new::<Eq>(&Fp::from(7u64)).unwrap();
        assert_eq!(ch.scalar(), Fp::from(7u64));
        let mut den = vec![Fq::from(2u64), Fq::ZERO];
        let mut pre = vec![Fq::ZERO; 2];
        assert!(!invert_all(&mut den, &mut pre));
    }
}
