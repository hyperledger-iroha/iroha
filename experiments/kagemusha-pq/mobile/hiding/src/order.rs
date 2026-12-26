//! Deterministic Field trait check for Goldilocks[X]/(X^4 - 7).
use p3_field::{Field, PrimeCharacteristicRing, PrimeField64, extension::BinomialExtensionField};
use p3_goldilocks::Goldilocks as F;

type Quartic = BinomialExtensionField<F, 4>;

#[test]
fn quartic_field_generator_has_full_order() {
    // Distinct prime divisors of (p - 1)(p + 1)(p^2 + 1).
    // Check primality and completeness below, including the power of two.
    const PRIMES: [u64; 16] = [
        2,
        3,
        5,
        7,
        13,
        17,
        37,
        113,
        179,
        257,
        1429,
        65537,
        274177,
        118_750_098_349,
        67_280_421_310_721,
        7_361_031_152_998_637,
    ];
    assert_eq!(F::ORDER_U64, 0xffff_ffff_0000_0001);
    let x = Quartic::new([F::ZERO, F::ONE, F::ZERO, F::ZERO]);
    assert_eq!(x.exp_u64(4), Quartic::from_u64(7));
    let g = Quartic::GENERATOR;
    assert_eq!(g, x + Quartic::from_u64(8));
    let order = F::order().pow(4) - 1u64;
    assert_eq!(order, Quartic::order() - 1u64);
    // Split the public exponent into 64-bit limbs, most significant first.
    let raise = |limbs: &[u64]| {
        limbs.iter().rev().fold(Quartic::ONE, |v, &limb| {
            v.exp_power_of_2(64) * g.exp_u64(limb)
        })
    };
    assert_eq!(raise(&order.to_u64_digits()), Quartic::ONE);
    let mut remaining = order.clone();
    for q in PRIMES {
        assert!(q == 2 || (q % 2 == 1 && (3..=q.isqrt()).step_by(2).all(|d| q % d != 0)));
        let divisor = if q == 2 { 1u64 << 34 } else { q };
        let next = &remaining / divisor;
        assert_eq!(&next * divisor, remaining);
        remaining = next;
        let exponent = &order / q;
        assert_ne!(
            raise(&exponent.to_u64_digits()),
            Quartic::ONE,
            "order misses factor {q}"
        );
    }
    assert_eq!(remaining.to_u64_digits(), [1]);
}
