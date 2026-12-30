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
        if suite == MlDsaSuite::MlDsa87 {
            let mut verifier = iroha_crypto::MlDsa87Verifier::new().unwrap();
            for i in 0..2 {
                verifier
                    .verify(keys[i], &[], messages[i], signatures[i])
                    .unwrap();
            }
            assert!(verifier.verify(keys[1], &[], &message, &tampered).is_err());
            assert!(
                verifier
                    .verify(keys[0], &[], &message, signatures[1])
                    .is_err()
            );
        }
        #[cfg(feature = "rayon")]
        rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .build()
            .unwrap()
            .install(|| {
                use iroha_crypto::verify_mldsa_batch_split;
                verify_mldsa_batch_split(suite, &keys, &messages, &signatures).unwrap();
                assert!(
                    verify_mldsa_batch_split(suite, &keys, &messages, &[&signature, &tampered])
                        .is_err()
                );
            });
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
fn distinct_pairs_odd_tails_and_mixed_runs_match_individual_verification() {
    // With an empty context the 66-byte prefix puts SHAKE256 padding
    // boundaries at message lengths 70 and 206. Pair messages on either
    // side of each boundary, then place a repeated run between distinct keys.
    let signers = [0, 1, 2, 3, 4, 5, 6, 6, 6, 2, 3, 4];
    let lengths = [32, 32, 69, 70, 206, 205, 0, 32, 32, 32, 32, 32];
    let messages =
        std::array::from_fn::<_, 12, _>(|i| vec![u8::try_from(i + 1).unwrap(); lengths[i]]);
    let msgs = messages.each_ref().map(Vec::as_slice);
    for suite in [
        MlDsaSuite::MlDsa44,
        MlDsaSuite::MlDsa65,
        MlDsaSuite::MlDsa87,
    ] {
        let pairs = [1, 2, 3, 4, 5, 6, 7].map(|seed| {
            soranet_pq::generate_mldsa_keypair_from_fips_seed(suite, &[seed; 32]).unwrap()
        });
        let keys = signers.map(|index| pairs[index].public_key());
        let mut rng = soranet_pq::deterministic_chacha20_rng(
            soranet_pq::HedgedRngSeed::from_entropy([0x53; 32]),
            b"iroha-crypto-distinct-pair-test",
        );
        let signatures = std::array::from_fn::<_, 12, _>(|i| {
            let sk = pairs[signers[i]].secret_key();
            let sig = soranet_pq::sign_mldsa(suite, sk, &[], msgs[i], &mut rng).unwrap();
            soranet_pq::verify_mldsa(suite, keys[i], &[], msgs[i], sig.as_bytes()).unwrap();
            sig
        });
        let sigs = signatures
            .each_ref()
            .map(soranet_pq::MlDsaSignature::as_bytes);
        for count in [2, 3, 6, 7, msgs.len()] {
            for verify in [pqc_verify_batch_deterministic, pqc_verify_aggregate] {
                verify(suite, &msgs[..count], &sigs[..count], &keys[..count]).unwrap();
            }
        }

        // Change one challenge at a time, including each side of a pair and
        // the unpaired signature, both before and after the repeated run.
        for count in [7, msgs.len()] {
            for i in 0..count {
                let mut corrupted = sigs[i].to_vec();
                corrupted[0] ^= 1;
                assert!(
                    soranet_pq::verify_mldsa(suite, keys[i], &[], msgs[i], &corrupted).is_err()
                );
                let mut wrong = sigs;
                wrong[i] = &corrupted;
                assert_eq!(
                    pqc_verify_batch_deterministic(
                        suite,
                        &msgs[..count],
                        &wrong[..count],
                        &keys[..count]
                    ),
                    Err(iroha_crypto::Error::BadSignature),
                    "{suite:?} failed to reject item {i} of {count}",
                );
            }
        }

        // A malformed hint in either lane must fail even with a valid partner.
        for i in [0, 1, 2] {
            let mut malformed = sigs[i].to_vec();
            *malformed.last_mut().unwrap() = u8::MAX;
            let mut wrong = sigs;
            wrong[i] = &malformed;
            assert_eq!(
                pqc_verify_batch_deterministic(suite, &msgs[..3], &wrong[..3], &keys[..3]),
                Err(iroha_crypto::Error::BadSignature)
            );
            wrong[i] = &malformed[1..];
            assert_eq!(
                pqc_verify_batch_deterministic(suite, &msgs[..3], &wrong[..3], &keys[..3]),
                Err(iroha_crypto::Error::BadSignature)
            );
        }
    }
}

#[cfg(feature = "pqc")]
#[test]
fn balanced_short_jobs_bind_every_key_message_and_signature() {
    let bytes = [0x6d; 69];
    let messages = [0, 1, 31, 32, 48, 64, 69, 3, 5, 9, 17, 33, 65].map(|n| &bytes[..n]);
    for suite in [
        MlDsaSuite::MlDsa44,
        MlDsaSuite::MlDsa65,
        MlDsaSuite::MlDsa87,
    ] {
        let pairs = std::array::from_fn::<_, 13, _>(|i| {
            soranet_pq::generate_mldsa_keypair_from_fips_seed(suite, &[i as u8 + 1; 32]).unwrap()
        });
        let keys = pairs.each_ref().map(|k| k.public_key());
        let signed = std::array::from_fn::<_, 13, _>(|i| {
            soranet_pq::sign_mldsa_deterministic(suite, pairs[i].secret_key(), &[], messages[i])
                .unwrap()
        });
        let signatures = signed.each_ref().map(soranet_pq::MlDsaSignature::as_bytes);
        let check = || {
            for n in [2, 3, 4, 5, 7, 8, 9, 10, 12, 13] {
                let verify = |sigs: &[&[u8]]| {
                    let result = pqc_verify_batch_deterministic(
                        suite,
                        &messages[..n],
                        &sigs[..n],
                        &keys[..n],
                    );
                    #[cfg(feature = "rayon")]
                    assert_eq!(
                        iroha_crypto::verify_mldsa_batch_split(
                            suite,
                            &keys[..n],
                            &messages[..n],
                            &sigs[..n]
                        )
                        .is_ok(),
                        result.is_ok()
                    );
                    result
                };
                verify(&signatures).unwrap();
                for i in 0..n {
                    let mut wrong = signatures;
                    // A different valid signature passes envelope checks.
                    wrong[i] = signatures[(i + 1) % n];
                    assert!(
                        soranet_pq::verify_mldsa(suite, keys[i], &[], messages[i], wrong[i])
                            .is_err()
                    );
                    assert_eq!(
                        verify(&wrong),
                        Err(iroha_crypto::Error::BadSignature),
                        "{suite:?} accepted a substituted signature at {i} of {n}"
                    );
                }
            }
        };
        #[cfg(feature = "rayon")]
        for width in [1, 2, 4, 6, 8] {
            rayon::ThreadPoolBuilder::new()
                .num_threads(width)
                .build()
                .unwrap()
                .install(check);
        }
        #[cfg(not(feature = "rayon"))]
        check();
    }
}

#[cfg(feature = "pqc")]
#[test]
fn distinct_key_windows_match_individual_verification_and_reject_corruption() {
    // An odd tail follows a full window and one more pair. A nested pool
    // with one worker must exercise the same checks as multiple workers.
    const COUNT: usize = 131;
    for suite in [
        MlDsaSuite::MlDsa44,
        MlDsaSuite::MlDsa65,
        MlDsaSuite::MlDsa87,
    ] {
        let mut rng = soranet_pq::deterministic_chacha20_rng(
            soranet_pq::HedgedRngSeed::from_entropy([0xb4; 32]),
            b"iroha-crypto-distinct-window",
        );
        let cases: Vec<_> = (0..COUNT)
            .map(|i| {
                let seed = [u8::try_from(i + 1).unwrap(); 32];
                let key = soranet_pq::generate_mldsa_keypair_from_fips_seed(suite, &seed).unwrap();
                let len = match i {
                    0 => 65536,
                    1 => 49152,
                    16 => 69,
                    17 => 70,
                    _ => 32,
                };
                let message = vec![seed[0]; len];
                let sig = soranet_pq::sign_mldsa(suite, key.secret_key(), &[], &message, &mut rng)
                    .unwrap();
                soranet_pq::verify_mldsa(suite, key.public_key(), &[], &message, sig.as_bytes())
                    .unwrap();
                (key.public_key().to_vec(), message, sig)
            })
            .collect();
        let keys: Vec<_> = cases.iter().map(|c| c.0.as_slice()).collect();
        let messages: Vec<_> = cases.iter().map(|c| c.1.as_slice()).collect();
        let sigs: Vec<_> = cases.iter().map(|c| c.2.as_bytes()).collect();
        assert_eq!(
            keys.iter().collect::<std::collections::BTreeSet<_>>().len(),
            COUNT
        );
        let check = || {
            for n in [3, 4, 5, 6, 7, 8, 9, 12, 15, 16, 17, 128, COUNT] {
                pqc_verify_batch_deterministic(suite, &messages[..n], &sigs[..n], &keys[..n])
                    .unwrap();
                // The final ticket can be a pair or a singleton. It must
                // reject a mismatched key on both sides of the cutover.
                let mut swapped = keys[..n].to_vec();
                swapped[n - 1] = keys[0];
                assert_eq!(
                    pqc_verify_batch_deterministic(suite, &messages[..n], &sigs[..n], &swapped),
                    Err(iroha_crypto::Error::BadSignature)
                );
            }
            for i in [0, 1, 16, 63, 126, 127, 128, 129, 130] {
                let mut changed = sigs[i].to_vec();
                changed[0] ^= 1;
                assert!(
                    soranet_pq::verify_mldsa(suite, keys[i], &[], messages[i], &changed).is_err()
                );
                let mut invalid = sigs.clone();
                invalid[i] = &changed;
                assert_eq!(
                    pqc_verify_aggregate(suite, &messages, &invalid, &keys),
                    Err(iroha_crypto::Error::BadSignature),
                    "{suite:?}, item {i}",
                );
            }
            // Move a repeated run into the middle. The next parallel
            // window starts on an odd index, after the whole prepared run.
            let mut mixed = (keys.clone(), messages.clone(), sigs.clone());
            for i in [33, 34] {
                mixed.0[i] = keys[32];
                mixed.1[i] = messages[32];
                mixed.2[i] = sigs[32];
            }
            pqc_verify_batch_deterministic(suite, &mixed.1, &mixed.2, &mixed.0).unwrap();
            mixed.0.swap(35, 36);
            assert_eq!(
                pqc_verify_batch_deterministic(suite, &mixed.1, &mixed.2, &mixed.0),
                Err(iroha_crypto::Error::BadSignature)
            );
        };
        #[cfg(feature = "rayon")]
        for workers in [1, 4] {
            rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .build()
                .unwrap()
                .install(check);
        }
        #[cfg(not(feature = "rayon"))]
        check();
    }
}

#[cfg(feature = "pqc")]
#[test]
fn distinct_keys_bind_the_one_byte_tail_after_a_full_byte_window() {
    let suite = MlDsaSuite::MlDsa65;
    let data = vec![0x34; 1024 * 1024];
    let mut messages = [data.as_slice(); 9];
    messages[8] = b"x";
    let signers = [1, 2, 3, 4, 5, 6, 7, 8, 9]
        .map(|seed| soranet_pq::generate_mldsa_keypair_from_fips_seed(suite, &[seed; 32]).unwrap());
    let keys = signers.each_ref().map(|k| k.public_key());
    let mut rng = soranet_pq::deterministic_chacha20_rng(
        soranet_pq::HedgedRngSeed::from_entropy([0x95; 32]),
        b"iroha-crypto-byte-window",
    );
    let signed = std::array::from_fn::<_, 9, _>(|i| {
        soranet_pq::sign_mldsa(suite, signers[i].secret_key(), &[], messages[i], &mut rng).unwrap()
    });
    let signatures = signed.each_ref().map(soranet_pq::MlDsaSignature::as_bytes);
    pqc_verify_batch_deterministic(suite, &messages, &signatures, &keys).unwrap();
    messages[8] = b"y";
    assert_eq!(
        pqc_verify_batch_deterministic(suite, &messages, &signatures, &keys),
        Err(iroha_crypto::Error::BadSignature)
    );
}

#[cfg(feature = "pqc")]
#[test]
fn prepared_signers_are_reusable_across_messages_and_reordered_subsets() {
    use iroha_crypto::{Error, MlDsaPreparedVerifyingKey, pqc_verify_prepared_batch_deterministic};

    for suite in [
        MlDsaSuite::MlDsa44,
        MlDsaSuite::MlDsa65,
        MlDsaSuite::MlDsa87,
    ] {
        let keys: Vec<_> = (1..=17)
            .map(|seed| {
                soranet_pq::generate_mldsa_keypair_from_fips_seed(suite, &[seed; 32]).unwrap()
            })
            .collect();
        let prepared: Vec<_> = keys
            .iter()
            .map(|k| MlDsaPreparedVerifyingKey::new(suite, k.public_key()).unwrap())
            .collect();
        let other = if suite == MlDsaSuite::MlDsa65 {
            MlDsaSuite::MlDsa87
        } else {
            MlDsaSuite::MlDsa65
        };
        let foreign =
            soranet_pq::generate_mldsa_keypair_from_fips_seed(other, &[0x72; 32]).unwrap();
        let foreign = MlDsaPreparedVerifyingKey::new(other, foreign.public_key()).unwrap();
        let mut rng = soranet_pq::deterministic_chacha20_rng(
            soranet_pq::HedgedRngSeed::from_entropy([0xc1; 32]),
            b"iroha-crypto-prepared-signers",
        );
        let verify = pqc_verify_prepared_batch_deterministic;
        assert_eq!(verify(suite, &[], &[], &[]), Err(Error::BadSignature));
        for round in 0..2 {
            let order: Vec<_> = (0..17 - round).map(|i| (i * 5 + round) % 17).collect();
            let pks: Vec<_> = order.iter().map(|&i| &prepared[i]).collect();
            let data: Vec<_> = order
                .iter()
                .map(|&i| {
                    let size = [32, 69, 70, 0, 4096][i % 5];
                    vec![u8::try_from(i + round).unwrap(); size]
                })
                .collect();
            let msgs: Vec<_> = data.iter().map(Vec::as_slice).collect();
            let signed: Vec<_> = order
                .iter()
                .zip(&msgs)
                .map(|(&i, m)| {
                    let sig = soranet_pq::sign_mldsa(suite, keys[i].secret_key(), &[], m, &mut rng)
                        .unwrap();
                    soranet_pq::verify_mldsa(suite, keys[i].public_key(), &[], m, sig.as_bytes())
                        .unwrap();
                    sig
                })
                .collect();
            let sigs: Vec<_> = signed
                .iter()
                .map(soranet_pq::MlDsaSignature::as_bytes)
                .collect();
            for n in [1, 2, 3, 15, msgs.len()] {
                verify(suite, &msgs[..n], &sigs[..n], &pks[..n]).unwrap();
            }
            let mut wrong = pks.clone();
            wrong.swap(0, 1);
            assert_eq!(
                verify(suite, &msgs, &sigs, &wrong),
                Err(Error::BadSignature)
            );
            wrong.clone_from(&pks);
            wrong[7] = &foreign;
            for rejected in [
                verify(suite, &msgs, &sigs, &wrong),
                verify(other, &msgs, &sigs, &pks),
                verify(suite, &msgs, &sigs[1..], &pks),
                verify(suite, &msgs, &sigs, &pks[1..]),
            ] {
                assert_eq!(rejected, Err(Error::BadSignature));
            }
            for i in 0..sigs.len() {
                let mut broken = sigs[i].to_vec();
                broken[0] ^= 1;
                let mut invalid = sigs.clone();
                invalid[i] = &broken;
                assert_eq!(
                    verify(suite, &msgs, &invalid, &pks),
                    Err(Error::BadSignature)
                );
            }
            let mut invalid = sigs.clone();
            let zeros = vec![0; suite.signature_len()];
            for malformed in [&zeros[..], &sigs[0][1..]] {
                invalid[0] = malformed;
                assert_eq!(
                    verify(suite, &msgs, &invalid, &pks),
                    Err(Error::BadSignature)
                );
            }
        }
    }
}

#[cfg(feature = "pqc")]
#[test]
fn repeated_runs_keep_every_challenge_and_the_full_key_bound_to_its_position() {
    for suite in [
        MlDsaSuite::MlDsa44,
        MlDsaSuite::MlDsa65,
        MlDsaSuite::MlDsa87,
    ] {
        let pairs = [0x18, 0xf2].map(|seed| {
            soranet_pq::generate_mldsa_keypair_from_fips_seed(suite, &[seed; 32]).unwrap()
        });
        // Exercise both sides of the preparation threshold and revisit the first
        // key. Equal keys occupy distinct buffers, as in a decoded batch.
        let signers = [0, 0, 0, 1, 0, 0, 1, 1, 1, 1, 0, 0, 0];
        let keys = signers.map(|index| pairs[index].public_key().to_vec());
        let messages: Vec<_> = (0..signers.len()).map(|i| i.to_le_bytes()).collect();
        let mut rng = soranet_pq::deterministic_chacha20_rng(
            soranet_pq::HedgedRngSeed::from_entropy([0x29; 32]),
            b"iroha-crypto-repeated-run-test",
        );
        let signatures: Vec<_> = signers
            .iter()
            .zip(&messages)
            .map(|(&index, message)| {
                soranet_pq::sign_mldsa(suite, pairs[index].secret_key(), &[], message, &mut rng)
                    .unwrap()
            })
            .collect();
        let msgs: Vec<_> = messages.iter().map(|m| m.as_slice()).collect();
        let sigs: Vec<_> = signatures.iter().map(|s| s.as_bytes()).collect();
        let pks = keys.each_ref().map(Vec::as_slice);
        for verify in [pqc_verify_batch_deterministic, pqc_verify_aggregate] {
            verify(suite, &msgs, &sigs, &pks).unwrap();
            for index in 0..msgs.len() {
                let mut wrong = msgs.clone();
                wrong[index] = b"different";
                assert_eq!(
                    verify(suite, &wrong, &sigs, &pks),
                    Err(iroha_crypto::Error::BadSignature)
                );
            }
            // Matching rho alone permits sharing A but cannot bind t1 or tr.
            let mut changed = keys[2].clone();
            *changed.last_mut().unwrap() ^= 1;
            let mut wrong_keys = pks;
            wrong_keys[2] = &changed;
            assert_eq!(
                verify(suite, &msgs, &sigs, &wrong_keys),
                Err(iroha_crypto::Error::BadSignature)
            );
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
