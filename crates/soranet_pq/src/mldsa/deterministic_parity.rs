//! The FIPS 204 deterministic signing variant against the RustCrypto implementation.
//!
//! The repository's ACVP corpus has no deterministic signature-generation groups, so the
//! independent check is RustCrypto `ml-dsa`, whose `sign_deterministic` implements the same
//! optional variant of FIPS 204 Algorithm 2.

use ml_dsa::{ExpandedSigningKey, MlDsa44, MlDsa65, MlDsa87, MlDsaParams, Seed};

use super::{
    ML_DSA_CONTEXT_MAX_LEN, MlDsaError, MlDsaSuite, generate_mldsa_keypair_from_fips_seed,
    sign_mldsa_deterministic, sign_mldsa_from_os, verify_mldsa,
};

fn fips_seed(first: u8) -> [u8; 32] {
    core::array::from_fn(|index| first.wrapping_add(u8::try_from(index).expect("32 bytes")))
}

/// RustCrypto's public key and deterministic signature for a FIPS 204 seed.
fn reference<P: MlDsaParams>(
    seed: &[u8; 32],
    context: &[u8],
    message: &[u8],
) -> (Vec<u8>, Vec<u8>) {
    let key = ExpandedSigningKey::<P>::from_seed(&Seed::from(*seed));
    let public = key.verifying_key().encode().as_slice().to_vec();
    let signature = key
        .sign_deterministic(message, context)
        .expect("context within 255 bytes")
        .encode()
        .as_slice()
        .to_vec();
    (public, signature)
}

fn reference_for(
    suite: MlDsaSuite,
    seed: &[u8; 32],
    context: &[u8],
    message: &[u8],
) -> (Vec<u8>, Vec<u8>) {
    match suite {
        MlDsaSuite::MlDsa44 => reference::<MlDsa44>(seed, context, message),
        MlDsaSuite::MlDsa65 => reference::<MlDsa65>(seed, context, message),
        MlDsaSuite::MlDsa87 => reference::<MlDsa87>(seed, context, message),
    }
}

const SUITES: [MlDsaSuite; 3] = [
    MlDsaSuite::MlDsa44,
    MlDsaSuite::MlDsa65,
    MlDsaSuite::MlDsa87,
];

#[test]
fn deterministic_signatures_match_rustcrypto() {
    let long_context = [0x5a_u8; ML_DSA_CONTEXT_MAX_LEN];
    let preimage = [0xa5_u8; 219];
    let cases: [(&[u8], &[u8]); 5] = [
        (b"", b""),
        (b"", b"message"),
        (b"sumeragi/consensus", &preimage),
        (b"sumeragi/consensus", &preimage[..101]),
        (&long_context, b"message"),
    ];
    for suite in SUITES {
        for (index, (context, message)) in cases.iter().enumerate() {
            let seed = fips_seed(u8::try_from(index).expect("few cases") + 1);
            let keypair = generate_mldsa_keypair_from_fips_seed(suite, &seed).expect("keypair");
            let (public, expected) = reference_for(suite, &seed, context, message);
            assert_eq!(
                keypair.public_key(),
                public.as_slice(),
                "{suite:?} public key"
            );
            let signature = sign_mldsa_deterministic(suite, keypair.secret_key(), context, message)
                .expect("sign");
            assert_eq!(
                signature.as_bytes(),
                expected.as_slice(),
                "{suite:?} case {index}"
            );
            verify_mldsa(
                suite,
                keypair.public_key(),
                context,
                message,
                signature.as_bytes(),
            )
            .expect("verify");
        }
    }
}

#[test]
fn deterministic_signatures_repeat_and_bind_context_and_message() {
    for suite in SUITES {
        let keypair = generate_mldsa_keypair_from_fips_seed(suite, &fips_seed(9)).expect("keypair");
        let sign = |context: &[u8], message: &[u8]| {
            sign_mldsa_deterministic(suite, keypair.secret_key(), context, message)
                .expect("sign")
                .as_bytes()
                .to_vec()
        };
        let first = sign(b"sumeragi/consensus", b"preimage");
        assert_eq!(first, sign(b"sumeragi/consensus", b"preimage"));
        assert_ne!(first, sign(b"sumeragi/consensus", b"preimagf"));
        assert_ne!(first, sign(b"", b"preimage"));
        assert!(
            verify_mldsa(suite, keypair.public_key(), b"", b"preimage", &first).is_err(),
            "{suite:?}: a signature under one context must not verify under another"
        );
    }
}

#[test]
fn hedged_signatures_differ_from_the_deterministic_one() {
    let suite = MlDsaSuite::MlDsa65;
    let keypair = generate_mldsa_keypair_from_fips_seed(suite, &fips_seed(17)).expect("keypair");
    let deterministic =
        sign_mldsa_deterministic(suite, keypair.secret_key(), b"ctx", b"message").expect("sign");
    let hedged = sign_mldsa_from_os(suite, keypair.secret_key(), b"ctx", b"message").expect("sign");
    assert_ne!(deterministic.as_bytes(), hedged.as_bytes());
    verify_mldsa(
        suite,
        keypair.public_key(),
        b"ctx",
        b"message",
        hedged.as_bytes(),
    )
    .expect("verify hedged");
}

#[test]
fn deterministic_signing_refuses_long_context_and_bad_keys() {
    let suite = MlDsaSuite::MlDsa65;
    let keypair = generate_mldsa_keypair_from_fips_seed(suite, &fips_seed(33)).expect("keypair");
    let long_context = [0_u8; ML_DSA_CONTEXT_MAX_LEN + 1];
    assert!(matches!(
        sign_mldsa_deterministic(suite, keypair.secret_key(), &long_context, b"message"),
        Err(MlDsaError::ContextTooLong { len }) if len == ML_DSA_CONTEXT_MAX_LEN + 1
    ));
    let short = &keypair.secret_key()[..keypair.secret_key().len() - 1];
    assert!(sign_mldsa_deterministic(suite, short, b"", b"message").is_err());
    assert!(
        sign_mldsa_deterministic(MlDsaSuite::MlDsa87, keypair.secret_key(), b"", b"message")
            .is_err(),
        "an ML-DSA-65 secret key is not an ML-DSA-87 key"
    );
}
