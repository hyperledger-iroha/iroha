//! Current/upstream relation and Rust allocation controls for the staged core.

use super::*;
use crate::{Error, KeyGenOption};
use group::Group;
use std::cell::Cell;
use w3f_bls::{EngineBLS, Message, SerializableToBytes as _};

use super::super::{
    implementation::{BlsConfiguration, BlsImpl, VerifyOkCacheAccess},
    normal::NormalConfiguration,
    small::SmallConfiguration,
};

use crate::test_allocations::OBSERVE;
pub(in crate::signature::bls) use crate::test_allocations::without_allocations;

#[test]
fn allocation_observer_detects_backing_and_retires_during_unwind() {
    let observed = std::panic::catch_unwind(|| {
        without_allocations(|| {
            std::hint::black_box(vec![0x5a_u8; 73]);
        });
    });
    assert!(observed.is_err(), "a real Vec allocation must be detected");
    assert!(!OBSERVE.with(Cell::get));
    let unwind = std::panic::catch_unwind(|| {
        without_allocations(|| panic!("unwind during the observed operation"));
    });
    assert!(unwind.is_err());
    assert!(!OBSERVE.with(Cell::get));
    without_allocations(|| ());
}

fn fixture<C: BlsConfiguration>(seed: u8, message: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let (public_key, private_key) =
        BlsImpl::<C>::try_keypair(KeyGenOption::UseSeed(vec![seed; 32])).unwrap();
    (
        public_key.to_bytes(),
        BlsImpl::<C>::try_sign(message, &private_key).unwrap(),
    )
}

fn compare<C: BlsConfiguration + VerifyOkCacheAccess>(
    orientation: Orientation,
    public_key: &[u8],
    signature: &[u8],
    message: &[u8],
) {
    // Both facades use the same relation; this checks their result/error adapters.
    // W3f/blst signatures and message-point controls below establish independent evidence.
    let typed = BlsImpl::<C>::parse_public_key(public_key)
        .map_err(Error::from)
        .and_then(|key| BlsImpl::<C>::verify(message, signature, &key));
    let borrowed = without_allocations(|| verify(orientation, public_key, signature, message));
    assert_eq!(
        borrowed.is_ok(),
        typed.is_ok(),
        "facade verification verdict"
    );
    match (typed, borrowed) {
        (Err(Error::BadSignature), Err(Rejection::Verification))
        | (Err(Error::Parse(_)), Err(Rejection::Parse(_)))
        | (Ok(()), Ok(())) => {}
        pair => panic!("deterministic rejection category changed: {pair:?}"),
    }
}

fn current_parity<C: BlsConfiguration + VerifyOkCacheAccess>(orientation: Orientation) {
    for message in [Vec::new(), vec![0x42; 32], vec![0x63; 16_384]] {
        for seed in [0x31, 0x32] {
            let (public_key, signature) = fixture::<C>(seed, &message);
            compare::<C>(orientation, &public_key, &signature, &message);
            without_allocations(|| verify(orientation, &public_key, &signature, &message))
                .expect("independently generated w3f signature verifies");
            compare::<C>(orientation, &public_key, &signature, b"changed message");
            assert!(matches!(
                without_allocations(|| verify(
                    orientation,
                    &public_key,
                    &signature,
                    b"changed message"
                )),
                Err(Rejection::Verification)
            ));
            let (wrong_key, _) = fixture::<C>(seed + 2, &message);
            compare::<C>(orientation, &wrong_key, &signature, &message);
            assert!(matches!(
                without_allocations(|| verify(orientation, &wrong_key, &signature, &message)),
                Err(Rejection::Verification)
            ));
        }
    }
}

#[test]
fn existing_normal_and_small_signatures_keep_the_exact_contextual_relation() {
    current_parity::<NormalConfiguration>(Orientation::Normal);
    current_parity::<SmallConfiguration>(Orientation::Small);
}

fn malformed_parity<C: BlsConfiguration + VerifyOkCacheAccess>(orientation: Orientation) {
    let message = [0x74; 32];
    let (public_key, signature) = fixture::<C>(0x73, &message);
    for len in 0..signature.len() {
        compare::<C>(orientation, &public_key, &signature[..len], &message);
    }
    for len in 0..public_key.len() {
        compare::<C>(orientation, &public_key[..len], &signature, &message);
    }
    for fill in [0, 0xff] {
        compare::<C>(
            orientation,
            &public_key,
            &vec![fill; signature.len()],
            &message,
        );
        compare::<C>(
            orientation,
            &vec![fill; public_key.len()],
            &signature,
            &message,
        );
    }
    let mut changed = signature.clone();
    changed.push(0);
    compare::<C>(orientation, &public_key, &changed, &message);
    let mut changed = public_key.clone();
    changed.push(0);
    compare::<C>(orientation, &changed, &signature, &message);
    // Every compressed flag combination, canonical infinity and one coordinate
    // bit per byte. No malformed fixture is accepted merely by test construction.
    for flags in 0..8 {
        let mut changed = signature.clone();
        changed[0] = (changed[0] & 0x1f) | (flags << 5);
        compare::<C>(orientation, &public_key, &changed, &message);
        let mut changed = public_key.clone();
        changed[0] = (changed[0] & 0x1f) | (flags << 5);
        compare::<C>(orientation, &changed, &signature, &message);
    }
    let mut identity = vec![0; signature.len()];
    identity[0] = 0xc0;
    compare::<C>(orientation, &public_key, &identity, &message);
    let mut identity = vec![0; public_key.len()];
    identity[0] = 0xc0;
    compare::<C>(orientation, &identity, &signature, &message);
    for offset in 0..signature.len() {
        let mut changed = signature.clone();
        changed[offset] ^= 1;
        compare::<C>(orientation, &public_key, &changed, &message);
    }
}

#[test]
fn malformed_encodings_preserve_current_rejection_categories_without_allocation() {
    malformed_parity::<NormalConfiguration>(Orientation::Normal);
    malformed_parity::<SmallConfiguration>(Orientation::Small);
}

#[test]
fn subgroup_controls_are_valid_points_and_rejected_in_both_positions() {
    // Exact existing subgroup controls from bls/tests.rs, not generated data.
    let g1_bytes = hex_literal::hex!(
        "8000000000000000000000000000000000000000000000000000000000000000\
         00000000000000000000000000000004"
    );
    let g2_bytes = hex_literal::hex!(
        "8158b0083c00046272a9b63583963fff07e147f3f9e6e24174328ad8bc2aa150\
         298f3189a9cf6ed626f461e944bbd3d117762a3b9108c4a74a151b732a6075bf\
         2199bc19c48c393d4ceb92d0a76057be02f08540770fabd60262cea73ea1906c"
    );
    let g1_point = G1Affine::from_compressed_unchecked(&g1_bytes).unwrap();
    let g2_point = G2Affine::from_compressed_unchecked(&g2_bytes).unwrap();
    assert!(bool::from(g1_point.is_on_curve()));
    assert!(bool::from(g2_point.is_on_curve()));
    assert!(!bool::from(g1_point.is_torsion_free()));
    assert!(!bool::from(g2_point.is_torsion_free()));
    let message = [0x81; 32];
    let (normal_key, normal_sig) = fixture::<NormalConfiguration>(0x81, &message);
    let (small_key, small_sig) = fixture::<SmallConfiguration>(0x82, &message);
    compare::<NormalConfiguration>(Orientation::Normal, &g1_bytes, &normal_sig, &message);
    compare::<NormalConfiguration>(Orientation::Normal, &normal_key, &g2_bytes, &message);
    compare::<SmallConfiguration>(Orientation::Small, &g2_bytes, &small_sig, &message);
    compare::<SmallConfiguration>(Orientation::Small, &small_key, &g1_bytes, &message);
    for (orientation, key, proof) in [
        (
            Orientation::Normal,
            g1_bytes.as_slice(),
            normal_sig.as_slice(),
        ),
        (
            Orientation::Normal,
            normal_key.as_slice(),
            g2_bytes.as_slice(),
        ),
        (
            Orientation::Small,
            g2_bytes.as_slice(),
            small_sig.as_slice(),
        ),
        (
            Orientation::Small,
            small_key.as_slice(),
            g1_bytes.as_slice(),
        ),
    ] {
        assert!(matches!(
            without_allocations(|| verify(orientation, key, proof, &message)),
            Err(Rejection::Parse(_))
        ));
    }
}

#[test]
fn fixed_prefixes_and_dst_match_the_current_upstream_message_points() {
    let message = [0x91; 32];
    let current = Message::new(b"for signing messages", &message);
    let normal = current.hash_to_signature_curve::<w3f_bls::ZBLS>();
    let normal = w3f_bls::ZBLS::signature_point_to_byte(&normal);
    let candidate = blstrs::G2Projective::hash_to_curve(&message, HASH_TO_FIELD_DST, NORMAL_PREFIX);
    assert_eq!(normal.as_slice(), candidate.to_compressed().as_slice());
    let small = current.hash_to_signature_curve::<w3f_bls::TinyBLS381>();
    let small = w3f_bls::TinyBLS381::signature_point_to_byte(&small);
    let candidate = blstrs::G1Projective::hash_to_curve(&message, HASH_TO_FIELD_DST, SMALL_PREFIX);
    assert_eq!(small.as_slice(), candidate.to_compressed().as_slice());
}

#[test]
fn independent_blst_signatures_verify_with_typed_and_borrowed_facades() {
    let message = [0xa1; 32];
    let normal = blst::min_pk::SecretKey::key_gen(&[0xa2; 32], &[]).unwrap();
    let signature = normal
        .sign(&message, HASH_TO_FIELD_DST, NORMAL_PREFIX)
        .to_bytes();
    compare::<NormalConfiguration>(
        Orientation::Normal,
        &normal.sk_to_pk().to_bytes(),
        &signature,
        &message,
    );
    without_allocations(|| {
        verify(
            Orientation::Normal,
            &normal.sk_to_pk().to_bytes(),
            &signature,
            &message,
        )
    })
    .expect("independent blst normal signature verifies");
    let small = blst::min_sig::SecretKey::key_gen(&[0xa3; 32], &[]).unwrap();
    let signature = small
        .sign(&message, HASH_TO_FIELD_DST, SMALL_PREFIX)
        .to_bytes();
    compare::<SmallConfiguration>(
        Orientation::Small,
        &small.sk_to_pk().to_bytes(),
        &signature,
        &message,
    );
    without_allocations(|| {
        verify(
            Orientation::Small,
            &small.sk_to_pk().to_bytes(),
            &signature,
            &message,
        )
    })
    .expect("independent blst small signature verifies");
}

/// Bytes that probe every rule of the compressed encoding for one point.
fn encoding_corpus(valid: &[u8], outside_subgroup: &[u8]) -> Vec<Vec<u8>> {
    let mut corpus = vec![valid.to_vec(), outside_subgroup.to_vec(), Vec::new()];
    for flags in 0..8_u8 {
        for source in [valid, outside_subgroup] {
            let mut changed = source.to_vec();
            changed[0] = (changed[0] & 0x1f) | (flags << 5);
            corpus.push(changed);
        }
        // The identity with every flag combination, and with one stray bit.
        let mut identity = vec![0; valid.len()];
        identity[0] = flags << 5;
        corpus.push(identity.clone());
        *identity.last_mut().unwrap() = 1;
        corpus.push(identity);
    }
    for bit in 0..valid.len() * 8 {
        let mut changed = valid.to_vec();
        changed[bit / 8] ^= 1 << (bit % 8);
        corpus.push(changed);
    }
    // The field modulus and its neighbours in every coordinate.
    let modulus = hex_literal::hex!(
        "1a0111ea397fe69a4b1ba7b6434bacd764774b84f38512bf6730d2a0f6b0f624\
         1eabfffeb153ffffb9feffffffffaaab"
    );
    for coordinate in 0..valid.len() / 48 {
        for low in [0xaa, 0xab, 0xac] {
            for sort in [0x80, 0xa0] {
                let mut changed = valid.to_vec();
                let limb = &mut changed[coordinate * 48..][..48];
                limb.copy_from_slice(&modulus);
                limb[47] = low;
                changed[0] = (changed[0] & 0x1f) | sort;
                corpus.push(changed);
            }
        }
    }
    // Small x coordinates: on and off the curve, all outside the subgroup.
    for x in 0..=64_u8 {
        for sort in [0x80, 0xa0] {
            let mut small = vec![0; valid.len()];
            small[0] = sort;
            *small.last_mut().unwrap() = x;
            corpus.push(small);
        }
    }
    for len in [1, 47, 49, 95, 97, 192] {
        let mut resized = valid.to_vec();
        resized.resize(len, 0);
        corpus.push(resized);
    }
    corpus
}

fn assert_decoders_agree<E: EngineBLS>(orientation: Orientation, key: &[u8], proof: &[u8]) {
    let g1_outside = hex_literal::hex!(
        "8000000000000000000000000000000000000000000000000000000000000000\
         00000000000000000000000000000004"
    );
    let g2_outside = hex_literal::hex!(
        "8158b0083c00046272a9b63583963fff07e147f3f9e6e24174328ad8bc2aa150\
         298f3189a9cf6ed626f461e944bbd3d117762a3b9108c4a74a151b732a6075bf\
         2199bc19c48c393d4ceb92d0a76057be02f08540770fabd60262cea73ea1906c"
    );
    let (outside_key, outside_proof): (&[u8], &[u8]) = match orientation {
        Orientation::Normal => (&g1_outside, &g2_outside),
        Orientation::Small => (&g2_outside, &g1_outside),
    };
    let core = |bytes: &[u8], wide: bool| {
        if wide {
            g2(bytes).is_some()
        } else {
            g1(bytes).is_some()
        }
    };
    let mut accepted = 0;
    for bytes in encoding_corpus(key, outside_key) {
        let typed = canonical::public_key::<E>(&bytes).map(drop);
        assert_eq!(
            core(&bytes, orientation == Orientation::Small),
            typed.is_ok(),
            "key verdict for {}",
            hex::encode(&bytes)
        );
        accepted += usize::from(typed.is_ok());
        assert_eq!(
            format!("{:?}", public_key(orientation, &bytes).map(drop)),
            format!("{typed:?}")
        );
    }
    // The valid point and its negation, each also reached by a flag or bit change.
    assert!(accepted >= 2);
    accepted = 0;
    for bytes in encoding_corpus(proof, outside_proof) {
        let typed = canonical::signature::<E>(&bytes).map(drop);
        assert_eq!(
            core(&bytes, orientation == Orientation::Normal),
            typed.is_ok(),
            "signature verdict for {}",
            hex::encode(&bytes)
        );
        accepted += usize::from(typed.is_ok());
        assert_eq!(
            format!("{:?}", signature(orientation, &bytes).map(drop)),
            format!("{typed:?}")
        );
    }
    assert!(accepted >= 2);
}

#[test]
fn fixed_core_and_typed_decoder_accept_the_same_encodings() {
    let message = [0xb1; 32];
    let (key, proof) = fixture::<NormalConfiguration>(0xb2, &message);
    assert_decoders_agree::<w3f_bls::ZBLS>(Orientation::Normal, &key, &proof);
    let (key, proof) = fixture::<SmallConfiguration>(0xb3, &message);
    assert_decoders_agree::<w3f_bls::TinyBLS381>(Orientation::Small, &key, &proof);
}

fn assert_acceptance_decodes_once<C: BlsConfiguration + VerifyOkCacheAccess>(
    orientation: Orientation,
) {
    let message = [0xc1; 32];
    let (first, first_proof) = fixture::<C>(0xc2, &message);
    let (second, second_proof) = fixture::<C>(0xc3, &message);
    let keys = [first.as_slice(), &second];
    let proofs = [first_proof.as_slice(), &second_proof];
    let before = canonical::typed_decodes_for_tests();
    BlsImpl::<C>::validate_public_key_for_decode(&first).unwrap();
    verify_facade(orientation, &first, &first_proof, &message).unwrap();
    BlsImpl::<C>::verify_encoded(&message, &first_proof, &first).unwrap();
    BlsImpl::<C>::verify_aggregate_same_message(&message, &proofs, &keys).unwrap();
    let aggregate = BlsImpl::<C>::aggregate_signatures(&proofs).unwrap();
    BlsImpl::<C>::verify_preaggregated_same_message(&message, &aggregate, &keys).unwrap();
    assert_eq!(
        canonical::typed_decodes_for_tests(),
        before,
        "accepted points must not run the typed decoder"
    );
}

#[test]
fn accepted_points_never_run_the_typed_decoder() {
    assert_acceptance_decodes_once::<NormalConfiguration>(Orientation::Normal);
    assert_acceptance_decodes_once::<SmallConfiguration>(Orientation::Small);
}

/// The aggregate relation as the typed library computes it.
fn typed_aggregate<E: EngineBLS>(
    message: &[u8],
    proofs: &[&[u8]],
    keys: &[&[u8]],
) -> (Vec<u8>, bool) {
    use core::ops::AddAssign as _;
    let mut proof = w3f_bls::Signature::<E>(Default::default());
    for bytes in proofs {
        proof
            .0
            .add_assign(&canonical::signature::<E>(bytes).unwrap().0.0);
    }
    let mut key = w3f_bls::PublicKey::<E>(Default::default());
    for bytes in keys {
        key.0
            .add_assign(&canonical::public_key::<E>(bytes).unwrap().0.0);
    }
    let verdict = proof.verify(&Message::new(b"for signing messages", message), &key);
    (proof.to_bytes(), verdict)
}

fn aggregate_parity<C: BlsConfiguration + VerifyOkCacheAccess>() {
    let message = [0xd1; 32];
    let signers: Vec<_> = (0xd2..0xd6)
        .map(|seed| fixture::<C>(seed, &message))
        .collect();
    let keys: Vec<&[u8]> = signers.iter().map(|(key, _)| key.as_slice()).collect();
    let proofs: Vec<&[u8]> = signers.iter().map(|(_, proof)| proof.as_slice()).collect();
    for (message, proofs, keys) in [
        (&message[..], &proofs[..], &keys[..]),
        (&message[..], &proofs[..1], &keys[..1]),
        (&message[..], &proofs[..3], &keys[1..]),
        (&b"another message"[..], &proofs[..], &keys[..]),
    ] {
        let (sum, verdict) = typed_aggregate::<C::Engine>(message, proofs, keys);
        let aggregate = BlsImpl::<C>::aggregate_signatures(proofs).unwrap();
        assert_eq!(aggregate, sum);
        assert_eq!(
            BlsImpl::<C>::verify_aggregate_same_message(message, proofs, keys).is_ok(),
            verdict
        );
        assert_eq!(
            BlsImpl::<C>::verify_preaggregated_same_message(message, &aggregate, keys).is_ok(),
            verdict
        );
    }
    // A point and its negation sum to the identity in either position.
    let negated = |bytes: &[u8]| {
        let mut bytes = bytes.to_vec();
        bytes[0] ^= 0x20;
        bytes
    };
    let (key, proof) = (negated(keys[0]), negated(proofs[0]));
    let opposite_keys = [keys[0], key.as_slice()];
    let opposite_proofs = [proofs[0], proof.as_slice()];
    for refused in [
        BlsImpl::<C>::aggregate_signatures(&opposite_proofs).map(drop),
        BlsImpl::<C>::aggregate_signatures(&[]).map(drop),
        BlsImpl::<C>::verify_aggregate_same_message(&message, &opposite_proofs, &keys[..2]),
        BlsImpl::<C>::verify_aggregate_same_message(&message, &proofs[..2], &opposite_keys),
        BlsImpl::<C>::verify_aggregate_same_message(&message, &proofs[..1], &keys[..2]),
        BlsImpl::<C>::verify_aggregate_same_message(&message, &[], &[]),
        BlsImpl::<C>::verify_preaggregated_same_message(&message, proofs[0], &opposite_keys),
        BlsImpl::<C>::verify_preaggregated_same_message(&message, proofs[0], &[]),
        BlsImpl::<C>::verify_preaggregated_same_message(&message, proofs[0], &[keys[0]; 2]),
    ] {
        assert!(matches!(refused, Err(Error::BadSignature)), "{refused:?}");
    }
    // A malformed signature is named before a malformed key.
    let malformed = [0xff_u8; 7];
    let refused = BlsImpl::<C>::verify_aggregate_same_message(&message, &[&[0; 9]], &[&malformed]);
    assert!(matches!(&refused, Err(Error::Parse(_))), "{refused:?}");
    assert!(
        refused
            .unwrap_err()
            .to_string()
            .contains("signature material")
    );
    let refused =
        BlsImpl::<C>::verify_preaggregated_same_message(&message, proofs[0], &[keys[0], &[0; 9]]);
    assert!(
        refused
            .unwrap_err()
            .to_string()
            .contains("public key material")
    );
}

#[test]
fn aggregate_verdicts_and_encodings_match_the_typed_library() {
    aggregate_parity::<NormalConfiguration>();
    aggregate_parity::<SmallConfiguration>();
}

/// Compare the text of every refused proof of possession with the typed decoder's reason.
fn possession_refusals<E: EngineBLS>(
    algorithm: Algorithm,
    (key, proof): &(Vec<u8>, Vec<u8>),
    outside_proof: &[u8],
    verify: fn(&crate::PublicKey, &[u8]) -> Result<(), Error>,
) {
    let key = crate::PublicKey::from_bytes(algorithm, key).unwrap();
    for bytes in encoding_corpus(proof, outside_proof) {
        let expected = match canonical::signature::<E>(&bytes) {
            // The signature of another message decodes and fails the relation.
            Ok(_) => Error::BadSignature,
            Err(failure) => failure.into_parse_error().into(),
        };
        assert_eq!(
            verify(&key, &bytes).unwrap_err().to_string(),
            expected.to_string(),
            "{}",
            hex::encode(&bytes)
        );
    }
}

#[test]
fn possession_refusals_keep_the_text_recorded_in_blocks() {
    let g1_outside = hex_literal::hex!(
        "8000000000000000000000000000000000000000000000000000000000000000\
         00000000000000000000000000000004"
    );
    let g2_outside = hex_literal::hex!(
        "8158b0083c00046272a9b63583963fff07e147f3f9e6e24174328ad8bc2aa150\
         298f3189a9cf6ed626f461e944bbd3d117762a3b9108c4a74a151b732a6075bf\
         2199bc19c48c393d4ceb92d0a76057be02f08540770fabd60262cea73ea1906c"
    );
    possession_refusals::<w3f_bls::ZBLS>(
        Algorithm::BlsNormal,
        &fixture::<NormalConfiguration>(0xb4, &[0xb1; 32]),
        &g2_outside,
        crate::bls_normal_pop_verify,
    );
    possession_refusals::<w3f_bls::TinyBLS381>(
        Algorithm::BlsSmall,
        &fixture::<SmallConfiguration>(0xb5, &[0xb1; 32]),
        &g1_outside,
        crate::bls_small_pop_verify,
    );
}

/// Multiply a curve point, inside or outside the prime-order subgroup, by a big-endian integer.
fn times<G: Group>(point: G, factor: &[u8]) -> G {
    let mut product = G::identity();
    for bit in factor
        .iter()
        .flat_map(|byte| (0..8).rev().map(move |shift| (byte >> shift) & 1 == 1))
    {
        product = product.double();
        if bit {
            product += point;
        }
    }
    product
}

/// The order of the BLS12-381 scalar field.
const SUBGROUP_ORDER: [u8; 32] =
    hex_literal::hex!("73eda753299d7d483339d80809a1d80553bda402fffe5bfeffffffff00000001");

/// Encodings with one exact cofactor component, alone and added to the valid point.
fn cofactor_corpus<G: Group>(
    valid: G,
    outside: G,
    components: &[Vec<Vec<u8>>],
    encode: impl Fn(G) -> Vec<u8>,
) -> Vec<Vec<u8>> {
    let torsion = times(outside, &SUBGROUP_ORDER);
    assert!(!bool::from(torsion.is_identity()));
    let mut corpus = Vec::new();
    for factors in components {
        let component = factors
            .iter()
            .fold(torsion, |point, factor| times(point, factor));
        assert!(!bool::from(component.is_identity()), "a real component");
        for point in [
            component,
            -component,
            component.double(),
            valid + component,
            valid - component,
        ] {
            corpus.push(encode(point));
        }
    }
    corpus
}

#[test]
fn both_decoders_refuse_every_cofactor_component() {
    fn refused<E: EngineBLS>(orientation: Orientation, keys: &[Vec<u8>], proofs: &[Vec<u8>]) {
        for bytes in keys {
            let typed = canonical::public_key::<E>(bytes).map(drop);
            assert!(typed.is_err(), "typed key {}", hex::encode(bytes));
            assert_eq!(
                format!("{:?}", public_key(orientation, bytes).map(drop)),
                format!("{typed:?}")
            );
        }
        for bytes in proofs {
            let typed = canonical::signature::<E>(bytes).map(drop);
            assert!(typed.is_err(), "typed signature {}", hex::encode(bytes));
            assert_eq!(
                format!("{:?}", signature(orientation, bytes).map(drop)),
                format!("{typed:?}")
            );
        }
    }
    let small_x = |x: u8| {
        let mut bytes = [0; 48];
        (bytes[0], bytes[47]) = (0x80, x);
        G1Projective::from(G1Affine::from_compressed_unchecked(&bytes).unwrap())
    };
    // #E(Fp) / r = 3 * 11^2 * 10177^2 * 859267^2 * 52437899^2.
    let cofactor = 0x396c_8c00_5555_e156_8c00_aaab_0000_aaab_u128;
    let components: Vec<_> = [
        3_u128,
        11 * 11,
        10_177 * 10_177,
        859_267 * 859_267,
        52_437_899 * 52_437_899,
    ]
    .map(|primary| {
        assert_eq!(cofactor % primary, 0);
        vec![(cofactor / primary).to_be_bytes().to_vec()]
    })
    .into();
    let g1_corpus = cofactor_corpus(
        G1Projective::generator(),
        // This point has a component in every one of these subgroups.
        small_x(11),
        &components,
        |point| point.to_affine().to_compressed().to_vec(),
    );
    // #E'(Fp2) / r = 13^2 * 23^2 * 2713 * 11953 * 262069 * q with a 448-bit prime q.
    let large = hex_literal::hex!(
        "8d9f503deeeb5d5c423572788bea4d6ae0490c5afca1eeb2a9d75bb98b95878a\
         fab9c0da5cf222c377d87384d026cd73826d177200c0d3b1"
    );
    let small = 13_u128.pow(2) * 23_u128.pow(2) * 2_713 * 11_953 * 262_069;
    let mut components: Vec<_> = [13 * 13, 23 * 23, 2_713, 11_953, 262_069]
        .map(|primary| vec![large.to_vec(), (small / primary).to_be_bytes().to_vec()])
        .into();
    components.push(vec![small.to_be_bytes().to_vec()]);
    let outside = hex_literal::hex!(
        "8158b0083c00046272a9b63583963fff07e147f3f9e6e24174328ad8bc2aa150\
         298f3189a9cf6ed626f461e944bbd3d117762a3b9108c4a74a151b732a6075bf\
         2199bc19c48c393d4ceb92d0a76057be02f08540770fabd60262cea73ea1906c"
    );
    let g2_corpus = cofactor_corpus(
        G2Projective::generator(),
        G2Affine::from_compressed_unchecked(&outside)
            .unwrap()
            .into(),
        &components,
        |point| point.to_affine().to_compressed().to_vec(),
    );
    refused::<w3f_bls::ZBLS>(Orientation::Normal, &g1_corpus, &g2_corpus);
    refused::<w3f_bls::TinyBLS381>(Orientation::Small, &g2_corpus, &g1_corpus);
}

/// The same-message relations as they were before the fixed core: every point decoded, summed
/// and paired by the typed library, with the original order of refusals.
mod retired {
    use super::*;
    use core::ops::AddAssign as _;

    fn sum_signatures<E: EngineBLS>(signatures: &[&[u8]]) -> Result<w3f_bls::Signature<E>, Error> {
        let mut sum = w3f_bls::Signature::<E>(Default::default());
        let identity = sum.to_bytes();
        for bytes in signatures {
            let (signature, _) = canonical::signature::<E>(bytes)
                .map_err(|failure| Error::from(failure.into_parse_error()))?;
            sum.0.add_assign(&signature.0);
        }
        if sum.to_bytes() == identity {
            return Err(Error::BadSignature);
        }
        Ok(sum)
    }

    fn sum_keys<E: EngineBLS>(keys: &[&[u8]]) -> Result<w3f_bls::PublicKey<E>, Error> {
        let mut sum = w3f_bls::PublicKey::<E>(Default::default());
        let identity = sum.to_bytes();
        let mut seen = BTreeSet::new();
        for bytes in keys {
            let (key, _) = canonical::public_key::<E>(bytes)
                .map_err(|failure| Error::from(failure.into_parse_error()))?;
            if !seen.insert(*bytes) {
                return Err(Error::BadSignature);
            }
            sum.0.add_assign(&key.0);
        }
        if sum.to_bytes() == identity {
            return Err(Error::BadSignature);
        }
        Ok(sum)
    }

    fn pair<E: EngineBLS>(
        message: &[u8],
        signature: &w3f_bls::Signature<E>,
        key: &w3f_bls::PublicKey<E>,
    ) -> Result<(), Error> {
        if signature.verify(&Message::new(b"for signing messages", message), key) {
            Ok(())
        } else {
            Err(Error::BadSignature)
        }
    }

    pub(super) fn aggregate_signatures<E: EngineBLS>(
        signatures: &[&[u8]],
    ) -> Result<Vec<u8>, Error> {
        if signatures.is_empty() {
            return Err(Error::BadSignature);
        }
        sum_signatures::<E>(signatures).map(|sum| sum.to_bytes())
    }

    pub(super) fn verify_aggregate<E: EngineBLS>(
        message: &[u8],
        signatures: &[&[u8]],
        keys: &[&[u8]],
    ) -> Result<(), Error> {
        if signatures.is_empty() || signatures.len() != keys.len() {
            return Err(Error::BadSignature);
        }
        let signature = sum_signatures::<E>(signatures)?;
        pair(message, &signature, &sum_keys::<E>(keys)?)
    }

    pub(super) fn verify_preaggregated<E: EngineBLS>(
        message: &[u8],
        aggregate: &[u8],
        keys: &[&[u8]],
    ) -> Result<(), Error> {
        if keys.is_empty() {
            return Err(Error::BadSignature);
        }
        let (signature, _) = canonical::signature::<E>(aggregate)
            .map_err(|failure| Error::from(failure.into_parse_error()))?;
        pair(message, &signature, &sum_keys::<E>(keys)?)
    }
}

/// Decide generated signer lists with the current and with the retired relation.
fn generated_aggregates<C: BlsConfiguration + VerifyOkCacheAccess>(
    outside_key: &[u8],
    outside_proof: &[u8],
) {
    let message = [0xe1; 32];
    let signers: Vec<_> = (0xe2..0xe6)
        .map(|seed| fixture::<C>(seed, &message))
        .collect();
    let replacements = |valid: &[u8], outside: &[u8]| {
        let mut negated = valid.to_vec();
        negated[0] ^= 0x20;
        let mut identity = vec![0; valid.len()];
        identity[0] = 0xc0;
        let mut uncompressed = valid.to_vec();
        uncompressed[0] &= 0x7f;
        let mut long = valid.to_vec();
        long.push(0);
        vec![
            valid.to_vec(),
            negated,
            identity,
            vec![0; valid.len()],
            uncompressed,
            long,
            valid[1..].to_vec(),
            Vec::new(),
            outside.to_vec(),
        ]
    };
    let keys_pool = replacements(&signers[0].0, outside_key);
    let proofs_pool = replacements(&signers[0].1, outside_proof);
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state % u64::try_from(bound).unwrap()).unwrap()
    };
    let mut decisions = std::collections::BTreeMap::<String, usize>::new();
    for _ in 0..192 {
        let (start, length) = (next(signers.len()), 1 + next(signers.len()));
        let (mut keys, mut proofs): (Vec<&[u8]>, Vec<&[u8]>) = (0..length)
            .map(|offset| &signers[(start + offset) % signers.len()])
            .map(|(key, proof)| (key.as_slice(), proof.as_slice()))
            .unzip();
        for _ in 0..next(3) {
            let position = next(length);
            if next(2) == 0 {
                keys[position] = &keys_pool[next(keys_pool.len())];
            } else {
                proofs[position] = &proofs_pool[next(proofs_pool.len())];
            }
        }
        if next(16) == 0 {
            keys.pop();
        }
        let sum = retired::aggregate_signatures::<C::Engine>(&proofs);
        assert_eq!(
            format!("{:?}", BlsImpl::<C>::aggregate_signatures(&proofs)),
            format!("{sum:?}")
        );
        let decision = retired::verify_aggregate::<C::Engine>(&message, &proofs, &keys);
        assert_eq!(
            format!(
                "{:?}",
                BlsImpl::<C>::verify_aggregate_same_message(&message, &proofs, &keys)
            ),
            format!("{decision:?}")
        );
        *decisions.entry(format!("{decision:?}")).or_default() += 1;
        let aggregate = sum.unwrap_or_else(|_| proofs[0].to_vec());
        assert_eq!(
            format!(
                "{:?}",
                BlsImpl::<C>::verify_preaggregated_same_message(&message, &aggregate, &keys)
            ),
            format!(
                "{:?}",
                retired::verify_preaggregated::<C::Engine>(&message, &aggregate, &keys)
            )
        );
    }
    assert!(decisions["Ok(())"] > 0, "{decisions:?}");
    assert!(decisions.len() > 6, "{decisions:?}");
}

#[test]
fn generated_aggregates_decide_like_the_retired_relation() {
    let g1_outside = hex_literal::hex!(
        "8000000000000000000000000000000000000000000000000000000000000000\
         00000000000000000000000000000004"
    );
    let g2_outside = hex_literal::hex!(
        "8158b0083c00046272a9b63583963fff07e147f3f9e6e24174328ad8bc2aa150\
         298f3189a9cf6ed626f461e944bbd3d117762a3b9108c4a74a151b732a6075bf\
         2199bc19c48c393d4ceb92d0a76057be02f08540770fabd60262cea73ea1906c"
    );
    generated_aggregates::<NormalConfiguration>(&g1_outside, &g2_outside);
    generated_aggregates::<SmallConfiguration>(&g2_outside, &g1_outside);
}
