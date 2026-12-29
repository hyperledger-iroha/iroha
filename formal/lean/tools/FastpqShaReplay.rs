//! SHA-512 and Ed25519 challenge replay using the workspace's release dependencies.
//! The first row carries a signed fixture. Other rows are hash-only update lists.

use std::io::{self, BufRead};

use curve25519_dalek::scalar::Scalar;
use graviola::{hashing::sha2::Sha512Context, signing::eddsa::Ed25519VerifyingKey};
use sha2::{Digest, Sha512, block_api::compress512};

fn bytes(hex: &str) -> Vec<u8> {
    assert!(hex.is_ascii() && hex.len().is_multiple_of(2));
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hexadecimal byte"))
        .collect()
}

fn hash<'a>(chunks: impl IntoIterator<Item = &'a [u8]>) -> [u8; 64] {
    let mut native = Sha512Context::new();
    let mut portable = Sha512::new();
    for bytes in chunks {
        native.update(bytes);
        portable.update(bytes);
    }
    let digest = native.finish();
    assert_eq!(digest, <[u8; 64]>::from(portable.finalize()));
    digest
}

fn compressed(input: &[u8]) -> [u8; 64] {
    let mut padded = [0_u8; 128];
    padded[..96].copy_from_slice(input);
    padded[96] = 128;
    padded[112..].copy_from_slice(&(96_u128 * 8).to_be_bytes());
    let mut state = [
        0x6a09e667f3bcc908,
        0xbb67ae8584caa73b,
        0x3c6ef372fe94f82b,
        0xa54ff53a5f1d36f1,
        0x510e527fade682d1,
        0x9b05688c2b3e6c1f,
        0x1f83d9abfb41bd6b,
        0x5be0cd19137e2179,
    ];
    compress512(&mut state, &[padded]);
    state
        .map(u64::to_be_bytes)
        .as_flattened()
        .try_into()
        .unwrap()
}

#[cfg(target_arch = "aarch64")]
fn lanes() {
    use std::arch::aarch64::*;

    if !std::arch::is_aarch64_feature_detected!("sha3") {
        return;
    }
    let sample =
        |n: u64| [0, 1].map(|j| (2 * n + j).wrapping_mul(0xab483a7658ffe239) ^ 0xdfb8531638324d8b);
    for i in 0..2048 {
        // SAFETY: SHA3 implies NEON. Each load copies two live u64 words.
        unsafe {
            let a = vld1q_u64(sample(i * 3).as_ptr());
            let b = vld1q_u64(sample(i * 3 + 1).as_ptr());
            let c = vld1q_u64(sample(i * 3 + 2).as_ptr());
            for v in [
                vsha512hq_u64(a, b, c),
                vsha512h2q_u64(a, b, c),
                vsha512su0q_u64(a, b),
                vsha512su1q_u64(a, b, c),
            ] {
                println!("{} {}", vgetq_lane_u64::<0>(v), vgetq_lane_u64::<1>(v));
            }
        }
    }
}

fn main() {
    #[cfg(target_arch = "x86_64")]
    assert!(
        std::is_x86_feature_detected!("bmi2")
            && std::is_x86_feature_detected!("adx")
            && std::is_x86_feature_detected!("ssse3")
    );
    assert!(graviola::util::is_cpu_supported());
    for (i, line) in io::stdin().lock().lines().enumerate() {
        let mut row: Vec<_> = line.expect("row").split('\t').map(bytes).collect();
        if i == 0 {
            let [sig, key, msg] = row.as_mut_slice() else {
                panic!("signed row")
            };
            Ed25519VerifyingKey::from_bytes(key)
                .unwrap()
                .verify(sig, msg)
                .unwrap();
            sig.truncate(32);
        }
        let input = row.concat();
        let digest = hash(row.iter().map(Vec::as_slice));
        assert_eq!(compressed(&input), digest);
        if i == 0 {
            for a in 0..=96 {
                for b in a..=96 {
                    assert_eq!(hash([&input[..a], &input[a..b], &input[b..]]), digest);
                }
            }
        }
        let challenge = Scalar::from_bytes_mod_order_wide(&digest);
        for byte in digest.iter().chain(challenge.as_bytes()) {
            print!("{byte:02x}");
        }
        println!();
    }
    #[cfg(target_arch = "aarch64")]
    lanes();
}
