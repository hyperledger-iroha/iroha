//! First-round IPA folding over an immutable, reusable public basis.

#[path = "joint.rs"]
mod joint;

use super::straus::{Addition, add_digits, straus_block};
use super::*;
use std::{
    ops::Deref,
    sync::{Mutex, OnceLock, TryLockError},
};

// A wallet challenge's two GLV components each fit 65 bits.
const TWO_PART_SHIFT: u32 = 32;
const THREE_PART_SHIFT: u32 = 22;
const WINDOW: u32 = 4;
const ODDS: usize = 1 << (WINDOW - 2);
const MIN_COLUMNS: usize = 1 << 14;
const MAX_COLUMNS: usize = 1 << 18;

/// Maximum retained heap bytes for the first-fold table at this basis size.
/// Two upper-half tables store affine points of 64 bytes each. Half of this
/// budget admits one table. Smaller budgets use the ordinary generator fold.
#[must_use]
pub const fn fixed_fold_cache_bytes(columns: usize) -> usize {
    if columns >= MIN_COLUMNS && columns <= MAX_COLUMNS && columns.is_power_of_two() {
        columns * std::mem::size_of::<crate::EpAffine>()
    } else {
        0
    }
}

/// Cached shifts of the same immutable upper-half generators.
enum Shifted<A> {
    At32(Vec<A>),
    At22And44(Vec<A>, Vec<A>),
}

/// The original generators and their lazily derived upper-half multiples.
/// The generators can only be borrowed; a new basis has its own empty table.
pub struct FixedGeneratorBasis<C: PastaCurve> {
    generators: Vec<C::AffineExt>,
    shifted: OnceLock<Shifted<C::AffineExt>>,
    preparing: Mutex<()>,
}

impl<C: PastaCurve> From<Vec<C::AffineExt>> for FixedGeneratorBasis<C> {
    fn from(generators: Vec<C::AffineExt>) -> Self {
        Self {
            generators,
            shifted: OnceLock::new(),
            preparing: Mutex::new(()),
        }
    }
}

impl<C: PastaCurve> Deref for FixedGeneratorBasis<C> {
    type Target = [C::AffineExt];

    fn deref(&self) -> &Self::Target {
        &self.generators
    }
}

impl<'a, C: PastaCurve> IntoIterator for &'a FixedGeneratorBasis<C> {
    type Item = &'a C::AffineExt;
    type IntoIter = std::slice::Iter<'a, C::AffineExt>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<C: PastaCurve> FixedGeneratorBasis<C> {
    /// Maximum additional retained bytes for a cold basis; half admits one shift.
    #[must_use]
    pub fn pending_cache_bytes(&self) -> usize {
        if self.shifted.get().is_none() {
            fixed_fold_cache_bytes(self.len())
        } else {
            0
        }
    }

    /// Prepare the immutable upper-half table for repeated public openings.
    /// This is optional. Callers with one-shot inputs or insufficient memory
    /// can fold directly, and repeated preparations share a single table.
    pub fn prepare_first_fold(&self) {
        self.prepare_first_fold_with_budget(self.pending_cache_bytes());
    }

    /// Prepare the largest supported first-fold table that fits the retained
    /// byte budget. Concurrent callers can fold while a table is built.
    pub fn prepare_first_fold_with_budget(&self, budget: usize) {
        let full = self.pending_cache_bytes();
        if full == 0 || budget < full / 2 {
            return;
        }
        // A worker inside shifted_points can steal another opening from this
        // same Rayon pool. Never wait for a parallel table build here.
        let _guard = match self.preparing.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::WouldBlock) => return,
            Err(TryLockError::Poisoned(err)) => err.into_inner(),
        };
        if self.shifted.get().is_none() {
            let high = &self[self.len() / 2..];
            let table = if budget >= full {
                let middle = shifted_points::<C>(high, THREE_PART_SHIFT);
                let upper = shifted_points::<C>(&middle, THREE_PART_SHIFT);
                Shifted::At22And44(middle, upper)
            } else {
                Shifted::At32(shifted_points::<C>(high, TWO_PART_SHIFT))
            };
            let _ = self.shifted.set(table);
        }
    }

    /// Fold the public pairs as `lo + u * hi`. The cached shifts let the
    /// two GLV components share one ladder over two or three shorter parts.
    #[must_use]
    pub fn fold_vartime(&self, u: &C::ScalarExt) -> Vec<C::AffineExt> {
        let (low, high) = self.split_at(self.len() / 2);
        let folded = match self.shifted.get() {
            Some(Shifted::At32(upper)) => {
                fold_with_shift::<C, 2>(low, [high, upper], TWO_PART_SHIFT, u)
            }
            Some(Shifted::At22And44(middle, upper)) => {
                fold_with_shift::<C, 3>(low, [high, middle, upper], THREE_PART_SHIFT, u)
            }
            None => None,
        };
        folded.unwrap_or_else(|| folded_generators_vartime::<C>(self, u))
    }
}

fn fold_with_shift<C: PastaCurve, const BASES: usize>(
    low: &[C::AffineExt],
    bases: [&[C::AffineExt]; BASES],
    shift: u32,
    u: &C::ScalarExt,
) -> Option<Vec<C::AffineExt>> {
    let schedule = schedule::<C, BASES>(u, shift)?;
    let mut out = low.to_vec();
    // Bound the number of table entries per worker to the two-base layout.
    let block = (block_lanes(low.len(), rayon::current_num_threads()) * 2 / BASES).max(1);
    out.par_chunks_mut(block)
        .enumerate()
        .with_max_len(1)
        .for_each(|(i, output)| {
            let start = i * block;
            let parts = bases.map(|points| &points[start..start + output.len()]);
            let ok = match &schedule {
                Schedule::Joint(columns) => joint::fold_block::<C, BASES>(parts, output, columns),
                Schedule::Wide(columns) => straus_block::<C, BASES, ODDS>(parts, output, columns),
            };
            if !ok {
                fold_block_reference::<C>(output, parts[0], u);
            }
        });
    Some(out)
}

enum Schedule {
    Joint(Vec<Vec<joint::Digit>>),
    Wide(Vec<Vec<Addition>>),
}

fn schedule<C: PastaCurve, const BASES: usize>(u: &C::ScalarExt, shift: u32) -> Option<Schedule> {
    let d = C::glv_decompose(u)?;
    let mask = (1u128 << shift) - 1;
    if d.k1 <= mask && d.k2 <= mask {
        return None;
    }
    // The last part is unmasked so full-width GLV components also reconstruct.
    let part = |value: u128, index: usize| {
        let high = value >> (index as u32 * shift);
        if index + 1 == BASES {
            high
        } else {
            high & mask
        }
    };
    let mut columns = Vec::new();
    if d.k1 >> 65 == 0 && d.k2 >> 65 == 0 {
        let signed = |v: u128, negative: bool| if negative { -(v as i64) } else { v as i64 };
        for i in 0..BASES {
            joint::digits::<BASES>(
                i,
                signed(part(d.k1, i), d.k1_neg),
                signed(part(d.k2, i), d.k2_neg),
                &mut columns,
            );
        }
        return Some(Schedule::Joint(columns));
    }
    let mut columns = Vec::new();
    for (endo, scalar, negative) in [(false, d.k1, d.k1_neg), (true, d.k2, d.k2_neg)] {
        for i in 0..BASES {
            add_digits::<BASES>(
                &mut columns,
                i,
                endo,
                &wnaf_u128(part(scalar, i), WINDOW),
                negative,
            );
        }
    }
    Some(Schedule::Wide(columns))
}

fn shifted_points<C: PastaCurve>(high: &[C::AffineExt], shift: u32) -> Vec<C::AffineExt> {
    let block = block_lanes(high.len(), rayon::current_num_threads());
    let mut points = high.to_vec();
    points
        .par_chunks_mut(block)
        .with_max_len(1)
        .for_each(|out| {
            let mut xs: Vec<_> = out.iter().map(PastaAffine::x).collect();
            let mut ys: Vec<_> = out.iter().map(PastaAffine::y).collect();
            let mut scratch = Scratch {
                den: vec![C::Base::ZERO; out.len()],
                prefix: vec![C::Base::ZERO; out.len()],
            };
            if (0..shift).all(|_| ba_double(&mut xs, &mut ys, &mut scratch)) {
                for (i, point) in out.iter_mut().enumerate() {
                    *point = crate::curve::affine_unchecked::<C::AffineExt>(xs[i], ys[i]);
                }
            } else {
                let doubled: Vec<_> = out
                    .iter()
                    .map(|p| (0..shift).fold(C::from(*p), |q, _| q.double()))
                    .collect();
                C::batch_normalize(&doubled, out);
            }
        });
    points
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Ep, Eq};
    use ff::{PrimeField, WithSmallOrderMulGroup};
    use group::{Curve, Group};
    use rand_chacha::ChaCha20Rng;
    use rand_core::SeedableRng;

    #[test]
    fn cold_and_warm_cache_sizes_are_bounded() {
        for n in [
            0,
            MIN_COLUMNS / 2,
            MIN_COLUMNS + 1,
            MAX_COLUMNS * 2,
            usize::MAX,
        ] {
            assert_eq!(fixed_fold_cache_bytes(n), 0);
        }
        assert_eq!(
            std::mem::size_of::<crate::EpAffine>(),
            std::mem::size_of::<crate::EqAffine>()
        );
        assert_eq!(fixed_fold_cache_bytes(MAX_COLUMNS), 16 << 20);
        assert_eq!(fixed_fold_cache_bytes(MAX_COLUMNS / 2), 8 << 20);
        let one = Ep::generator().to_affine();
        let basis = FixedGeneratorBasis::<Ep>::from(vec![one; MIN_COLUMNS]);
        assert_eq!(basis.pending_cache_bytes(), MIN_COLUMNS * 64);
        basis.prepare_first_fold();
        assert_eq!(basis.pending_cache_bytes(), 0);
        let table = basis.shifted.get().unwrap();
        basis.prepare_first_fold();
        assert!(std::ptr::eq(basis.shifted.get().unwrap(), table));
        assert!(matches!(table, Shifted::At22And44(..)));
        let limited = FixedGeneratorBasis::<Ep>::from(basis.to_vec());
        let full = limited.pending_cache_bytes();
        limited.prepare_first_fold_with_budget(full / 2 - 1);
        assert_eq!(limited.pending_cache_bytes(), full);
        limited.prepare_first_fold_with_budget(full / 2);
        assert!(matches!(limited.shifted.get(), Some(Shifted::At32(..))));
        assert_eq!(limited.pending_cache_bytes(), 0);
        let short = FixedGeneratorBasis::<Ep>::from(basis[..MIN_COLUMNS / 2].to_vec());
        short.prepare_first_fold();
        assert!(short.shifted.get().is_none());
        let fresh = FixedGeneratorBasis::<Ep>::from(basis.to_vec());
        assert!(fresh.shifted.get().is_none());
    }

    #[test]
    fn shared_first_fold_preparation_does_not_wait_on_rayon_workers() {
        let p = Ep::generator().to_affine();
        let u = crate::Fq::from((1u64 << TWO_PART_SHIFT) + 31);
        let expected = (Ep::from(p) + Ep::from(p) * u).to_affine();
        for workers in [1, 2] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap();
            let basis = FixedGeneratorBasis::<Ep>::from(vec![p; MIN_COLUMNS]);
            // An opening entering while a builder owns the claim can finish
            // the ordinary fold immediately, even on a one-worker pool.
            let claim = basis.preparing.lock().unwrap();
            pool.install(|| {
                basis.prepare_first_fold();
                assert!(basis.shifted.get().is_none());
                assert!(basis.fold_vartime(&u).iter().all(|q| *q == expected));
            });
            drop(claim);
            let open = || {
                basis.prepare_first_fold();
                assert!(basis.fold_vartime(&u).iter().all(|q| *q == expected));
            };
            pool.install(|| rayon::join(open, open));
            assert_eq!(basis.pending_cache_bytes(), 0);
        }
    }

    fn compare<C: PastaCurve>() {
        let mut rng = ChaCha20Rng::seed_from_u64(8989);
        let zeta = C::ScalarExt::ZETA;
        let limb = C::ScalarExt::from_u128((1u128 << 64) + (1 << 32) + 3);
        let wallet = (limb + C::ScalarExt::from(97)) * zeta - limb;
        let full = C::ScalarExt::random(&mut rng);
        let half = 133;
        let mut bases: Vec<_> = (0..2 * half)
            .map(|_| C::random(&mut rng).to_affine())
            .collect();
        let compare = |bases: &[C::AffineExt]| {
            let basis = FixedGeneratorBasis::<C>::from(bases.to_vec());
            let shifted = shifted_points::<C>(&basis[half..], TWO_PART_SHIFT);
            for (p, q) in basis[half..].iter().zip(&shifted) {
                assert_eq!(
                    C::from(*p) * C::ScalarExt::from(1u64 << TWO_PART_SHIFT),
                    C::from(*q)
                );
            }
            assert!(basis.shifted.set(Shifted::At32(shifted)).is_ok());
            let large = FixedGeneratorBasis::<C>::from(bases.to_vec());
            let middle = shifted_points::<C>(&large[half..], THREE_PART_SHIFT);
            let upper = shifted_points::<C>(&middle, THREE_PART_SHIFT);
            assert!(large.shifted.set(Shifted::At22And44(middle, upper)).is_ok());
            assert!(matches!(
                schedule::<C, 2>(&wallet, TWO_PART_SHIFT),
                Some(Schedule::Joint(_))
            ));
            assert!(matches!(
                schedule::<C, 2>(&full, TWO_PART_SHIFT),
                Some(Schedule::Wide(_))
            ));
            for u in [
                C::ScalarExt::ZERO,
                C::ScalarExt::ONE,
                -C::ScalarExt::ONE,
                C::ScalarExt::from((1u64 << THREE_PART_SHIFT) - 1),
                C::ScalarExt::from(1u64 << (2 * THREE_PART_SHIFT)),
                C::ScalarExt::from((1u64 << (2 * THREE_PART_SHIFT)) + 1),
                C::ScalarExt::from(1u64 << TWO_PART_SHIFT),
                wallet,
                -wallet,
                full,
                -full,
            ] {
                let out = basis.fold_vartime(&u);
                assert_eq!(large.fold_vartime(&u), out);
                for ((lo, hi), got) in basis.iter().zip(&basis[half..]).zip(out) {
                    assert_eq!(C::from(got), C::from(*lo) + C::from(*hi) * u);
                }
            }
        };
        compare(&bases);
        // With all inputs finite, force exceptional final denominators after
        // the entire multiplication: opposite points in lane 1 and equal
        // points in lane 2. The complete fallback must see the original lows.
        bases[1] = (-(C::from(bases[half + 1]) * wallet)).to_affine();
        bases[2] = (C::from(bases[half + 2]) * wallet).to_affine();
        compare(&bases);
        // Infinity in the upper half exercises the separate preparation and
        // input-preflight fallbacks.
        bases[half] = C::AffineExt::default();
        compare(&bases);
    }

    #[test]
    fn fixed_fold_matches_complete_products_on_both_curves() {
        compare::<Ep>();
        compare::<Eq>();
    }
}
