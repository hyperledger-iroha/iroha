//! Canonical envelope, scalar, and facade controls for borrowed GOST verification.

use super::*;
use crate::signature::gost;
use crate::{KeyPair, PublicKey, PublicKeyCompact, PublicKeyMaterial, Signature};
use num_bigint::BigUint;
use num_traits::{One, Zero};

const ALGORITHMS: [Algorithm; 5] = [
    Algorithm::Gost3410_2012_256ParamSetA,
    Algorithm::Gost3410_2012_256ParamSetB,
    Algorithm::Gost3410_2012_256ParamSetC,
    Algorithm::Gost3410_2012_512ParamSetA,
    Algorithm::Gost3410_2012_512ParamSetB,
];

#[test]
fn signed_mixed_add_handles_nonunit_z_and_both_signs() {
    fn check<const LIMBS: usize>(curve: &CurveParameters<LIMBS>) {
        let g = &curve.affine_generator();
        let z = FieldElement::from_uint(Uint::from_u8(17), curve.field_params());
        let zz = z.square();
        let scaled = JacobianPoint {
            x: g.x.mul(&zz),
            y: g.y.mul(&zz.mul(&z)),
            z,
        };
        for addend in [Addend::Public(g), Addend::Generator(curve)] {
            let positive = add_signed_affine(&scaled, addend, false)
                .as_affine()
                .unwrap();
            let expected = curve.generator().double().as_affine().unwrap();
            assert_eq!(positive.x.as_uint(), expected.x.as_uint());
            assert_eq!(positive.y.as_uint(), expected.y.as_uint());
            assert!(bool::from(
                add_signed_affine(&scaled, addend, true).is_infinity()
            ));
            let infinity = JacobianPoint::infinity(curve.field_params());
            let negative = add_signed_affine(&infinity, addend, true)
                .as_affine()
                .unwrap();
            assert_eq!(negative.x.as_uint(), g.x.as_uint());
            assert_eq!(negative.y.as_uint(), g.y.negate().as_uint());
        }
    }
    for algorithm in ALGORITHMS {
        match curve_for_algorithm(algorithm).unwrap() {
            CurveSelection::Bits256(curve) => check(curve),
            CurveSelection::Bits512(curve) => check(curve),
        }
    }
}

#[test]
fn merged_step_matches_separate_group_operations() {
    fn check<const LIMBS: usize>(curve: &CurveParameters<LIMBS>) {
        let g = curve.affine_generator();
        let two_g = curve.generator().double();
        let affine_two_g = two_g.as_affine().unwrap();
        let z = FieldElement::from_uint(Uint::from_u8(17), curve.field_params());
        let zz = z.square();
        let scaled_g = JacobianPoint {
            x: g.x.mul(&zz),
            y: g.y.mul(&zz.mul(&z)),
            z,
        };
        let infinity = JacobianPoint::infinity(curve.field_params());
        let coordinates =
            |point: JacobianPoint<LIMBS>| point.as_affine().map(|p| (p.x.as_uint(), p.y.as_uint()));
        // Covers P = O, P = ±Q, 2P = ±Q, and a nonunit Jacobian scale.
        for p in [infinity, scaled_g, two_g] {
            for (point, q) in [
                (Addend::Generator(curve), g),
                (Addend::Public(&g), g),
                (Addend::Public(&affine_two_g), affine_two_g),
            ] {
                for negative in [false, true] {
                    let mut q = JacobianPoint::from_affine(&q, curve.field_params());
                    if negative {
                        q.y = q.y.negate();
                    }
                    let expected = p.double().add(&q, curve);
                    let actual = signed_step(&p, point, negative, MixedStep::DoubleAndAdd);
                    assert_eq!(coordinates(actual), coordinates(expected));
                }
            }
        }
    }
    for algorithm in ALGORITHMS {
        match curve_for_algorithm(algorithm).unwrap() {
            CurveSelection::Bits256(curve) => check(curve),
            CurveSelection::Bits512(curve) => check(curve),
        }
    }
}

#[test]
fn public_lincomb_handles_top_carries_and_signed_point_collisions() {
    use super::super::uint_to_biguint;
    fn check<const LIMBS: usize>(curve: &CurveParameters<LIMBS>, algorithm: Algorithm) {
        let params = gost::params_for_algorithm(algorithm).unwrap().curve();
        let generator = curve.affine_generator();
        let negative_g = AffinePoint {
            x: generator.x,
            y: generator.y.negate(),
        };
        let top = Uint::<LIMBS>::ONE.shl_vartime(Uint::<LIMBS>::BITS - 1);
        let alternating =
            Uint::<LIMBS>::from_be_slice(&[0xaa; U512::BYTES][..Uint::<LIMBS>::BYTES]);
        for (k, l) in [
            (Uint::<LIMBS>::ZERO, Uint::<LIMBS>::ZERO),
            (Uint::<LIMBS>::ONE, Uint::<LIMBS>::ONE),
            (Uint::<LIMBS>::ONE, Uint::<LIMBS>::from_u8(3)),
            (Uint::<LIMBS>::MAX, Uint::<LIMBS>::ZERO),
            (Uint::<LIMBS>::ZERO, Uint::<LIMBS>::MAX),
            (Uint::<LIMBS>::MAX, Uint::<LIMBS>::MAX),
            (top, alternating),
            (alternating, Uint::<LIMBS>::MAX),
        ] {
            let big_k = uint_to_biguint(&k);
            let big_l = uint_to_biguint(&l);
            for (point, combined) in [
                (&generator, (&big_k + &big_l) % &params.q),
                (
                    &negative_g,
                    (&big_k + &params.q - (&big_l % &params.q)) % &params.q,
                ),
            ] {
                let actual = mul_add(curve, &k, &l, point).as_affine().map(|p| {
                    (
                        uint_to_biguint(&p.x.as_uint()),
                        uint_to_biguint(&p.y.as_uint()),
                    )
                });
                let expected = gost::compat_scalar_mul(params, &combined, &params.generator())
                    .map(|p| (p.x, p.y));
                assert_eq!(actual, expected, "{algorithm:?}, k={k:x}, l={l:x}");
            }
        }
    }
    for algorithm in ALGORITHMS {
        match curve_for_algorithm(algorithm).unwrap() {
            CurveSelection::Bits256(curve) => check(curve, algorithm),
            CurveSelection::Bits512(curve) => check(curve, algorithm),
        }
    }
}

#[test]
fn borrowed_key_boundaries_preserve_diagnostics_and_key_before_signature_order() {
    for algorithm in ALGORITHMS {
        let params = gost::params_for_algorithm(algorithm).unwrap().curve();
        let expected = params.scalar_len * 2;
        for actual in [0, 1, expected - 1, expected + 1, 65_536] {
            let bytes = vec![0; actual];
            let rejection = KeyRejection {
                algorithm,
                reason: KeyRejectionReason::Length { expected, actual },
            };
            assert_eq!(validate_public_key(algorithm, &bytes), Err(rejection));
            let exact = format!(
                "public key for {} must be {expected} bytes, got {actual}",
                params.name
            );
            assert_eq!(rejection.into_parse_error().to_string(), exact);
            let malformed = PublicKey(PublicKeyCompact::new(algorithm, &bytes));
            let signature = Signature::from_bytes(&[]);
            for result in [
                signature.verify(&malformed, b""),
                crate::verify_signature_for_admission(&signature, &malformed, b""),
            ] {
                let error = result.unwrap_err();
                assert!(matches!(error, Error::Parse(ref error) if error.to_string() == exact));
            }
        }
        let zero = vec![0; expected];
        let error = KeyRejection {
            algorithm,
            reason: KeyRejectionReason::AllZero,
        };
        assert_eq!(validate_public_key(algorithm, &zero), Err(error));
        assert_eq!(
            error.into_parse_error().to_string(),
            format!("public key for {} must not be all zero", params.name)
        );
        let mut generator = gost::point_to_le_bytes(&params.generator(), params.scalar_len);
        validate_public_key(algorithm, &generator).unwrap();
        for coordinate in [0, params.scalar_len] {
            for value in [
                &params.p,
                &((BigUint::one() << (params.scalar_len * 8)) - BigUint::one()),
            ] {
                let invalid = gost::scalar_to_le_bytes(value, params.scalar_len);
                let original = generator[coordinate..coordinate + params.scalar_len].to_vec();
                generator[coordinate..coordinate + params.scalar_len].copy_from_slice(&invalid);
                let error = KeyRejection {
                    algorithm,
                    reason: KeyRejectionReason::NotOnCurve,
                };
                assert_eq!(validate_public_key(algorithm, &generator), Err(error));
                assert_eq!(
                    error.into_parse_error().to_string(),
                    format!("public key is not on the curve for {}", params.name)
                );
                generator[coordinate..coordinate + params.scalar_len].copy_from_slice(&original);
            }
        }
    }
    assert_eq!(
        validate_public_key(Algorithm::Ed25519, &[]),
        Err(KeyRejection {
            algorithm: Algorithm::Ed25519,
            reason: KeyRejectionReason::Unsupported
        })
    );
    assert_eq!(
        KeyRejection {
            algorithm: Algorithm::Ed25519,
            reason: KeyRejectionReason::Unsupported
        }
        .into_parse_error()
        .to_string(),
        "algorithm Ed25519 is not a supported GOST parameter set"
    );
}

fn compare_scalar<const LIMBS: usize>(curve: &CurveParameters<LIMBS>, params: &gost::CurveParams) {
    for message in [
        &b""[..],
        &b"borrowed scalar relation"[..],
        &[0xa5; 63],
        &[0x5a; 64],
        &[0xc3; 65],
    ] {
        let actual = super::super::uint_to_biguint(&message_scalar(
            curve.subgroup_order().as_ref(),
            message,
        ));
        assert_eq!(
            actual,
            gost::hash_to_scalar(params, message),
            "{} digest byte order",
            params.name
        );
        let inverse = gost::mod_inv(&actual, &params.q).unwrap();
        for (r, s) in [
            (BigUint::one(), &params.q - 1u8),
            (&params.q - 1u8, &params.q - 2u8),
        ] {
            let (z1, z2) = verification_scalars(
                curve,
                message,
                &super::super::biguint_to_uint(&r).unwrap(),
                &super::super::biguint_to_uint(&s).unwrap(),
            )
            .unwrap();
            assert_eq!(super::super::uint_to_biguint(&z1), s * &inverse % &params.q);
            assert_eq!(
                super::super::uint_to_biguint(&z2),
                (&params.q - r) * &inverse % &params.q
            );
        }
    }
    for value in [
        BigUint::zero(),
        BigUint::one(),
        &params.q - BigUint::one(),
        params.q.clone(),
        &params.q + BigUint::one(),
        (BigUint::one() << Uint::<LIMBS>::BITS) - BigUint::one(),
    ] {
        let fixed = super::super::biguint_to_uint(&value).unwrap();
        let actual = reduce_digest(curve.subgroup_order().as_ref(), &fixed);
        let mut expected = &value % &params.q;
        if expected.is_zero() {
            expected = BigUint::one();
        }
        assert_eq!(super::super::uint_to_biguint(&actual), expected);
        let inverse = actual
            .invert_odd_mod_vartime(&curve.subgroup_order())
            .unwrap();
        assert_eq!(
            super::super::uint_to_biguint(&inverse),
            gost::mod_inv(&expected, &params.q).unwrap()
        );
    }
}

#[test]
fn shared_subgroup_arithmetic_handles_zero_and_full_width_operands() {
    fn check<const N: usize>(order: Odd<Uint<N>>) {
        let q = super::super::uint_to_biguint(order.as_ref());
        let neg_inv = super::super::field::montgomery_neg_inv(&order);
        assert!(subgroup_inverse(&U512::ZERO, &order.resize()).is_err());
        for a in [
            Uint::ZERO,
            Uint::ONE,
            order.as_ref().wrapping_sub(&Uint::ONE),
            Uint::MAX,
        ] {
            let lhs = super::super::uint_to_biguint(&a);
            for b in [Uint::ZERO, Uint::ONE, *order.as_ref(), Uint::MAX] {
                let rhs = super::super::uint_to_biguint(&b);
                let scaled =
                    super::super::biguint_to_uint(&((&rhs << Uint::<N>::BITS) % &q)).unwrap();
                assert_eq!(
                    super::super::uint_to_biguint(&subgroup_product(&a, &scaled, &order, neg_inv)),
                    &lhs * &rhs % &q
                );
            }
        }
    }
    for algorithm in ALGORITHMS {
        match curve_for_algorithm(algorithm).unwrap() {
            CurveSelection::Bits256(curve) => {
                let order = curve.subgroup_order();
                check(order);
                check::<{ U512::LIMBS }>(order.resize());
            }
            CurveSelection::Bits512(curve) => check(curve.subgroup_order()),
        }
    }
}

#[test]
fn digest_order_zero_reduction_and_inverse_match_existing_independent_arithmetic() {
    for algorithm in ALGORITHMS {
        let params = gost::params_for_algorithm(algorithm).unwrap().curve();
        match curve_for_algorithm(algorithm).unwrap() {
            CurveSelection::Bits256(curve) => compare_scalar(curve, params),
            CurveSelection::Bits512(curve) => compare_scalar(curve, params),
        }
    }
}

#[test]
fn signature_ranges_messages_and_every_signature_byte_are_bound_for_all_sets() {
    for algorithm in ALGORITHMS {
        let params = gost::params_for_algorithm(algorithm).unwrap().curve();
        let (public, private) =
            gost::generate_seeded_keypair(algorithm, b"fixed GOST verification controls").unwrap();
        let message = b"all five canonical GOST relations";
        let mut nonce = gost::StreebogNonceGenerator::new();
        let signature = gost::sign_impl(params, message, &private, &mut nonce, None).unwrap();
        verify_bytes(algorithm, message, &signature, public.as_bytes()).unwrap();
        gost::verify(algorithm, message, &signature, &public).unwrap();
        for length in [0, 1, signature.len() - 1] {
            assert!(matches!(
                verify_bytes(algorithm, message, &signature[..length], public.as_bytes()),
                Err(Error::BadSignature)
            ));
        }
        let mut oversized = signature.clone();
        oversized.push(0);
        assert!(matches!(
            verify_bytes(algorithm, message, &oversized, public.as_bytes()),
            Err(Error::BadSignature)
        ));
        for offset in [0, params.scalar_len] {
            for scalar in [
                BigUint::zero(),
                params.q.clone(),
                (BigUint::one() << (params.scalar_len * 8)) - BigUint::one(),
            ] {
                let mut invalid = signature.clone();
                invalid[offset..offset + params.scalar_len]
                    .copy_from_slice(&gost::scalar_to_le_bytes(&scalar, params.scalar_len));
                assert!(matches!(
                    verify_bytes(algorithm, message, &invalid, public.as_bytes()),
                    Err(Error::BadSignature)
                ));
            }
        }
        for index in 0..signature.len() {
            let mut invalid = signature.clone();
            invalid[index] ^= 1;
            assert!(
                verify_bytes(algorithm, message, &invalid, public.as_bytes()).is_err(),
                "{algorithm:?} signature byte {index}"
            );
        }
        for index in 0..message.len() {
            let mut invalid = message.to_vec();
            invalid[index] ^= 1;
            assert!(
                verify_bytes(algorithm, &invalid, &signature, public.as_bytes()).is_err(),
                "{algorithm:?} message byte {index}"
            );
        }
        for index in 0..public.as_bytes().len() {
            let mut invalid = public.as_bytes().to_vec();
            invalid[index] ^= 1;
            assert!(
                verify_bytes(algorithm, message, &signature, &invalid).is_err(),
                "{algorithm:?} public byte {index}"
            );
        }
        for other in ALGORITHMS {
            if other != algorithm {
                assert!(
                    verify_bytes(other, message, &signature, public.as_bytes()).is_err(),
                    "cross-parameter {algorithm:?}/{other:?}"
                );
            }
        }
    }
}

#[test]
fn compact_gost_material_borrows_original_bytes_and_never_enters_decoded_cache() {
    for algorithm in ALGORITHMS {
        let pair = KeyPair::from_seed(vec![0x4a; 32], algorithm);
        let key = pair.public_key();
        let (_, bytes) = key.try_to_bytes().unwrap();
        let material = crate::parse_public_key_material(algorithm, bytes).unwrap();
        let PublicKeyMaterial::Gost {
            algorithm: parsed,
            bytes: borrowed,
        } = material
        else {
            panic!("GOST must remain borrowed");
        };
        assert_eq!(parsed, algorithm);
        assert!(core::ptr::eq(bytes.as_ptr(), borrowed.as_ptr()));
        crate::signature::PUBLIC_KEY_FULL_CACHE.with(|cache| cache.borrow_mut().clear());
        for _ in 0..3 {
            let material = crate::signature::public_key_material_cached(key).unwrap();
            let PublicKeyMaterial::Gost {
                algorithm: parsed,
                bytes: borrowed,
            } = material
            else {
                panic!("GOST must remain borrowed");
            };
            assert_eq!(parsed, algorithm);
            assert!(core::ptr::eq(bytes.as_ptr(), borrowed.as_ptr()));
            assert!(matches!(
                Signature::from_bytes(&[]).verify(key, b""),
                Err(Error::BadSignature)
            ));
            assert_eq!(
                crate::signature::PUBLIC_KEY_FULL_CACHE.with(|cache| cache.borrow().len()),
                0
            );
        }
        let compact = PublicKeyMaterial::Gost { algorithm, bytes }.into_public_key();
        assert_eq!(&compact, key);
    }
}

#[test]
fn malformed_gost_key_precedes_keypair_algorithm_mismatch() {
    let pair = KeyPair::from_seed(vec![0x51; 32], Algorithm::Ed25519);
    for algorithm in ALGORITHMS {
        let malformed = PublicKey(PublicKeyCompact::new(algorithm, &[]));
        let error = KeyPair::new(malformed, pair.private_key().clone()).unwrap_err();
        assert!(matches!(error, Error::Parse(_)));
        let other = KeyPair::from_seed(vec![0x41; 32], algorithm);
        let error =
            KeyPair::new(other.public_key().clone(), pair.private_key().clone()).unwrap_err();
        assert!(matches!(error, Error::KeyGen(ref text) if text == "Mismatch of key algorithms"));
    }
}

fn check_infinite_sum<const LIMBS: usize>(
    curve: &CurveParameters<LIMBS>,
    algorithm: Algorithm,
    params: &gost::CurveParams,
) {
    use crate::{Hash, HashOf, SignatureOf, verify_signature_for_admission};
    let hash = HashOf::<()>::from_untyped_unchecked(Hash::prehashed([0x61; 32]));
    let public = gost::point_to_le_bytes(&params.generator(), params.scalar_len);
    let point = parse_point(curve, &public).unwrap();
    // Q=G and r=s=1 are individually canonical nonzero scalars. The verifier's
    // actual joint relation must still reject (1/e)G + (-1/e)Q = infinity.
    let (z1, z2) = verification_scalars(curve, hash.as_ref(), &Uint::ONE, &Uint::ONE).unwrap();
    assert_ne!(z1, Uint::ZERO);
    assert_ne!(z2, Uint::ZERO);
    assert!(z1 < *curve.subgroup_order().as_ref());
    assert!(z2 < *curve.subgroup_order().as_ref());
    assert!(bool::from(mul_add(curve, &z1, &z2, &point).is_infinity()));
    let mut signature = vec![0; params.scalar_len * 2];
    signature[0] = 1;
    signature[params.scalar_len] = 1;
    let key = PublicKey::from_bytes(algorithm, &public).unwrap();
    let owned = gost::parse_public_key(algorithm, &public).unwrap();
    let proof = Signature::from_bytes(&signature);
    let typed = SignatureOf::<()>::from_signature(proof.clone());
    for result in [
        verify_bytes(algorithm, hash.as_ref(), &signature, &public),
        gost::verify(algorithm, hash.as_ref(), &signature, &owned),
        proof.verify(&key, hash.as_ref()),
        typed.verify_hash(&key, hash),
        verify_signature_for_admission(&proof, &key, hash.as_ref()),
    ] {
        assert!(matches!(result, Err(Error::BadSignature)));
    }
}

#[test]
fn infinite_joint_relation_is_rejected_by_all_public_paths_for_every_parameter_set() {
    for algorithm in ALGORITHMS {
        let params = gost::params_for_algorithm(algorithm).unwrap().curve();
        match curve_for_algorithm(algorithm).unwrap() {
            CurveSelection::Bits256(curve) => check_infinite_sum(curve, algorithm, params),
            CurveSelection::Bits512(curve) => check_infinite_sum(curve, algorithm, params),
        }
    }
}

#[test]
fn fixed_native_widths_cover_full_field_and_scalar_boundaries_without_narrowing() {
    fn check<const LIMBS: usize>(curve: &CurveParameters<LIMBS>, params: &gost::CurveParams) {
        assert_eq!(Uint::<LIMBS>::BYTES, params.scalar_len);
        assert_eq!(core::mem::size_of::<Uint<LIMBS>>(), params.scalar_len);
        let modulus = curve.field_params().modulus().as_ref();
        for value in [
            BigUint::zero(),
            BigUint::one(),
            &params.p - BigUint::one(),
            params.p.clone(),
            &params.q - BigUint::one(),
            params.q.clone(),
            (BigUint::one() << (params.scalar_len * 8)) - BigUint::one(),
        ] {
            let encoded = gost::scalar_to_le_bytes(&value, params.scalar_len);
            let fixed = Uint::<LIMBS>::from_le_slice(&encoded);
            assert_eq!(super::super::uint_to_biguint(&fixed), value);
            assert_eq!(fixed < *modulus, value < params.p);
            assert_eq!(fixed < *curve.subgroup_order().as_ref(), value < params.q);
            let in_range = !value.is_zero() && value < params.q;
            assert_eq!(valid_signature_scalars(curve, &fixed, &Uint::ONE), in_range);
            assert_eq!(valid_signature_scalars(curve, &Uint::ONE, &fixed), in_range);
            assert_eq!(
                super::super::uint_to_biguint(
                    &FieldElement::from_uint(fixed, curve.field_params()).as_uint()
                ),
                &value % &params.p
            );
            let expected_scalar = (&value % &params.q).max(BigUint::one());
            assert_eq!(
                super::super::uint_to_biguint(&reduce_digest(
                    curve.subgroup_order().as_ref(),
                    &fixed
                )),
                expected_scalar
            );
        }
    }
    for algorithm in ALGORITHMS {
        let params = gost::params_for_algorithm(algorithm).unwrap().curve();
        match curve_for_algorithm(algorithm).unwrap() {
            CurveSelection::Bits256(curve) => check(curve, params),
            CurveSelection::Bits512(curve) => check(curve, params),
        }
    }
}

#[test]
fn projective_x_matches_integer_reduction_at_field_boundaries() {
    fn check<const LIMBS: usize>(curve: &CurveParameters<LIMBS>, params: &gost::CurveParams) {
        let p = &params.p;
        let q = &params.q;
        let mut rs = vec![BigUint::one(), q - 1u8];
        if p < q {
            rs.extend([p - 1u8, p.clone(), p + 1u8]);
        } else {
            // Cross the exact upper bound for the second lift.
            rs.extend([p - q - 1u8, p - q, p - q + 1u8]);
        }
        let radix = BigUint::one() << (params.scalar_len * 8);
        let z = FieldElement::from_uint(Uint::from_u64(17), curve.field_params());
        for r in rs {
            let r_fixed = super::super::biguint_to_uint(&r).unwrap();
            let lift = &r + q;
            for x in [&r % p, &lift % p, (&lift % &radix) % p, p - 1u8] {
                let scaled_x = (&x * 17u32 * 17u32) % p;
                let point = JacobianPoint {
                    x: FieldElement::from_uint(
                        super::super::biguint_to_uint(&scaled_x).unwrap(),
                        curve.field_params(),
                    ),
                    y: FieldElement::one(curve.field_params()),
                    z,
                };
                assert_eq!(
                    matches_signature_x(curve, &point, &r_fixed),
                    &x % q == r,
                    "{}",
                    params.name
                );
            }
            assert!(!matches_signature_x(
                curve,
                &JacobianPoint::infinity(curve.field_params()),
                &r_fixed
            ));
        }
    }
    for algorithm in ALGORITHMS {
        let params = gost::params_for_algorithm(algorithm).unwrap().curve();
        match curve_for_algorithm(algorithm).unwrap() {
            CurveSelection::Bits256(curve) => check(curve, params),
            CurveSelection::Bits512(curve) => check(curve, params),
        }
    }
}

#[test]
fn verifies_signatures_whose_affine_x_is_r_plus_q() {
    let message = b"GOST upper affine x lift";
    // For the three sets with q < p, these small r give a valid x = q+r.
    for (algorithm, r) in [
        (Algorithm::Gost3410_2012_256ParamSetA, 4u8),
        (Algorithm::Gost3410_2012_256ParamSetC, 3u8),
        (Algorithm::Gost3410_2012_512ParamSetA, 3u8),
    ] {
        let params = gost::params_for_algorithm(algorithm).unwrap().curve();
        let r = BigUint::from(r);
        let x = &params.q + &r;
        assert!(x < params.p);
        // All three field primes are 3 mod 4, so a square root is v^((p+1)/4).
        let rhs = (x.pow(3) + &params.a * &x + &params.b) % &params.p;
        let y = rhs.modpow(&((&params.p + BigUint::one()) >> 2u8), &params.p);
        let target = gost::AffinePoint::new(x, y);
        assert!(gost::is_on_curve(params, &target));

        // Use the independent affine oracle to set Q = G - (e/r)P. Then the
        // verification relation for (r,s) = (r,r) produces exactly P.
        let e = gost::hash_to_scalar(params, message);
        let coefficient = &params.q - e * gost::mod_inv(&r, &params.q).unwrap() % &params.q;
        let offset = gost::compat_scalar_mul(params, &coefficient, &target).unwrap();
        let public = gost::compat_point_add(params, &params.generator(), &offset).unwrap();
        let public = PublicKey::from_bytes(
            algorithm,
            &gost::point_to_le_bytes(&public, params.scalar_len),
        )
        .unwrap();
        let scalar = gost::scalar_to_le_bytes(&r, params.scalar_len);
        let signature = Signature::from_bytes(&scalar.repeat(2));
        signature.verify(&public, message).unwrap();
    }
}
