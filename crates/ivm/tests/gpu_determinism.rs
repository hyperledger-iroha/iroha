#[cfg(feature = "cuda")]
use crate::common;
#[cfg(feature = "cuda")]
use ivm::{IVM, Memory, encoding, instruction};

#[cfg(feature = "cuda")]
use common::{MODE_VECTOR, assemble_with_mode};

#[cfg(feature = "cuda")]
use crate::sha256_test_common::sha256_compress as sha256_compress_ref;

#[cfg(feature = "cuda")]
#[test]
fn merkle_root_accel_matches_cpu_for_large_input() {
    // Build a large buffer to exceed the GPU threshold (8192 leaves * 32 bytes = 262,144 bytes)
    let chunk = 32usize;
    let leaves = 10_000usize;
    let mut data = vec![0u8; leaves * chunk];
    for (i, byte) in data.iter_mut().enumerate() {
        *byte = (i as u8).wrapping_mul(31).wrapping_add(7);
    }

    if !ivm::cuda_available() {
        eprintln!("CUDA not available; skipping merkle accel test");
        return;
    }

    let t_cpu = ivm::ByteMerkleTree::from_bytes_parallel(&data, chunk);
    let root_gpu = ivm::ByteMerkleTree::root_from_bytes_accel(&data, chunk);
    assert_eq!(t_cpu.root(), root_gpu);
}

#[cfg(all(target_os = "macos", feature = "metal"))]
#[test]
fn merkle_root_accel_metal_matches_cpu_for_large_input() {
    if !ivm::metal_available() {
        eprintln!("Metal not available; skipping merkle accel test");
        return;
    }
    let chunk = 32usize;
    let leaves = 10_000usize;
    let mut data = vec![0u8; leaves * chunk];
    for (i, byte) in data.iter_mut().enumerate() {
        *byte = (i as u8).wrapping_mul(17).wrapping_add(3);
    }
    let t_cpu = ivm::ByteMerkleTree::from_bytes_parallel(&data, chunk);
    let root_gpu = ivm::ByteMerkleTree::root_from_bytes_accel(&data, chunk);
    assert_eq!(t_cpu.root(), root_gpu);
}

#[cfg(feature = "cuda")]
#[test]
fn test_gpu_cpu_determinism_sha256block() {
    if !ivm::cuda_available() {
        eprintln!("No CUDA GPU available; skipping test");
        return;
    }

    const HALT: [u8; 4] = encoding::wide::encode_halt().to_le_bytes();
    let block = [0u8; 64];
    let initial = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let instr = encoding::wide::encode_rr(instruction::wide::crypto::SHA256BLOCK, 0, 1, 0);
    let mut prog = Vec::new();
    prog.extend_from_slice(&instr.to_le_bytes());
    prog.extend_from_slice(&HALT);
    let prog = assemble_with_mode(&prog, MODE_VECTOR);
    let run_once = || {
        let mut vm = IVM::new(u64::MAX);
        for (i, b) in block.iter().enumerate() {
            vm.store_u8(Memory::HEAP_START + i as u64, *b).unwrap();
        }
        vm.set_register(1, Memory::HEAP_START);
        vm.set_vector_register(0, [initial[0], initial[1], initial[2], initial[3]]);
        vm.set_vector_register(1, [initial[4], initial[5], initial[6], initial[7]]);
        vm.load_program(&prog).unwrap();
        vm.run().unwrap();
        let mut out = [0u32; 8];
        out[..4].copy_from_slice(&vm.vector_register(0));
        out[4..].copy_from_slice(&vm.vector_register(1));
        out
    };
    let gpu_first = run_once();
    let gpu_second = run_once();
    assert_eq!(gpu_first, gpu_second);
    let cpu_expected = sha256_compress_ref(initial, &block);
    assert_eq!(gpu_first, cpu_expected);
}
