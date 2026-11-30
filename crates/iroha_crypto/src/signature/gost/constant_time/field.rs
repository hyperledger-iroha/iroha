//! Fixed-width modular corrections and Montgomery reduction.
use crypto_bigint::{Limb, Uint, Word};

#[expect(
    clippy::inline_always,
    reason = "keep the fixed-width borrow chain inline in modular corrections"
)]
#[inline(always)]
fn difference<const N: usize>(a: &Uint<N>, b: &Uint<N>) -> (Uint<N>, bool) {
    let mut out = Uint::ZERO;
    let mut borrow = false;
    for ((dest, &x), &y) in out
        .as_mut_words()
        .iter_mut()
        .zip(a.as_words())
        .zip(b.as_words())
    {
        (*dest, borrow) = x.borrowing_sub(y, borrow);
    }
    (out, borrow)
}

// The final carry selects a single mask for all words of the correction.
#[expect(
    clippy::inline_always,
    reason = "keep constant-time mask selection inline in each correction"
)]
#[inline(always)]
fn mask(bit: bool) -> Word {
    Word::from(subtle::Choice::from(u8::from(bit)).unwrap_u8()).wrapping_neg()
}

// The widened value carry*R + low is below 2p. Keep low only when the
// full value is below p. Otherwise the wrapping difference is canonical.
#[expect(
    clippy::inline_always,
    reason = "keep the single-subtraction correction inline at each arithmetic boundary"
)]
#[inline(always)]
fn reduce_once<const N: usize>(low: Uint<N>, carry: bool, p: &Uint<N>) -> Uint<N> {
    let (mut reduced, borrow) = difference(&low, p);
    let keep = mask(borrow & !carry);
    for (word, &original) in reduced.as_mut_words().iter_mut().zip(low.as_words()) {
        *word ^= (*word ^ original) & keep;
    }
    reduced
}

pub(super) fn add<const N: usize>(a: &Uint<N>, b: &Uint<N>, p: &Uint<N>) -> Uint<N> {
    let mut sum = Uint::ZERO;
    let mut carry = false;
    for ((word, &x), &y) in sum
        .as_mut_words()
        .iter_mut()
        .zip(a.as_words())
        .zip(b.as_words())
    {
        (*word, carry) = x.carrying_add(y, carry);
    }
    reduce_once(sum, carry, p)
}

pub(super) fn sub<const N: usize>(a: &Uint<N>, b: &Uint<N>, p: &Uint<N>) -> Uint<N> {
    let (mut out, borrow) = difference(a, b);
    let correction = mask(borrow);
    let mut carry = false;
    for (word, &modulus_word) in out.as_mut_words().iter_mut().zip(p.as_words()) {
        (*word, carry) = word.carrying_add(modulus_word & correction, carry);
    }
    out
}

pub(super) fn half<const N: usize>(a: &Uint<N>, p: &Uint<N>) -> Uint<N> {
    let odd = a.as_words()[0] & 1 != 0;
    // For an odd residue, (p + 1)/2 is (p >> 1) plus the initial carry.
    let mask = mask(odd);
    let mut out = a.shr_vartime(1);
    let p = p.shr_vartime(1);
    let mut carry = odd;
    for (word, &correction) in out.as_mut_words().iter_mut().zip(p.as_words()) {
        (*word, carry) = word.carrying_add(correction & mask, carry);
    }
    out
}

pub(super) fn double<const N: usize>(a: &Uint<N>, p: &Uint<N>) -> Uint<N> {
    let carry = a.as_words()[N - 1] >> (Word::BITS - 1);
    reduce_once(a.shl_vartime(1), carry != 0, p)
}

/// Negative inverse of the odd modulus modulo one native limb.
pub(super) fn montgomery_neg_inv<const N: usize>(modulus: &crypto_bigint::Odd<Uint<N>>) -> Limb {
    crypto_bigint::U64::from_u64(modulus.as_uint_ref().invert_mod_u64()).as_limbs()[0]
        .wrapping_neg()
}

// Montgomery REDC for 0 <= x < pR, where R is the integer radix. A round chooses m so
// low[0] + m*p[0] vanishes modulo the word radix. Add the low and high
// halves of m*p in separate carry chains, discarding that cancelled word.
// After all rounds the result is below 2p, so one subtraction suffices.
#[inline(never)]
pub(super) fn reduce_montgomery<const N: usize>(
    (mut low, high): (Uint<N>, Uint<N>),
    p: &Uint<N>,
    neg_inv: Limb,
) -> Uint<N> {
    let mut top = 0;
    for &next in high.as_words() {
        let multiplier = low.as_words()[0].wrapping_mul(neg_inv.0);
        let mut product_low = Uint::<N>::ZERO;
        let mut product_high = Uint::<N>::ZERO;
        for (i, &word) in p.as_words().iter().enumerate() {
            let (lo, hi) = Limb(multiplier).carrying_mul_add(Limb(word), Limb::ZERO, Limb::ZERO);
            product_low.as_mut_words()[i] = lo.0;
            product_high.as_mut_words()[i] = hi.0;
        }
        // Two complementary low words sum to one radix unless both are zero.
        let mut carry = low.as_words()[0] != 0;
        for i in 1..N {
            (low.as_mut_words()[i - 1], carry) =
                low.as_words()[i].carrying_add(product_low.as_words()[i], carry);
        }
        (low.as_mut_words()[N - 1], carry) = next.carrying_add(top, carry);
        top = Word::from(carry);
        carry = false;
        for (word, &upper) in low.as_mut_words().iter_mut().zip(product_high.as_words()) {
            (*word, carry) = word.carrying_add(upper, carry);
        }
        top += Word::from(carry);
    }
    reduce_once(low, top != 0, p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signature::gost::constant_time::{
        CURVE_256_A, CURVE_256_B, CURVE_256_C, CURVE_512_A, CURVE_512_B, FieldElement,
        biguint_to_uint, uint_to_biguint,
    };
    use num_bigint::BigUint;
    use num_traits::{One, Zero};

    #[test]
    fn field_operations_match_integer_arithmetic_across_word_boundaries() {
        fn check<const N: usize>(field: &'static super::super::CoordinateField<N>) {
            let p = uint_to_biguint(field.modulus().as_ref());
            let radix = BigUint::one() << Uint::<N>::BITS;
            let mut inputs = vec![
                BigUint::zero(),
                BigUint::one(),
                &p - 1u8,
                &p - 2u8,
                &p >> 1,
                (&p >> 1) + 1u8,
                &radix - &p,
            ];
            for bits in (Word::BITS..Uint::<N>::BITS).step_by(Word::BITS as usize) {
                let word = BigUint::one() << bits;
                inputs.extend([&word - 1u8, word.clone(), &word + 1u8, &p - &word]);
            }
            let two_inverse = (&p + 1u8) >> 1;
            for a in &inputs {
                let x = FieldElement::from_canonical(biguint_to_uint(a).unwrap(), field);
                assert_eq!(uint_to_biguint(&x.as_uint()), *a);
                assert_eq!(uint_to_biguint(&x.double().as_uint()), (a << 1) % &p);
                assert_eq!(
                    uint_to_biguint(&x.half().as_uint()),
                    (a * &two_inverse) % &p
                );
                assert_eq!(uint_to_biguint(&x.square().as_uint()), (a * a) % &p);
                if let Some(inverse) = x.invert() {
                    assert_eq!(uint_to_biguint(&inverse.mul(&x).as_uint()), BigUint::one());
                } else {
                    assert!(a.is_zero());
                }
                for b in &inputs {
                    let y = FieldElement::from_canonical(biguint_to_uint(b).unwrap(), field);
                    assert_eq!(uint_to_biguint(&x.add(&y).as_uint()), (a + b) % &p);
                    assert_eq!(uint_to_biguint(&x.sub(&y).as_uint()), (a + &p - b) % &p);
                    assert_eq!(uint_to_biguint(&x.mul(&y).as_uint()), (a * b) % &p);
                }
            }
        }
        for curve in [&CURVE_256_A, &CURVE_256_B, &CURVE_256_C] {
            check(curve.field_params());
        }
        for curve in [&CURVE_512_A, &CURVE_512_B] {
            check(curve.field_params());
        }
    }

    #[test]
    fn montgomery_reduction_accepts_the_full_bounded_wide_input() {
        fn check<const N: usize>(prime: &Uint<N>, neg_inv: Limb) {
            let radix = BigUint::one() << Uint::<N>::BITS;
            let low_mask = &radix - 1u8;
            let p = uint_to_biguint(prime);
            let limit = &p * &radix;
            let inverse = radix.modpow(&(&p - 2u8), &p);
            for low in [
                BigUint::zero(),
                BigUint::one(),
                &radix - 1u8,
                &radix - (BigUint::one() << Word::BITS),
                &p - 1u8,
            ] {
                for high in [BigUint::zero(), BigUint::one(), &p >> 1, &p - 2u8, &p - 1u8] {
                    let x = (&high << Uint::<N>::BITS) + &low;
                    assert!(x < limit);
                    let wide = (
                        biguint_to_uint(&(&x & &low_mask)).unwrap(),
                        biguint_to_uint(&high).unwrap(),
                    );
                    assert_eq!(
                        uint_to_biguint(&reduce_montgomery(wide, prime, neg_inv)),
                        (&x * &inverse) % &p
                    );
                }
            }
        }
        for curve in [&CURVE_256_A, &CURVE_256_B, &CURVE_256_C] {
            let field = curve.field_params();
            let modulus = field.modulus();
            check(modulus.as_ref(), montgomery_neg_inv(modulus));
        }
        fn check_order<const N: usize>(order: crypto_bigint::Odd<Uint<N>>) {
            let neg_inv = montgomery_neg_inv(&order);
            check(order.as_ref(), neg_inv);
        }
        for curve in [&CURVE_256_A, &CURVE_256_B, &CURVE_256_C] {
            check_order(curve.subgroup_order());
        }
        for curve in [&CURVE_512_A, &CURVE_512_B] {
            check_order(curve.subgroup_order());
        }
    }
}
