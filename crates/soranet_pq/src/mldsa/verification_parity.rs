//! Differential verification against the previous RustCrypto implementation and NIST inputs.

use ml_dsa::{
    EncodedVerifyingKey, MlDsa44, MlDsa65, MlDsa87, MlDsaParams, Signature, VerifyingKey,
};
use norito::json::Value;

use super::{
    MlDsaPreparedVerifyingKey, MlDsaSuite,
    mldsa_primitives::{PolyVec, unpack_z, vec_chknorm, z_packed_bytes},
    verify_mldsa,
};
use crate::acvp_tests::{bytes, cases, groups, text};

fn compare<P: MlDsaParams>(
    suite: MlDsaSuite,
    key: &[u8],
    context: &[u8],
    message: &[u8],
    signature: &[u8],
    expected: bool,
) {
    let public = EncodedVerifyingKey::<P>::try_from(key).unwrap();
    let reference = Signature::<P>::try_from(signature).is_ok_and(|sig| {
        VerifyingKey::<P>::decode(&public).verify_with_context(message, context, &sig)
    });
    assert_eq!(reference, expected, "RustCrypto verdict for {suite:?}");
    assert_eq!(
        verify_mldsa(suite, key, context, message, signature).is_ok(),
        reference,
        "one-shot verdict for {suite:?}",
    );
    let prepared = MlDsaPreparedVerifyingKey::new(suite, key).unwrap();
    assert_eq!(
        prepared.verify(context, message, signature).is_ok(),
        reference,
        "prepared verdict for {suite:?}"
    );
}

fn check_group<P: MlDsaParams>(
    suite: MlDsaSuite,
    group: &Value,
    gamma1: i32,
    beta: i32,
    k: usize,
    omega: usize,
    commitment: usize,
) {
    let case = &cases(group)[0];
    let key = bytes(case, "pk");
    let signature = bytes(case, "signature");
    let message = bytes(case, "message");
    let context = bytes(case, "context");
    compare::<P>(suite, &key, &context, &message, &signature, true);
    let mut other_message = message.clone();
    other_message.push(0x5c);
    compare::<P>(suite, &key, &context, &other_message, &signature, false);
    let other_context = if context.is_empty() { &[1][..] } else { &[] };
    compare::<P>(suite, &key, other_context, &message, &signature, false);
    for offset in [0, 32] {
        let mut changed = key.clone();
        changed[offset] ^= 1; // Matrix seed or packed t1.
        compare::<P>(suite, &changed, &context, &message, &signature, false);
    }
    let mut changed = signature.clone();
    changed[0] ^= 1;
    compare::<P>(suite, &key, &context, &message, &changed, false);

    let mut changed = signature.clone();
    let hint_start = changed.len() - k - omega;
    let (indices, ends) = changed[hint_start..].split_at_mut(omega);
    indices.fill(0);
    indices[0] = 17;
    ends.fill(1); // Exactly one hint in the first row.
    assert_ne!(changed, signature);
    assert!(Signature::<P>::try_from(changed.as_slice()).is_ok());
    compare::<P>(suite, &key, &context, &message, &changed, false);

    let bound = gamma1 - beta;
    let mask = u32::try_from(2 * gamma1 - 1).unwrap();
    for coefficient in [bound - 1, bound, bound + 1, 1 - bound, -bound, -bound - 1] {
        let mut changed = signature.clone();
        // The first response coefficient occupies the low 18 or 20 bits.
        let packed = &mut changed[commitment..commitment + 3];
        let original = u32::from_le_bytes([packed[0], packed[1], packed[2], 0]);
        let encoded = (original & !mask) | u32::try_from(gamma1 - coefficient).unwrap();
        packed.copy_from_slice(&encoded.to_le_bytes()[..3]);
        let allowed = coefficient.abs() < bound;
        let first_poly = PolyVec {
            polys: [unpack_z(
                &changed[commitment..commitment + z_packed_bytes(gamma1)],
                gamma1,
            )],
        };
        assert_eq!(first_poly.polys[0].coeffs[0], coefficient);
        assert_eq!(!vec_chknorm(&first_poly, bound), allowed);
        assert_eq!(
            Signature::<P>::try_from(changed.as_slice()).is_ok(),
            allowed
        );
        compare::<P>(
            suite,
            &key,
            &context,
            &message,
            &changed,
            changed == signature,
        );
    }
}

#[test]
fn streamed_and_prepared_verification_match_rustcrypto_across_suites() {
    for group in groups("ML-DSA-sigGen-FIPS204-tr1") {
        match text(group, "parameterSet") {
            "ML-DSA-44" => {
                check_group::<MlDsa44>(MlDsaSuite::MlDsa44, group, 1 << 17, 78, 4, 80, 32)
            }
            "ML-DSA-65" => {
                check_group::<MlDsa65>(MlDsaSuite::MlDsa65, group, 1 << 19, 196, 6, 55, 48)
            }
            "ML-DSA-87" => {
                check_group::<MlDsa87>(MlDsaSuite::MlDsa87, group, 1 << 19, 120, 8, 75, 64)
            }
            other => panic!("unexpected ACVP parameter set {other}"),
        }
    }
}
