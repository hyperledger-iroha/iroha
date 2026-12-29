#![cfg(feature = "ivm_zk_tests")]
use ivm::halo2::Sha256BlockCircuit;
use rand_core::{OsRng, TryRngCore};

use crate::sha256_test_common::sha256_compress as sha256_compress_ref;

#[test]
fn test_sha256block_circuit_known_vector() {
    let block = [0u8; 64];
    let state = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let expected = sha256_compress_ref(state, &block);
    let circuit = Sha256BlockCircuit {
        state,
        block,
        result: expected,
    };
    assert!(circuit.verify().is_ok());
}

#[test]
fn test_sha256block_circuit_random() {
    let mut rng = OsRng;
    let mut block = [0u8; 64];
    rng.try_fill_bytes(&mut block)
        .expect("OS RNG must fill SHA-256 circuit block fixture");
    let mut state = [0u32; 8];
    for s in &mut state {
        *s = rng
            .try_next_u32()
            .expect("OS RNG must fill SHA-256 circuit state fixture");
    }
    let expected = sha256_compress_ref(state, &block);
    let circuit = Sha256BlockCircuit {
        state,
        block,
        result: expected,
    };
    assert!(circuit.verify().is_ok());
}

#[test]
fn test_sha256block_circuit_bad_witness() {
    let block = [0u8; 64];
    let state = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut expected = sha256_compress_ref(state, &block);
    expected[0] ^= 1; // flip a bit
    let circuit = Sha256BlockCircuit {
        state,
        block,
        result: expected,
    };
    assert!(circuit.verify().is_err());
}

#[test]
fn test_sha256_ch_maj() {
    fn ch(x: u32, y: u32, z: u32) -> u32 {
        (x & y) ^ ((!x) & z)
    }
    fn maj(x: u32, y: u32, z: u32) -> u32 {
        (x & y) ^ (x & z) ^ (y & z)
    }
    assert_eq!(ch(0xffff_ffff, 0x1234_5678, 0x9abc_def0), 0x1234_5678);
    assert_eq!(ch(0, 0x1234_5678, 0x9abc_def0), 0x9abc_def0);
    assert_eq!(maj(0xffff_ffff, 0, 0), 0);
    assert_eq!(maj(0xffff_ffff, 0xffff_ffff, 0), 0xffff_ffff);
}

#[test]
fn test_addition_wraparound() {
    let a: u32 = 0xffff_ffff;
    let b: u32 = 1;
    let sum = a.wrapping_add(b);
    assert_eq!(sum, 0);
}
