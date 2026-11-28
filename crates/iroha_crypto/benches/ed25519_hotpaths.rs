//! Benchmarks for Ed25519 parse and verification hot paths.
use criterion::{BatchSize, Criterion};
use iroha_crypto::{
    Algorithm, Ed25519BatchScratch, KeyPair, PrivateKey, Signature, ed25519_parse_public_key,
    ed25519_public_key_is_valid, ed25519_verify_batch_preparsed_deterministic_with_scratch,
    verify_ed25519_signature_borrowed,
};
use std::hint::black_box;
fn seeded_keypair(seed: u16) -> KeyPair {
    let mut bytes = [0x55; 32];
    bytes[..2].copy_from_slice(&seed.to_le_bytes());
    KeyPair::try_from_seed(bytes.to_vec(), Algorithm::Ed25519)
        .expect("bench Ed25519 seeded keypair should be valid")
}
fn checked_signature(private_key: &PrivateKey, message: &[u8]) -> Signature {
    Signature::try_new(private_key, message).expect("bench Ed25519 signature should succeed")
}
fn checked_ed25519_public_key_payload(keypair: &KeyPair) -> &[u8] {
    let (algorithm, payload) = keypair
        .public_key()
        .try_to_bytes()
        .expect("bench Ed25519 public key must be well-formed");
    assert_eq!(algorithm, Algorithm::Ed25519);
    payload
}
fn bench_public_key_parse(c: &mut Criterion) {
    let warm = seeded_keypair(7);
    let warm_payload = checked_ed25519_public_key_payload(&warm);
    ed25519_parse_public_key(warm_payload).expect("warm public key parse");
    c.bench_function("ed25519/public_key_parse/warm_same_key", |b| {
        b.iter(|| black_box(ed25519_parse_public_key(black_box(warm_payload)).unwrap()))
    });
    let bytes = warm_payload.try_into().unwrap();
    c.bench_function("ed25519/public_key_parse/uncached", |b| {
        b.iter(|| assert!(ed25519_public_key_is_valid(black_box(bytes))))
    });
    let keys = (0..256)
        .map(seeded_keypair)
        .map(|keypair| checked_ed25519_public_key_payload(&keypair).to_vec())
        .collect::<Vec<_>>();
    c.bench_function("ed25519/public_key_parse/many_keys", |b| {
        b.iter(|| {
            for payload in &keys {
                black_box(ed25519_parse_public_key(black_box(payload)).unwrap());
            }
        })
    });
}
fn bench_single_verify(c: &mut Criterion) {
    let keypair = seeded_keypair(11);
    let message = b"iroha-ed25519-hotpath-message";
    c.bench_function("ed25519/sign/single", |b| {
        b.iter(|| checked_signature(black_box(keypair.private_key()), black_box(message)))
    });
    let signature = checked_signature(keypair.private_key(), message);
    let public_bytes = checked_ed25519_public_key_payload(&keypair)
        .try_into()
        .unwrap();
    let signature_bytes = signature.payload().try_into().unwrap();
    c.bench_function("ed25519/verify/borrowed_uncached", |b| {
        b.iter(|| {
            verify_ed25519_signature_borrowed(
                black_box(public_bytes),
                black_box(signature_bytes),
                black_box(message),
            )
            .unwrap()
        })
    });
    let mut counter = 0u64;
    c.bench_function("ed25519/verify/fresh_signature_warm_key", |b| {
        b.iter_batched(
            || {
                counter += 1;
                let mut message = [0u8; 32];
                message[..8].copy_from_slice(&counter.to_le_bytes());
                (message, checked_signature(keypair.private_key(), &message))
            },
            |(message, signature)| {
                signature
                    .verify(black_box(keypair.public_key()), black_box(&message))
                    .unwrap()
            },
            BatchSize::SmallInput,
        )
    });
    c.bench_function("ed25519/verify/single", |b| {
        b.iter(|| {
            signature
                .verify(black_box(keypair.public_key()), black_box(message))
                .unwrap();
            black_box(())
        })
    });
    let cache_message = [0x42_u8; 32];
    let cache_signature = checked_signature(keypair.private_key(), &cache_message);
    cache_signature
        .verify(keypair.public_key(), &cache_message)
        .expect("prime exact verify cache");
    c.bench_function("ed25519/verify/exact_32_byte_cache_hit", |b| {
        b.iter(|| {
            cache_signature
                .verify(black_box(keypair.public_key()), black_box(&cache_message))
                .unwrap();
            black_box(())
        })
    });
}
fn bench_batch_verify(c: &mut Criterion) {
    for &count in &[16usize, 64, 256] {
        let keypairs = (0..count)
            .map(|idx| seeded_keypair(u16::try_from(idx).expect("seed fits u16")))
            .collect::<Vec<_>>();
        let messages = (0..count)
            .map(|idx| format!("iroha-ed25519-batch-message-{idx}").into_bytes())
            .collect::<Vec<_>>();
        let signatures = keypairs
            .iter()
            .zip(messages.iter())
            .map(|(keypair, message)| {
                checked_signature(keypair.private_key(), message)
                    .payload()
                    .to_vec()
            })
            .collect::<Vec<_>>();
        let parsed_public_keys = keypairs
            .iter()
            .map(|keypair| {
                let payload = checked_ed25519_public_key_payload(keypair);
                ed25519_parse_public_key(payload).expect("parse batch public key")
            })
            .collect::<Vec<_>>();
        let message_refs = messages.iter().map(Vec::as_slice).collect::<Vec<_>>();
        let signature_refs = signatures.iter().map(Vec::as_slice).collect::<Vec<_>>();
        let mut scratch = Ed25519BatchScratch::default();
        c.bench_function(&format!("ed25519/verify_batch_preparsed/{count}"), |b| {
            b.iter(|| {
                ed25519_verify_batch_preparsed_deterministic_with_scratch(
                    black_box(&message_refs),
                    black_box(&signature_refs),
                    black_box(&parsed_public_keys),
                    black_box(&mut scratch),
                )
                .unwrap();
                black_box(())
            })
        });
    }
}
fn main() {
    let mut c = Criterion::default().configure_from_args();
    bench_public_key_parse(&mut c);
    bench_single_verify(&mut c);
    bench_batch_verify(&mut c);
    c.final_summary();
}
