use crate::common;
use common::{MODE_VECTOR, assemble, assemble_with_mode};
use ivm::{IVM, Memory, ProgramMetadata, encoding, instruction};

const HALT_WORD: u32 = encoding::wide::encode_halt();
const VECTOR_BASE: usize = 32;

fn words(words: &[u32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(words.len() * 4);
    for &word in words {
        out.extend_from_slice(&word.to_le_bytes());
    }
    out
}

#[test]
fn test_vadd32_basic() {
    let mut vm = IVM::new(u64::MAX);
    vm.set_vector_register(0, [1, 2, 3, 4]);
    vm.set_vector_register(1, [5, 6, 7, 8]);
    let instr = encoding::wide::encode_rr(instruction::wide::crypto::VADD32, 2, 0, 1);
    let prog = assemble_with_mode(&words(&[instr, HALT_WORD]), MODE_VECTOR);
    vm.load_program(&prog).unwrap();
    vm.run().unwrap();
    assert_eq!(vm.vector_register(2), [6, 8, 10, 12]);
}

#[test]
fn test_vadd64_basic() {
    let mut vm = IVM::new(u64::MAX);
    vm.set_vector_register(0, [0xffff_ffff, 0, 0x1234_5678, 0]);
    vm.set_vector_register(1, [1, 0, 0xffff_ffff, 0]);
    let instr = encoding::wide::encode_rr(instruction::wide::crypto::VADD64, 2, 0, 1);
    let prog = assemble_with_mode(&words(&[instr, HALT_WORD]), MODE_VECTOR);
    vm.load_program(&prog).unwrap();
    vm.run().unwrap();
    assert_eq!(vm.vector_register(2), [0, 1, 0x1234_5677, 1]);
}

#[test]
fn test_vector_bit_ops() {
    let mut vm = IVM::new(u64::MAX);
    vm.set_vector_register(0, [0xffff_0000, 0xaaaa_aaaa, 0x1234_5678, 0]);
    vm.set_vector_register(1, [0xff00_ff00, 0x5555_5555, 0xffff_ffff, 0xffff_ffff]);

    let instr_and = encoding::wide::encode_rr(instruction::wide::crypto::VAND, 2, 0, 1);
    let instr_xor = encoding::wide::encode_rr(instruction::wide::crypto::VXOR, 3, 0, 1);
    let prog = assemble_with_mode(&words(&[instr_and, instr_xor, HALT_WORD]), MODE_VECTOR);
    vm.load_program(&prog).unwrap();
    vm.run().unwrap();
    assert_eq!(
        vm.vector_register(2),
        [0xff00_0000, 0x0000_0000, 0x1234_5678, 0]
    );
    assert_eq!(
        vm.vector_register(3),
        [0x00ff_ff00, 0xffff_ffff, 0xedcb_a987, 0xffff_ffff]
    );
}

#[test]
fn test_vrot32_basic() {
    let mut vm = IVM::new(u64::MAX);
    vm.set_vector_register(0, [0x1111_2222, 0x3333_4444, 0x5555_6666, 0x7777_8888]);
    let instr = encoding::wide::encode_ri(instruction::wide::crypto::VROT32, 1, 0, 8);
    let prog = assemble_with_mode(&words(&[instr, HALT_WORD]), MODE_VECTOR);
    vm.load_program(&prog).unwrap();
    vm.run().unwrap();
    assert_eq!(
        vm.vector_register(1),
        [0x1122_2211, 0x3344_4433, 0x5566_6655, 0x7788_8877]
    );
}

#[test]
fn vector_add_chunked_stride_eight() {
    let meta = ProgramMetadata {
        mode: MODE_VECTOR,
        vector_length: 8,
        abi_version: 1,
        ..ProgramMetadata::default()
    };
    let add = encoding::wide::encode_rr(instruction::wide::crypto::VADD32, 2, 0, 1);
    let mut prog = meta.encode();
    prog.extend_from_slice(&add.to_le_bytes());
    prog.extend_from_slice(&HALT_WORD.to_le_bytes());

    let mut vm = IVM::new(u64::MAX);
    vm.load_program(&prog).unwrap();

    let base = VECTOR_BASE;
    let stride = 8usize;
    let lhs = [1u32, 2, 3, 4, 5, 6, 7, 8];
    let rhs = [10u32, 20, 30, 40, 50, 60, 70, 80];
    for (i, &val) in lhs.iter().enumerate() {
        vm.set_register(base + i, val as u64);
    }
    for (i, &val) in rhs.iter().enumerate() {
        vm.set_register(base + stride + i, val as u64);
    }

    vm.run().unwrap();

    let out_base = base + 2 * stride;
    let expected = [11u64, 22, 33, 44, 55, 66, 77, 88];
    for (i, &exp) in expected.iter().enumerate() {
        assert_eq!(vm.register(out_base + i), exp);
    }
}

#[test]
fn vector_bit_ops_cover_tail_lanes() {
    let meta = ProgramMetadata {
        mode: MODE_VECTOR,
        vector_length: 6,
        abi_version: 1,
        ..ProgramMetadata::default()
    };
    let op = encoding::wide::encode_rr(instruction::wide::crypto::VXOR, 3, 0, 1);
    let mut prog = meta.encode();
    prog.extend_from_slice(&op.to_le_bytes());
    prog.extend_from_slice(&HALT_WORD.to_le_bytes());

    let mut vm = IVM::new(u64::MAX);
    vm.load_program(&prog).unwrap();

    let base = VECTOR_BASE;
    let stride = 6usize;
    let lhs = [
        0xffff_0000u32,
        0xaaaa_aaaa,
        0x1234_5678,
        0,
        0xdeaf_beef,
        0xffff_ffff,
    ];
    let rhs = [
        0xff00_ff00u32,
        0x5555_5555,
        0xffff_ffff,
        0xffff_ffff,
        0x0,
        0x1357_9bdf,
    ];
    for (i, &val) in lhs.iter().enumerate() {
        vm.set_register(base + i, val as u64);
    }
    for (i, &val) in rhs.iter().enumerate() {
        vm.set_register(base + stride + i, val as u64);
    }

    vm.run().unwrap();

    let out_base = base + 3 * stride;
    let expected = [
        0x00ff_ff00u64,
        0xffff_ffff,
        0xedcb_a987,
        0xffff_ffff,
        0xdeaf_beef,
        0xeca8_6420,
    ];
    for (i, &exp) in expected.iter().enumerate() {
        assert_eq!(vm.register(out_base + i), exp);
    }
}

#[test]
fn vrot32_chunked_stride_eight() {
    let meta = ProgramMetadata {
        mode: MODE_VECTOR,
        vector_length: 8,
        abi_version: 1,
        ..ProgramMetadata::default()
    };
    let rot = encoding::wide::encode_ri(instruction::wide::crypto::VROT32, 1, 0, 8);
    let mut prog = meta.encode();
    prog.extend_from_slice(&rot.to_le_bytes());
    prog.extend_from_slice(&HALT_WORD.to_le_bytes());

    let mut vm = IVM::new(u64::MAX);
    vm.load_program(&prog).unwrap();

    let base = VECTOR_BASE;
    let stride = 8usize;
    let values = [
        0x1111_2222u32,
        0x3333_4444,
        0x5555_6666,
        0x7777_8888,
        0xaaaa_bbbb,
        0xcccc_dddd,
        0x0102_0304,
        0x0f0e_0d0c,
    ];
    for (i, &val) in values.iter().enumerate() {
        vm.set_register(base + i, val as u64);
    }

    vm.run().unwrap();

    let out_base = base + stride;
    let expected = [
        0x1122_2211u64,
        0x3344_4433,
        0x5566_6655,
        0x7788_8877,
        0xaabb_bbaa,
        0xccdd_ddcc,
        0x0203_0401,
        0x0e0d_0c0f,
    ];
    for (i, &exp) in expected.iter().enumerate() {
        assert_eq!(vm.register(out_base + i), exp);
    }
}

use crate::sha256_test_common::sha256_compress as sha256_compress_ref;

#[test]
fn test_sha256block_and_gas() {
    let block = [0u8; 64];
    let initial = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let expected = sha256_compress_ref(initial, &block);

    // Prepare VM
    let mut vm = IVM::new(u64::MAX);
    for (i, b) in block.iter().enumerate() {
        vm.store_u8(Memory::HEAP_START + i as u64, *b).unwrap();
    }
    vm.set_register(1, Memory::HEAP_START);
    vm.set_vector_register(0, [initial[0], initial[1], initial[2], initial[3]]);
    vm.set_vector_register(1, [initial[4], initial[5], initial[6], initial[7]]);
    let instr = encoding::wide::encode_rr(instruction::wide::crypto::SHA256BLOCK, 0, 1, 0);
    let code = words(&[instr, HALT_WORD]);

    // Enough gas
    let prog_vec = assemble_with_mode(&code, MODE_VECTOR);
    vm.load_program(&prog_vec).unwrap();
    vm.set_gas_limit(50);
    vm.run().expect("sha256 should succeed");
    let mut result = [0u32; 8];
    result[..4].copy_from_slice(&vm.vector_register(0));
    result[4..].copy_from_slice(&vm.vector_register(1));
    assert_eq!(result, expected);

    // Insufficient gas
    let mut vm2 = IVM::new(u64::MAX);
    for (i, b) in block.iter().enumerate() {
        vm2.store_u8(Memory::HEAP_START + i as u64, *b).unwrap();
    }
    vm2.set_register(1, Memory::HEAP_START);
    vm2.set_vector_register(0, [initial[0], initial[1], initial[2], initial[3]]);
    vm2.set_vector_register(1, [initial[4], initial[5], initial[6], initial[7]]);
    let prog_vec = assemble_with_mode(&code, MODE_VECTOR);
    vm2.load_program(&prog_vec).unwrap();
    vm2.set_gas_limit(49);
    let res = vm2.run();
    assert!(res.is_err());
}

#[test]
fn test_vector_disabled_error() {
    let block = [0u8; 64];
    let initial = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let mut vm = IVM::new(u64::MAX);
    for (i, b) in block.iter().enumerate() {
        vm.store_u8(Memory::HEAP_START + i as u64, *b).unwrap();
    }
    vm.set_register(1, Memory::HEAP_START);
    vm.set_vector_register(0, [initial[0], initial[1], initial[2], initial[3]]);
    vm.set_vector_register(1, [initial[4], initial[5], initial[6], initial[7]]);
    let instr = encoding::wide::encode_rr(instruction::wide::crypto::SHA256BLOCK, 0, 1, 0);
    // assemble without vector mode
    let prog = assemble(&words(&[instr, HALT_WORD]));
    vm.load_program(&prog).unwrap();
    vm.set_gas_limit(50);
    let res = vm.run();
    assert!(matches!(res, Err(ivm::VMError::VectorExtensionDisabled)));
}

#[test]
fn test_auto_vector_helpers() {
    let lanes = ivm::simd_lanes();
    let a: Vec<u32> = (0..lanes as u32).collect();
    let b: Vec<u32> = vec![1; lanes];
    let out = ivm::vadd32_auto(&a, &b);
    assert_eq!(out.len(), lanes);
    for i in 0..lanes {
        assert_eq!(out[i], a[i].wrapping_add(b[i]));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn test_metal_bit_pipeline_cached() {
    if !ivm::metal_available() {
        return;
    }
    ivm::release_metal_state();
    assert_eq!(ivm::bit_pipe_compile_count(), 0);
    let a = [1u32, 2, 3, 4];
    let b = [5u32, 6, 7, 8];
    ivm::vand(a, b);
    assert_eq!(ivm::bit_pipe_compile_count(), 3);
    ivm::vxor(a, b);
    ivm::vor(a, b);
    assert_eq!(ivm::bit_pipe_compile_count(), 3);
}
