//! Fixed-width field and point arithmetic for the five admitted GOST parameter sets.
//!
//! Coordinate products use sparse-prime reductions on the A and B sets and
//! Montgomery arithmetic on 256-C. Signing adapts its outer integers to this
//! relation. Verification uses borrowed bytes and fixed-width
//! scalars throughout.
use super::{AffinePoint as OuterAffinePoint, CurveParams as OuterCurveParams};
use crate::Algorithm;
use crypto_bigint::{
    Odd, U256, U512, Uint,
    modular::{FixedMontyForm, FixedMontyParams},
};
use num_bigint::BigUint;
use std::{ptr, sync::OnceLock};
use subtle::{Choice, ConditionallySelectable, ConstantTimeEq};
use zeroize::Zeroize;

// The complete canonical moduli determine each reduction identity.
const PRIME_256_A: U256 = U256::from_be_hex(super::parameters::PARAM_256_A.p);
const PRIME_256_B: U256 = U256::from_be_hex(super::parameters::PARAM_256_B.p);
const PRIME_256_C: Odd<U256> = Odd::<U256>::from_be_hex(super::parameters::PARAM_256_C.p);
const PRIME_512_A: U512 = U512::from_be_hex(super::parameters::PARAM_512_A.p);
const PRIME_512_B: Odd<U512> = Odd::<U512>::from_be_hex(super::parameters::PARAM_512_B.p);
const MONTGOMERY_C: FixedMontyParams<{ U256::LIMBS }> = FixedMontyParams::new_vartime(PRIME_256_C);
const FOLD_256_A: crypto_bigint::Word = PRIME_256_A.wrapping_neg().as_words()[0];
const OFFSET_256_B: crypto_bigint::Word = PRIME_256_B.as_words()[0];
const FOLD_512_A: crypto_bigint::Word = PRIME_512_A.wrapping_neg().as_words()[0];
const OFFSET_512_B: crypto_bigint::Word = PRIME_512_B.as_ref().as_words()[0];
const LOW_256_A: crypto_bigint::Word = PRIME_256_A.as_words()[0];
const LOW_256_C: crypto_bigint::Word = PRIME_256_C.as_ref().as_words()[0];
const _: () =
    assert!(LOW_256_A != OFFSET_256_B && LOW_256_A != LOW_256_C && OFFSET_256_B != LOW_256_C);
const R2_256_C: U256 = *MONTGOMERY_C.r2();
const NEG_INV_256_C: crypto_bigint::Limb = MONTGOMERY_C.mod_neg_inv();

struct CoordinateField<const LIMBS: usize> {
    prime: Odd<Uint<LIMBS>>,
}

impl<const LIMBS: usize> CoordinateField<LIMBS> {
    const fn is_montgomery(&self) -> bool {
        LIMBS == U256::LIMBS && self.prime.as_ref().as_words()[0] == LOW_256_C
    }
    const fn is_512_b(&self) -> bool {
        LIMBS == U512::LIMBS && self.prime.as_ref().as_words()[0] == OFFSET_512_B
    }
    const fn modulus(&self) -> &Odd<Uint<LIMBS>> {
        &self.prime
    }
}

#[inline(never)]
fn reduce_coordinate_256(wide: (U256, U256), prime: &U256) -> U256 {
    match prime.as_words()[0] {
        OFFSET_256_B => reduce_sparse_b::<{ U256::LIMBS }, OFFSET_256_B>(wide),
        LOW_256_A => reduce_sparse_a::<{ U256::LIMBS }, FOLD_256_A>(wide),
        _ => field::reduce_montgomery(wide, prime, NEG_INV_256_C),
    }
}

// Fold low + factor * high. The two carries accumulate the low and high
// halves of independent limb products, with the high halves shifted one limb.
#[inline(always)]
fn fold_high<const N: usize>(
    low: &mut Uint<N>,
    high: &Uint<N>,
    factor: crypto_bigint::Limb,
) -> crypto_bigint::Limb {
    use crypto_bigint::{Limb, Word};
    let mut previous_high = 0;
    let mut carry_low = false;
    let mut carry_high = false;
    for (word, &hi) in low.as_mut_words().iter_mut().zip(high.as_limbs()) {
        let (lo, upper) = hi.carrying_mul_add(factor, Limb::ZERO, Limb::ZERO);
        (*word, carry_low) = word.carrying_add(lo.0, carry_low);
        (*word, carry_high) = word.carrying_add(previous_high, carry_high);
        previous_high = upper.0;
    }
    Limb(previous_high + Word::from(carry_low) + Word::from(carry_high))
}

#[inline(never)]
fn reduce_sparse_a<const N: usize, const FOLD: crypto_bigint::Word>(
    (mut low, high): (Uint<N>, Uint<N>),
) -> Uint<N> {
    use crypto_bigint::{Limb, Word};
    // For R = 2^(N * word_bits) and p = R-c, L + H*R = L + H*c (mod p).
    // Fold the product to k*R + w with 0 <= k <= c.
    // The largest correction FOLD*(FOLD+1) must fit a 32-bit word.
    const { assert!(FOLD > 0 && FOLD < 65_535) };
    let c = Limb(FOLD);
    let k = fold_high(&mut low, &high, c);
    // Now w + k*c < 2p. It reaches p exactly when w + (k+1)c overflows.
    // The correction fits in one word, so overflow requires every upper
    // word of w to be MAX and a carry out of its low word.
    let words = low.as_words();
    let upper = words[1..].iter().fold(Word::MAX, |all, word| all & word);
    let (_, carry) = words[0].overflowing_add((k.0 + 1) * c.0);
    let subtract_p = Word::from((upper == Word::MAX) & carry);
    low.wrapping_add(&Uint::from_word((k.0 + subtract_p) * c.0))
}

#[inline(never)]
fn reduce_sparse_b<const N: usize, const OFFSET: crypto_bigint::Word>(
    (mut low, high): (Uint<N>, Uint<N>),
) -> Uint<N> {
    use crypto_bigint::Limb;
    // The largest correction (2*OFFSET)(2*OFFSET+1) must fit a 32-bit word.
    const { assert!(OFFSET > 0 && OFFSET < 32_768) };
    // Put S = low + c * (R - 1 - high), where R is the width radix and c=2*offset.
    // Since R = -c (mod p), low + R*high = S + c*(c+1) (mod p).
    // A fixed carry chain gives S = k*R + w, with k <= c.
    let c = 2 * OFFSET;
    let carry = fold_high(&mut low, &!high, Limb(c));
    let top = &mut low.as_mut_words()[N - 1];
    let top_bit = *top >> (Limb::BITS - 1);
    *top &= crypto_bigint::Word::MAX >> 1;
    // Fold the top bit using R/2 ≡ -offset (mod p).  The correction is positive
    // even at k = c. The corrected value is below R/2 + c(c+1).
    let correction = c * (c + 1 - carry.0) - top_bit * OFFSET;
    let mut value = low.wrapping_add(&Uint::from_word(correction));
    // Above R/2, the excess is bounded by c*(c+1), which fits a single
    // limb. In that range value >= p iff the low word is at least offset.
    let words = value.as_mut_words();
    let high_bit = words[N - 1] >> (Limb::BITS - 1);
    let reduce = high_bit & crypto_bigint::Word::from(words[0] >= OFFSET);
    words[0] = words[0].wrapping_sub(OFFSET * reduce);
    words[N - 1] ^= reduce << (Limb::BITS - 1);
    value
}

// Share the dispatch and the widened temporary between multiplication and squaring.
#[inline(never)]
fn reduce_512(wide: (U512, U512), is_b: bool) -> U512 {
    if is_b {
        reduce_sparse_b::<{ U512::LIMBS }, OFFSET_512_B>(wide)
    } else {
        reduce_sparse_a::<{ U512::LIMBS }, FOLD_512_A>(wide)
    }
}

#[inline(never)]
fn wide_product_512(x: &U512, y: &U512) -> (U512, U512) {
    use crypto_bigint::Limb;
    if U512::LIMBS != 8 {
        return x.widening_mul(y);
    }
    // Four half-width schoolbook products expose independent work on 64-bit limbs.
    // In radix 2^256, the cross terms overlap the two central digits.
    let (x0, x1): (U256, U256) = x.split();
    let (y0, y1): (U256, U256) = y.split();
    let (low, mid_low) = x0.widening_mul(&y0);
    let (mid_high, high) = x1.widening_mul(&y1);
    let middle = mid_low.concat(&mid_high);
    let (middle, carry1) = middle.carrying_add(&x0.concatenating_mul(&y1), Limb::ZERO);
    let (middle, carry2) = middle.carrying_add(&x1.concatenating_mul(&y0), Limb::ZERO);
    let high = high.wrapping_add(&U256::from_word(carry1.0 + carry2.0));
    let (mid_low, mid_high): (U256, U256) = middle.split();
    (low.concat(&mid_low), mid_high.concat(&high))
}

#[path = "constant_time/field.rs"]
mod field;
/// A reduced coordinate and a reference to its curve’s field.
#[derive(Clone, Copy)]
struct FieldElement<const LIMBS: usize> {
    residue: Uint<LIMBS>,
    params: &'static CoordinateField<LIMBS>,
}
impl<const LIMBS: usize> FieldElement<LIMBS> {
    fn zero(params: &'static CoordinateField<LIMBS>) -> Self {
        Self {
            residue: Uint::ZERO,
            params,
        }
    }
    fn one(params: &'static CoordinateField<LIMBS>) -> Self {
        Self {
            residue: if !params.is_montgomery() {
                Uint::ONE
            } else {
                // The admitted primes exceed R/2, so R mod p = R - p.
                params.modulus().as_ref().wrapping_neg()
            },
            params,
        }
    }
    // Callers check the public coordinate bound or supply a canonical curve constant.
    fn from_canonical(value: Uint<LIMBS>, params: &'static CoordinateField<LIMBS>) -> Self {
        debug_assert!(matches!(
            value.cmp_vartime(params.modulus().as_ref()),
            std::cmp::Ordering::Less
        ));
        let residue = if !params.is_montgomery() {
            value
        } else {
            field::reduce_montgomery(
                value.resize::<{ U256::LIMBS }>().widening_mul(&R2_256_C),
                &params.prime.as_ref().resize(),
                NEG_INV_256_C,
            )
            .resize()
        };
        Self { residue, params }
    }
    #[cfg(test)]
    fn from_uint(value: Uint<LIMBS>, params: &'static CoordinateField<LIMBS>) -> Self {
        Self::from_canonical(value.rem(params.modulus().as_nz_ref()), params)
    }
    fn as_uint(&self) -> Uint<LIMBS> {
        if self.params.is_montgomery() {
            field::reduce_montgomery(
                (self.residue.resize(), U256::ZERO),
                &self.params.prime.as_ref().resize(),
                NEG_INV_256_C,
            )
            .resize()
        } else {
            self.residue
        }
    }
    // Share the limb reductions across point formulas to keep code size bounded.
    #[inline(never)]
    fn add(&self, rhs: &Self) -> Self {
        debug_assert!(ptr::eq(self.params, rhs.params));
        Self {
            residue: field::add(&self.residue, &rhs.residue, self.params.modulus().as_ref()),
            ..*self
        }
    }
    #[inline(never)]
    fn sub(&self, rhs: &Self) -> Self {
        debug_assert!(ptr::eq(self.params, rhs.params));
        Self {
            residue: field::sub(&self.residue, &rhs.residue, self.params.modulus().as_ref()),
            ..*self
        }
    }
    #[inline(never)]
    fn mul(&self, rhs: &Self) -> Self {
        debug_assert!(ptr::eq(self.params, rhs.params));
        let residue = if LIMBS == U512::LIMBS {
            let a: U512 = self.residue.resize();
            let b: U512 = rhs.residue.resize();
            let wide = wide_product_512(&a, &b);
            reduce_512(wide, self.params.is_512_b()).resize()
        } else {
            let a: U256 = self.residue.resize();
            reduce_coordinate_256(
                a.widening_mul(&rhs.residue.resize::<{ U256::LIMBS }>()),
                &self.params.prime.as_ref().resize(),
            )
            .resize()
        };
        Self { residue, ..*self }
    }
    #[inline(never)]
    fn square(&self) -> Self {
        let residue = if LIMBS == U512::LIMBS {
            let a: U512 = self.residue.resize();
            let wide = a.widening_square();
            reduce_512(wide, self.params.is_512_b()).resize()
        } else {
            reduce_coordinate_256(
                self.residue.resize::<{ U256::LIMBS }>().widening_square(),
                &self.params.prime.as_ref().resize(),
            )
            .resize()
        };
        Self { residue, ..*self }
    }
    #[inline(never)]
    fn double(&self) -> Self {
        Self {
            residue: field::double(&self.residue, self.params.modulus().as_ref()),
            ..*self
        }
    }
    fn half(&self) -> Self {
        let residue = field::half(&self.residue, self.params.modulus().as_ref());
        Self { residue, ..*self }
    }
    fn triple(&self) -> Self {
        self.double().add(self)
    }
    fn negate(&self) -> Self {
        Self {
            residue: field::sub(&Uint::ZERO, &self.residue, self.params.modulus().as_ref()),
            ..*self
        }
    }
    fn is_zero(&self) -> Choice {
        self.residue.ct_eq(&Uint::ZERO)
    }
    fn invert(&self) -> Option<Self> {
        let inverse = self
            .as_uint()
            .invert_odd_mod(self.params.modulus())
            .into_option()?;
        Some(Self::from_canonical(inverse, self.params))
    }
    fn conditional_select(a: &Self, b: &Self, choice: Choice) -> Self {
        debug_assert!(ptr::eq(a.params, b.params));
        Self {
            residue: Uint::conditional_select(&a.residue, &b.residue, choice),
            params: a.params,
        }
    }
}
impl<const LIMBS: usize> ConstantTimeEq for FieldElement<LIMBS> {
    fn ct_eq(&self, other: &Self) -> Choice {
        debug_assert!(ptr::eq(self.params, other.params));
        self.residue.ct_eq(&other.residue)
    }
}
#[derive(Clone, Copy)]
struct AffinePoint<const LIMBS: usize> {
    x: FieldElement<LIMBS>,
    y: FieldElement<LIMBS>,
}
#[derive(Clone, Copy)]
struct JacobianPoint<const LIMBS: usize> {
    x: FieldElement<LIMBS>,
    y: FieldElement<LIMBS>,
    z: FieldElement<LIMBS>,
}
impl<const LIMBS: usize> JacobianPoint<LIMBS> {
    fn infinity(params: &'static CoordinateField<LIMBS>) -> Self {
        Self {
            x: FieldElement::zero(params),
            y: FieldElement::one(params),
            z: FieldElement::zero(params),
        }
    }
    fn from_affine(point: &AffinePoint<LIMBS>, params: &'static CoordinateField<LIMBS>) -> Self {
        Self {
            x: point.x,
            y: point.y,
            z: FieldElement::one(params),
        }
    }
    fn is_infinity(&self) -> Choice {
        self.z.is_zero()
    }
    fn double(&self) -> Self {
        // Scale the usual Jacobian double by 1/2: (X'/4, Y'/8, Z'/2)
        // represents the same affine point. With a = -3, the new slope
        // numerator is 3(X - Z²)(X + Z²)/2. Z' = YZ also covers infinity.
        let yy = self.y.square();
        let yyyy = yy.square();
        let zz = self.z.square();
        let scaled_x = self.x.mul(&yy);
        let slope = self.x.sub(&zz).mul(&self.x.add(&zz));
        let scaled_slope = slope.add(&slope.half());
        let x = scaled_slope.square().sub(&scaled_x.double());
        let y = scaled_slope.mul(&scaled_x.sub(&x)).sub(&yyyy);
        let z = self.y.mul(&self.z);
        Self { x, y, z }
    }
    fn add(&self, other: &Self, curve: &CurveParameters<LIMBS>) -> Self {
        let params = curve.field_params();
        let inf_self = self.is_infinity();
        let inf_other = other.is_infinity();
        let z1z1 = self.z.square();
        let z2z2 = other.z.square();
        let u1 = self.x.mul(&z2z2);
        let u2 = other.x.mul(&z1z1);
        let z1_cubed = self.z.mul(&z1z1);
        let z2_cubed = other.z.mul(&z2z2);
        let s1 = self.y.mul(&z2_cubed);
        let s2 = other.y.mul(&z1_cubed);
        // Use H and R directly as the scaled secant denominator and numerator.
        let h = u2.sub(&u1);
        let r = s2.sub(&s1);
        let hh = h.square();
        let hhh = h.mul(&hh);
        let v = u1.mul(&hh);
        let x = r.square().sub(&hhh).sub(&v.double());
        let generic = Self {
            x,
            y: r.mul(&v.sub(&x)).sub(&s1.mul(&hhh)),
            z: self.z.mul(&other.z).mul(&h),
        };
        let same_x = h.is_zero();
        let same_y = r.is_zero();
        let infinity = Self::infinity(params);
        let doubled = self.double();
        // H == 0 && R == 0  => points are equal (use doubling)
        let select_double = same_x & same_y;
        // H == 0 && R != 0 => result is infinity
        let select_infinity = same_x & !same_y;
        let mut result = Self::conditional_select(&generic, &infinity, select_infinity);
        result = Self::conditional_select(&result, &doubled, select_double);
        result = Self::conditional_select(&result, other, inf_self);
        result = Self::conditional_select(&result, self, inf_other);
        result
    }
    fn conditional_select(a: &Self, b: &Self, choice: Choice) -> Self {
        Self {
            x: FieldElement::conditional_select(&a.x, &b.x, choice),
            y: FieldElement::conditional_select(&a.y, &b.y, choice),
            z: FieldElement::conditional_select(&a.z, &b.z, choice),
        }
    }
    fn as_affine(&self) -> Option<AffinePoint<LIMBS>> {
        if bool::from(self.is_infinity()) {
            return None;
        }
        let z_inv = self.z.invert()?;
        let z_inv2 = z_inv.square();
        let z_inv3 = z_inv2.mul(&z_inv);
        let x = self.x.mul(&z_inv2);
        let y = self.y.mul(&z_inv3);
        Some(AffinePoint { x, y })
    }
}
struct CurveParameters<const LIMBS: usize> {
    field: &'static CoordinateField<LIMBS>,
    generator_y: Uint<LIMBS>,
    // The low half of q in little-endian order, with its known odd bit
    // repurposed for the low bit of the generator abscissa.
    order_and_generator: [[u8; crypto_bigint::Limb::BYTES / 2]; LIMBS],
}
impl<const LIMBS: usize> CurveParameters<LIMBS> {
    // b = gy² - gx(gx² - 3). Each admitted generator has gx in 0..=3,
    // so the signed correction has magnitude at most 18.
    #[cfg(test)]
    fn coefficient_b(&self) -> FieldElement<LIMBS> {
        let gx = i32::from(self.generator_x());
        let delta = gx * (gx * gx - 3);
        let correction =
            FieldElement::from_canonical(Uint::from_u32(delta.unsigned_abs()), self.field);
        let y_squared = self.generator_y().square();
        if delta < 0 {
            y_squared.add(&correction)
        } else {
            y_squared.sub(&correction)
        }
    }

    fn mul_generator_x(&self, value: &FieldElement<LIMBS>) -> FieldElement<LIMBS> {
        // curve_from_constants checks the complete generator abscissa fits two bits.
        match self.generator_x() {
            0 => FieldElement::zero(self.field_params()),
            1 => *value,
            2 => value.double(),
            _ => value.triple(),
        }
    }
    fn generator_y(&self) -> FieldElement<LIMBS> {
        FieldElement {
            residue: self.generator_y,
            params: self.field_params(),
        }
    }
    fn affine_generator(&self) -> AffinePoint<LIMBS> {
        AffinePoint {
            x: self.mul_generator_x(&FieldElement::one(self.field_params())),
            y: self.generator_y(),
        }
    }
    // Keep construction temporaries out of the joint multiplication stack frame.
    #[inline(never)]
    fn generator(&self) -> JacobianPoint<LIMBS> {
        JacobianPoint::from_affine(&self.affine_generator(), self.field_params())
    }
    // The 256-bit generators have x in {0,1}, the 512-bit ones in {2,3}.
    const fn generator_x(&self) -> u8 {
        let low_bit = self.order_and_generator[0][0] & 1;
        if LIMBS == U512::LIMBS {
            2 + low_bit
        } else {
            low_bit
        }
    }
    // Share the reconstruction across scalar range checks and arithmetic.
    #[inline(never)]
    const fn subgroup_order(&self) -> Odd<Uint<LIMBS>> {
        // Only the B sets need bit zero of the prime's upper half raised.
        // In 256-A/B the generator bit is one; in 256-C it is zero.
        // In 512-A that bit is already one. Construction checks the full order.
        let mut bytes = self.field.modulus().as_ref().to_le_bytes();
        let (low, high) = bytes.as_mut_slice().split_at_mut(Uint::<LIMBS>::BYTES / 2);
        low.copy_from_slice(self.order_and_generator.as_flattened());
        high[0] |= if LIMBS == U512::LIMBS { 1 } else { low[0] & 1 };
        low[0] |= 1;
        Uint::from_le_slice(bytes.as_slice())
            .to_odd()
            .expect_copied("the low bit is set")
    }
    fn field_params(&self) -> &'static CoordinateField<LIMBS> {
        self.field
    }
}
const fn curve_from_constants<const LIMBS: usize>(
    constants: &super::parameters::CurveConstants,
    field_params: &'static CoordinateField<LIMBS>,
) -> CurveParameters<LIMBS> {
    let order = Odd::<Uint<LIMBS>>::from_be_hex(constants.q);
    assert!(constants.scalar_len == Uint::<LIMBS>::BYTES);
    let p = field_params.modulus().as_ref();
    // Bind each low-word dispatch to its full reduction identity.
    let low = p.as_words()[0];
    let radix_half = Uint::<LIMBS>::ONE.shl_vartime(Uint::<LIMBS>::BITS - 1);
    let expected = if field_params.is_montgomery() {
        PRIME_256_C.as_ref().resize()
    } else if (LIMBS == U256::LIMBS && low == OFFSET_256_B) || field_params.is_512_b() {
        radix_half.wrapping_add(&Uint::from_word(low))
    } else {
        let fold = if LIMBS == U256::LIMBS {
            FOLD_256_A
        } else {
            FOLD_512_A
        };
        Uint::from_word(fold).wrapping_neg()
    };
    assert!(matches!(
        p.cmp_vartime(&expected),
        std::cmp::Ordering::Equal
    ));
    // Doubling and projective verification require a=-3 and p<2q.
    let a = Uint::from_be_hex(constants.a);
    assert!(matches!(
        a.cmp_vartime(&p.wrapping_sub(&Uint::from_u64(3))),
        std::cmp::Ordering::Equal
    ));
    assert!(matches!(
        p.shr_vartime(1).cmp_vartime(order.as_ref()),
        std::cmp::Ordering::Less
    ));
    // One subtraction reduces a full-width digest when q has its top bit set.
    assert!(order.as_ref().leading_zeros() == 0);
    let gx = Uint::<LIMBS>::from_be_hex(constants.gx);
    assert!(gx.cmp_vartime(&Uint::from_word(3)).is_le());
    // Check the generator equation against the literal b before omitting b
    // from the runtime curve. Both small operands are at most 27.
    let gx_word = gx.as_words()[0];
    let modulus = field_params.modulus();
    let gy = Uint::from_be_hex(constants.gy);
    assert!(matches!(gy.cmp_vartime(p), std::cmp::Ordering::Less));
    let montgomery = FixedMontyParams::new_vartime(*modulus);
    let gy_squared = FixedMontyForm::new(&gy, &montgomery).square().retrieve();
    let b = gy_squared
        .add_mod(&Uint::from_word(3 * gx_word), modulus.as_nz_ref())
        .sub_mod(
            &Uint::from_word(gx_word * gx_word * gx_word),
            modulus.as_nz_ref(),
        );
    assert!(matches!(
        b.cmp_vartime(&Uint::from_be_hex(constants.b)),
        std::cmp::Ordering::Equal
    ));
    let mut order_and_generator = [[0u8; crypto_bigint::Limb::BYTES / 2]; LIMBS];
    let order_bytes = order.as_ref().to_le_bytes();
    order_and_generator
        .as_flattened_mut()
        .copy_from_slice(order_bytes.as_slice().split_at(Uint::<LIMBS>::BYTES / 2).0);
    order_and_generator[0][0] = (order_and_generator[0][0] & !1) | (gx_word as u8 & 1);
    let curve = CurveParameters {
        field: field_params,
        generator_y: if field_params.is_montgomery() {
            FixedMontyForm::new(&gy, &montgomery).to_montgomery()
        } else {
            gy
        },
        order_and_generator,
    };
    assert!(curve.generator_x() as crypto_bigint::Word == gx_word);
    assert!(matches!(
        curve.subgroup_order().as_ref().cmp_vartime(order.as_ref()),
        std::cmp::Ordering::Equal
    ));
    curve
}
macro_rules! curve {
    ($name:ident, $width:ty, $constants:path) => {
        static $name: CurveParameters<{ <$width>::LIMBS }> = {
            static FIELD: CoordinateField<{ <$width>::LIMBS }> = CoordinateField {
                prime: Odd::<$width>::from_be_hex($constants.p),
            };
            curve_from_constants(&$constants, &FIELD)
        };
    };
}
curve!(CURVE_256_A, U256, super::parameters::PARAM_256_A);
curve!(CURVE_256_B, U256, super::parameters::PARAM_256_B);
curve!(CURVE_256_C, U256, super::parameters::PARAM_256_C);
curve!(CURVE_512_A, U512, super::parameters::PARAM_512_A);
curve!(CURVE_512_B, U512, super::parameters::PARAM_512_B);

enum CurveSelection {
    Bits256(&'static CurveParameters<{ U256::LIMBS }>),
    Bits512(&'static CurveParameters<{ U512::LIMBS }>),
}
fn curve_for_algorithm(algo: Algorithm) -> Option<CurveSelection> {
    match algo {
        Algorithm::Gost3410_2012_256ParamSetA => Some(CurveSelection::Bits256(&CURVE_256_A)),
        Algorithm::Gost3410_2012_256ParamSetB => Some(CurveSelection::Bits256(&CURVE_256_B)),
        Algorithm::Gost3410_2012_256ParamSetC => Some(CurveSelection::Bits256(&CURVE_256_C)),
        Algorithm::Gost3410_2012_512ParamSetA => Some(CurveSelection::Bits512(&CURVE_512_A)),
        Algorithm::Gost3410_2012_512ParamSetB => Some(CurveSelection::Bits512(&CURVE_512_B)),
        _ => None,
    }
}
fn biguint_to_uint<const LIMBS: usize>(value: &BigUint) -> Option<Uint<LIMBS>> {
    let digits = value.iter_u32_digits();
    if digits.len() > Uint::<LIMBS>::BYTES / 4 {
        return None;
    }
    let mut bytes = Uint::<LIMBS>::ZERO.to_le_bytes();
    for (chunk, digit) in bytes.as_mut_slice().chunks_exact_mut(4).zip(digits) {
        chunk.copy_from_slice(&digit.to_le_bytes());
    }
    let fixed = Uint::from_le_slice(bytes.as_slice());
    bytes.as_mut_slice().zeroize();
    Some(fixed)
}
fn uint_to_biguint<const LIMBS: usize>(value: &Uint<LIMBS>) -> BigUint {
    BigUint::from_bytes_le(value.to_le_bytes().as_slice())
}
#[cfg(test)]
fn affine_from_outer<const LIMBS: usize>(
    curve: &CurveParameters<LIMBS>,
    point: &OuterAffinePoint,
) -> Option<AffinePoint<LIMBS>> {
    let params = curve.field_params();
    let x = FieldElement::from_uint(biguint_to_uint::<LIMBS>(&point.x)?, params);
    let y = FieldElement::from_uint(biguint_to_uint::<LIMBS>(&point.y)?, params);
    Some(AffinePoint { x, y })
}
#[cfg(test)]
fn point_add_impl<const LIMBS: usize>(
    curve: &CurveParameters<LIMBS>,
    p: &OuterAffinePoint,
    q: &OuterAffinePoint,
) -> Option<OuterAffinePoint> {
    let params = curve.field_params();
    let p_jacobian = JacobianPoint::from_affine(&affine_from_outer(curve, p)?, params);
    let q_jacobian = JacobianPoint::from_affine(&affine_from_outer(curve, q)?, params);
    let sum = p_jacobian.add(&q_jacobian, curve);
    let affine = sum.as_affine()?;
    Some(OuterAffinePoint::new(
        uint_to_biguint(&affine.x.as_uint()),
        uint_to_biguint(&affine.y.as_uint()),
    ))
}
fn scalar_mul_base_impl<const LIMBS: usize>(
    curve: &CurveParameters<LIMBS>,
    scalar: &BigUint,
    comb: &OnceLock<[JacobianPoint<LIMBS>; 2]>,
) -> Option<OuterAffinePoint> {
    let scalar = biguint_to_uint(scalar)?;
    let half = Uint::<LIMBS>::BITS / 2;
    let [high, both] = comb.get_or_init(|| {
        let base = curve.generator();
        let mut high = base;
        for _ in 0..half {
            high = high.double();
        }
        [high, base.add(&high, curve)]
    });
    // kG = k_low G + k_high (2^half G). The loop reads only the low
    // 'half' bits of each argument, even when the scalar has leading zeros.
    let upper = scalar.shr_vartime(half);
    let point = joint_mul(curve, &scalar, &upper, half, high, both).as_affine()?;
    Some(OuterAffinePoint::new(
        uint_to_biguint(&point.x.as_uint()),
        uint_to_biguint(&point.y.as_uint()),
    ))
}
pub(super) fn scalar_mul_base(
    params: &OuterCurveParams,
    scalar: &BigUint,
) -> Option<OuterAffinePoint> {
    // Each private-operation call site owns its two comb points. Verification
    // can link just the immutable curve without reserving this writable table.
    macro_rules! multiply {
        ($curve:ident, $uint:ty) => {{
            static COMB: OnceLock<[JacobianPoint<{ <$uint>::LIMBS }>; 2]> = OnceLock::new();
            scalar_mul_base_impl(&$curve, scalar, &COMB)
        }};
    }
    match params.algorithm {
        Algorithm::Gost3410_2012_256ParamSetA => multiply!(CURVE_256_A, U256),
        Algorithm::Gost3410_2012_256ParamSetB => multiply!(CURVE_256_B, U256),
        Algorithm::Gost3410_2012_256ParamSetC => multiply!(CURVE_256_C, U256),
        Algorithm::Gost3410_2012_512ParamSetA => multiply!(CURVE_512_A, U512),
        Algorithm::Gost3410_2012_512ParamSetB => multiply!(CURVE_512_B, U512),
        _ => None,
    }
}
// Interleave two scalar bit streams with one doubling per column. All
// selections are masked because signing also uses this loop with a secret k.
fn joint_mul<const LIMBS: usize>(
    curve: &CurveParameters<LIMBS>,
    scalar_g: &Uint<LIMBS>,
    scalar_q: &Uint<LIMBS>,
    columns: u32,
    point_q: &JacobianPoint<LIMBS>,
    g_plus_q: &JacobianPoint<LIMBS>,
) -> JacobianPoint<LIMBS> {
    let zero = JacobianPoint::infinity(curve.field_params());
    let base = curve.generator();
    let mut acc = zero;
    for i in (0..columns).rev() {
        let bit_g = Choice::from(scalar_g.bit(i));
        let bit_q = Choice::from(scalar_q.bit(i));
        let without_q = JacobianPoint::conditional_select(&zero, &base, bit_g);
        let with_q = JacobianPoint::conditional_select(point_q, g_plus_q, bit_g);
        let addend = JacobianPoint::conditional_select(&without_q, &with_q, bit_q);
        acc = acc.double().add(&addend, curve);
    }
    acc
}
#[cfg(test)]
pub(super) fn mul_add_for_test(
    algorithm: Algorithm,
    scalar_g: &BigUint,
    scalar_q: &BigUint,
    point_q: &OuterAffinePoint,
) -> Option<OuterAffinePoint> {
    fn run<const LIMBS: usize>(
        curve: &CurveParameters<LIMBS>,
        scalar_g: &BigUint,
        scalar_q: &BigUint,
        point_q: &OuterAffinePoint,
    ) -> Option<OuterAffinePoint> {
        let actual = verification::mul_add(
            curve,
            &biguint_to_uint(scalar_g)?,
            &biguint_to_uint(scalar_q)?,
            &affine_from_outer(curve, point_q)?,
        )
        .as_affine()?;
        Some(OuterAffinePoint::new(
            uint_to_biguint(&actual.x.as_uint()),
            uint_to_biguint(&actual.y.as_uint()),
        ))
    }
    match curve_for_algorithm(algorithm)? {
        CurveSelection::Bits256(curve) => run(curve, scalar_g, scalar_q, point_q),
        CurveSelection::Bits512(curve) => run(curve, scalar_g, scalar_q, point_q),
    }
}
#[cfg(test)]
pub(super) fn point_add(
    params: &OuterCurveParams,
    p: &OuterAffinePoint,
    q: &OuterAffinePoint,
) -> Option<OuterAffinePoint> {
    curve_for_algorithm(params.algorithm).and_then(|selection| match selection {
        CurveSelection::Bits256(curve) => point_add_impl(curve, p, q),
        CurveSelection::Bits512(curve) => point_add_impl(curve, p, q),
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        rng::rng_from_seed,
        signature::gost::{Params, compat_point_add, compat_scalar_mul, params_for_algorithm},
    };
    use num_bigint::BigUint;
    use num_traits::{One, Zero};
    use rand_core::Rng;
    #[test]
    fn generator_is_on_curve_all_params() {
        for algo in [
            Algorithm::Gost3410_2012_256ParamSetA,
            Algorithm::Gost3410_2012_256ParamSetB,
            Algorithm::Gost3410_2012_256ParamSetC,
            Algorithm::Gost3410_2012_512ParamSetA,
            Algorithm::Gost3410_2012_512ParamSetB,
        ] {
            match curve_for_algorithm(algo).unwrap() {
                CurveSelection::Bits256(curve) => {
                    let generator_point = curve.generator();
                    let affine = generator_point
                        .as_affine()
                        .expect("generator not at infinity");
                    let compat_params = match params_for_algorithm(algo).unwrap() {
                        Params::Bits256(p) => p,
                        _ => unreachable!(),
                    };
                    let x = BigUint::from_bytes_le(&affine.x.as_uint().to_le_bytes());
                    let y = BigUint::from_bytes_le(&affine.y.as_uint().to_le_bytes());
                    let compat = compat_params.generator();
                    assert_eq!(x, compat.x);
                    assert_eq!(y, compat.y);
                }
                CurveSelection::Bits512(curve) => {
                    let generator_point = curve.generator();
                    let affine = generator_point
                        .as_affine()
                        .expect("generator not at infinity");
                    let compat_params = match params_for_algorithm(algo).unwrap() {
                        Params::Bits512(p) => p,
                        _ => unreachable!(),
                    };
                    let x = BigUint::from_bytes_le(&affine.x.as_uint().to_le_bytes());
                    let y = BigUint::from_bytes_le(&affine.y.as_uint().to_le_bytes());
                    let compat = compat_params.generator();
                    assert_eq!(x, compat.x);
                    assert_eq!(y, compat.y);
                }
            }
        }
    }
    #[test]
    fn jacobian_double_matches_compat_add() {
        fn check<const LIMBS: usize>(curve: &CurveParameters<LIMBS>, params: &OuterCurveParams) {
            let g = curve.affine_generator();
            let expected =
                compat_point_add(params, &params.generator(), &params.generator()).unwrap();
            for scale in [1, 2, 17] {
                let z = FieldElement::from_uint(Uint::from_u8(scale), curve.field_params());
                let zz = z.square();
                let scaled = JacobianPoint {
                    x: g.x.mul(&zz),
                    y: g.y.mul(&zz.mul(&z)),
                    z,
                };
                let affine = scaled.double().as_affine().expect("finite double");
                assert_eq!(uint_to_biguint(&affine.x.as_uint()), expected.x);
                assert_eq!(uint_to_biguint(&affine.y.as_uint()), expected.y);
            }
            assert!(bool::from(
                JacobianPoint::infinity(curve.field_params())
                    .double()
                    .is_infinity()
            ));
        }
        for algorithm in PARAMETER_ALGORITHMS {
            let params = params_for_algorithm(algorithm).unwrap().curve();
            match curve_for_algorithm(algorithm).unwrap() {
                CurveSelection::Bits256(curve) => check(curve, params),
                CurveSelection::Bits512(curve) => check(curve, params),
            }
        }
    }
    #[test]
    fn scalar_mul_matches_compat() {
        let curve = &CURVE_256_B;
        let params = match params_for_algorithm(Algorithm::Gost3410_2012_256ParamSetB).unwrap() {
            Params::Bits256(p) => p,
            _ => unreachable!(),
        };
        let mut rng = rng_from_seed(b"ct-scalar-test".to_vec());
        let mut scalar_bytes = vec![0u8; params.scalar_len];
        rng.fill_bytes(&mut scalar_bytes);
        let modulus_big = params.q.clone();
        let mut scalar_big = BigUint::from_bytes_le(&scalar_bytes);
        scalar_big %= &modulus_big;
        if scalar_big.is_zero() {
            scalar_big = BigUint::one();
        }
        let mut reduced_bytes = scalar_big.to_bytes_le();
        reduced_bytes.resize(U256::BYTES, 0);
        let scalar = U256::from_le_slice(&reduced_bytes);
        let mut acc = JacobianPoint::infinity(curve.field_params());
        let base = curve.generator();
        for i in (0..U256::BITS).rev() {
            acc = acc.double();
            if bool::from(scalar.bit(i)) {
                acc = acc.add(&base, curve);
            }
        }
        let affine = acc.as_affine().expect("affine conversion");
        let compat_point = compat_scalar_mul(params, &scalar_big, &params.generator()).unwrap();
        let x = BigUint::from_bytes_le(&affine.x.as_uint().to_le_bytes());
        let y = BigUint::from_bytes_le(&affine.y.as_uint().to_le_bytes());
        assert_eq!(x, compat_point.x);
        assert_eq!(y, compat_point.y);
    }

    fn compare_parameter_fields<const LIMBS: usize>(
        curve: &CurveParameters<LIMBS>,
        params: &OuterCurveParams,
    ) {
        assert_eq!(
            Uint::<LIMBS>::BYTES,
            params.scalar_len,
            "{} width",
            params.name
        );
        assert_eq!(
            uint_to_biguint(curve.field_params().modulus().as_ref()),
            params.p,
            "{} p",
            params.name
        );
        assert_eq!(
            uint_to_biguint(curve.subgroup_order().as_ref()),
            params.q,
            "{} q",
            params.name
        );
        assert_eq!(
            uint_to_biguint(curve.field_params().modulus().as_ref()) - 3u8,
            params.a,
            "{} a",
            params.name
        );
        assert_eq!(
            uint_to_biguint(&curve.coefficient_b().as_uint()),
            params.b,
            "{} b",
            params.name
        );
        assert_eq!(
            uint_to_biguint(&curve.affine_generator().x.as_uint()),
            params.gx,
            "{} gx",
            params.name
        );
        assert_eq!(
            uint_to_biguint(&curve.affine_generator().y.as_uint()),
            params.gy,
            "{} gy",
            params.name
        );
    }

    fn assert_generator_order<const LIMBS: usize>(
        curve: &CurveParameters<LIMBS>,
        params: &OuterCurveParams,
    ) {
        let order = uint_to_biguint(curve.subgroup_order().as_ref());
        let generator = params.generator();
        assert!(super::super::is_on_curve(params, &generator));
        assert!(
            compat_scalar_mul(params, &order, &generator).is_none(),
            "{} independent qG",
            params.name
        );
        assert!(
            scalar_mul_base(params, &order).is_none(),
            "{} fixed qG",
            params.name
        );
        let previous = &order - BigUint::one();
        let expected = compat_scalar_mul(params, &previous, &generator).expect("(q-1)G is nonzero");
        let actual = scalar_mul_base(params, &previous).expect("fixed (q-1)G is nonzero");
        assert_eq!(actual, expected, "{} predecessor", params.name);
    }

    const PARAMETER_ALGORITHMS: [Algorithm; 5] = [
        Algorithm::Gost3410_2012_256ParamSetA,
        Algorithm::Gost3410_2012_256ParamSetB,
        Algorithm::Gost3410_2012_256ParamSetC,
        Algorithm::Gost3410_2012_512ParamSetA,
        Algorithm::Gost3410_2012_512ParamSetB,
    ];

    #[test]
    fn compact_points_and_fixed_base_precomputation_fit_the_curve_storage_budget() {
        fn check<const LIMBS: usize>(
            curve: &CurveParameters<LIMBS>,
            max_verify_bytes: usize,
            max_total_bytes: usize,
        ) {
            let field_size = (Uint::<LIMBS>::BYTES + size_of::<&CoordinateField<LIMBS>>())
                .next_multiple_of(align_of::<FieldElement<LIMBS>>());
            assert_eq!(size_of::<FieldElement<LIMBS>>(), field_size);
            assert_eq!(size_of::<AffinePoint<LIMBS>>(), 2 * field_size);
            assert_eq!(size_of::<JacobianPoint<LIMBS>>(), 3 * field_size);
            assert!(field_size < size_of::<FixedMontyForm<LIMBS>>());
            let conversion_bytes = if curve.field_params().is_montgomery() {
                size_of_val(&R2_256_C) + size_of_val(&NEG_INV_256_C)
            } else {
                0
            };
            let curve_bytes =
                size_of_val(curve) + size_of_val(curve.field_params()) + conversion_bytes;
            assert!(
                curve_bytes <= max_verify_bytes,
                "{curve_bytes} bytes per curve"
            );
            assert!(
                curve_bytes + size_of::<OnceLock<[JacobianPoint<LIMBS>; 2]>>() <= max_total_bytes
            );
        }
        for curve in [&CURVE_256_A, &CURVE_256_B] {
            check(curve, 88, 336);
        }
        check(&CURVE_256_C, 128, 376);
        check(&CURVE_512_A, 168, 608);
        check(&CURVE_512_B, 168, 608);
    }

    #[test]
    fn wide_product_512_preserves_carries_between_halves() {
        let half = U256::MAX.resize::<{ U512::LIMBS }>();
        let upper = half.shl_vartime(U256::BITS);
        let operands = [
            U512::ZERO,
            U512::ONE,
            half,
            upper,
            half.wrapping_add(&U512::ONE),
            upper.bitor(&U512::ONE),
            // This pair produces a carry on both cross-term additions.
            U512::MAX.wrapping_sub(&U512::ONE.shl_vartime(U256::BITS)),
            U512::MAX.wrapping_sub(&U512::from_u8(2).shl_vartime(U256::BITS)),
            U512::MAX.wrapping_sub(&U512::ONE),
            U512::MAX,
        ];
        for x in operands {
            for y in operands {
                let (lo, hi) = wide_product_512(&x, &y);
                assert_eq!(
                    (uint_to_biguint(&hi) << U512::BITS) + uint_to_biguint(&lo),
                    uint_to_biguint(&x) * uint_to_biguint(&y),
                );
            }
        }
    }

    #[test]
    fn sparse_fold_preserves_the_full_carry() {
        use crypto_bigint::{Limb, Word};
        fn check<const N: usize>() {
            let alternating =
                Uint::<N>::from_words(std::array::from_fn(
                    |i| {
                        if i % 2 == 0 { Word::MAX } else { 0 }
                    },
                ));
            for low in [Uint::ZERO, Uint::ONE, alternating, Uint::MAX] {
                for high in [Uint::ZERO, alternating, !alternating, Uint::MAX] {
                    for factor in [
                        1,
                        FOLD_256_A,
                        FOLD_512_A,
                        2 * OFFSET_256_B,
                        2 * OFFSET_512_B,
                    ] {
                        let mut folded = low;
                        let carry = fold_high(&mut folded, &high, Limb(factor));
                        let actual =
                            (BigUint::from(carry.0) << Uint::<N>::BITS) + uint_to_biguint(&folded);
                        assert_eq!(
                            actual,
                            uint_to_biguint(&low) + uint_to_biguint(&high) * factor
                        );
                    }
                }
            }
        }
        check::<{ U256::LIMBS }>();
        check::<{ U512::LIMBS }>();
    }

    #[test]
    fn sparse_a_reduction_matches_big_integers_across_fold_carries() {
        fn check<const N: usize, const C: crypto_bigint::Word>(prime: &Uint<N>) {
            let radix = BigUint::one() << Uint::<N>::BITS;
            let p = uint_to_biguint(prime);
            let c = C;
            for carry in [0, 1, c / 2, c - 1, c] {
                // Select w on both sides of w+(carry+1)c = R, including a
                // low-word carry that stops short of the most significant word.
                let threshold = &radix - BigUint::from((carry + 1) * c);
                for w in [
                    BigUint::zero(),
                    &threshold - 1u8,
                    threshold.clone(),
                    &threshold + 1u8,
                    &threshold - (BigUint::one() << crypto_bigint::Limb::BITS),
                    &radix - 1u8,
                ] {
                    let folded = &radix * carry + w;
                    let high = (&folded / c).min(&radix - 1u8);
                    let low = folded - &high * c;
                    if low < radix {
                        let reduced = reduce_sparse_a::<N, C>((
                            biguint_to_uint(&low).unwrap(),
                            biguint_to_uint(&high).unwrap(),
                        ));
                        assert_eq!(
                            uint_to_biguint(&reduced),
                            ((high << Uint::<N>::BITS) + low) % &p
                        );
                    }
                }
            }
        }
        check::<{ U256::LIMBS }, FOLD_256_A>(&PRIME_256_A);
        check::<{ U512::LIMBS }, FOLD_512_A>(&PRIME_512_A);
    }

    #[test]
    fn sparse_b_reduction_matches_big_integers_at_canonical_boundaries() {
        fn check<const N: usize, const OFFSET: crypto_bigint::Word>(prime: &Uint<N>) {
            let p = uint_to_biguint(prime);
            let radix = BigUint::one() << Uint::<N>::BITS;
            let middle = &radix >> 1usize;
            for high in [
                Uint::<N>::ZERO,
                Uint::<N>::ONE,
                prime.wrapping_sub(&Uint::<N>::ONE),
                *prime,
                Uint::<N>::MAX,
            ] {
                let upper = uint_to_biguint(&high) << Uint::<N>::BITS;
                let upper_mod = &upper % &p;
                for expected in [
                    BigUint::zero(),
                    BigUint::one(),
                    BigUint::from(OFFSET),
                    &middle - 1u8,
                    middle.clone(),
                    &middle + 1u8,
                    &p - 2u8,
                    &p - 1u8,
                ] {
                    // Both low halves map to the requested residue when they fit.
                    let low = (&p + &expected - &upper_mod) % &p;
                    for low in [low.clone(), low + &p] {
                        if low < radix {
                            let reduced = reduce_sparse_b::<N, OFFSET>((
                                biguint_to_uint(&low).unwrap(),
                                high,
                            ));
                            assert_eq!(uint_to_biguint(&reduced), expected);
                        }
                    }
                }
                for low in [Uint::<N>::ZERO, Uint::<N>::MAX] {
                    assert_eq!(
                        uint_to_biguint(&reduce_sparse_b::<N, OFFSET>((low, high))),
                        (&upper + uint_to_biguint(&low)) % &p
                    );
                }
            }
        }
        check::<{ U256::LIMBS }, OFFSET_256_B>(&PRIME_256_B);
        check::<{ U512::LIMBS }, OFFSET_512_B>(PRIME_512_B.as_ref());
    }

    #[test]
    fn full_width_512_products_match_integers_for_field_and_subgroup_moduli() {
        let mut rng = rng_from_seed(b"gost-512-products".to_vec());
        for curve in [&CURVE_512_A, &CURVE_512_B] {
            let params = curve.field_params();
            let subgroup_order = uint_to_biguint(curve.subgroup_order().as_ref());
            let field_modulus = uint_to_biguint(params.modulus().as_ref());
            for _ in 0..64 {
                let mut lhs = [0_u8; U512::BYTES];
                let mut rhs = [0_u8; U512::BYTES];
                rng.fill_bytes(&mut lhs);
                rng.fill_bytes(&mut rhs);
                let x = U512::from_le_slice(&lhs);
                let y = U512::from_le_slice(&rhs);
                let a = FieldElement::from_uint(x, params);
                let b = FieldElement::from_uint(y, params);
                let lhs = BigUint::from_bytes_le(&lhs);
                let rhs = BigUint::from_bytes_le(&rhs);
                assert_eq!(
                    uint_to_biguint(&a.mul(&b).as_uint()),
                    (&lhs * &rhs) % &field_modulus
                );
                assert_eq!(
                    uint_to_biguint(&a.square().as_uint()),
                    (&lhs * &lhs) % &field_modulus
                );
                let order = curve.subgroup_order();
                let modulus = order.as_nz_ref();
                assert_eq!(
                    uint_to_biguint(&x.mul_mod_vartime(&y, modulus)),
                    (&lhs * &rhs) % &subgroup_order
                );
                assert_eq!(
                    uint_to_biguint(&x.mul_mod_vartime(&x, modulus)),
                    (&lhs * &lhs) % &subgroup_order
                );
            }
        }
    }

    #[test]
    fn coordinate_arithmetic_matches_big_integers_at_boundaries() {
        fn check<const LIMBS: usize>(params: &'static CoordinateField<LIMBS>) {
            let modulus = uint_to_biguint(params.modulus().as_ref());
            let maximum = (BigUint::one() << Uint::<LIMBS>::BITS) - BigUint::one();
            let inputs = [
                BigUint::zero(),
                BigUint::one(),
                BigUint::from(2u8),
                &modulus - BigUint::one(),
                modulus.clone(),
                maximum,
            ];
            let zero = FieldElement::zero(params);
            let one = FieldElement::one(params);
            for a in &inputs {
                let reduced = a % &modulus;
                let field = FieldElement::from_uint(biguint_to_uint(a).unwrap(), params);
                let even = if reduced.bit(0) {
                    &reduced + &modulus
                } else {
                    reduced.clone()
                };
                assert_eq!(uint_to_biguint(&field.half().as_uint()), even >> 1);
                assert_eq!(bool::from(field.is_zero()), reduced.is_zero());
                assert_eq!(bool::from(field.ct_eq(&one)), reduced.is_one());
                assert_eq!(bool::from(field.ct_eq(&zero)), reduced.is_zero());
                assert_eq!(
                    field.invert().map(|v| uint_to_biguint(&v.as_uint())),
                    super::super::mod_inv(&reduced, &modulus)
                );
                assert_eq!(
                    uint_to_biguint(&field.negate().as_uint()),
                    (&modulus - &reduced) % &modulus
                );
                assert_eq!(
                    uint_to_biguint(&field.square().as_uint()),
                    (&reduced * &reduced) % &modulus
                );
                assert_eq!(
                    uint_to_biguint(&field.double().as_uint()),
                    (&reduced * 2u8) % &modulus
                );
                assert_eq!(
                    uint_to_biguint(&field.triple().as_uint()),
                    (&reduced * 3u8) % &modulus
                );
                for b in &inputs {
                    let rhs = FieldElement::from_uint(biguint_to_uint(b).unwrap(), params);
                    assert_eq!(
                        uint_to_biguint(&field.add(&rhs).as_uint()),
                        (a + b) % &modulus
                    );
                    assert_eq!(
                        uint_to_biguint(&field.sub(&rhs).as_uint()),
                        (&reduced + &modulus - b % &modulus) % &modulus
                    );
                    assert_eq!(
                        uint_to_biguint(&field.mul(&rhs).as_uint()),
                        (a * b) % &modulus
                    );
                    for choice in [0, 1] {
                        let selected =
                            FieldElement::conditional_select(&field, &rhs, Choice::from(choice));
                        assert_eq!(
                            selected.as_uint(),
                            if choice == 0 {
                                field.as_uint()
                            } else {
                                rhs.as_uint()
                            }
                        );
                    }
                }
            }
        }
        for algorithm in PARAMETER_ALGORITHMS {
            match curve_for_algorithm(algorithm).unwrap() {
                CurveSelection::Bits256(curve) => {
                    check(curve.field_params());
                }
                CurveSelection::Bits512(curve) => {
                    check(curve.field_params());
                }
            }
        }
    }

    #[test]
    fn fixed_and_outer_parameters_match_all_six_fields_in_all_five_sets() {
        for algorithm in PARAMETER_ALGORITHMS {
            let params = params_for_algorithm(algorithm).unwrap().curve();
            match curve_for_algorithm(algorithm).unwrap() {
                CurveSelection::Bits256(curve) => compare_parameter_fields(curve, params),
                CurveSelection::Bits512(curve) => compare_parameter_fields(curve, params),
            }
        }
    }

    #[test]
    fn fixed_base_comb_crosses_both_columns_for_all_curves() {
        for algorithm in PARAMETER_ALGORITHMS {
            let params = params_for_algorithm(algorithm).unwrap().curve();
            let half = params.scalar_len * 4;
            let tooth = BigUint::one() << half;
            let max = (&tooth * &tooth) - 1u8;
            let generator = params.generator();
            for scalar in [
                BigUint::zero(),
                BigUint::one(),
                &tooth - 1u8,
                tooth.clone(),
                &tooth + 1u8,
                max.clone(),
            ] {
                let expected = compat_scalar_mul(params, &scalar, &generator);
                assert_eq!(
                    scalar_mul_base(params, &scalar),
                    expected,
                    "{algorithm:?}: {scalar}"
                );
            }
            assert!(scalar_mul_base(params, &(max + 1u8)).is_none());
        }
    }

    #[test]
    fn canonical_generator_orders_match_independent_relation_for_all_five_sets() {
        for algorithm in PARAMETER_ALGORITHMS {
            let params = params_for_algorithm(algorithm).unwrap().curve();
            match curve_for_algorithm(algorithm).unwrap() {
                CurveSelection::Bits256(curve) => assert_generator_order(curve, params),
                CurveSelection::Bits512(curve) => assert_generator_order(curve, params),
            }
        }
    }
}

#[path = "constant_time/verification.rs"]
mod verification;
pub(crate) use verification::KeyRejection;
pub(super) use verification::{validate_public_key, verify_bytes};
