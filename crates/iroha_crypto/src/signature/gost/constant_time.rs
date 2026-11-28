//! Fixed-width field and point arithmetic for the five admitted GOST parameter sets.
//!
//! This module provides field operations backed by `crypto-bigint`’s constant-time
//! Montgomery arithmetic and Jacobian point helpers. Signing adapts its outer
//! integers to this relation; verification uses borrowed bytes and fixed-width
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
/// A canonical Montgomery residue and its shared field or scalar modulus.
#[derive(Clone, Copy)]
struct FieldElement<const LIMBS: usize> {
    residue: Uint<LIMBS>,
    params: &'static FixedMontyParams<LIMBS>,
}
impl<const LIMBS: usize> FieldElement<LIMBS> {
    fn zero(params: &'static FixedMontyParams<LIMBS>) -> Self {
        Self {
            residue: Uint::ZERO,
            params,
        }
    }
    fn one(params: &'static FixedMontyParams<LIMBS>) -> Self {
        Self {
            residue: *params.one(),
            params,
        }
    }
    const fn from_uint(value: Uint<LIMBS>, params: &'static FixedMontyParams<LIMBS>) -> Self {
        Self {
            residue: FixedMontyForm::new(&value, params).to_montgomery(),
            params,
        }
    }
    fn as_monty(&self) -> FixedMontyForm<LIMBS> {
        FixedMontyForm::from_montgomery(self.residue, self.params)
    }
    fn as_uint(&self) -> Uint<LIMBS> {
        self.as_monty().retrieve()
    }
    fn add(&self, rhs: &Self) -> Self {
        debug_assert!(ptr::eq(self.params, rhs.params));
        Self {
            residue: self
                .residue
                .add_mod(&rhs.residue, self.params.modulus().as_nz_ref()),
            ..*self
        }
    }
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
        Self {
            residue: self.as_monty().mul(&rhs.as_monty()).to_montgomery(),
            ..*self
        }
    }
    fn square(&self) -> Self {
        Self {
            residue: self.as_monty().square().to_montgomery(),
            ..*self
        }
    }
    fn double(&self) -> Self {
        Self {
            residue: self.residue.double_mod(self.params.modulus().as_nz_ref()),
            ..*self
        }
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
        self.as_monty().invert().into_option().map(|inverse| Self {
            residue: inverse.to_montgomery(),
            ..*self
        })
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
    fn infinity(params: &'static FixedMontyParams<LIMBS>) -> Self {
        Self {
            x: FieldElement::zero(params),
            y: FieldElement::one(params),
            z: FieldElement::zero(params),
        }
    }
    fn from_affine(point: &AffinePoint<LIMBS>, params: &'static FixedMontyParams<LIMBS>) -> Self {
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
        // All five curves have a = -3. Factor 3X² + aZ⁴ into
        // 3(X - Z²)(X + Z²). Z' = 2YZ also handles infinity and Y = 0.
        let yy = self.y.square();
        let yyyy = yy.square();
        let zz = self.z.square();
        let s = self.x.mul(&yy).double().double();
        let m = self.x.sub(&zz).mul(&self.x.add(&zz)).triple();
        let x = m.square().sub(&s.double());
        let y = m.mul(&s.sub(&x)).sub(&yyyy.double().double().double());
        let z = self.y.mul(&self.z).double();
        Self { x, y, z }
    }
    fn add(&self, other: &Self, curve: &CurveParameters<LIMBS>) -> Self {
        let params = curve.field_params;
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
        let delta_x = u2.sub(&u1);
        let double_delta_y = s2.sub(&s1).double();
        let delta_x_is_zero = delta_x.is_zero();
        let double_delta_y_is_zero = double_delta_y.is_zero();
        let doubled_delta_x = delta_x.double();
        let delta_x_double_squared = doubled_delta_x.square();
        let delta_x_cubed = delta_x.mul(&delta_x_double_squared);
        let u1_scaled = u1.mul(&delta_x_double_squared);
        let x3_generic = double_delta_y
            .square()
            .sub(&delta_x_cubed)
            .sub(&u1_scaled.double());
        let y3_generic = double_delta_y
            .mul(&u1_scaled.sub(&x3_generic))
            .sub(&s1.mul(&delta_x_cubed).double());
        let z3_generic = (self.z.add(&other.z))
            .square()
            .sub(&z1z1)
            .sub(&z2z2)
            .mul(&delta_x);
        let generic = Self {
            x: x3_generic,
            y: y3_generic,
            z: z3_generic,
        };
        let infinity = Self::infinity(params);
        let doubled = self.double();
        // H == 0 && R == 0  => points are equal (use doubling)
        let select_double = delta_x_is_zero & double_delta_y_is_zero;
        // H == 0 && R != 0 => result is infinity
        let select_infinity = delta_x_is_zero & (!double_delta_y_is_zero);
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
    field_params: &'static FixedMontyParams<LIMBS>,
    b: FieldElement<LIMBS>,
    generator: AffinePoint<LIMBS>,
    scalar_params: &'static FixedMontyParams<LIMBS>,
    name: &'static str,
}
impl<const LIMBS: usize> CurveParameters<LIMBS> {
    fn generator(&self) -> JacobianPoint<LIMBS> {
        JacobianPoint::from_affine(&self.generator, self.field_params)
    }
    fn scalar_modulus(&self) -> &Uint<LIMBS> {
        self.scalar_params.modulus().as_ref()
    }
    fn field_params(&self) -> &'static FixedMontyParams<LIMBS> {
        self.field_params
    }
}
const fn params_from_hex<const LIMBS: usize>(hex: &str) -> FixedMontyParams<LIMBS> {
    FixedMontyParams::new_vartime(Odd::<Uint<LIMBS>>::from_be_hex(hex))
}
const fn fe_from_hex<const LIMBS: usize>(
    hex: &str,
    params: &'static FixedMontyParams<LIMBS>,
) -> FieldElement<LIMBS> {
    FieldElement::from_uint(Uint::<LIMBS>::from_be_hex(hex), params)
}
const fn curve_from_constants<const LIMBS: usize>(
    constants: &super::parameters::CurveConstants,
    field_params: &'static FixedMontyParams<LIMBS>,
    scalar_params: &'static FixedMontyParams<LIMBS>,
) -> CurveParameters<LIMBS> {
    assert!(constants.scalar_len == Uint::<LIMBS>::BYTES);
    // The doubling and projective verification formulas require a=-3 and p<2q.
    let p = field_params.modulus().as_ref();
    let a = Uint::from_be_hex(constants.a);
    assert!(matches!(
        a.cmp_vartime(&p.wrapping_sub(&Uint::from_u64(3))),
        std::cmp::Ordering::Equal
    ));
    assert!(matches!(
        p.shr_vartime(1)
            .cmp_vartime(scalar_params.modulus().as_ref()),
        std::cmp::Ordering::Less
    ));
    CurveParameters {
        field_params,
        b: fe_from_hex(constants.b, field_params),
        generator: AffinePoint {
            x: fe_from_hex(constants.gx, field_params),
            y: fe_from_hex(constants.gy, field_params),
        },
        scalar_params,
        name: constants.name,
    }
}
// Give every modulus one shared address for all of its coordinates and scalars.
macro_rules! define_curve {
    ($name:ident, $uint:ty, $constants:path) => {
        static $name: CurveParameters<{ <$uint>::LIMBS }> = {
            static FIELD: FixedMontyParams<{ <$uint>::LIMBS }> = params_from_hex($constants.p);
            static SCALAR: FixedMontyParams<{ <$uint>::LIMBS }> = params_from_hex($constants.q);
            curve_from_constants(&$constants, &FIELD, &SCALAR)
        };
    };
}
define_curve!(CURVE_256_A, U256, super::parameters::PARAM_256_A);
define_curve!(CURVE_256_B, U256, super::parameters::PARAM_256_B);
define_curve!(CURVE_256_C, U256, super::parameters::PARAM_256_C);
define_curve!(CURVE_512_A, U512, super::parameters::PARAM_512_A);
define_curve!(CURVE_512_B, U512, super::parameters::PARAM_512_B);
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
        let curve = &CURVE_256_A;
        let generator_point = curve.generator();
        let doubled = generator_point.double();
        let affine = doubled.as_affine().expect("affine conversion");
        let compat_params =
            match params_for_algorithm(Algorithm::Gost3410_2012_256ParamSetA).unwrap() {
                Params::Bits256(p) => p,
                _ => unreachable!(),
            };
        let compat_gen = compat_params.generator();
        let compat_double =
            compat_point_add(compat_params, &compat_gen, &compat_gen).expect("compat double");
        let x = BigUint::from_bytes_le(&affine.x.as_uint().to_le_bytes());
        let y = BigUint::from_bytes_le(&affine.y.as_uint().to_le_bytes());
        assert_eq!(x, compat_double.x);
        assert_eq!(y, compat_double.y);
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
            uint_to_biguint(curve.field_params.modulus().as_ref()),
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
            uint_to_biguint(curve.field_params.modulus().as_ref()) - 3u8,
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
            uint_to_biguint(&curve.generator.x.as_uint()),
            params.gx,
            "{} gx",
            params.name
        );
        assert_eq!(
            uint_to_biguint(&curve.generator.y.as_uint()),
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
        fn check<const LIMBS: usize>(max_verify_bytes: usize, max_total_bytes: usize) {
            let field_size = (Uint::<LIMBS>::BYTES + size_of::<&FixedMontyParams<LIMBS>>())
                .next_multiple_of(align_of::<FieldElement<LIMBS>>());
            assert_eq!(size_of::<FieldElement<LIMBS>>(), field_size);
            assert_eq!(size_of::<AffinePoint<LIMBS>>(), 2 * field_size);
            assert_eq!(size_of::<JacobianPoint<LIMBS>>(), 3 * field_size);
            assert!(field_size < size_of::<FixedMontyForm<LIMBS>>());
            // The two Montgomery parameter blocks are shared. Private operations
            // additionally own a separate two-point comb for this curve.
            let curve_bytes =
                size_of::<CurveParameters<LIMBS>>() + 2 * size_of::<FixedMontyParams<LIMBS>>();
            assert!(
                curve_bytes <= max_verify_bytes,
                "{curve_bytes} bytes per curve"
            );
            assert!(
                curve_bytes + size_of::<OnceLock<[JacobianPoint<LIMBS>; 2]>>() <= max_total_bytes
            );
        }
        check::<{ U256::LIMBS }>(376, 624);
        check::<{ U512::LIMBS }>(664, 1104);
    }

    #[test]
    fn compact_field_and_scalar_arithmetic_matches_big_integers_at_boundaries() {
        fn check<const LIMBS: usize>(params: &'static FixedMontyParams<LIMBS>) {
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
                    check(curve.field_params);
                    check(curve.scalar_params);
                }
                CurveSelection::Bits512(curve) => {
                    check(curve.field_params);
                    check(curve.scalar_params);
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
