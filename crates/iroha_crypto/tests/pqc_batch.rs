//! Deterministic FIPS 204 batch verification tests.
#[cfg(feature = "pqc")]
use iroha_crypto::{Algorithm, KeyPair, Signature, pqc_verify_aggregate};
use iroha_crypto::{MlDsaSuite, pqc_verify_batch_deterministic};

#[cfg(feature = "pqc")]
#[test]
fn all_parameter_sets_verify_known_answers_and_independent_votes() {
    let vectors: norito::json::Value = norito::json::from_slice(include_bytes!(
        "../../soranet_pq/tests/fixtures/pq_vectors.json"
    ))
    .expect("parse tracked ML-DSA vectors");
    let rows = vectors.get("mldsa").unwrap().as_array().unwrap();
    for (name, suite, wrong_suite) in [
        ("mldsa44", MlDsaSuite::MlDsa44, MlDsaSuite::MlDsa65),
        ("mldsa65", MlDsaSuite::MlDsa65, MlDsaSuite::MlDsa87),
        ("mldsa87", MlDsaSuite::MlDsa87, MlDsaSuite::MlDsa44),
    ] {
        let vector = rows
            .iter()
            .find(|row| row.get("suite").and_then(|value| value.as_str()) == Some(name))
            .expect("known answer for every supported parameter set");
        let bytes = |field| hex::decode(vector.get(field).unwrap().as_str().unwrap()).unwrap();
        let message = bytes("message");
        let key = bytes("public_key");
        let signature = bytes("signature");
        let other = soranet_pq::generate_mldsa_keypair_from_fips_seed(suite, &[0x72; 32]).unwrap();
        let mut rng = soranet_pq::deterministic_chacha20_rng(
            soranet_pq::HedgedRngSeed::from_entropy([0x73; 32]),
            b"iroha-crypto-batch-test",
        );
        let other_signature =
            soranet_pq::sign_mldsa(suite, other.secret_key(), &[], &message, &mut rng).unwrap();
        let messages = [message.as_slice(); 2];
        let keys = [key.as_slice(), other.public_key()];
        let signatures = [signature.as_slice(), other_signature.as_bytes()];
        let mut tampered = other_signature.as_bytes().to_vec();
        tampered[0] ^= 1;
        assert_ne!(keys[0], keys[1]);
        for verify in [pqc_verify_batch_deterministic, pqc_verify_aggregate] {
            verify(suite, &messages, &signatures, &keys).expect("independent votes verify");
            for rejected in [
                verify(wrong_suite, &messages, &signatures, &keys),
                verify(suite, &messages, &signatures, &[keys[1], keys[0]]),
                verify(suite, &messages, &[&signature, &tampered], &keys),
                verify(suite, &[&message, b"changed vote"], &signatures, &keys),
                verify(suite, &messages, &signatures[..1], &keys),
            ] {
                assert_eq!(rejected, Err(iroha_crypto::Error::BadSignature), "{name}");
            }
        }
    }
}

#[cfg(feature = "pqc")]
#[test]
fn pqc_batch_verify_ok_and_fail() {
    // Prepare a few distinct messages and signatures
    let kp = KeyPair::try_from_seed(b"iroha:ml-dsa:pqc-batch".to_vec(), Algorithm::MlDsa)
        .expect("fixture seed derives ML-DSA batch keypair");
    let (algorithm, public_bytes) = kp
        .public_key()
        .try_to_bytes()
        .expect("fixture ML-DSA public key must be well-formed");
    assert_eq!(algorithm, Algorithm::MlDsa);
    let sk = kp.private_key();
    let msgs: Vec<Vec<u8>> = (0..5)
        .map(|i| format!("ml-dsa-msg-{i}").into_bytes())
        .collect();
    let sigs: Vec<Vec<u8>> = msgs
        .iter()
        .map(|m| {
            Signature::try_new(sk, m)
                .expect("sign ML-DSA fixture")
                .payload()
                .to_vec()
        })
        .collect();
    let pks: Vec<Vec<u8>> = msgs.iter().map(|_| public_bytes.to_vec()).collect();
    let msg_refs: Vec<&[u8]> = msgs.iter().map(Vec::as_slice).collect();
    let sig_refs: Vec<&[u8]> = sigs.iter().map(Vec::as_slice).collect();
    let pk_refs: Vec<&[u8]> = pks.iter().map(Vec::as_slice).collect();
    // All valid
    pqc_verify_batch_deterministic(MlDsaSuite::MlDsa65, &msg_refs, &sig_refs, &pk_refs)
        .expect("pqc batch ok");
    // Now corrupt one signature and expect failure
    let mut broken = sigs.clone();
    broken[2][0] ^= 0x01;
    let broken_refs: Vec<&[u8]> = broken.iter().map(Vec::as_slice).collect();
    assert!(
        pqc_verify_batch_deterministic(MlDsaSuite::MlDsa65, &msg_refs, &broken_refs, &pk_refs)
            .is_err()
    );
}
#[test]
fn pqc_batch_verify_rejects_empty_input() {
    let empty: Vec<&[u8]> = Vec::new();
    assert!(pqc_verify_batch_deterministic(MlDsaSuite::MlDsa65, &empty, &empty, &empty).is_err());
}
#[cfg(feature = "pqc")]
#[test]
fn pqc_batch_verify_rejects_all_zero_material_before_backend() {
    let kp = KeyPair::try_from_seed(
        b"iroha:ml-dsa:pqc-batch-all-zero".to_vec(),
        Algorithm::MlDsa,
    )
    .expect("fixture seed derives ML-DSA all-zero-admission keypair");
    let (_, public_bytes) = kp
        .public_key()
        .try_to_bytes()
        .expect("fixture ML-DSA public key must be well-formed");
    let secret = kp.private_key();
    let message = b"iroha:ml-dsa:pqc-batch-all-zero";
    let signature = Signature::try_new(secret, message)
        .expect("sign ML-DSA fixture")
        .payload()
        .to_vec();
    let all_zero_signature = vec![0u8; iroha_crypto::ML_DSA_65_SIGNATURE_BYTES];
    let all_zero_public_key = vec![0u8; iroha_crypto::ML_DSA_65_PUBLIC_KEY_BYTES];
    let message_ref: &[u8] = message;
    assert!(
        pqc_verify_batch_deterministic(
            MlDsaSuite::MlDsa65,
            &[message_ref],
            &[all_zero_signature.as_slice()],
            &[public_bytes],
        )
        .is_err(),
        "all-zero ML-DSA signature must fail before backend verification"
    );
    assert!(
        pqc_verify_batch_deterministic(
            MlDsaSuite::MlDsa65,
            &[message_ref],
            &[signature.as_slice()],
            &[all_zero_public_key.as_slice()],
        )
        .is_err(),
        "all-zero ML-DSA public key must fail before backend verification"
    );
}
#[cfg(feature = "pqc")]
#[test]
fn pqc_aggregate_wrapper_accepts_valid_and_rejects_adversarial_material() {
    let kp = KeyPair::try_from_seed(
        b"iroha:ml-dsa:pqc-aggregate-admission".to_vec(),
        Algorithm::MlDsa,
    )
    .expect("fixture seed derives ML-DSA aggregate keypair");
    let (_, public_bytes) = kp
        .public_key()
        .try_to_bytes()
        .expect("fixture ML-DSA public key must be well-formed");
    let public_key = public_bytes.to_vec();
    let secret = kp.private_key();
    let messages = [
        b"iroha:ml-dsa:pqc-aggregate:0".to_vec(),
        b"iroha:ml-dsa:pqc-aggregate:1".to_vec(),
    ];
    let signatures: Vec<Vec<u8>> = messages
        .iter()
        .map(|message| {
            Signature::try_new(secret, message)
                .expect("sign ML-DSA fixture")
                .payload()
                .to_vec()
        })
        .collect();
    let public_keys = vec![public_key.clone(), public_key];
    let message_refs: Vec<&[u8]> = messages.iter().map(Vec::as_slice).collect();
    let signature_refs: Vec<&[u8]> = signatures.iter().map(Vec::as_slice).collect();
    let public_key_refs: Vec<&[u8]> = public_keys.iter().map(Vec::as_slice).collect();
    pqc_verify_aggregate(
        MlDsaSuite::MlDsa65,
        &message_refs,
        &signature_refs,
        &public_key_refs,
    )
    .expect("valid ML-DSA aggregate wrapper inputs verify");
    let mut tampered_signature = signatures.clone();
    tampered_signature[0][0] ^= 0x01;
    let tampered_signature_refs: Vec<&[u8]> =
        tampered_signature.iter().map(Vec::as_slice).collect();
    assert!(
        pqc_verify_aggregate(
            MlDsaSuite::MlDsa65,
            &message_refs,
            &tampered_signature_refs,
            &public_key_refs
        )
        .is_err(),
        "tampered ML-DSA signature must fail aggregate wrapper verification"
    );
    let mut all_zero_signature = signatures.clone();
    all_zero_signature[1].fill(0);
    let all_zero_signature_refs: Vec<&[u8]> =
        all_zero_signature.iter().map(Vec::as_slice).collect();
    assert!(
        pqc_verify_aggregate(
            MlDsaSuite::MlDsa65,
            &message_refs,
            &all_zero_signature_refs,
            &public_key_refs
        )
        .is_err(),
        "all-zero ML-DSA signature must fail before backend verification"
    );
    let mut all_zero_public_key = public_keys.clone();
    all_zero_public_key[0].fill(0);
    let all_zero_public_key_refs: Vec<&[u8]> =
        all_zero_public_key.iter().map(Vec::as_slice).collect();
    assert!(
        pqc_verify_aggregate(
            MlDsaSuite::MlDsa65,
            &message_refs,
            &signature_refs,
            &all_zero_public_key_refs
        )
        .is_err(),
        "all-zero ML-DSA public key must fail before backend verification"
    );
    assert!(
        pqc_verify_aggregate(
            MlDsaSuite::MlDsa65,
            &message_refs[..1],
            &signature_refs,
            &public_key_refs
        )
        .is_err(),
        "mismatched aggregate wrapper input lengths must fail closed"
    );
}
