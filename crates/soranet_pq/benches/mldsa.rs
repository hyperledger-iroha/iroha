//! End-to-end FIPS 204 timings over a repeatable corpus, including signing retries.

use std::{hint::black_box, time::Instant};

use soranet_pq::{
    HedgedRngSeed, MlDsaSuite, deterministic_chacha20_rng, generate_mldsa_keypair_from_fips_seed,
    mldsa_public_key_from_secret_key, sign_mldsa, verify_mldsa,
};

const CASES: u8 = 64;

fn measure(label: &str, mut run: impl FnMut(usize)) {
    let mut samples = [0.0; 7];
    for sample in &mut samples {
        let start = Instant::now();
        for index in 0..usize::from(CASES) {
            run(index);
        }
        *sample = start.elapsed().as_secs_f64() * 1e6 / f64::from(CASES);
    }
    samples.sort_by(f64::total_cmp);
    println!("{label:24} {:8.1} us/op", samples[samples.len() / 2]);
}

fn main() {
    let messages: Vec<_> = (1..=CASES).map(|index| [index; 128]).collect();
    for suite in [
        MlDsaSuite::MlDsa44,
        MlDsaSuite::MlDsa65,
        MlDsaSuite::MlDsa87,
    ] {
        println!("{suite:?}");
        let seeds: Vec<_> = (1..=CASES).map(|index| [index; 32]).collect();
        let keys: Vec<_> = seeds
            .iter()
            .map(|seed| generate_mldsa_keypair_from_fips_seed(suite, seed).unwrap())
            .collect();
        let sign = |index: usize| {
            let mut rng = deterministic_chacha20_rng(
                HedgedRngSeed::from_entropy(seeds[index]),
                b"soranet-pq:mldsa-benchmark",
            );
            sign_mldsa(
                suite,
                keys[index].secret_key(),
                b"bench",
                &messages[index],
                &mut rng,
            )
            .unwrap()
        };
        let signatures: Vec<_> = (0..usize::from(CASES)).map(sign).collect();
        let mut digest = blake3::Hasher::new();
        for (key, signature) in keys.iter().zip(&signatures) {
            digest.update(key.public_key());
            digest.update(key.secret_key());
            digest.update(signature.as_bytes());
        }
        println!("fixture digest {}", digest.finalize());
        let malformed: Vec<_> = signatures
            .iter()
            .map(|signature| {
                let mut bytes = signature.as_bytes().to_vec();
                *bytes.last_mut().unwrap() = 255;
                bytes
            })
            .collect();
        measure("key generation", |index| {
            black_box(generate_mldsa_keypair_from_fips_seed(suite, &seeds[index]).unwrap());
        });
        measure("public key recovery", |index| {
            black_box(mldsa_public_key_from_secret_key(suite, keys[index].secret_key()).unwrap());
        });
        measure("sign", |index| {
            black_box(sign(index));
        });
        measure("verify", |index| {
            verify_mldsa(
                suite,
                keys[index].public_key(),
                b"bench",
                &messages[index],
                signatures[index].as_bytes(),
            )
            .unwrap();
        });
        measure("reject malformed hint", |index| {
            black_box(
                verify_mldsa(
                    suite,
                    keys[index].public_key(),
                    b"bench",
                    &messages[index],
                    &malformed[index],
                )
                .unwrap_err(),
            );
        });
    }
}
