//! Paired valid-signature benchmarks against the previous one-shot RustCrypto verifier.

use ml_dsa::{EncodedSignature, EncodedVerifyingKey, MlDsaParams, Signature, VerifyingKey};
use soranet_pq::{
    HedgedRngSeed, MlDsaPreparedVerifyingKey, MlDsaSuite, deterministic_chacha20_rng,
    generate_mldsa_keypair_from_fips_seed, sign_mldsa, verify_mldsa,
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

fn suite_benchmark<P: MlDsaParams>(suite: MlDsaSuite) {
    println!("{suite:?}");
    let keys: Vec<_> = (1..=CASES)
        .map(|i| generate_mldsa_keypair_from_fips_seed(suite, &[i; 32]).unwrap())
        .collect();
    let messages: Vec<_> = (1..=CASES).map(|i| [i; 128]).collect();
    let sign = |key: usize, i: usize| {
        let mut rng = deterministic_chacha20_rng(
            HedgedRngSeed::from_entropy([u8::try_from(i + 1).unwrap(); 32]),
            b"soranet-pq:valid-verification",
        );
        sign_mldsa(
            suite,
            keys[key].secret_key(),
            CONTEXT,
            &messages[i],
            &mut rng,
        )
        .unwrap()
    };
    let distinct: Vec<_> = (0..keys.len()).map(|i| sign(i, i)).collect();
    let repeated: Vec<_> = (0..keys.len()).map(|i| sign(0, i)).collect();

    // Match the prior public API including its encoded-material admission checks.
    let previous = |i: usize, key: usize, signature: &[u8]| {
        let pk = keys[key].public_key();
        suite.validate_public_key(pk).unwrap();
        suite.validate_signature(signature).unwrap();
        let sig =
            Signature::<P>::decode(<&EncodedSignature<P>>::try_from(signature).unwrap()).unwrap();
        let vk = VerifyingKey::<P>::decode(<&EncodedVerifyingKey<P>>::try_from(pk).unwrap());
        assert!(vk.verify_with_context(&messages[i], CONTEXT, &sig));
    };
    let ordinary = |i: usize, key: usize, signature: &[u8]| {
        verify_mldsa(
            suite,
            keys[key].public_key(),
            CONTEXT,
            &messages[i],
            signature,
        )
        .unwrap();
    };
    let prepared = MlDsaPreparedVerifyingKey::new(suite, keys[0].public_key()).unwrap();
    compare(
        "distinct keys, one-shot",
        |i| previous(i, i, distinct[i].as_bytes()),
        |i| ordinary(i, i, distinct[i].as_bytes()),
    );
    compare(
        "same key, one-shot",
        |i| previous(i, 0, repeated[i].as_bytes()),
        |i| ordinary(i, 0, repeated[i].as_bytes()),
    );
    compare(
        "same key, prepared vs one-shot",
        |i| previous(i, 0, repeated[i].as_bytes()),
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
}
