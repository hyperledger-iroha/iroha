//! Benchmarks for Ed25519 parse and verification hot paths.
use criterion::{BatchSize, Criterion};
use iroha_crypto::{
    Algorithm, Ed25519BatchScratch, Ed25519ParsedPublicKey, KeyPair, PrivateKey, PublicKey,
    Signature, ed25519_parse_public_key, ed25519_parse_signature, ed25519_public_key_is_valid,
    ed25519_verify_batch_preparsed_deterministic,
    ed25519_verify_batch_preparsed_deterministic_with_scratch, verify_ed25519_signature_borrowed,
    verify_signature_for_admission,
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
/// Exercise the full individual equation on both sides of the per-thread table limit.
/// Evidence verification bypasses the signature success cache even on repeated tuples.
fn bench_equation_evidence(c: &mut Criterion) {
    let cases: Vec<_> = (1..=256_u16)
        .map(|seed| {
            let pair = seeded_keypair(seed);
            let key = ed25519_parse_public_key(checked_ed25519_public_key_payload(&pair)).unwrap();
            let mut message = [0; 32];
            message[..2].copy_from_slice(&seed.to_le_bytes());
            let signature = checked_signature(pair.private_key(), &message);
            (key, message, signature)
        })
        .collect();
    for count in [1, 2, 64, 128, 256] {
        let mut inputs = cases[..count].iter().cycle();
        c.bench_function(&format!("ed25519/equation_evidence/keys/{count}"), |b| {
            b.iter(|| {
                let (key, message, signature) = inputs.next().unwrap();
                key.verify_equation_for_evidence(black_box(message), black_box(signature.payload()))
                    .unwrap()
            })
        });
    }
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
/// Keep the hit tuple fixed and sign each miss outside the timed section.
fn bench_batch_cache_misses(c: &mut Criterion) {
    let pair = seeded_keypair(87);
    let key = ed25519_parse_public_key(checked_ed25519_public_key_payload(&pair)).unwrap();
    let keys = [key; 256];
    let cached_message = [0xa5_u8; 32];
    let cached_proof = checked_signature(pair.private_key(), &cached_message);
    let mut counter = 0_u64;
    cached_proof
        .verify(pair.public_key(), &cached_message)
        .unwrap();
    let messages = [cached_message.as_slice(); 256];
    let signatures = [cached_proof.payload(); 256];
    c.bench_function("ed25519/batch_256/fresh_scratch_all_cached", |b| {
        b.iter(|| {
            ed25519_verify_batch_preparsed_deterministic(
                black_box(&messages),
                black_box(&signatures),
                black_box(&keys),
            )
            .unwrap()
        })
    });
    let wrong_message = [0x33; 32];
    let mut wrong_messages = messages;
    wrong_messages[128] = &wrong_message;
    c.bench_function("ed25519/batch_256/fresh_scratch_one_wrong_message", |b| {
        b.iter(|| {
            assert!(
                ed25519_verify_batch_preparsed_deterministic(
                    black_box(&wrong_messages),
                    black_box(&signatures),
                    black_box(&keys),
                )
                .is_err()
            )
        })
    });
    c.bench_function("ed25519/batch_256/fresh_scratch_one_miss", |b| {
        b.iter_batched(
            || {
                cached_proof
                    .verify(pair.public_key(), &cached_message)
                    .unwrap();
                counter += 1;
                let mut fresh = [0_u8; 32];
                fresh[..8].copy_from_slice(&counter.to_le_bytes());
                let proof = checked_signature(pair.private_key(), &fresh);
                (fresh, proof)
            },
            |(fresh, proof)| {
                let mut messages = messages;
                let mut signatures = signatures;
                messages[128] = &fresh;
                signatures[128] = proof.payload();
                ed25519_verify_batch_preparsed_deterministic(
                    black_box(&messages),
                    black_box(&signatures),
                    black_box(&keys),
                )
                .unwrap()
            },
            BatchSize::SmallInput,
        )
    });
}
/// Distinct signed 32-byte transaction-hash messages.
///
/// The pool is much larger than the bounded thread-local success caches, so cycling
/// through it measures the uncached verification work every new transaction pays.
struct UncachedPool {
    public_keys: Vec<PublicKey>,
    parsed_public_keys: Vec<Ed25519ParsedPublicKey>,
    messages: Vec<[u8; 32]>,
    signatures: Vec<Signature>,
}
const UNCACHED_POOL_SIZE: usize = 1 << 16;
const UNCACHED_POOL_KEYS: usize = 64;
fn uncached_pool() -> UncachedPool {
    let keypairs = (0..UNCACHED_POOL_KEYS)
        .map(|idx| seeded_keypair(u16::try_from(idx + 1).expect("seed fits u16")))
        .collect::<Vec<_>>();
    let mut pool = UncachedPool {
        public_keys: Vec::with_capacity(UNCACHED_POOL_SIZE),
        parsed_public_keys: Vec::with_capacity(UNCACHED_POOL_SIZE),
        messages: Vec::with_capacity(UNCACHED_POOL_SIZE),
        signatures: Vec::with_capacity(UNCACHED_POOL_SIZE),
    };
    for idx in 0..UNCACHED_POOL_SIZE {
        let keypair = &keypairs[idx % UNCACHED_POOL_KEYS];
        let mut message = [0_u8; 32];
        message[..8].copy_from_slice(&u64::try_from(idx).expect("index fits u64").to_le_bytes());
        message[8..16].copy_from_slice(b"txperf-f");
        pool.signatures
            .push(checked_signature(keypair.private_key(), &message));
        pool.public_keys.push(keypair.public_key().clone());
        pool.parsed_public_keys.push(
            ed25519_parse_public_key(checked_ed25519_public_key_payload(keypair))
                .expect("parse pool public key"),
        );
        pool.messages.push(message);
    }
    pool
}
fn bench_uncached_verify(c: &mut Criterion) {
    let pool = uncached_pool();
    let len = pool.messages.len();
    let mut cursor = 0usize;
    c.bench_function("ed25519/uncached/admission_signature_relation", |b| {
        b.iter(|| {
            let idx = cursor % len;
            cursor = cursor.wrapping_add(1);
            verify_signature_for_admission(
                black_box(&pool.signatures[idx]),
                black_box(&pool.public_keys[idx]),
                black_box(&pool.messages[idx]),
            )
            .unwrap();
        })
    });
    c.bench_function("ed25519/uncached/signature_verify", |b| {
        b.iter(|| {
            let idx = cursor % len;
            cursor = cursor.wrapping_add(1);
            pool.signatures[idx]
                .verify(
                    black_box(&pool.public_keys[idx]),
                    black_box(&pool.messages[idx]),
                )
                .unwrap();
        })
    });
    c.bench_function("ed25519/uncached/preparsed_single", |b| {
        b.iter(|| {
            let idx = cursor % len;
            cursor = cursor.wrapping_add(1);
            ed25519_verify_batch_preparsed_deterministic(
                black_box(&[pool.messages[idx].as_slice()]),
                black_box(&[pool.signatures[idx].payload()]),
                black_box(&[pool.parsed_public_keys[idx]]),
            )
            .unwrap();
        })
    });
    let message_refs: Vec<_> = pool.messages.iter().map(<[u8; 32]>::as_slice).collect();
    let signature_refs: Vec<_> = pool.signatures.iter().map(Signature::payload).collect();
    for &count in &[16usize, 64, 256] {
        let mut scratch = Ed25519BatchScratch::default();
        let mut start = 0usize;
        c.bench_function(&format!("ed25519/uncached/batch_preparsed/{count}"), |b| {
            b.iter(|| {
                if start + count > len {
                    start = 0;
                }
                let range = start..start + count;
                start += count;
                ed25519_verify_batch_preparsed_deterministic_with_scratch(
                    black_box(&message_refs[range.clone()]),
                    black_box(&signature_refs[range.clone()]),
                    black_box(&pool.parsed_public_keys[range]),
                    &mut scratch,
                )
                .unwrap();
            })
        });
    }
    c.bench_function("ed25519/uncached/parse_signature", |b| {
        b.iter(|| {
            let idx = cursor % len;
            cursor = cursor.wrapping_add(1);
            black_box(ed25519_parse_signature(black_box(pool.signatures[idx].payload())).unwrap())
        })
    });
    let key_bytes = pool
        .parsed_public_keys
        .iter()
        .take(UNCACHED_POOL_KEYS)
        .map(|key| *key.as_bytes())
        .collect::<Vec<_>>();
    c.bench_function("ed25519/uncached/public_key_is_valid", |b| {
        b.iter(|| {
            let idx = cursor % key_bytes.len();
            cursor = cursor.wrapping_add(1);
            assert!(ed25519_public_key_is_valid(black_box(&key_bytes[idx])));
        })
    });
}
fn main() {
    let mut c = Criterion::default().configure_from_args();
    bench_public_key_parse(&mut c);
    bench_single_verify(&mut c);
    bench_equation_evidence(&mut c);
    bench_batch_verify(&mut c);
    bench_batch_cache_misses(&mut c);
    bench_uncached_verify(&mut c);
    c.final_summary();
}
