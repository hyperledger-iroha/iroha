//! Fixed-width field and point arithmetic for the five admitted GOST parameter sets.
//!
//! Coordinate products use RustCrypto’s pseudo-Mersenne reduction on 512-A and
//! Montgomery arithmetic on the other four curves. Signing adapts its outer
//! integers to this relation; verification uses borrowed bytes and fixed-width
//! scalars throughout.
use super::{AffinePoint as OuterAffinePoint, CurveParams as OuterCurveParams};
use crate::Algorithm;
use crypto_bigint::{
    Odd, U256, U512, Uint,
    modular::{ConstMontyForm, ConstMontyParams, FixedMontyForm, FixedMontyParams},
};
use num_bigint::BigUint;
use std::{ptr, sync::OnceLock};
use subtle::{Choice, ConditionallySelectable, ConstantTimeEq};
use zeroize::Zeroize;

// For p = 2^512 - c, a product lo + hi * 2^512 reduces to lo + hi * c.
const PRIME_512_A: U512 = U512::from_be_hex(super::parameters::PARAM_512_A.p);
const FOLD_512_A: crypto_bigint::Limb = PRIME_512_A.wrapping_neg().as_limbs()[0];
const _: () = assert!(PRIME_512_A.wrapping_neg().bits_vartime() <= crypto_bigint::Limb::BITS);

/// Shared coordinate modulus and its residue representation.
enum CoordinateField<const LIMBS: usize> {
    Montgomery(&'static FixedMontyParams<LIMBS>),
    PseudoMersenne512A(&'static Odd<Uint<LIMBS>>),
}

impl<const LIMBS: usize> CoordinateField<LIMBS> {
    const fn modulus(&self) -> &'static Odd<Uint<LIMBS>> {
        match self {
            Self::Montgomery(m) => m.modulus(),
            Self::PseudoMersenne512A(p) => p,
        }
    }
}

crypto_bigint::const_monty_params!(PrimeB512, U512, super::parameters::PARAM_512_B.p);

// Width is checked at dispatch. Both operands already use the selected
// coordinate field's Montgomery radix, including on 32-bit targets.
fn mul_montgomery_512_b<const LIMBS: usize>(a: &Uint<LIMBS>, b: &Uint<LIMBS>) -> Uint<LIMBS> {
    debug_assert_eq!(LIMBS, U512::LIMBS);
    type Monty = ConstMontyForm<PrimeB512, { U512::LIMBS }>;
    Monty::from_montgomery(a.resize())
        .mul(&Monty::from_montgomery(b.resize()))
        .to_montgomery()
        .resize()
}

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
            residue: match params {
                CoordinateField::Montgomery(m) => *m.one(),
                CoordinateField::PseudoMersenne512A(_) => Uint::ONE,
            },
            params,
        }
    }
    const fn from_uint(value: Uint<LIMBS>, params: &'static CoordinateField<LIMBS>) -> Self {
        Self {
            residue: match params {
                CoordinateField::Montgomery(m) => FixedMontyForm::new(&value, m).to_montgomery(),
                CoordinateField::PseudoMersenne512A(_) => {
                    value.add_mod_special(&Uint::ZERO, FOLD_512_A)
                }
            },
            params,
        }
    }
    fn as_uint(&self) -> Uint<LIMBS> {
        match self.params {
            CoordinateField::Montgomery(m) => {
                FixedMontyForm::from_montgomery(self.residue, m).retrieve()
            }
            CoordinateField::PseudoMersenne512A(_) => self.residue,
        }
    }
    // Share the limb reductions across point formulas to keep code size bounded.
    #[inline(never)]
    fn add(&self, rhs: &Self) -> Self {
        debug_assert!(ptr::eq(self.params, rhs.params));
        Self {
            residue: self
                .residue
                .add_mod(&rhs.residue, self.params.modulus().as_nz_ref()),
            ..*self
        }
    }
    #[inline(never)]
    fn sub(&self, rhs: &Self) -> Self {
        debug_assert!(ptr::eq(self.params, rhs.params));
        Self {
            residue: self
                .residue
                .sub_mod(&rhs.residue, self.params.modulus().as_nz_ref()),
            ..*self
        }
    }
    fn mul(&self, rhs: &Self) -> Self {
        debug_assert!(ptr::eq(self.params, rhs.params));
        let residue = match self.params {
            CoordinateField::PseudoMersenne512A(_) => {
                self.residue.mul_mod_special(&rhs.residue, FOLD_512_A)
            }
            CoordinateField::Montgomery(_) if LIMBS == U512::LIMBS => {
                mul_montgomery_512_b(&self.residue, &rhs.residue)
            }
            CoordinateField::Montgomery(m) => Self::mul_dynamic(&self.residue, &rhs.residue, m),
        };
        Self { residue, ..*self }
    }
    #[inline(never)]
    fn mul_dynamic(a: &Uint<LIMBS>, b: &Uint<LIMBS>, m: &FixedMontyParams<LIMBS>) -> Uint<LIMBS> {
        FixedMontyForm::from_montgomery(*a, m)
            .mul(&FixedMontyForm::from_montgomery(*b, m))
            .to_montgomery()
    }
    fn square(&self) -> Self {
        if LIMBS != U512::LIMBS
            && let CoordinateField::Montgomery(m) = self.params
        {
            return Self {
                residue: FixedMontyForm::from_montgomery(self.residue, m)
                    .square()
                    .to_montgomery(),
                ..*self
            };
        }
        self.mul(self)
    }
    #[inline(never)]
    fn double(&self) -> Self {
        Self {
            residue: self.residue.double_mod(self.params.modulus().as_nz_ref()),
            ..*self
        }
    }
    fn half(&self) -> Self {
        let residue = match self.params {
            CoordinateField::Montgomery(m) => FixedMontyForm::from_montgomery(self.residue, m)
                .div_by_2()
                .to_montgomery(),
            CoordinateField::PseudoMersenne512A(_) => {
                // For odd x, x/2 in the field is floor(x/2) + (p+1)/2.
                let half_up = PRIME_512_A.shr_vartime(1).wrapping_add(&U512::ONE).resize();
                let add =
                    Uint::conditional_select(&Uint::ZERO, &half_up, self.residue.is_odd().into());
                self.residue.shr_vartime(1).wrapping_add(&add)
            }
        };
        Self { residue, ..*self }
    }
    fn triple(&self) -> Self {
        self.double().add(self)
    }
    fn negate(&self) -> Self {
        Self {
            residue: self.residue.neg_mod(self.params.modulus().as_nz_ref()),
            ..*self
        }
    }
    fn is_zero(&self) -> Choice {
        self.residue.ct_eq(&Uint::ZERO)
    }
    fn invert(&self) -> Option<Self> {
        let residue = match self.params {
            CoordinateField::PseudoMersenne512A(p) => self.residue.invert_odd_mod(p).into_option(),
            CoordinateField::Montgomery(m) => FixedMontyForm::from_montgomery(self.residue, m)
                .invert()
                .into_option()
                .map(|inv| inv.to_montgomery()),
        }?;
        Some(Self { residue, ..*self })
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
        let s = self.x.mul(&yy);
        let slope = self.x.sub(&zz).mul(&self.x.add(&zz));
        let m = slope.add(&slope.half());
        let x = m.square().sub(&s.double());
        let y = m.mul(&s.sub(&x)).sub(&yyyy);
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
    b: FieldElement<LIMBS>,
    generator_y: Uint<LIMBS>,
    generator_x: u8,
    order: Odd<Uint<LIMBS>>,
    name: &'static str,
}
impl<const LIMBS: usize> CurveParameters<LIMBS> {
    fn mul_generator_x(&self, value: &FieldElement<LIMBS>) -> FieldElement<LIMBS> {
        // curve_from_constants checks the complete generator abscissa fits two bits.
        match self.generator_x {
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
    fn generator(&self) -> JacobianPoint<LIMBS> {
        JacobianPoint::from_affine(&self.affine_generator(), self.field_params())
    }
    fn scalar_modulus(&self) -> &Uint<LIMBS> {
        self.order.as_ref()
    }
    fn field_params(&self) -> &'static CoordinateField<LIMBS> {
        self.b.params
    }
}
const fn fe_from_hex<const LIMBS: usize>(
    hex: &str,
    params: &'static CoordinateField<LIMBS>,
) -> FieldElement<LIMBS> {
    FieldElement::from_uint(Uint::<LIMBS>::from_be_hex(hex), params)
}
const fn curve_from_constants<const LIMBS: usize>(
    constants: &super::parameters::CurveConstants,
    field_params: &'static CoordinateField<LIMBS>,
) -> CurveParameters<LIMBS> {
    let order = Odd::<Uint<LIMBS>>::from_be_hex(constants.q);
    assert!(constants.scalar_len == Uint::<LIMBS>::BYTES);
    // The doubling and projective verification formulas require a=-3 and p<2q.
    let p = field_params.modulus().as_ref();
    match field_params {
        CoordinateField::PseudoMersenne512A(_) => assert!(
            LIMBS == U512::LIMBS
                && matches!(
                    p.cmp_vartime(&PRIME_512_A.resize()),
                    std::cmp::Ordering::Equal
                )
        ),
        CoordinateField::Montgomery(_) if LIMBS == U512::LIMBS => assert!(matches!(
            p.cmp_vartime(&PrimeB512::PARAMS.modulus().as_ref().resize()),
            std::cmp::Ordering::Equal
        )),
        CoordinateField::Montgomery(_) => {}
    }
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
    assert!(order.as_ref().bits_vartime() == Uint::<LIMBS>::BITS);
    let gx = Uint::<LIMBS>::from_be_hex(constants.gx);
    assert!(gx.bits_vartime() <= 2);
    CurveParameters {
        b: fe_from_hex(constants.b, field_params),
        generator_x: gx.as_words()[0] as u8,
        generator_y: fe_from_hex(constants.gy, field_params).residue,
        order,
        name: constants.name,
    }
}
macro_rules! montgomery_curve {
    ($name:ident, $uint:ty, $constants:path) => {
        static $name: CurveParameters<{ <$uint>::LIMBS }> = {
            static FIELD: CoordinateField<{ <$uint>::LIMBS }> = CoordinateField::Montgomery(
                &FixedMontyParams::new_vartime(Odd::<$uint>::from_be_hex($constants.p)),
            );
            curve_from_constants(&$constants, &FIELD)
        };
    };
}
montgomery_curve!(CURVE_256_A, U256, super::parameters::PARAM_256_A);
montgomery_curve!(CURVE_256_B, U256, super::parameters::PARAM_256_B);
montgomery_curve!(CURVE_256_C, U256, super::parameters::PARAM_256_C);
static CURVE_512_A: CurveParameters<{ U512::LIMBS }> = {
    static FIELD: CoordinateField<{ U512::LIMBS }> = CoordinateField::PseudoMersenne512A(
        &Odd::<U512>::from_be_hex(super::parameters::PARAM_512_A.p),
    );
    curve_from_constants(&super::parameters::PARAM_512_A, &FIELD)
};
montgomery_curve!(CURVE_512_B, U512, super::parameters::PARAM_512_B);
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
            uint_to_biguint(curve.scalar_modulus()),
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
            uint_to_biguint(&curve.b.as_uint()),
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
        let order = uint_to_biguint(curve.scalar_modulus());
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
            let modulus_bytes = match curve.field_params() {
                CoordinateField::Montgomery(m) => size_of_val(*m),
                CoordinateField::PseudoMersenne512A(p) => size_of_val(*p),
            };
            let curve_bytes =
                size_of_val(curve) + size_of_val(curve.field_params()) + modulus_bytes;
            assert!(
                curve_bytes <= max_verify_bytes,
                "{curve_bytes} bytes per curve"
            );
            assert!(
                curve_bytes + size_of::<OnceLock<[JacobianPoint<LIMBS>; 2]>>() <= max_total_bytes
            );
        }
        for curve in [&CURVE_256_A, &CURVE_256_B, &CURVE_256_C] {
            check(curve, 256, 504);
        }
        check(&CURVE_512_A, 304, 744);
        check(&CURVE_512_B, 448, 888);
    }

    #[test]
    fn full_width_512_products_match_integers_for_field_and_subgroup_moduli() {
        let mut rng = rng_from_seed(b"gost-512-products".to_vec());
        for curve in [&CURVE_512_A, &CURVE_512_B] {
            let params = curve.field_params();
            let q = uint_to_biguint(curve.scalar_modulus());
            let p = uint_to_biguint(params.modulus().as_ref());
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
                assert_eq!(uint_to_biguint(&a.mul(&b).as_uint()), (&lhs * &rhs) % &p);
                assert_eq!(uint_to_biguint(&a.square().as_uint()), (&lhs * &lhs) % &p);
                let modulus = curve.order.as_nz_ref();
                assert_eq!(
                    uint_to_biguint(&x.mul_mod_vartime(&y, modulus)),
                    (&lhs * &rhs) % &q
                );
                assert_eq!(
                    uint_to_biguint(&x.mul_mod_vartime(&x, modulus)),
                    (&lhs * &lhs) % &q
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
