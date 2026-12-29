//! SHA-256 compression parity tests (accelerated vs scalar reference)
//!
//! Ensures `ivm::sha256_compress` (which may use Metal/CUDA fast paths) yields
//! identical results to a local scalar reference implementation for:
//! - Random initial states and random 64-byte blocks
//! - The standard "abc" single-block padded message with known digest

use ivm::sha256_compress;

// Deterministic PRNG reused from other tests (no external deps)
#[derive(Clone)]
struct Rng(u64);
impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }
    fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        (x.wrapping_mul(0x2545F4914F6CDD1D) >> 32) as u32
    }
    fn fill_bytes(&mut self, buf: &mut [u8]) {
        let mut i = 0;
        while i + 4 <= buf.len() {
            let w = self.next_u32().to_le_bytes();
            buf[i..i + 4].copy_from_slice(&w);
            i += 4;
        }
        while i < buf.len() {
            buf[i] = (self.next_u32() & 0xFF) as u8;
            i += 1;
        }
    }
}

use crate::sha256_test_common::sha256_compress as sha256_compress_ref;

#[test]
fn sha256_compress_random_blocks_parity() {
    let mut rng = Rng::new(0xBADC0FFEE0DDF00D);
    for _ in 0..128 {
        let mut block = [0u8; 64];
        rng.fill_bytes(&mut block);

        let mut st_ref = [0u32; 8];
        let mut st_acc = [0u32; 8];
        for i in 0..8 {
            let w = rng.next_u32();
            st_ref[i] = w;
            st_acc[i] = w;
        }

        st_ref = sha256_compress_ref(st_ref, &block);
        sha256_compress(&mut st_acc, &block);
        assert_eq!(st_ref, st_acc);
    }
}

#[test]
fn sha256_abc_single_block_matches_known_digest() {
    // Initial IV as per FIPS 180-4
    let mut state = [
        0x6a09e667u32,
        0xbb67ae85,
        0x3c6ef372,
        0xa54ff53a,
        0x510e527f,
        0x9b05688c,
        0x1f83d9ab,
        0x5be0cd19,
    ];
    // Padded block for "abc"
    let mut block = [0u8; 64];
    block[0] = b'a';
    block[1] = b'b';
    block[2] = b'c';
    block[3] = 0x80;
    // last 8 bytes are 64-bit big-endian bit length = 24
    block[63] = 24; // low byte
    sha256_compress(&mut state, &block);

    // Construct digest from state (big-endian words)
    let mut digest = [0u8; 32];
    for (i, word) in state.iter().enumerate() {
        digest[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    let expected: [u8; 32] = [
        0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22,
        0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00,
        0x15, 0xad,
    ];
    assert_eq!(digest, expected);
}
