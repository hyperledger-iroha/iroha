//! Borrowed GOST verification using the existing fixed-width point relation.
//!
//! Public bytes are checked before conversion or Montgomery reduction. The
//! selected curve fixes the wire and digest widths. The verifier borrows its inputs
//! and uses fixed-width integers on the stack for subgroup and point arithmetic.

use super::{
    AffinePoint, CurveParameters, CurveSelection, FieldElement, JacobianPoint, Uint,
    curve_for_algorithm,
};
use crate::{Algorithm, Error, ParseError};
use crypto_bigint::{Limb, Odd, U512};
use streebog::{Digest, Streebog256, Streebog512};
use subtle::ConstantTimeEq;

/// Public-key error and the algorithm selected by the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct KeyRejection {
    algorithm: Algorithm,
    reason: KeyRejectionReason,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyRejectionReason {
    Unsupported,
    Length { expected: usize, actual: usize },
    AllZero,
    NotOnCurve,
}

impl KeyRejection {
    /// Materialize the existing public diagnostic at the fallible facade boundary.
    pub(crate) fn into_parse_error(self) -> ParseError {
        // TODO: fund these public diagnostic Strings, including any subsequent
        // Norito Message conversion, before materializing them.
        let algorithm = self.algorithm;
        ParseError::Invalid(match self.reason {
            KeyRejectionReason::Unsupported => {
                format!("algorithm {algorithm:?} is not a supported GOST parameter set")
            }
            KeyRejectionReason::Length { expected, actual } => format!(
                "public key for Algorithm::{algorithm:?} must be {expected} bytes, got {actual}"
            ),
            KeyRejectionReason::AllZero => {
                format!("public key for Algorithm::{algorithm:?} must not be all zero")
            }
            KeyRejectionReason::NotOnCurve => {
                format!("public key is not on the curve for Algorithm::{algorithm:?}")
            }
        })
    }
}

fn parse_point<const LIMBS: usize>(
    curve: &CurveParameters<LIMBS>,
    payload: &[u8],
) -> Result<AffinePoint<LIMBS>, KeyRejectionReason> {
    let expected = Uint::<LIMBS>::BYTES * 2;
    if payload.len() != expected {
        return Err(KeyRejectionReason::Length {
            expected,
            actual: payload.len(),
        });
    }
    if payload.iter().all(|&byte| byte == 0) {
        return Err(KeyRejectionReason::AllZero);
    }
    let (x_bytes, y_bytes) = payload.split_at(Uint::<LIMBS>::BYTES);
    let x = Uint::<LIMBS>::from_le_slice(x_bytes);
    let y = Uint::<LIMBS>::from_le_slice(y_bytes);
    let modulus = curve.field_params().modulus().as_ref();
    if x >= *modulus || y >= *modulus {
        return Err(KeyRejectionReason::NotOnCurve);
    }
    let point = AffinePoint {
        x: FieldElement::from_canonical(x, curve.field_params()),
        y: FieldElement::from_canonical(y, curve.field_params()),
    };
    let gy = curve.generator_y();
    let lhs = point.y.sub(&gy).mul(&point.y.add(&gy));
    let x = &point.x;
    let one = FieldElement::one(curve.field_params());
    // x³−3x−(g³−3g), with g in 0..=3. For g=1 or 2 this factors
    // as a square times a linear term.
    let rhs = match curve.generator_x() {
        0 => x.square().sub(&one.triple()).mul(x),
        1 => x.sub(&one).square().mul(&x.add(&one.double())),
        2 => x.add(&one).square().mul(&x.sub(&one.double())),
        _ => x
            .square()
            .mul(x)
            .sub(&x.triple())
            .sub(&FieldElement::from_canonical(
                Uint::from_u8(18),
                curve.field_params(),
            )),
    };
    if !bool::from(lhs.ct_eq(&rhs)) {
        return Err(KeyRejectionReason::NotOnCurve);
    }
    Ok(point)
}

pub(in crate::signature::gost) fn validate_public_key(
    algorithm: Algorithm,
    payload: &[u8],
) -> Result<(), KeyRejection> {
    match curve_for_algorithm(algorithm) {
        Some(CurveSelection::Bits256(curve)) => parse_point(curve, payload).map(drop),
        Some(CurveSelection::Bits512(curve)) => parse_point(curve, payload).map(drop),
        None => Err(KeyRejectionReason::Unsupported),
    }
    .map_err(|reason| KeyRejection { algorithm, reason })
}

fn reduce_digest<const LIMBS: usize>(q: &Uint<LIMBS>, digest: &Uint<LIMBS>) -> Uint<LIMBS> {
    // Every admitted order has the top bit set, so the digest is below 2q.
    let reduced = if digest >= q {
        digest.wrapping_sub(q)
    } else {
        *digest
    };
    if reduced == Uint::ZERO {
        Uint::ONE
    } else {
        reduced
    }
}

#[inline(never)]
fn message_scalar<const LIMBS: usize>(q: &Uint<LIMBS>, message: &[u8]) -> Uint<LIMBS> {
    // The canonical existing relation reverses the digest before little-endian
    // decoding, which is exactly big-endian decoding of the original digest.
    let digest = if Uint::<LIMBS>::BYTES == 32 {
        Uint::from_be_slice(Streebog256::digest(message).as_slice())
    } else {
        Uint::from_be_slice(Streebog512::digest(message).as_slice())
    };
    reduce_digest(q, &digest)
}

// Only verification calls this variable-time multiplication. Its digits depend
// on the signature and message digest. Private operations use the masked comb.
pub(super) fn mul_add<const LIMBS: usize>(
    curve: &CurveParameters<LIMBS>,
    scalar_g: &Uint<LIMBS>,
    scalar_q: &Uint<LIMBS>,
    point_q: &AffinePoint<LIMBS>,
) -> JacobianPoint<LIMBS> {
    // The non-adjacent signed digits of k are the bitwise differences of
    // floor(3k/2) and floor(k/2). Compute the former with its carry so a run
    // of ones reaching the top bit produces +1 in the extra column.
    let (positive_g, carry_g) = scalar_g.carrying_add(&scalar_g.shr_vartime(1), Limb::ZERO);
    let (positive_q, carry_q) = scalar_q.carrying_add(&scalar_q.shr_vartime(1), Limb::ZERO);
    let mut acc = if carry_g != Limb::ZERO {
        curve.generator()
    } else {
        JacobianPoint::infinity(curve.field_params())
    };
    if carry_q != Limb::ZERO {
        acc = add_signed_affine(&acc, Addend::Public(point_q), false);
    }
    for i in (0..Uint::<LIMBS>::BITS).rev() {
        let negative_g = scalar_g.bit_vartime(i + 1);
        let negative_q = scalar_q.bit_vartime(i + 1);
        let add_g = positive_g.bit_vartime(i) != negative_g;
        let add_q = positive_q.bit_vartime(i) != negative_q;
        if add_g {
            acc = signed_step(
                &acc,
                Addend::Generator(curve),
                negative_g,
                MixedStep::DoubleAndAdd,
            );
            if add_q {
                acc = add_signed_affine(&acc, Addend::Public(point_q), negative_q);
            }
        } else if add_q {
            acc = signed_step(
                &acc,
                Addend::Public(point_q),
                negative_q,
                MixedStep::DoubleAndAdd,
            );
        } else {
            acc = acc.double();
        }
    }
    acc
}

#[derive(Clone, Copy)]
enum Addend<'a, const LIMBS: usize> {
    Generator(&'a CurveParameters<LIMBS>),
    Public(&'a AffinePoint<LIMBS>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MixedStep {
    Add,
    DoubleAndAdd,
}
fn add_signed_affine<const LIMBS: usize>(
    acc: &JacobianPoint<LIMBS>,
    point: Addend<'_, LIMBS>,
    negative: bool,
) -> JacobianPoint<LIMBS> {
    signed_step(acc, point, negative, MixedStep::Add)
}

fn signed_step<const LIMBS: usize>(
    acc: &JacobianPoint<LIMBS>,
    point: Addend<'_, LIMBS>,
    negative: bool,
    step: MixedStep,
) -> JacobianPoint<LIMBS> {
    let y2 = match point {
        Addend::Generator(curve) => curve.generator_y(),
        Addend::Public(point) => point.y,
    };
    let params = y2.params;
    let y2 = if negative { y2.negate() } else { y2 };
    if bool::from(acc.is_infinity()) {
        let x = match point {
            Addend::Generator(curve) => curve.mul_generator_x(&FieldElement::one(params)),
            Addend::Public(point) => point.x,
        };
        return JacobianPoint {
            x,
            y: y2,
            z: FieldElement::one(params),
        };
    }
    // H and R are the scaled secant denominator and numerator for P + Q.
    let zz = acc.z.square();
    let scaled_y = y2.mul(&acc.z.mul(&zz));
    let zero_x = matches!(point, Addend::Generator(curve) if LIMBS == crypto_bigint::U256::LIMBS && curve.generator_x() == 0);
    // For the 256-C generator choose H = X and reverse R as well. This
    // negates both the resulting Y and Z, preserving the affine point.
    let (mut h, mut numerator) = if zero_x {
        (acc.x, acc.y.sub(&scaled_y))
    } else {
        let u = match point {
            Addend::Generator(_) if LIMBS == crypto_bigint::U256::LIMBS => zz,
            Addend::Generator(curve) => curve.mul_generator_x(&zz),
            Addend::Public(point) => point.x.mul(&zz),
        };
        (u.sub(&acc.x), scaled_y.sub(&acc.y))
    };
    let tangent = bool::from(h.is_zero());
    if tangent {
        if !bool::from(numerator.is_zero()) || bool::from(acc.y.is_zero()) {
            return if step == MixedStep::DoubleAndAdd {
                *acc
            } else {
                JacobianPoint::infinity(params)
            };
        }
        // Substitute the tangent denominator and numerator for P = Q.
        h = acc.y.double();
        numerator = acc.x.sub(&zz).mul(&acc.x.add(&zz)).triple();
    }
    // At the common Jacobian scale ZH, P has coordinates (V,YH³)
    // and P + Q has coordinates (X,R(V-X)-YH³).
    let mut z = acc.z.mul(&h);
    let hh = h.square();
    h = h.mul(&hh);
    let (mut scaled_x, mut x) = if zero_x && !tangent {
        // U2 = 0 and V = X H² = H³, so X3 = R² - V.
        (h, numerator.square().sub(&h))
    } else {
        let scaled_x = acc.x.mul(&hh);
        let mut x = numerator.square().sub(&scaled_x.double());
        if !tangent {
            x = x.sub(&h);
        }
        (scaled_x, x)
    };
    let mut y = h.mul(&acc.y);
    if step == MixedStep::DoubleAndAdd {
        // The second secant joins P to P + Q. Its denominator is D = X-V
        // and its numerator is -(RD+2YH³). A zero D gives projective Z = 0.
        x = x.sub(&scaled_x);
        numerator = numerator.mul(&x).add(&y.double());
        z = z.mul(&x);
        h = x.square();
        x = h.mul(&x);
        scaled_x = h.mul(&scaled_x);
        h = numerator.square().sub(&x).sub(&scaled_x.double());
        y = numerator.mul(&h.sub(&scaled_x)).sub(&x.mul(&y));
        JacobianPoint { x: h, y, z }
    } else {
        y = numerator.mul(&scaled_x.sub(&x)).sub(&y);
        JacobianPoint { x, y, z }
    }
}

// RFC 7091 compares the affine x modulo q. With p < 2q, its only
// possible representatives in [0,p) are r and r+q. Test X = x Z²
// directly in the prime field to avoid an inversion and computing y.
fn matches_signature_x<const LIMBS: usize>(
    curve: &CurveParameters<LIMBS>,
    sum: &JacobianPoint<LIMBS>,
    r: &Uint<LIMBS>,
) -> bool {
    let p = curve.field_params().modulus().as_ref();
    if bool::from(sum.is_infinity()) || r >= p {
        return false;
    }
    let zz = sum.z.square();
    let matches = |x| {
        let x = FieldElement::from_canonical(x, curve.field_params());
        bool::from(sum.x.ct_eq(&x.mul(&zz)))
    };
    if matches(*r) {
        return true;
    }
    // Saturation maps an overflowing lift to MAX, which fails the strict bound.
    let lifted = r.saturating_add(curve.subgroup_order().as_ref());
    lifted < *p && matches(lifted)
}

// The second factor is a Montgomery residue. REDC returns the product as an
// ordinary scalar. With scaled < q and a < R the full product is below qR.
#[inline(never)]
fn subgroup_product<const LIMBS: usize>(
    a: &Uint<LIMBS>,
    scaled: &Uint<LIMBS>,
    order: &Odd<Uint<LIMBS>>,
    neg_inv: Limb,
) -> Uint<LIMBS> {
    let wide = if LIMBS == U512::LIMBS {
        let (low, high) = super::wide_product_512(&a.resize(), &scaled.resize());
        (low.resize(), high.resize())
    } else {
        a.widening_mul(scaled)
    };
    super::field::reduce_montgomery(wide, order.as_ref(), neg_inv)
}

#[inline(never)]
fn subgroup_inverse(value: &U512, order: &Odd<U512>) -> Result<U512, Error> {
    value
        .invert_odd_mod_vartime(order)
        .into_option()
        .ok_or(Error::BadSignature)
}

#[inline(never)]
fn verification_scalars<const LIMBS: usize>(
    curve: &CurveParameters<LIMBS>,
    message: &[u8],
    r: &Uint<LIMBS>,
    s: &Uint<LIMBS>,
) -> Result<(Uint<LIMBS>, Uint<LIMBS>), Error> {
    let order = curve.subgroup_order();
    let digest = message_scalar(order.as_ref(), message);
    // R is 2^256 or 2^512. REDC(e) = e/R mod q, so inverting it once
    // supplies R/e for both scalar products without a stored R² mod q.
    let neg_inv = super::field::montgomery_neg_inv(&order);
    let scaled_digest =
        super::field::reduce_montgomery((digest, Uint::ZERO), order.as_ref(), neg_inv);
    let inverse = subgroup_inverse(&scaled_digest.resize(), &order.resize())?.resize();
    let z1 = subgroup_product(s, &inverse, &order, neg_inv);
    let z2 = subgroup_product(&order.as_ref().wrapping_sub(r), &inverse, &order, neg_inv);
    Ok((z1, z2))
}

// Keep the reconstructed order off the point multiplication stack.
#[inline(never)]
fn valid_signature_scalars<const LIMBS: usize>(
    curve: &CurveParameters<LIMBS>,
    r: &Uint<LIMBS>,
    s: &Uint<LIMBS>,
) -> bool {
    let order = curve.subgroup_order();
    let q = order.as_ref();
    r != &Uint::ZERO && r < q && s != &Uint::ZERO && s < q
}

// Keep each fixed-width verification frame separate from the algorithm dispatch.
#[inline(never)]
fn verify<const LIMBS: usize>(
    curve: &CurveParameters<LIMBS>,
    message: &[u8],
    signature: &[u8],
    public: &[u8],
) -> Result<(), Error> {
    if signature.len() != Uint::<LIMBS>::BYTES * 2 {
        return Err(Error::BadSignature);
    }
    let (r_bytes, s_bytes) = signature.split_at(Uint::<LIMBS>::BYTES);
    let r = Uint::<LIMBS>::from_le_slice(r_bytes);
    let s = Uint::<LIMBS>::from_le_slice(s_bytes);
    if !valid_signature_scalars(curve, &r, &s) {
        return Err(Error::BadSignature);
    }
    let point = parse_point(curve, public).map_err(|_| Error::BadSignature)?;
    let (z1, z2) = verification_scalars(curve, message, &r, &s)?;
    let sum = mul_add(curve, &z1, &z2, &point);
    if matches_signature_x(curve, &sum, &r) {
        Ok(())
    } else {
        Err(Error::BadSignature)
    }
}

pub(in crate::signature::gost) fn verify_bytes(
    algorithm: Algorithm,
    message: &[u8],
    signature: &[u8],
    public: &[u8],
) -> Result<(), Error> {
    match curve_for_algorithm(algorithm).ok_or_else(|| {
        Error::KeyGen(
            KeyRejection {
                algorithm,
                reason: KeyRejectionReason::Unsupported,
            }
            .into_parse_error()
            .to_string(),
        )
    })? {
        CurveSelection::Bits256(curve) => verify(curve, message, signature, public),
        CurveSelection::Bits512(curve) => verify(curve, message, signature, public),
    }
}

#[cfg(test)]
#[path = "verification/tests.rs"]
mod tests;
