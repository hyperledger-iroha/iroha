//! Baseline SHA3BLOCK memory order, Keccak-f[1600] parity and guest traps.

use ivm::{AccessRange, IVM, IvmProfileId, Memory, Perm, ProgramMetadata, VMError};
use ivm_abi::{baseline as abi, error::VmTrap};

const GAS: u64 = 50;
const SEED: u64 = 0x5a3b_10c0_0000_0001;
const STATE: usize = 200;
const RATE: usize = 136;

fn machine() -> IVM {
    let mut code = abi::encode_header(&ProgramMetadata::default(), 0);
    for word in [
        abi::encoding::wide::encode_rr(abi::instruction::wide::crypto::SHA3BLOCK, 255, 10, 11),
        abi::encoding::wide::encode_halt(),
    ] {
        code.extend_from_slice(&word.to_le_bytes());
    }
    let mut vm = IVM::deterministic_builder(GAS)
        .suppress_startup_banner()
        .build();
    vm.load_program_for_profile(&code, IvmProfileId::BASELINE_ABI_V1)
        .unwrap();
    vm.memory.attach_access_logs();
    vm
}

// Build the reference from one pre-instruction image, including when a write
// overlaps either input. Keccak-f is supplied by the independent dev dependency.
fn reference(image: &mut [u8], state: usize, block: usize, output: usize) {
    let mut bytes: [u8; STATE] = image[state..state + STATE].try_into().unwrap();
    for (a, b) in bytes.iter_mut().zip(&image[block..block + RATE]) {
        *a ^= *b;
    }
    let mut lanes =
        std::array::from_fn(|i| u64::from_le_bytes(bytes[i * 8..][..8].try_into().unwrap()));
    tiny_keccak::keccakf(&mut lanes);
    for (dst, word) in image[output..output + STATE].chunks_exact_mut(8).zip(lanes) {
        dst.copy_from_slice(&word.to_le_bytes());
    }
}

#[test]
fn sha3block_seeded_guest_differential() {
    let mut vm = machine();
    let mut rng = SEED;
    let mut checked = 0;
    // Disjoint ranges, in-place output, partial overlaps, shared inputs and
    // all three pointers equal. Every image ends at the heap boundary.
    let mut image = [0_u8; 640];
    let base = Memory::INPUT_START - image.len() as u64;
    let addr = |offset: usize| base + offset as u64;
    for (state, block, output) in [
        (0, 256, 440),
        (440, 7, 440),
        (13, 256, 256),
        (17, 504, 18),
        (216, 409, 215),
        (0, 200, 199),
        (225, 70, 71),
        (231, 232, 9),
        (211, 211, 3),
        (2, 2, 2),
    ] {
        for case in 0..10_000 {
            vm.reset().unwrap();
            vm.set_gas_limit(GAS);
            for chunk in image.chunks_exact_mut(8) {
                rng ^= rng >> 12;
                rng ^= rng << 25;
                rng ^= rng >> 27;
                chunk.copy_from_slice(&rng.wrapping_mul(0x2545_f491_4f6c_dd1d).to_le_bytes());
            }
            match case {
                0 if checked == 0 => image.fill(0),
                1 if checked == 1 => image.fill(0xff),
                2..=1089 => {
                    image[block..block + RATE].fill(0);
                    image[block + (case - 2) / 8] = 1 << ((case - 2) % 8);
                }
                _ => (),
            }
            vm.memory.store_bytes(base, &image).unwrap();
            vm.memory.clear_tracking();
            vm.set_register(10, addr(state));
            vm.set_register(11, addr(block));
            vm.set_register(255, addr(output));
            let registers: [u64; 256] = std::array::from_fn(|i| vm.register(i));
            reference(&mut image, state, block, output);
            vm.run()
                .unwrap_or_else(|error| panic!("seed={SEED:#x} input={checked}: {error:?}"));
            assert_eq!((vm.pc(), vm.remaining_gas()), (8, 0));
            assert_eq!(std::array::from_fn(|i| vm.register(i)), registers);
            assert_eq!(
                &*vm.memory.try_read_log_snapshot().unwrap(),
                &[
                    AccessRange {
                        addr: addr(state),
                        len: STATE as u64
                    },
                    AccessRange {
                        addr: addr(block),
                        len: RATE as u64
                    },
                ]
            );
            let writes = vm.memory.try_write_log_snapshot().unwrap();
            assert_eq!(writes.len(), 1);
            assert_eq!(writes[0].address(), addr(output));
            assert_eq!(
                writes[0].bytes(),
                &image[output..output + STATE],
                "seed={SEED:#x} input={checked}"
            );
            assert_eq!(
                vm.memory.load_region(base, image.len() as u64).unwrap(),
                image
            );
            checked += 1;
        }
    }
    assert_eq!(checked, 100_000);
    println!("SHA3BLOCK seed={SEED:#x} checked={checked}");
}

#[test]
fn sha3block_faults_preserve_exact_read_prefix_and_do_not_write() {
    let state = Memory::HEAP_START;
    let block = state + STATE as u64;
    let output = block + RATE as u64;
    let reads = [
        AccessRange {
            addr: state,
            len: STATE as u64,
        },
        AccessRange {
            addr: block,
            len: RATE as u64,
        },
    ];
    let refuse = |src, input, dst, gas, count| {
        let mut vm = machine();
        vm.set_gas_limit(gas);
        vm.set_register(10, src);
        vm.set_register(11, input);
        vm.set_register(255, dst);
        let before: [u64; 256] = std::array::from_fn(|i| vm.register(i));
        let Err(VMError::Trap(trap)) = vm.run() else {
            panic!("expected a deterministic guest trap");
        };
        assert_eq!(vm.pc(), 0);
        assert_eq!(vm.remaining_gas(), if gas < GAS { gas } else { 0 });
        assert_eq!(std::array::from_fn(|i| vm.register(i)), before);
        assert_eq!(
            &*vm.memory.try_read_log_snapshot().unwrap(),
            &reads[..count]
        );
        assert!(vm.memory.try_write_log_snapshot().unwrap().is_empty());
        trap
    };
    let bad_state = Memory::INPUT_START - STATE as u64 + 1;
    let bad_block = Memory::INPUT_START - RATE as u64 + 1;
    assert!(matches!(
        refuse(bad_state, bad_block, bad_state, GAS - 1, 0),
        VmTrap::OutOfGas
    ));
    assert!(
        matches!(refuse(bad_state, block, output, GAS, 0), VmTrap::MemoryAccessViolation { addr, perm } if u64::from(addr) == bad_state && perm == Perm::READ)
    );
    assert!(
        matches!(refuse(state, bad_block, output, GAS, 1), VmTrap::MemoryAccessViolation { addr, perm } if u64::from(addr) == bad_block && perm == Perm::READ)
    );
    for dst in [bad_state, Memory::INPUT_START] {
        assert!(
            matches!(refuse(state, block, dst, GAS, 2), VmTrap::MemoryAccessViolation { addr, perm } if u64::from(addr) == dst && perm == Perm::WRITE)
        );
    }
}
