//! Criterion benchmarks comparing SM2/SM3/SM4 primitives against baseline algorithms.
#![cfg(feature = "sm")]
use chacha20poly1305::{
    ChaCha20Poly1305, KeyInit, Nonce, Tag,
    aead::{AeadInOut, inout::InOutBuf},
};
use criterion::{BenchmarkId, Criterion, Throughput};
use iroha_crypto::{
    Algorithm, KeyPair, PrivateKey, PublicKey, Signature,
    sm::{Sm2PrivateKey, Sm2PublicKey, Sm3Digest, Sm4Key, SmIntrinsicPolicy},
};
use sha2::{Digest, Sha256};
use std::{hint::black_box, time::Duration};
fn checked_signature(private_key: &PrivateKey, message: &[u8]) -> Signature {
    Signature::try_new(private_key, message).expect("bench Ed25519 signature should succeed")
}
/// Compares deterministic SM2 signing/verification performance with Ed25519.
fn bench_sm2_vs_ed25519(c: &mut Criterion) {
    let mut sign_group = c.benchmark_group("sm2_vs_ed25519_sign");
    sign_group.sample_size(60);
    sign_group.measurement_time(Duration::from_secs(6));
    let message = b"iroha sm2 benchmark payload";
    let sm2_private = Sm2PrivateKey::from_seed(
        iroha_crypto::sm::Sm2PublicKey::default_distid(),
        b"iroha-sm2-bench-seed",
    )
    .expect("SM2 seed must produce a valid key");
    let sm2_public = sm2_private.public_key();
    sign_group.bench_function("sm2_sign", |b| {
        b.iter(|| {
            black_box(sm2_private.sign(black_box(message)));
        });
    });
    let ed_pair = KeyPair::try_from_seed(b"iroha-ed25519-bench-seed".to_vec(), Algorithm::Ed25519)
        .expect("bench Ed25519 seeded keypair should be valid");
    let ed_private = ed_pair.private_key().clone();
    sign_group.bench_function("ed25519_sign", |b| {
        b.iter(|| {
            black_box(checked_signature(&ed_private, black_box(message)));
        });
    });
    sign_group.finish();
    let mut keygen = c.benchmark_group("sm2_key_derivation");
    let seed = b"iroha-sm2-bench-seed";
    let pair = KeyPair::try_from_seed(seed.to_vec(), Algorithm::Sm2).unwrap();
    keygen.bench_function("seeded_pair", |b| {
        b.iter(|| KeyPair::try_from_seed(black_box(seed).to_vec(), Algorithm::Sm2).unwrap())
    });
    keygen.bench_function("compact_public", |b| {
        b.iter(|| PublicKey::from_private_key(black_box(pair.private_key())).unwrap())
    });
    keygen.finish();
    let mut verify_group = c.benchmark_group("sm2_vs_ed25519_verify");
    verify_group.sample_size(60);
    verify_group.measurement_time(Duration::from_secs(6));
    let sm2_signature = sm2_private.sign(message);
    verify_group.bench_function(BenchmarkId::new("verify", "sm2"), |b| {
        b.iter(|| {
            sm2_public
                .verify(black_box(message), black_box(&sm2_signature))
                .expect("SM2 signature should verify");
        });
    });
    let ed_public = ed_pair.public_key().clone();
    let ed_signature = checked_signature(&ed_private, message);
    verify_group.bench_function(BenchmarkId::new("verify", "ed25519"), |b| {
        b.iter(|| {
            ed_signature
                .verify(&ed_public, black_box(message))
                .expect("Ed25519 signature should verify");
        });
    });
    verify_group.finish();

    c.bench_function("sm2_signature_der", |b| {
        b.iter(|| black_box(&sm2_signature).try_as_der().unwrap());
    });

    let mut export = c.benchmark_group("sm2_key_export");
    export.bench_function("prefixed_text", |b| {
        b.iter(|| black_box(&sm2_public).try_to_prefixed_string().unwrap())
    });
    let long_id_key =
        Sm2PublicKey::from_sec1_bytes("z".repeat(8191), &sm2_public.to_sec1_bytes(false)).unwrap();
    export.bench_function("prefixed_text_max_id", |b| {
        b.iter(|| black_box(&long_id_key).try_to_prefixed_string().unwrap())
    });
    export.bench_function("public_der", |b| {
        b.iter(|| black_box(&sm2_public).to_public_key_der().unwrap())
    });
    export.bench_function("public_pem", |b| {
        b.iter(|| black_box(&sm2_public).to_public_key_pem().unwrap())
    });
    for (label, key) in [("default_id", &sm2_public), ("max_id", &long_id_key)] {
        let raw = iroha_crypto::sm::encode_sm2_private_key_payload(
            key.distid(),
            &sm2_private.secret_bytes(),
        )
        .unwrap();
        let exposed =
            iroha_crypto::ExposedPrivateKey(PrivateKey::from_bytes(Algorithm::Sm2, &raw).unwrap());
        export.bench_function(BenchmarkId::new("private_bare", label), |b| {
            b.iter(|| black_box(&exposed).try_to_multihash_string().unwrap())
        });
        export.bench_function(BenchmarkId::new("private_prefixed", label), |b| {
            b.iter(|| black_box(&exposed).try_to_prefixed_string().unwrap())
        });
    }
    export.finish();

    let literal = hex::encode(sm2_signature.as_bytes());
    c.bench_function("sm2_signature_from_hex", |b| {
        b.iter(|| iroha_crypto::Sm2Signature::from_hex(black_box(&literal)).unwrap())
    });

    let mut import = c.benchmark_group("sm2_key_import");
    for (label, key) in [("default_id", &sm2_public), ("max_id", &long_id_key)] {
        for (form, compressed) in [("sec1_hex", false), ("sec1_hex_compressed", true)] {
            let text = hex::encode(key.to_sec1_bytes(compressed));
            import.bench_function(BenchmarkId::new(form, label), |b| {
                b.iter(|| Sm2PublicKey::from_hex(key.distid(), black_box(&text)).unwrap())
            });
        }
        let encoded = key.try_to_prefixed_string().unwrap();
        import.bench_function(BenchmarkId::new("public", label), |b| {
            b.iter(|| black_box(encoded.as_str()).parse::<PublicKey>().unwrap())
        });
        let envelope = iroha_crypto::sm::encode_sm2_public_key_payload(
            key.distid(),
            &key.to_sec1_bytes(false),
        )
        .unwrap();
        let raw = hex::encode(&envelope);
        import.bench_function(BenchmarkId::new("public_raw_hex", label), |b| {
            b.iter(|| PublicKey::from_hex(Algorithm::Sm2, black_box(&raw)).unwrap())
        });
        let payload = iroha_crypto::sm::encode_sm2_private_key_payload(
            key.distid(),
            &sm2_private.secret_bytes(),
        )
        .unwrap();
        let private = PrivateKey::from_bytes(Algorithm::Sm2, &payload).unwrap();
        let encoded = iroha_crypto::ExposedPrivateKey(private)
            .try_to_prefixed_string()
            .unwrap();
        import.bench_function(BenchmarkId::new("private", label), |b| {
            b.iter(|| black_box(encoded.as_str()).parse::<PrivateKey>().unwrap())
        });
    }
    let raw_sig = hex::encode(sm2_signature.as_bytes());
    import.bench_function("checked_signature_hex", |b| {
        b.iter(|| Signature::try_from_hex(black_box(&raw_sig)).unwrap())
    });
    import.finish();

    let malformed = iroha_crypto::Sm2Signature {
        r: [0; 32],
        s: [0; 32],
    };
    let mut reject = c.benchmark_group("sm2_reject_zero_scalar");
    for (label, key) in [("default_id", &sm2_public), ("max_id", &long_id_key)] {
        reject.bench_function(label, |b| {
            b.iter(|| {
                key.verify(black_box(message), black_box(&malformed))
                    .unwrap_err()
            })
        });
    }
    reject.finish();

    let mut identity_group = c.benchmark_group("sm2_identity");
    let sec1 = sm2_public.to_sec1_bytes(false);
    for (label, distid) in [
        ("standard", iroha_crypto::sm::Sm2PublicKey::DEFAULT_DISTID),
        ("custom", "1234567812345679"),
    ] {
        let payload = iroha_crypto::sm::encode_sm2_public_key_payload(distid, &sec1)
            .expect("valid SM2 payload");
        identity_group.bench_function(BenchmarkId::new("compute_z", label), |b| {
            b.iter(|| sm2_public.compute_z(black_box(distid)).unwrap());
        });
        identity_group.bench_function(BenchmarkId::new("parse_compact", label), |b| {
            b.iter(|| {
                iroha_crypto::PublicKey::from_bytes(Algorithm::Sm2, black_box(&payload)).unwrap()
            });
        });
    }
    identity_group.finish();
}
/// Measures SM3 hashing throughput against SHA-256 on typical payloads.
fn bench_sm3_vs_sha256(c: &mut Criterion) {
    let mut group = c.benchmark_group("sm3_vs_sha256_hash");
    group.sample_size(80);
    group.measurement_time(Duration::from_secs(6));
    let payload = vec![0xA5; 4096];
    group.throughput(Throughput::Bytes(payload.len() as u64));
    group.bench_function("sm3_hash", |b| {
        b.iter(|| {
            black_box(Sm3Digest::hash(black_box(&payload)));
        });
    });
    group.bench_function("sha256_hash", |b| {
        b.iter(|| {
            let mut hasher = Sha256::new();
            hasher.update(black_box(&payload));
            black_box(hasher.finalize());
        });
    });
    group.finish();
}
/// Evaluates SM4-GCM seal/open speed relative to ChaCha20-Poly1305.
fn bench_sm4_vs_chacha20poly1305(c: &mut Criterion) {
    let mut encrypt_group = c.benchmark_group("sm4_vs_chacha20poly1305_encrypt");
    encrypt_group.sample_size(80);
    encrypt_group.measurement_time(Duration::from_secs(6));
    let sm4_key = Sm4Key::new([0x11; 16]);
    let sm4_nonce = [0x22; 12];
    let aad = [0x33; 16];
    let plaintext = vec![0x44; 1024];
    encrypt_group.throughput(Throughput::Bytes(plaintext.len() as u64));
    encrypt_group.bench_function("sm4_gcm_encrypt", |b| {
        b.iter(|| {
            let (cipher, tag) = sm4_key
                .encrypt_gcm(
                    black_box(&sm4_nonce),
                    black_box(&aad),
                    black_box(&plaintext),
                )
                .expect("SM4-GCM encryption should succeed");
            black_box((cipher, tag));
        });
    });
    let chacha = ChaCha20Poly1305::new_from_slice(&[0x55; 32])
        .expect("ChaCha20-Poly1305 key should be valid");
    let chacha_nonce = Nonce::from([0x66; 12]);
    encrypt_group.bench_function("chacha20poly1305_encrypt", |b| {
        b.iter(|| {
            let mut buffer = black_box(plaintext.clone());
            let mut inout = InOutBuf::from(buffer.as_mut_slice());
            let tag = chacha
                .encrypt_inout_detached(&chacha_nonce, black_box(&aad), inout.reborrow())
                .expect("ChaCha20-Poly1305 encryption should succeed");
            black_box((buffer, tag));
        });
    });
    encrypt_group.finish();
    let (sm4_cipher, sm4_tag) = sm4_key
        .encrypt_gcm(&sm4_nonce, &aad, &plaintext)
        .expect("SM4-GCM encryption should succeed");
    let mut chacha_cipher = plaintext.clone();
    let mut chacha_buf = InOutBuf::from(chacha_cipher.as_mut_slice());
    let chacha_tag: Tag = chacha
        .encrypt_inout_detached(&chacha_nonce, &aad, chacha_buf.reborrow())
        .expect("ChaCha20-Poly1305 encryption should succeed");
    let mut decrypt_group = c.benchmark_group("sm4_vs_chacha20poly1305_decrypt");
    decrypt_group.sample_size(80);
    decrypt_group.measurement_time(Duration::from_secs(6));
    decrypt_group.throughput(Throughput::Bytes(plaintext.len() as u64));
    decrypt_group.bench_function("sm4_gcm_decrypt", |b| {
        b.iter(|| {
            let plain = sm4_key
                .decrypt_gcm(
                    black_box(&sm4_nonce),
                    black_box(&aad),
                    black_box(&sm4_cipher),
                    black_box(&sm4_tag),
                )
                .expect("SM4-GCM decryption should succeed");
            black_box(plain);
        });
    });
    decrypt_group.bench_function("chacha20poly1305_decrypt", |b| {
        b.iter(|| {
            let mut buffer = chacha_cipher.clone();
            let mut inout = InOutBuf::from(buffer.as_mut_slice());
            chacha
                .decrypt_inout_detached(
                    &chacha_nonce,
                    black_box(&aad),
                    inout.reborrow(),
                    &chacha_tag,
                )
                .expect("ChaCha20-Poly1305 decryption should succeed");
            black_box(buffer);
        });
    });
    decrypt_group.finish();
}
/// Exercises the GCM counter-group boundaries and larger messages through the public API.
fn bench_sm4_gcm_sizes(c: &mut Criterion) {
    let mut group = c.benchmark_group("sm4_gcm_sizes");
    let key = Sm4Key::new([0x11; 16]);
    let nonce = [0x22; 12];
    let aad = [0x33; 16];
    for len in [
        1, 16, 31, 32, 33, 63, 64, 127, 128, 192, 255, 256, 1024, 4097, 65536,
    ] {
        let message = vec![0x44; len];
        let (ciphertext, tag) = key.encrypt_gcm(&nonce, &aad, &message).unwrap();
        group.throughput(Throughput::Bytes(len as u64));
        group.bench_function(BenchmarkId::new("encrypt", len), |b| {
            b.iter(|| key.encrypt_gcm(&nonce, &aad, black_box(&message)).unwrap());
        });
        group.bench_function(BenchmarkId::new("decrypt", len), |b| {
            b.iter(|| {
                key.decrypt_gcm(&nonce, &aad, black_box(&ciphertext), &tag)
                    .unwrap()
            });
        });
    }
    group.finish();
}

/// Measures the public single-block operations including round-key expansion.
fn bench_sm4_block(c: &mut Criterion) {
    let mut group = c.benchmark_group("sm4_block");
    let key = Sm4Key::new([0x51; 16]);
    let plaintext = [0xa2; 16];
    let ciphertext = key.encrypt_block(&plaintext);
    group.throughput(Throughput::Bytes(16));
    group.bench_function("encrypt", |b| {
        b.iter(|| key.encrypt_block(black_box(&plaintext)));
    });
    group.bench_function("decrypt", |b| {
        b.iter(|| key.decrypt_block(black_box(&ciphertext)));
    });
    group.finish();
}

/// Measures CCM with run-time nonce and tag sizes, as selected by the public API.
fn bench_sm4_ccm(c: &mut Criterion) {
    let mut group = c.benchmark_group("sm4_ccm");
    let key = Sm4Key::new([0x11; 16]);
    let nonce: &[u8] = &[0x22; 12];
    let aad = [0x33; 16];
    for len in [
        1, 16, 17, 32, 33, 63, 64, 127, 128, 192, 255, 256, 1024, 65536,
    ] {
        let plaintext = vec![0x44; len];
        group.throughput(Throughput::Bytes(len as u64));
        let (ciphertext, tag) = key.encrypt_ccm(nonce, &aad, &plaintext, 16).unwrap();
        group.bench_function(BenchmarkId::new("encrypt", len), |b| {
            b.iter(|| {
                key.encrypt_ccm(black_box(nonce), &aad, black_box(&plaintext), black_box(16))
                    .unwrap()
            });
        });
        group.bench_function(BenchmarkId::new("decrypt", len), |b| {
            b.iter(|| {
                key.decrypt_ccm(
                    black_box(nonce),
                    &aad,
                    black_box(&ciphertext),
                    black_box(&tag),
                )
                .unwrap()
            });
        });
    }
    group.finish();
}

fn apply_intrinsic_policy_from_env() {
    let raw_policy = match std::env::var("CRYPTO_SM_INTRINSICS") {
        Ok(value) => value,
        Err(_) => return,
    };
    let policy = match raw_policy.trim().to_ascii_lowercase().as_str() {
        "force-enable" | "force_enable" | "enable" | "on" | "true" | "1" => {
            SmIntrinsicPolicy::ForceEnable
        }
        "force-disable" | "force_disable" | "disable" | "off" | "false" | "0" => {
            SmIntrinsicPolicy::ForceDisable
        }
        _ => SmIntrinsicPolicy::Auto,
    };
    iroha_crypto::sm::set_intrinsic_policy(policy);
    eprintln!("sm_perf: applied SM intrinsic policy from CRYPTO_SM_INTRINSICS={raw_policy}");
}
/// Runs the SM performance benchmarks with Criterion's default harness.
fn main() {
    apply_intrinsic_policy_from_env();
    let mut criterion = Criterion::default().configure_from_args();
    bench_sm2_vs_ed25519(&mut criterion);
    bench_sm3_vs_sha256(&mut criterion);
    bench_sm4_block(&mut criterion);
    bench_sm4_gcm_sizes(&mut criterion);
    bench_sm4_vs_chacha20poly1305(&mut criterion);
    bench_sm4_ccm(&mut criterion);
    criterion.final_summary();
}
