//! Valid-signature benchmarks for one-shot, prepared and paired ML-DSA verification.

use ml_dsa::{EncodedSignature, EncodedVerifyingKey, MlDsaParams, Signature, VerifyingKey};
use soranet_pq::{
    HedgedRngSeed, MlDsaPreparedVerifyingKey, MlDsaSuite, deterministic_chacha20_rng,
    generate_mldsa_keypair_from_fips_seed, sign_mldsa, sign_mldsa_deterministic, verify_mldsa,
    verify_mldsa_pair,
};
use std::{hint::black_box, time::Duration};

const CASES: u8 = 64;
const SAMPLES: usize = 9;
const CONTEXT: &[u8] = b"bench";

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn now() -> Duration {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: clock_gettime initializes the supplied timespec on success.
    #[allow(unsafe_code)]
    let status = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &raw mut ts) };
    assert_eq!(status, 0);
    Duration::new(
        ts.tv_sec.try_into().unwrap(),
        ts.tv_nsec.try_into().unwrap(),
    )
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn now() -> Duration {
    use std::{sync::OnceLock, time::Instant};
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed()
}

fn sample(run: &impl Fn(usize)) -> f64 {
    let start = now();
    for i in 0..usize::from(CASES) {
        run(black_box(i));
    }
    now()
        .checked_sub(start)
        .expect("monotonic benchmark clock")
        .as_secs_f64()
        * 1e6
        / f64::from(CASES)
}

fn compare(label: &str, before: impl Fn(usize), after: impl Fn(usize)) {
    let mut baseline = [0.0; SAMPLES];
    let mut candidate = [0.0; SAMPLES];
    sample(&before);
    sample(&after);
    for i in 0..SAMPLES {
        if i % 2 == 0 {
            baseline[i] = sample(&before);
            candidate[i] = sample(&after);
        } else {
            candidate[i] = sample(&after);
            baseline[i] = sample(&before);
        }
    }
    baseline.sort_by(f64::total_cmp);
    candidate.sort_by(f64::total_cmp);
    let before = baseline[SAMPLES / 2];
    let after = candidate[SAMPLES / 2];
    println!(
        "{label:32} {before:8.2} -> {after:8.2} us/op  {:5.2}x",
        before / after
    );
}

// Compare within short ABBA/BAAB windows so
// clock drift between independent runs does not dominate the difference.
fn compare_distinct(label: &str, individual: impl Fn(usize), paired: impl Fn(usize)) {
    const QUARTETS: usize = 41;
    let mut reductions = [0.0; QUARTETS];
    sample(&individual);
    sample(&paired);
    for (i, reduction) in reductions.iter_mut().enumerate() {
        let mut times = [0.0; 2];
        for offset in [0, 1, 1, 0] {
            let which = (i + offset) % 2;
            times[which] += if which == 0 {
                sample(&individual)
            } else {
                sample(&paired)
            };
        }
        *reduction = 100.0 * (1.0 - times[1] / times[0]);
    }
    reductions.sort_by(f64::total_cmp);
    println!(
        "{label:32} {:+.2}% time saved (median of {QUARTETS} quartets)",
        reductions[QUARTETS / 2]
    );
}

fn suite_benchmark<P: MlDsaParams>(suite: MlDsaSuite) {
    println!("{suite:?}");
    let keys: Vec<_> = (1..=CASES)
        .map(|i| generate_mldsa_keypair_from_fips_seed(suite, &[i; 32]).unwrap())
        .collect();
    let messages: Vec<_> = (1..=CASES).map(|i| [i; 128]).collect();
    let sign = |key: usize, i: usize, context: &[u8], message: &[u8]| {
        let mut rng = deterministic_chacha20_rng(
            HedgedRngSeed::from_entropy([u8::try_from(i + 1).unwrap(); 32]),
            b"soranet-pq:valid-verification",
        );
        sign_mldsa(suite, keys[key].secret_key(), context, message, &mut rng).unwrap()
    };
    let distinct: Vec<_> = (0..keys.len())
        .map(|i| sign(i, i, CONTEXT, &messages[i]))
        .collect();
    let repeated: Vec<_> = (0..keys.len())
        .map(|i| sign(0, i, CONTEXT, &messages[i]))
        .collect();

    // Match the prior public API including its encoded-material admission checks.
    let previous = |key: usize, context: &[u8], message: &[u8], signature: &[u8]| {
        let pk = keys[key].public_key();
        suite.validate_public_key(pk).unwrap();
        suite.validate_signature(signature).unwrap();
        let sig =
            Signature::<P>::decode(<&EncodedSignature<P>>::try_from(signature).unwrap()).unwrap();
        let vk = VerifyingKey::<P>::decode(<&EncodedVerifyingKey<P>>::try_from(pk).unwrap());
        assert!(vk.verify_with_context(message, context, &sig));
    };
    let ordinary = |key: usize, context: &[u8], message: &[u8], signature: &[u8]| {
        verify_mldsa(suite, keys[key].public_key(), context, message, signature).unwrap();
    };
    let prepared = MlDsaPreparedVerifyingKey::new(suite, keys[0].public_key()).unwrap();
    compare(
        "distinct keys, one-shot",
        |i| previous(i, CONTEXT, &messages[i], distinct[i].as_bytes()),
        |i| ordinary(i, CONTEXT, &messages[i], distinct[i].as_bytes()),
    );
    compare(
        "same key, one-shot",
        |i| previous(0, CONTEXT, &messages[i], repeated[i].as_bytes()),
        |i| ordinary(0, CONTEXT, &messages[i], repeated[i].as_bytes()),
    );
    compare(
        "same key, prepared vs one-shot",
        |i| previous(0, CONTEXT, &messages[i], repeated[i].as_bytes()),
        |i| {
            prepared
                .verify(CONTEXT, &messages[i], repeated[i].as_bytes())
                .unwrap()
        },
    );

    let reference = VerifyingKey::<P>::decode(
        <&EncodedVerifyingKey<P>>::try_from(keys[0].public_key()).unwrap(),
    );
    compare(
        "same key, both prepared",
        |i| {
            let bytes = repeated[i].as_bytes();
            suite.validate_signature(bytes).unwrap();
            let sig =
                Signature::<P>::decode(<&EncodedSignature<P>>::try_from(bytes).unwrap()).unwrap();
            assert!(reference.verify_with_context(&messages[i], CONTEXT, &sig));
        },
        |i| {
            prepared
                .verify(CONTEXT, &messages[i], repeated[i].as_bytes())
                .unwrap()
        },
    );

    let mut costs = [0.0; SAMPLES];
    for cost in &mut costs {
        *cost = sample(&|i| {
            black_box(MlDsaPreparedVerifyingKey::new(suite, keys[i].public_key()).unwrap());
        });
    }
    costs.sort_by(f64::total_cmp);
    println!(
        "prepare and drop one key         {:8.2} us/op",
        costs[SAMPLES / 2]
    );
    compare(
        "prepare + verify vs one-shot",
        |i| {
            let key = MlDsaPreparedVerifyingKey::new(suite, keys[i].public_key()).unwrap();
            key.verify(CONTEXT, &messages[i], distinct[i].as_bytes())
                .unwrap();
        },
        |i| ordinary(i, CONTEXT, &messages[i], distinct[i].as_bytes()),
    );

    // Both paths cover exactly CASES distinct keys with an empty context.
    const { assert!(CASES.is_multiple_of(2)) };
    let digests: Vec<_> = messages.iter().map(|m| &m[..32]).collect();
    let signatures: Vec<_> = (0..keys.len())
        .map(|i| sign(i, i, &[], digests[i]))
        .collect();
    // Exercise the single-block case, overlap across several matrix rows,
    // and the sequential tail once all matrix streams have finished.
    compare(
        "distinct, 32 B, empty context",
        |i| previous(i, &[], digests[i], signatures[i].as_bytes()),
        |i| ordinary(i, &[], digests[i], signatures[i].as_bytes()),
    );
    // Time one complete verification per sample on the warmed corpus.
    // Rotate the first key so an individual slot has no fixed pass position.
    let mut elapsed = Vec::with_capacity(121 * keys.len());
    for pass in 0..121 {
        for offset in 0..keys.len() {
            let i = (pass + offset) % keys.len();
            let start = std::time::Instant::now();
            ordinary(i, &[], digests[i], signatures[i].as_bytes());
            elapsed.push(start.elapsed());
        }
    }
    report_wall_time("one-shot wall time, 32 B", &mut elapsed);
    for kib in [4, 16, 32, 64] {
        let payloads: Vec<_> = (1..=CASES).map(|i| vec![i; kib * 1024]).collect();
        let signed: Vec<_> = (0..keys.len())
            .map(|i| sign(i, i, CONTEXT, &payloads[i]))
            .collect();
        compare(
            &format!("distinct, {kib} KiB, one-shot"),
            |i| previous(i, CONTEXT, &payloads[i], signed[i].as_bytes()),
            |i| ordinary(i, CONTEXT, &payloads[i], signed[i].as_bytes()),
        );
    }
    // Each pair competes with its corresponding optimized individual path.
    // For prepared keys, exclude the same setup work from both measurements.
    let prepared: Vec<_> = keys
        .iter()
        .map(|key| MlDsaPreparedVerifyingKey::new(suite, key.public_key()).unwrap())
        .collect();
    let paired = |label: &str, inputs: &[&[u8]], signed: &[soranet_pq::MlDsaSignature]| {
        compare_distinct(
            &format!("encoded pair, {label}"),
            |i| ordinary(i, &[], inputs[i], signed[i].as_bytes()),
            |i| {
                if i.is_multiple_of(2) {
                    verify_mldsa_pair(
                        suite,
                        [keys[i].public_key(), keys[i + 1].public_key()],
                        [inputs[i], inputs[i + 1]],
                        [signed[i].as_bytes(), signed[i + 1].as_bytes()],
                    )
                    .unwrap();
                }
            },
        );
        compare_distinct(
            &format!("prepared pair, {label}"),
            |i| {
                prepared[i]
                    .verify(&[], inputs[i], signed[i].as_bytes())
                    .unwrap();
            },
            |i| {
                if i.is_multiple_of(2) {
                    MlDsaPreparedVerifyingKey::verify_pair(
                        [&prepared[i], &prepared[i + 1]],
                        [inputs[i], inputs[i + 1]],
                        [signed[i].as_bytes(), signed[i + 1].as_bytes()],
                    )
                    .unwrap();
                }
            },
        );
    };
    paired("32 B", &digests, &signatures);
    for (label, lengths) in [
        ("64 KiB", [65536, 65536]),
        ("48 and 64 KiB", [49152, 65536]),
        ("32 B and 64 KiB", [32, 65536]),
    ] {
        let payloads: Vec<_> = (1..=CASES)
            .map(|i| vec![i; lengths[usize::from(i) % 2]])
            .collect();
        let inputs: Vec<_> = payloads.iter().map(Vec::as_slice).collect();
        let signed: Vec<_> = (0..keys.len())
            .map(|i| sign(i, i, &[], inputs[i]))
            .collect();
        paired(label, &inputs, &signed);
    }
}

fn report_wall_time(label: &str, elapsed: &mut [Duration]) {
    elapsed.sort_unstable();
    let below = elapsed.partition_point(|&t| t < Duration::from_micros(30));
    println!(
        "{label:32} p50 {:8.3} us   p95 {:8.3} us   p99 {:8.3} us   ({} calls, {below} below 30 us)",
        elapsed[elapsed.len() / 2].as_secs_f64() * 1e6,
        elapsed[(95 * elapsed.len()).div_ceil(100) - 1].as_secs_f64() * 1e6,
        elapsed[(99 * elapsed.len()).div_ceil(100) - 1].as_secs_f64() * 1e6,
        elapsed.len(),
    );
}

// Use each encoded key exactly once per verifier. Keep generation, signing, uniqueness
// checks and the permutation of indices outside the timed region.
fn fresh_keys_87() {
    const SUITE: MlDsaSuite = MlDsaSuite::MlDsa87;
    let mut keys = std::collections::BTreeSet::new();
    let corpus: Vec<_> = (0..4096_u32)
        .map(|id| {
            let seed = blake3::hash(&id.to_le_bytes());
            let key = generate_mldsa_keypair_from_fips_seed(SUITE, seed.as_bytes()).unwrap();
            let pk = key.public_key().to_vec();
            assert!(keys.insert(*blake3::hash(&pk).as_bytes()));
            let message = *blake3::hash(&id.to_be_bytes().repeat(2)).as_bytes();
            let signature =
                sign_mldsa_deterministic(SUITE, key.secret_key(), &[], &message).unwrap();
            (pk, message, signature)
        })
        .collect();
    let mut elapsed = Vec::with_capacity(corpus.len());
    // An odd stride is relatively prime to the power-of-two corpus size.
    for i in 0..corpus.len() {
        let (pk, message, signature) = &corpus[(i * 1619 + 7) % corpus.len()];
        let start = std::time::Instant::now();
        verify_mldsa(SUITE, black_box(pk), &[], message, signature.as_bytes()).unwrap();
        elapsed.push(start.elapsed());
    }
    report_wall_time("ML-DSA-87 fresh keys, 32 B", &mut elapsed);
    #[cfg(all(feature = "simd", target_arch = "aarch64"))]
    if std::arch::is_aarch64_feature_detected!("sha3") {
        for limit in 1..=4 {
            let mut verifier = soranet_pq::MlDsa87Verifier::with_helper_limit(limit).unwrap();
            elapsed.clear();
            for i in 0..corpus.len() {
                let (pk, message, signature) = &corpus[(i * 1619 + 7) % corpus.len()];
                let start = std::time::Instant::now();
                verifier
                    .verify(black_box(pk), &[], message, signature.as_bytes())
                    .unwrap();
                elapsed.push(start.elapsed());
            }
            report_wall_time(
                &format!("ML-DSA-87 fresh, limit {limit}, 32 B"),
                &mut elapsed,
            );
        }
    }
}

fn main() {
    let clock = if cfg!(any(target_os = "linux", target_os = "macos")) {
        "thread CPU"
    } else {
        "wall"
    };
    println!("Median of {SAMPLES} paired passes over {CASES} valid signatures ({clock} time)");
    suite_benchmark::<ml_dsa::MlDsa44>(MlDsaSuite::MlDsa44);
    suite_benchmark::<ml_dsa::MlDsa65>(MlDsaSuite::MlDsa65);
    suite_benchmark::<ml_dsa::MlDsa87>(MlDsaSuite::MlDsa87);
    fresh_keys_87();
}
