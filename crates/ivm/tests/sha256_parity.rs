//! SHA-256 compression parity tests (accelerated vs scalar reference)
//!
//! Ensures `ivm::sha256_compress` (which may use Metal/CUDA fast paths) yields
//! identical results to a local scalar reference implementation for:
//! - Random initial states and random 64-byte blocks
//! - The standard "abc" single-block padded message with known digest
//!
//! Guest tests also check the baseline opcode, chained blocks, gas and traps.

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
fn sha256_compress_scalar(state: &mut [u32; 8], block: &[u8; 64]) {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut w = [0u32; 64];
    for (t, chunk) in block.chunks(4).enumerate().take(16) {
        w[t] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
    }
    for t in 16..64 {
        let s0 = w[t - 15].rotate_right(7) ^ w[t - 15].rotate_right(18) ^ (w[t - 15] >> 3);
        let s1 = w[t - 2].rotate_right(17) ^ w[t - 2].rotate_right(19) ^ (w[t - 2] >> 10);
        w[t] = w[t - 16]
            .wrapping_add(s0)
            .wrapping_add(w[t - 7])
            .wrapping_add(s1);
    }
    let mut a = state[0];
    let mut b = state[1];
    let mut c = state[2];
    let mut d = state[3];
    let mut e = state[4];
    let mut f = state[5];
    let mut g = state[6];
    let mut h = state[7];
    for t in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let temp1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(K[t])
            .wrapping_add(w[t]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = s0.wrapping_add(maj);
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }
    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
    state[5] = state[5].wrapping_add(f);
    state[6] = state[6].wrapping_add(g);
    state[7] = state[7].wrapping_add(h);
}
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
        sha256_compress_scalar(&mut st_ref, &block);
        sha256_compress(&mut st_acc, &block);
        assert_eq!(st_ref, st_acc);
    }
}

// Initial chaining state from FIPS 180-4.
const SHA256_IV: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

#[test]
fn sha256_abc_single_block_matches_known_digest() {
    let mut state = SHA256_IV;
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

mod baseline_opcode {
    use ivm::{AccessRange, IVM, IvmProfileId, Memory, Perm, ProgramMetadata, VMError};
    use ivm_abi::{baseline as abi, error::VmTrap};

    use super::{Rng, SHA256_IV, sha256_compress_scalar};

    const GAS: u64 = 50;
    const PTR: usize = 10;
    const SEED: u64 = 0x5a26_b10c_0000_0001;

    fn machine(mode: u8, width: u8, destination: u8, pointers: &[u8]) -> IVM {
        let mut code = abi::encode_header(
            &ProgramMetadata {
                mode,
                ..ProgramMetadata::default()
            },
            width,
        );
        for &pointer in pointers {
            let word = abi::encoding::wide::encode_rr(
                abi::instruction::wide::crypto::SHA256BLOCK,
                destination,
                pointer,
                0,
            );
            code.extend_from_slice(&word.to_le_bytes());
        }
        code.extend_from_slice(&abi::encoding::wide::encode_halt().to_le_bytes());
        let mut vm = IVM::deterministic_builder(GAS)
            .suppress_startup_banner()
            .build();
        vm.load_program_for_profile(&code, IvmProfileId::BASELINE_ABI_V1)
            .expect("admitted baseline SHA256BLOCK and HALT");
        vm.memory.attach_access_logs();
        vm
    }

    // The baseline packs each half of an eight-word state into the first four
    // lanes of one vector. A shorter vector supplies zeros for missing words.
    // Higher lanes and all registers outside the two vectors must survive.
    #[test]
    fn sha256block_seeded_guest_differential() {
        let mut rng = Rng::new(SEED);
        let mut checked = 0;
        for width in [0, 1, 2, 3, 4, 5, 7, 8, 32, 64] {
            // Header zero selects four lanes. Exercise the last complete pair
            // of vectors for each explicit width, including register 255.
            let stride = if width == 0 { 4 } else { usize::from(width) };
            let destination = if width == 0 {
                0
            } else {
                (256 - 32) / stride - 2
            };
            let base = 32 + destination * stride;
            let mut vm = machine(abi::mode::VECTOR, width, destination as u8, &[PTR as u8]);
            assert_eq!(vm.vector_length(), stride);
            for case in 0..10_000 {
                vm.reset().unwrap();
                vm.set_gas_limit(GAS);
                let mut block = [0u8; 64];
                match case {
                    0 => (),
                    1 => block.fill(0xff),
                    2..=513 => block[(case - 2) / 8] = 1 << ((case - 2) % 8),
                    _ => rng.fill_bytes(&mut block),
                }
                let addr = if case == 0 {
                    Memory::INPUT_START - 64
                } else {
                    Memory::HEAP_START + (case % 64) as u64
                };
                vm.memory.store_bytes(addr, &block).unwrap();
                vm.memory.clear_tracking();
                vm.set_register(PTR, addr);
                let mut state = [0; 8];
                for half in 0..2 {
                    for lane in 0..stride {
                        // Distinguish the two edge inputs across widths even
                        // after packing. Width zero keeps the zero and all-ones
                        // state fixtures for the default four-lane vectors.
                        let word = match case {
                            0 => u32::from(width),
                            1 => !u32::from(width),
                            _ => rng.next_u32(),
                        };
                        if lane < 4 {
                            state[half * 4 + lane] = word;
                        }
                        // Dirty high bits expose incorrect reads or partial writes.
                        vm.set_register(
                            base + half * stride + lane,
                            0xa5a5_a5a5_0000_0000 | u64::from(word),
                        );
                    }
                }
                let mut expected: [u64; 256] = std::array::from_fn(|i| vm.register(i));
                sha256_compress_scalar(&mut state, &block);
                for (i, &word) in state.iter().enumerate() {
                    if i % 4 < stride {
                        expected[base + (i / 4) * stride + i % 4] = u64::from(word);
                    }
                }
                vm.run().unwrap_or_else(|error| {
                    panic!("seed={SEED:#x} width={width} case={case}: {error:?}")
                });
                assert_eq!(
                    (vm.pc(), vm.remaining_gas()),
                    (8, 0),
                    "width={width} case={case}"
                );
                for (i, &value) in expected.iter().enumerate() {
                    assert_eq!(
                        vm.register(i),
                        value,
                        "seed={SEED:#x} width={width} case={case} r{i}"
                    );
                }
                assert_eq!(
                    &*vm.memory.try_read_log_snapshot().unwrap(),
                    &[AccessRange { addr, len: 64 }]
                );
                assert!(vm.memory.try_write_log_snapshot().unwrap().is_empty());
                checked += 1;
            }
        }
        assert_eq!(checked, 100_000);
        println!("SHA256BLOCK seed={SEED:#x} checked={checked}");
    }

    #[test]
    fn sha256block_chains_at_the_padding_boundary_and_debits_each_block() {
        // A 56-byte message needs a second block for its big-endian bit count.
        // The final digest is a fixed known answer, independent of both compression helpers.
        let message = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        let digest: [u32; 8] = [
            0x248d6a61, 0xd20638b8, 0xe5c02693, 0x0c3e6039, 0xa33ce459, 0x64ff2167, 0xf6ecedd4,
            0x19db06c1,
        ];
        let mut padded = [0_u8; 128];
        padded[..56].copy_from_slice(message);
        padded[56] = 0x80;
        padded[120..].copy_from_slice(&448_u64.to_be_bytes());
        let mut first = SHA256_IV;
        sha256_compress_scalar(&mut first, padded[..64].try_into().unwrap());

        // The fifth lane of each vector must survive both instructions.
        let addr = Memory::INPUT_START - 128;
        let reads = [
            AccessRange { addr, len: 64 },
            AccessRange {
                addr: addr + 64,
                len: 64,
            },
        ];
        for gas in [2 * GAS - 1, 2 * GAS] {
            let mut vm = machine(abi::mode::VECTOR, 5, 0, &[PTR as u8, (PTR + 1) as u8]);
            vm.set_gas_limit(gas);
            vm.memory.store_bytes(addr, &padded).unwrap();
            vm.memory.clear_tracking();
            vm.set_register(PTR, addr);
            vm.set_register(PTR + 1, addr + 64);
            let register = |word: usize| 32 + (word / 4) * 5 + word % 4;
            for (index, word) in SHA256_IV.into_iter().enumerate() {
                vm.set_register(register(index), u64::from(word));
            }
            vm.set_register(36, u64::MAX);
            vm.set_register(41, 1 << 63);
            let mut expected: [u64; 256] = std::array::from_fn(|i| vm.register(i));
            let (state, count) = if gas == 2 * GAS {
                vm.run().unwrap();
                assert_eq!((vm.pc(), vm.remaining_gas()), (12, 0));
                (digest, 2)
            } else {
                // The failed second compression must not read or change the first result.
                assert!(matches!(vm.run(), Err(VMError::Trap(VmTrap::OutOfGas))));
                assert_eq!((vm.pc(), vm.remaining_gas()), (4, GAS - 1));
                (first, 1)
            };
            for (index, word) in state.into_iter().enumerate() {
                expected[register(index)] = u64::from(word);
            }
            assert_eq!(std::array::from_fn(|i| vm.register(i)), expected);
            assert_eq!(
                &*vm.memory.try_read_log_snapshot().unwrap(),
                &reads[..count]
            );
            assert!(vm.memory.try_write_log_snapshot().unwrap().is_empty());
        }
    }

    #[test]
    fn sha256block_traps_before_state_or_memory_effects() {
        let enabled = abi::mode::VECTOR;
        let valid = Memory::HEAP_START;
        let crossing = Memory::INPUT_START - 63;
        let refused = |mode, rd, addr, gas, remaining| {
            let mut vm = machine(mode, 0, rd, &[PTR as u8]);
            vm.set_gas_limit(gas);
            vm.set_register(PTR, addr);
            for i in 32..256 {
                vm.set_register(i, u64::MAX - i as u64);
            }
            let before: [u64; 256] = std::array::from_fn(|i| vm.register(i));
            let Err(VMError::Trap(trap)) = vm.run() else {
                panic!("expected a deterministic guest trap");
            };
            assert_eq!((vm.pc(), vm.remaining_gas()), (0, remaining));
            assert_eq!(std::array::from_fn(|i| vm.register(i)), before);
            assert!(vm.memory.try_read_log_snapshot().unwrap().is_empty());
            assert!(vm.memory.try_write_log_snapshot().unwrap().is_empty());
            trap
        };
        assert!(matches!(
            refused(enabled, 0, valid, GAS - 1, GAS - 1),
            VmTrap::OutOfGas
        ));
        assert!(matches!(
            refused(0, 0, valid, GAS, 0),
            VmTrap::VectorExtensionDisabled
        ));
        assert!(matches!(
            refused(enabled, 55, valid, GAS, 0),
            VmTrap::RegisterOutOfBounds
        ));
        assert!(matches!(refused(enabled, 0, crossing, GAS, 0),
            VmTrap::MemoryAccessViolation { addr, perm } if u64::from(addr) == crossing && perm == Perm::READ));
    }
}
