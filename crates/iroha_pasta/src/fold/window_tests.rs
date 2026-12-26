//! Ordinary window selection under signed wallet challenges and complete group arithmetic.
use super::*;
use crate::{Ep, Eq};
use ff::{PrimeField, WithSmallOrderMulGroup};

fn scalar<C: PastaCurve>(a: u128, b: u128) -> C::ScalarExt {
    C::ScalarExt::from_u128(a) + C::ScalarExt::from_u128(b) * C::ScalarExt::ZETA
}

#[test]
fn signed_wallet_components_select_either_table_and_reconstruct() {
    // Components of the signed predecessor IPA challenges on each curve.
    fn check<C: PastaCurve>(a: u128, b: u128, expected: (usize, usize), narrow: bool) {
        let u = scalar::<C>(a, b);
        let d = C::glv_decompose(&u).unwrap();
        assert_eq!((d.k1, d.k2, d.k1_neg, d.k2_neg), (a, b, false, false));
        let cost = |w, rows| window_cost(&wnaf_u128(a, w), &wnaf_u128(b, w), rows);
        assert_eq!(
            (cost(WIDTH, TABLE), cost(NARROW_WIDTH, NARROW_TABLE)),
            expected
        );
        for first in [C::ScalarExt::from_u128(a), -C::ScalarExt::from_u128(a)] {
            for second in [C::ScalarExt::from_u128(b), -C::ScalarExt::from_u128(b)] {
                let u = first + second * C::ScalarExt::ZETA;
                let ch = FoldChallenge::new::<C>(&u).unwrap();
                let reconstruct = |digits: &[i8]| {
                    digits.iter().rev().fold(C::ScalarExt::ZERO, |acc, &digit| {
                        let term = C::ScalarExt::from(u64::from(digit.unsigned_abs()));
                        acc.double() + if digit < 0 { -term } else { term }
                    })
                };
                assert_eq!(ch.narrow_table, narrow);
                assert_eq!(reconstruct(&ch.d1), first);
                assert_eq!(reconstruct(&ch.d2), second);
            }
        }
        for u in [
            C::ScalarExt::ZERO,
            C::ScalarExt::ONE,
            scalar::<C>(1u128 << 100, 1u128 << 101),
        ] {
            let d = C::glv_decompose(&u).unwrap();
            let ch = FoldChallenge::new::<C>(&u).unwrap();
            assert!(!ch.narrow_table);
            assert_eq!((ch.d1, ch.d2), signed_digits(&d, WIDTH));
        }
    }
    // Each declining case still saves some modeled work, less than 2%.
    check::<Eq>(
        16_162_479_572_684_395_396,
        18_480_250_467_718_624_925,
        (5911, 5635),
        true,
    );
    check::<Eq>(
        18_892_524_178_111_212_657,
        26_374_218_098_864_148_562,
        (5890, 5842),
        false,
    );
    check::<Ep>(
        19_724_860_763_143_627_575,
        17_133_969_940_913_348_804,
        (5979, 5793),
        true,
    );
    check::<Ep>(
        19_999_082_721_371_472_005,
        25_389_081_318_957_402_646,
        (5859, 5821),
        false,
    );
}

#[test]
fn reduced_window_and_exceptional_retries_match_complete_folds() {
    fn check<C: PastaCurve>(a: u128, b: u128) {
        let p = C::generator();
        let high = [p.to_affine(), p.double().to_affine()];
        for u in [scalar::<C>(a, b), -scalar::<C>(a, b)] {
            let challenge = FoldChallenge::new::<C>(&u).unwrap();
            assert!(challenge.narrow_table);
            let mut low = [high[1], high[0]];
            let expected: [_; 2] =
                std::array::from_fn(|i| (C::from(low[i]) + C::from(high[i]) * u).to_affine());
            assert!(fold_block::<C, NARROW_TABLE>(&mut low, &high, &challenge));
            assert_eq!(low, expected);
            // The final addition on the two lanes needs identity and doubling.
            let special = [
                (-(C::from(high[0]) * u)).to_affine(),
                (C::from(high[1]) * u).to_affine(),
            ];
            let mut untouched = special;
            assert!(!fold_block::<C, NARROW_TABLE>(
                &mut untouched,
                &high,
                &challenge
            ));
            assert_eq!(untouched, special);
            let mut pair = [special[0], special[1], high[0], high[1]];
            let mut reference = pair;
            fold_generators_reference::<C>(&mut reference, &u);
            fold_generators_with::<C>(&mut pair, &challenge);
            assert_eq!(pair, reference);
        }
    }
    check::<Eq>(16_162_479_572_684_395_396, 18_480_250_467_718_624_925);
    check::<Ep>(19_724_860_763_143_627_575, 17_133_969_940_913_348_804);
}
