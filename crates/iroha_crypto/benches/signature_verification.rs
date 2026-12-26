//! Signature verification with signing and key generation outside the timed loops.
//! Encoded-key timings include all expansion. Prepared-key cases measure
//! reusable inputs and report the cost of preparation and cleanup separately.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use iroha_crypto::{
    Algorithm, BlsNormalPopVerifiedKey, KeyPair, MlDsaPreparedVerifyingKey, MlDsaSuite, Signature,
    bls::consensus, bls_normal_pop_prove, pqc_verify_batch_deterministic,
    pqc_verify_prepared_batch_deterministic, verify_signature_borrowed,
};

#[cfg(feature = "rayon")]
#[path = "../src/mldsa_batch/workers.rs"]
mod workers;

fn admission(c: &mut Criterion) {
    let message = [0x42; 32];
    for algorithm in [
        Algorithm::Ed25519,
        Algorithm::MlDsa,
        Algorithm::MlDsa87,
        Algorithm::AigisSig2Sm3,
        Algorithm::BlsNormal,
        Algorithm::BlsSmall,
    ] {
        let pair = KeyPair::try_from_seed(vec![0x31; 32], algorithm).unwrap();
        let signature = Signature::try_new(pair.private_key(), &message).unwrap();
        c.bench_function(&format!("admission/{algorithm:?}"), |b| {
            b.iter(|| {
                verify_signature_borrowed(
                    black_box(&signature),
                    black_box(pair.public_key()),
                    black_box(&message),
                )
                .unwrap()
            })
        });
    }
}

// Control for core count. Use the same worker limit for independent checks
// with one signature per ticket and for the two-signature ticket control.
#[cfg(feature = "rayon")]
fn parallel_individual(count: usize, step: usize, verify: impl Fn(usize) + Sync) {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let next = AtomicUsize::new(0);
    let drain = || loop {
        let i = next.fetch_add(step, Ordering::Relaxed);
        if i >= count {
            break;
        }
        verify(i);
        if step == 2 && i + 1 < count {
            verify(i + 1);
        }
    };
    workers::run(drain);
}

// Match the batch ticket sizes, including the two-key decision.
// Only the verifier inside each ticket changes.
#[cfg(feature = "rayon")]
fn balanced_individual(count: usize, verify: impl Fn(usize) + Sync) {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    if count == 2 && workers::split_two() {
        rayon::join(|| verify(0), || verify(1));
        return;
    }
    if count <= 2 {
        (0..count).for_each(verify);
        return;
    }
    let pairs = workers::short_pairs(count, workers::width());
    let next = AtomicUsize::new(0);
    workers::run(|| {
        loop {
            let job = next.fetch_add(1, Relaxed);
            if job >= count - pairs {
                break;
            }
            let i = job + job.min(pairs);
            verify(i);
            if job < pairs {
                verify(i + 1);
            }
        }
    });
}

fn prepared_signers(
    c: &mut Criterion,
    suite: MlDsaSuite,
    messages: &[&[u8]],
    signatures: &[&[u8]],
    keys: &[&[u8]],
) {
    const COUNT: usize = 64;
    let bytes = messages[0].len();
    let name = |method| format!("prepared/{suite:?}/{bytes}B/{method}/{COUNT}");
    let prepare = || {
        std::array::from_fn::<_, COUNT, _>(|i| {
            MlDsaPreparedVerifyingKey::new(suite, black_box(keys[i])).unwrap()
        })
    };
    // Key setup is independent of the messages. Measure it once per suite.
    if bytes == 32 {
        c.bench_function(
            &format!("prepared/{suite:?}/prepare_and_drop/{COUNT}"),
            |b| {
                b.iter(|| drop(black_box(prepare())));
            },
        );
    }
    let prepared = prepare();
    let public_keys = prepared.each_ref();
    let inputs = (&messages[..COUNT], &signatures[..COUNT], &public_keys);
    c.bench_function(&name("individual"), |b| {
        b.iter(|| {
            let (msgs, sigs, pks) = black_box(inputs);
            for i in 0..COUNT {
                pks[i].verify(&[], msgs[i], sigs[i]).unwrap();
            }
        });
    });
    #[cfg(feature = "rayon")]
    c.bench_function(&name("parallel_individual"), |b| {
        b.iter(|| {
            let (msgs, sigs, pks) = black_box(inputs);
            parallel_individual(COUNT, 1, |i| pks[i].verify(&[], msgs[i], sigs[i]).unwrap());
        });
    });
    c.bench_function(&name("distinct_keys"), |b| {
        b.iter(|| {
            let (msgs, sigs, pks) = black_box(inputs);
            pqc_verify_prepared_batch_deterministic(suite, msgs, sigs, pks).unwrap();
        });
    });
}

fn mldsa_batches(c: &mut Criterion) {
    for suite in [
        MlDsaSuite::MlDsa44,
        MlDsaSuite::MlDsa65,
        MlDsaSuite::MlDsa87,
    ] {
        let pairs: Vec<_> = (0..2048_u32)
            .map(|i| {
                let mut seed = [0x2a; 32];
                seed[..4].copy_from_slice(&i.to_le_bytes());
                soranet_pq::generate_mldsa_keypair_from_fips_seed(suite, &seed).unwrap()
            })
            .collect();
        let mut rng = soranet_pq::deterministic_chacha20_rng(
            soranet_pq::HedgedRngSeed::from_entropy([0x73; 32]),
            b"iroha-crypto-batch-bench",
        );
        for (group, lengths, same_key, counts) in [
            ("batch", &[32, 32][..], true, &[2, 3, 8, 32][..]),
            (
                "batch",
                &[32, 32][..],
                false,
                &[
                    2, 3, 4, 5, 6, 7, 8, 9, 12, 15, 16, 17, 18, 23, 24, 32, 64, 128, 256, 512, 768,
                    1024, 2048,
                ][..],
            ),
            (
                "batch_short_mixed",
                &[0, 1, 31, 32, 48, 64, 69][..],
                false,
                &[2, 3, 4, 5, 7, 8, 9, 12, 15, 16, 18, 24, 64, 512, 1024][..],
            ),
            ("batch_64k", &[65536][..], false, &[64][..]),
            ("batch_mixed", &[32, 65536][..], false, &[64][..]),
            ("batch_8mib", &[131072][..], false, &[64][..]),
            ("batch_over_8mib", &[131073][..], false, &[64][..]),
            ("batch_over_mixed", &[32, 262144][..], false, &[64][..]),
            (
                "batch_staggered",
                &[32, 4096, 4096, 8192, 8192, 16384, 16384, 32768][..],
                false,
                &[8][..],
            ),
        ] {
            let (individual, batch) = if same_key {
                ("individual", "same_key")
            } else {
                ("individual_distinct", "distinct_keys")
            };
            let total = *counts.last().unwrap();
            let signers: Vec<_> = (0..total)
                .map(|i| &pairs[if same_key { 0 } else { i }])
                .collect();
            let messages: Vec<_> = (0..total)
                .map(|i| {
                    let id = u32::try_from(i).unwrap().to_le_bytes();
                    id.into_iter()
                        .cycle()
                        .take(lengths[i % lengths.len()])
                        .collect::<Vec<_>>()
                })
                .collect();
            let msgs: Vec<_> = messages.iter().map(Vec::as_slice).collect();
            let signatures: Vec<_> = signers
                .iter()
                .zip(&msgs)
                .map(|(key, msg)| {
                    soranet_pq::sign_mldsa(suite, key.secret_key(), &[], msg, &mut rng).unwrap()
                })
                .collect();
            let sigs: Vec<_> = signatures
                .iter()
                .map(soranet_pq::MlDsaSignature::as_bytes)
                .collect();
            // Separate buffers model decoded batches even when all key bytes match.
            let keys: Vec<_> = signers
                .iter()
                .map(|key| key.public_key().to_vec())
                .collect();
            let pks: Vec<_> = keys.iter().map(Vec::as_slice).collect();
            if !same_key {
                assert_eq!(
                    pks.iter().collect::<std::collections::BTreeSet<_>>().len(),
                    total
                );
                if lengths.iter().all(|&len| len == lengths[0]) {
                    prepared_signers(c, suite, &msgs, &sigs, &pks);
                }
            }
            for &count in counts {
                let inputs = (&msgs[..count], &sigs[..count], &pks[..count]);
                let name = |method| format!("{group}/{suite:?}/{method}/{count}");
                c.bench_function(&name(individual), |b| {
                    b.iter(|| {
                        let (messages, signatures, keys) = black_box(inputs);
                        for ((msg, sig), key) in messages.iter().zip(signatures).zip(keys) {
                            soranet_pq::verify_mldsa(suite, key, &[], msg, sig).unwrap();
                        }
                    });
                });
                #[cfg(feature = "rayon")]
                if !same_key {
                    for (label, step) in [
                        ("parallel_individual", 1),
                        ("parallel_individual_two_per_job", 2),
                        ("individual_balanced", 0),
                    ] {
                        if step == 0 && (count > 1024 || lengths.iter().any(|&n| n >= 70)) {
                            continue;
                        }
                        c.bench_function(&name(label), |b| {
                            b.iter(|| {
                                let (messages, signatures, keys) = black_box(inputs);
                                let verify = |i: usize| {
                                    soranet_pq::verify_mldsa(
                                        suite,
                                        keys[i],
                                        &[],
                                        messages[i],
                                        signatures[i],
                                    )
                                    .unwrap();
                                };
                                if step == 0 {
                                    balanced_individual(count, verify);
                                } else {
                                    parallel_individual(count, step, verify);
                                }
                            });
                        });
                    }
                }
                c.bench_function(&name(batch), |b| {
                    b.iter(|| {
                        let (messages, signatures, keys) = black_box(inputs);
                        pqc_verify_batch_deterministic(suite, messages, signatures, keys).unwrap()
                    })
                });
            }
        }
    }
}

fn consensus_bls(c: &mut Criterion) {
    let pair = KeyPair::try_from_seed(vec![0x31; 32], Algorithm::BlsNormal).unwrap();
    let proof = bls_normal_pop_prove(pair.private_key()).unwrap();
    let key = BlsNormalPopVerifiedKey::new(pair.public_key(), &proof).unwrap();
    let keys = [&key];
    let mut groups = Vec::new();
    let mut signatures = Vec::new();
    // A signer may sign distinct messages. Each group contributes one Miller term.
    for index in 0..9 {
        let mut preimage = [index; consensus::ConsensusContext::Commit.preimage_len()];
        preimage[..13].copy_from_slice(b"sumeragi/sig\x03");
        let digest = consensus::ConsensusDigest::from_preimage(&preimage).unwrap();
        signatures.push(consensus::sign(pair.private_key(), &digest).unwrap());
        groups.push((keys.as_slice(), digest));
    }
    c.bench_function("consensus/single", |b| {
        b.iter(|| {
            assert!(consensus::verify(
                black_box(&key),
                black_box(&groups[0].1),
                black_box(&signatures[0]),
            ))
        })
    });
    for count in [1, 3, 7, 8, 9] {
        let aggregate = consensus::aggregate(&signatures[..count]).unwrap();
        c.bench_function(&format!("consensus/message_groups/{count}"), |b| {
            b.iter(|| {
                assert!(consensus::verify_aggregate_multi(
                    black_box(&groups[..count]),
                    black_box(&aggregate),
                ))
            })
        });
    }
}

criterion_group!(verification, admission, mldsa_batches, consensus_bls);
criterion_main!(verification);
