//! Joint endomorphism digits for ordinary folds of a large public generator vector.

use super::{
    FoldChallenge, GlvDecomposition, NARROW_TABLE, PastaAffine, PastaCurve, Scratch, TABLE, ba_add,
    straus, window_cost,
};
use ff::Field;
use group::CurveAffine;

// Each row (a,b) represents a*P + b*phi(P). Its six unit multiples need
// one field multiplication: phi rotates (a,b) to (-b,a-b), while the three
// x coordinates are x, beta*x and -x-beta*x and share the same y.
const ROWS: [(i8, i8); 5] = [(1, 0), (1, -1), (2, -1), (1, -2), (0, -3)];
// Build consecutive rows as lhs +/- phi^rotation(rhs).
const ADDITIONS: [(usize, usize, usize, bool); 4] = [
    (0, 0, 1, true),
    (0, 1, 0, false),
    (1, 0, 1, true),
    (0, 2, 1, true),
];

#[derive(Clone, Copy, Default)]
struct Digit {
    a: i8,
    b: i8,
    row: usize,
    rotation: usize,
    negative: bool,
}

/// A single joint digit per occupied column. Its sign and both components
/// are public, as are all operations that choose the schedule.
pub(super) struct Schedule {
    rows: usize,
    columns: Vec<Vec<Digit>>,
    cost: usize,
}

fn digits(rows: usize) -> (Vec<Digit>, [Vec<usize>; 4]) {
    let mut digits = vec![Digit::default()];
    let mut by_parity: [Vec<usize>; 4] = Default::default();
    by_parity[0].push(0);
    for (row, &(mut a, mut b)) in ROWS[..rows].iter().enumerate() {
        for rotation in 0..3 {
            for sign in [1, -1] {
                let (a, b) = (a * sign, b * sign);
                by_parity[((a & 1) * 2 + (b & 1)) as usize].push(digits.len());
                digits.push(Digit {
                    a,
                    b,
                    row,
                    rotation,
                    negative: sign < 0,
                });
            }
            (a, b) = (-b, a - b);
        }
    }
    (digits, by_parity)
}

// Each remaining coefficient equals its original value shifted right by the
// bit position, plus a carry. All digits have components in [-3, 3], hence
// (carry + bit - digit) / 2 stays in [-4, 4] starting from zero.
const CARRIES: usize = 9 * 9;
const UNREACHED: u8 = u8::MAX;
const MIN_LANES: usize = 8192;

pub(super) fn wallet_components(d: &GlvDecomposition) -> Option<(i128, i128)> {
    let wallet = (1u128 << 63)..(1u128 << 65);
    if !wallet.contains(&d.k1) || !wallet.contains(&d.k2) {
        return None;
    }
    let signed = |n: i128, negative| if negative { -n } else { n };
    Some((
        signed(i128::try_from(d.k1).ok()?, d.k1_neg),
        signed(i128::try_from(d.k2).ok()?, d.k2_neg),
    ))
}

fn index(a: i8, b: i8) -> usize {
    debug_assert!((-4..=4).contains(&a) && (-4..=4).contains(&b));
    (9 * (a + 4) + (b + 4)) as usize
}

impl Schedule {
    fn with_rows(a: i128, b: i128, rows: usize) -> Option<Self> {
        let (digits, by_parity) = digits(rows);
        let mut scores = [UNREACHED; CARRIES];
        scores[index(0, 0)] = 0;
        let mut history = Vec::with_capacity(68);
        let mut best = None;
        // Two 65-bit magnitudes plus their bounded final signed carries.
        for bit in 0..68 {
            let (a, b) = (a >> bit, b >> bit);
            let mut next = [UNREACHED; CARRIES];
            let mut paths = [(0u8, 0u8); CARRIES];
            for (state, &occupied) in scores.iter().enumerate() {
                if occupied == UNREACHED {
                    continue;
                }
                let x = (state / 9) as i8 - 4 + (a & 1) as i8;
                let y = (state % 9) as i8 - 4 + (b & 1) as i8;
                for &i in &by_parity[((x & 1) * 2 + (y & 1)) as usize] {
                    let digit = digits[i];
                    let (ca, cb) = ((x - digit.a) / 2, (y - digit.b) / 2);
                    let target = index(ca, cb);
                    let used = occupied + u8::from(i != 0);
                    // Future columns depend only on these two carries. For an
                    // equal bit position fewer nonzero columns always wins.
                    if used >= next[target] {
                        continue;
                    }
                    next[target] = used;
                    paths[target] = (state as u8, i as u8);
                    if (a >> 1, b >> 1) == (-i128::from(ca), -i128::from(cb)) {
                        // Same 10*M + 9*S units as fold::window_cost. Every
                        // column below the leading digit costs a double (68).
                        // A nonzero replaces it by a fused double/add (+40).
                        // rows-1 table additions + one low-generator addition
                        // cost 59*rows; each orbit costs another 10 for beta*x.
                        let cost = 68 * bit + 40 * usize::from(used - 1) + 69 * rows;
                        if best.is_none_or(|(previous, _, _)| cost < previous) {
                            best = Some((cost, bit + 1, target));
                        }
                    }
                }
            }
            history.push(paths);
            if best.is_some_and(|(cost, _, _)| cost <= 68 * (bit + 1) + 69 * rows) {
                break;
            }
            scores = next;
        }
        let (cost, len, mut state) = best?;
        let mut columns = vec![Vec::new(); len];
        for bit in (0..len).rev() {
            let (previous, d) = history[bit][state];
            if d != 0 {
                columns[bit].push(digits[d as usize]);
            }
            state = usize::from(previous);
        }
        Some(Self {
            rows,
            columns,
            cost,
        })
    }

    pub(super) fn select<F>(ch: &FoldChallenge<F>, lanes: usize) -> Option<Self> {
        if lanes < MIN_LANES {
            return None;
        }
        let (a, b) = ch.wallet_components?;
        let wnaf_rows = if ch.narrow_table { NARROW_TABLE } else { TABLE };
        let wnaf_cost = window_cost(&ch.d1, &ch.d2, wnaf_rows);
        (3..=ROWS.len())
            .filter_map(|rows| Self::with_rows(a, b, rows))
            .min_by_key(|plan| plan.cost)
            .filter(|plan| plan.cost < wnaf_cost)
    }

    pub(super) fn fold<C: PastaCurve>(&self, lo: &mut [C::AffineExt], hi: &[C::AffineExt]) -> bool {
        if lo.iter().chain(hi).any(|p| bool::from(p.is_identity())) {
            return false;
        }
        let m = lo.len();
        let mut scratch = Scratch {
            den: vec![C::Base::ZERO; m],
            prefix: vec![C::Base::ZERO; m],
        };
        let beta = C::AffineExt::endo_beta();
        // At most twenty coordinate rows, four work rows and the two
        // accumulator rows in straus; the width-five fold uses more.
        let mut x: Vec<Vec<C::Base>> = Vec::with_capacity(3 * self.rows);
        let mut y: Vec<Vec<C::Base>> = Vec::with_capacity(self.rows);
        let mut dx: Vec<_> = hi.iter().map(PastaAffine::x).collect();
        let mut dy: Vec<_> = hi.iter().map(PastaAffine::y).collect();
        for row in 0..self.rows {
            if row > 0 {
                let (lhs, rhs, rotation, negative) = ADDITIONS[row - 1];
                dx.copy_from_slice(&x[3 * lhs]);
                dy.copy_from_slice(&y[lhs]);
                if !ba_add(
                    &mut dx,
                    &mut dy,
                    &x[3 * rhs + rotation],
                    &y[rhs],
                    negative,
                    &mut scratch,
                ) {
                    return false;
                }
            }
            let endo: Vec<_> = dx.iter().map(|x| *x * beta).collect();
            let conjugate = dx
                .iter()
                .zip(&endo)
                .map(|(x, beta_x)| -*x - beta_x)
                .collect();
            x.extend([dx.clone(), endo, conjugate]);
            y.push(dy.clone());
        }
        straus::accumulate::<C, _>(
            lo,
            &self.columns,
            &mut scratch,
            (&mut dx, &mut dy),
            |digit| {
                (
                    &x[3 * digit.row + digit.rotation],
                    &y[digit.row],
                    digit.negative,
                )
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Ep, Eq};
    use ff::{PrimeField, WithSmallOrderMulGroup};
    use group::Curve;

    #[test]
    fn joint_columns_reconstruct_both_signed_components_and_their_cost() {
        for a in [(1i128 << 63), (1 << 64) + 19, (1 << 65) - 1] {
            for b in [(1i128 << 63) + 1, (1 << 64) - 25, (1 << 65) - 1] {
                for (a, b) in [(a, b), (-a, b), (a, -b), (-a, -b)] {
                    for rows in 3..=ROWS.len() {
                        let plan = Schedule::with_rows(a, b, rows).unwrap();
                        let mut recovered = (0i128, 0i128);
                        let mut occupied = 0;
                        for column in plan.columns.iter().rev() {
                            recovered.0 *= 2;
                            recovered.1 *= 2;
                            if let [digit] = column.as_slice() {
                                occupied += 1;
                                let (mut x, mut y) = ROWS[digit.row];
                                for _ in 0..digit.rotation {
                                    (x, y) = (-y, x - y);
                                }
                                let sign = if digit.negative { -1 } else { 1 };
                                recovered.0 += i128::from(sign * x);
                                recovered.1 += i128::from(sign * y);
                            } else {
                                assert!(column.is_empty());
                            }
                        }
                        assert_eq!(recovered, (a, b));
                        assert_eq!(
                            plan.cost,
                            (plan.columns.len() - occupied) * 68 + (occupied - 1) * 108 + rows * 69
                        );
                    }
                }
            }
        }
    }

    fn group_oracle<C: PastaCurve>() {
        let p = C::generator();
        let a = C::ScalarExt::from_u128(18_892_524_178_111_212_657);
        let b = C::ScalarExt::from_u128(26_374_218_098_864_148_562);
        for scalar in [a + b * C::ScalarExt::ZETA, a - b * C::ScalarExt::ZETA] {
            let ch = FoldChallenge::new::<C>(&scalar).unwrap();
            let plan = Schedule::select(&ch, MIN_LANES).unwrap();
            assert!(Schedule::select(&ch, MIN_LANES - 1).is_none());
            let high: Vec<_> = (1..=19)
                .map(|i| (p * C::ScalarExt::from(i)).to_affine())
                .collect();
            let low: Vec<_> = high.iter().rev().copied().collect();
            let mut got = low.clone();
            assert!(plan.fold::<C>(&mut got, &high));
            for ((base, multiple), result) in low.iter().zip(&high).zip(&got) {
                assert_eq!(
                    *result,
                    (C::from(*base) + C::from(*multiple) * scalar).to_affine()
                );
            }
            // Final cancellation and an input identity require the complete
            // block fallback. Both failures leave every low generator intact.
            let mut cancelled = low.clone();
            cancelled[9] = (-(C::from(high[9]) * scalar)).to_affine();
            let original = cancelled.clone();
            assert!(!plan.fold::<C>(&mut cancelled, &high));
            assert_eq!(cancelled, original);
            let mut identity = high.clone();
            identity[9] = C::identity().to_affine();
            assert!(!plan.fold::<C>(&mut got, &identity));
        }
        let sparse = C::ScalarExt::from_u128(0x1_0000_a001_4002_8005)
            + C::ScalarExt::from_u128(0x80a0_0140_0280_0500) * C::ScalarExt::ZETA;
        let sparse = FoldChallenge::new::<C>(&sparse).unwrap();
        assert!(sparse.wallet_components.is_some());
        assert!(Schedule::select(&sparse, MIN_LANES).is_none());
        let small = FoldChallenge::new::<C>(&C::ScalarExt::ONE).unwrap();
        assert!(small.wallet_components.is_none());
        assert!(Schedule::select(&small, MIN_LANES).is_none());
    }

    #[test]
    fn ordinary_joint_fold_matches_complete_arithmetic_on_both_curves() {
        group_oracle::<Ep>();
        group_oracle::<Eq>();
    }

    #[test]
    fn large_joint_fold_preserves_borrowed_and_cancellable_results() {
        use crate::{CancellationToken, Cancelled, Fp};
        use group::Group;

        let u = Fp::from_u128(18_892_524_178_111_212_657)
            + Fp::from_u128(26_374_218_098_864_148_562) * Fp::ZETA;
        let point = Eq::generator();
        let expected = (point + point * u).to_affine();
        let original = vec![point.to_affine(); 2 * MIN_LANES];
        let ch = FoldChallenge::new::<Eq>(&u).unwrap();
        assert!(Schedule::select(&ch, MIN_LANES).is_some());
        let borrowed = super::super::folded_generators_vartime::<Eq>(&original, &u);
        assert!(borrowed.iter().all(|p| *p == expected));
        let token = CancellationToken::new();
        let mut points = original.clone();
        assert_eq!(
            super::super::fold_generators_cancellable::<Eq>(&mut points, &u, Some(&token)),
            Ok(MIN_LANES)
        );
        assert_eq!(points[..MIN_LANES], borrowed);
        assert_eq!(points[MIN_LANES..], original[MIN_LANES..]);
        token.cancel();
        let mut cancelled = original.clone();
        assert_eq!(
            super::super::fold_generators_cancellable::<Eq>(&mut cancelled, &u, Some(&token)),
            Err(Cancelled)
        );
        assert_eq!(cancelled, original);
    }
}
