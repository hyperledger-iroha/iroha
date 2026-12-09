//! Arithmetic and canonicality checks for the shared polynomial field owner.

use super::super::polynomial_reference;
use super::*;
use rand::{SeedableRng, TryRng, rngs::StdRng};

// Independent inverse through all three Frobenius conjugates in F_{p^4}.
fn frobenius_inverse(point: GoldilocksFp4V1) -> Option<GoldilocksFp4V1> {
    if point == GoldilocksFp4V1::ZERO || point.noncanonical_coefficient().is_some() {
        return None;
    }
    let first = point.power(GOLDILOCKS_MODULUS);
    let second = first.power(GOLDILOCKS_MODULUS);
    let third = second.power(GOLDILOCKS_MODULUS);
    let conjugates = first.mul(second).mul(third);
    let [norm, b, c, d] = point.mul(conjugates).coefficients();
    if [b, c, d] != [0; 3] {
        return None;
    }
    norm.inverse().map(|inverse| conjugates.mul_base(inverse))
}

#[test]
fn field_inverses_preserve_the_existing_basis_and_all_coordinates() {
    assert_eq!(0_u64.inverse(), None);
    assert_eq!(GoldilocksFp4V1::ZERO.inverse(), None);
    for value in polynomial_reference::points()
        .into_iter()
        .filter(|value| *value != GoldilocksFp4V1::ZERO)
    {
        let inverse = value.inverse().unwrap();
        assert_eq!(value.mul(inverse), GoldilocksFp4V1::ONE);
        assert_eq!(inverse.mul(value), GoldilocksFp4V1::ONE);
        assert_eq!(inverse.inverse(), Some(value));
    }
    for value in [1, 7, 1 << 32, GOLDILOCKS_MODULUS - 1] {
        let embedded = GoldilocksFp4V1::embed_base(value);
        assert_eq!(
            embedded.inverse(),
            Some(GoldilocksFp4V1::embed_base(field_inverse(value)))
        );
        for power in [0, 1, 2, 31, GOLDILOCKS_MODULUS] {
            assert_eq!(
                embedded.power(power),
                GoldilocksFp4V1::embed_base(super::super::field_pow(value, power))
            );
        }
    }
}

#[test]
fn quartic_inverse_matches_frobenius_on_every_coordinate_support() {
    let mut rng = StdRng::from_seed([43; 32]);
    for support in 1_u8..16 {
        for sample in 0..8 {
            let words = core::array::from_fn(|lane| {
                if support & (1 << lane) == 0 {
                    0
                } else if sample == 0 {
                    GOLDILOCKS_MODULUS - 1
                } else {
                    1 + rng.try_next_u64().unwrap() % (GOLDILOCKS_MODULUS - 1)
                }
            });
            let point = GoldilocksFp4V1::new(words).unwrap();
            assert_eq!(point.inverse(), Some(frobenius_inverse(point).unwrap()));
        }
    }
}

#[test]
#[ignore = "manual timing of dense quartic inversion on one CPU thread"]
fn benchmark_quartic_inverse_against_frobenius() {
    use std::{
        hint::black_box,
        time::{Duration, Instant},
    };

    const POINTS: u32 = 4_096;
    const SAMPLES: usize = 11;
    let mut rng = StdRng::from_seed([79; 32]);
    let points: Vec<_> = (0..POINTS)
        .map(|_| {
            GoldilocksFp4V1::new(core::array::from_fn(|_| {
                1 + rng.try_next_u64().unwrap() % (GOLDILOCKS_MODULUS - 1)
            }))
            .unwrap()
        })
        .collect();
    for &point in &points {
        let expected = frobenius_inverse(point).unwrap();
        assert_eq!(point.inverse(), Some(expected));
        assert_eq!(point.mul(expected), GoldilocksFp4V1::ONE);
    }
    let methods: [fn(GoldilocksFp4V1) -> Option<GoldilocksFp4V1>; 2] =
        [frobenius_inverse, GoldilocksFp4V1::inverse];
    let mut times = [[Duration::ZERO; SAMPLES]; 2];
    for sample in 0..SAMPLES {
        for step in 0..2 {
            let method = (sample + step) % 2;
            let inverse = methods[method];
            let start = Instant::now();
            for &point in &points {
                black_box(inverse(black_box(point)).unwrap());
            }
            times[method][sample] = start.elapsed() / POINTS;
        }
    }
    for samples in &mut times {
        samples.sort_unstable();
    }
    eprintln!(
        "{POINTS} dense points, median of {SAMPLES} batches, time per inverse: Frobenius {:?}, tower norm {:?}",
        times[0][SAMPLES / 2],
        times[1][SAMPLES / 2]
    );
}

#[test]
fn malformed_field_coordinates_are_rejected_before_inversion() {
    for value in [GOLDILOCKS_MODULUS, u64::MAX] {
        assert_eq!(value.inverse(), None);
        assert!(
            matches!(value.validate("point", &[9]), Err(Error::NonCanonicalGoldilocksElement { indices, .. }) if indices == [9])
        );
        for lane in 0..4 {
            let mut words = [0; 4];
            words[lane] = value;
            let point = GoldilocksFp4V1::from_coefficients_unchecked_for_test(words);
            assert_eq!(point.inverse(), None);
            assert!(
                matches!(point.validate("point", &[9]), Err(Error::NonCanonicalGoldilocksElement { indices, .. }) if indices == [9, lane])
            );
        }
    }
}

#[test]
fn fp4_inversion_matches_independent_big_exponent_vectors() {
    let vectors: [([u64; 4], [u64; 4]); 4] = [
        (
            [19, 31, 0, 0],
            [
                10_449_979_523_578_133_997,
                16_930_877_747_294_120_912,
                13_152_949_513_120_778_590,
                870_193_615_252_173_847,
            ],
        ),
        (
            [19, 0, 31, 0],
            [14_068_322_723_375_401_646, 0, 1_318_452_490_038_271_421, 0],
        ),
        (
            [19, 0, 0, 31],
            [
                7_508_680_214_721_908_129,
                12_178_771_568_672_285_613,
                6_244_347_143_616_962_327,
                10_079_264_575_797_699_336,
            ],
        ),
        (
            [13, 17, 23, 29],
            [
                6_445_649_592_975_166_559,
                12_198_359_575_640_447_885,
                157_916_207_088_556_095,
                2_145_492_762_898_322_422,
            ],
        ),
    ];
    for (point, inverse) in vectors {
        assert_eq!(
            GoldilocksFp4V1::new(point).unwrap().inverse(),
            GoldilocksFp4V1::new(inverse)
        );
    }
}
