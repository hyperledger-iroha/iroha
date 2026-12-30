//! Seeded scalar/control programs with independent word arithmetic.

use ivm::{IVM, ProgramMetadata, TraceMode, VMError};
use ivm_abi::{
    encoding::wide::{encode_branch, encode_halt, encode_rr},
    error::VmTrap,
    instruction::wide::{REGISTER_COUNT, arithmetic as alu, control},
};

const SEED: u64 = 0x6d75_6c68_0000_0001;
const SIGN: u64 = 1 << 63;
const MASK: u64 = u32::MAX as u64;

// Four 32-bit limb products give the carry into the high word without using
// the interpreter's 128-bit multiplication. Interpreting a top bit as a sign
// subtracts the other operand from the high word, modulo 2^64.
fn product(a: u64, b: u64, op: u8) -> (u64, u64) {
    let low = (a & MASK) * (b & MASK);
    let left = (a >> 32) * (b & MASK);
    let right = (a & MASK) * (b >> 32);
    let middle = (low >> 32) + (left & MASK) + (right & MASK);
    let mut high = (a >> 32) * (b >> 32) + (left >> 32) + (right >> 32) + (middle >> 32);
    if op != alu::MULHU && a & SIGN != 0 {
        high = high.wrapping_sub(b);
    }
    if op == alu::MULH && b & SIGN != 0 {
        high = high.wrapping_sub(a);
    }
    ((middle << 32) | (low & MASK), high)
}

fn run_programs(count: u32, gas: u64) {
    const EDGE: [u64; 11] = [
        0,
        1,
        2,
        MASK,
        MASK + 1,
        MASK + 2,
        SIGN - 1,
        SIGN,
        SIGN + 1,
        u64::MAX - 1,
        u64::MAX,
    ];
    const BRANCHES: [u8; 6] = [
        control::BEQ,
        control::BNE,
        control::BLT,
        control::BGE,
        control::BLTU,
        control::BGEU,
    ];
    assert!(count <= 1 << 20);
    let mut rng = SEED;
    let mut next = || {
        rng ^= rng >> 12;
        rng ^= rng << 25;
        rng ^= rng >> 27;
        rng.wrapping_mul(0x2545_f491_4f6c_dd1d)
    };
    let mut vm = IVM::deterministic_builder(gas)
        .suppress_startup_banner()
        .build();
    let mut code = ProgramMetadata::default().encode();
    let header = code.len();
    let mut paths = [[0; 2]; 18];
    for case in 0..count {
        // The odd multiplier permutes 20 bits. Three disjoint register ranges
        // encode nine bits, two unrestricted destinations encode ten, and the
        // order of the low product's inputs encodes one. Each program is unique.
        let key = case.wrapping_mul(0x9e377) & 0xfffff;
        let x = 1 + (key & 7) as u8;
        let y = 9 + ((key >> 3) & 7) as u8;
        let low_dst = 17 + ((key >> 6) & 7) as u8;
        let dst = ((key >> 9) & 31) as u8;
        let xor_dst = ((key >> 14) & 31) as u8;
        let (first, second) = if key & (1 << 19) == 0 { (x, y) } else { (y, x) };
        let variant = case as usize % 18;
        let op = [alu::MULH, alu::MULHU, alu::MULHSU][variant / 6];
        let branch = BRANCHES[variant % 6];
        let pair = case as usize / 18;
        let (a, b) = if pair < EDGE.len() * EDGE.len() {
            (EDGE[pair / EDGE.len()], EDGE[pair % EDGE.len()])
        } else {
            (next(), next())
        };

        code.truncate(header);
        for word in [
            encode_rr(alu::MUL, low_dst, first, second),
            encode_rr(op, dst, x, y),
            encode_branch(branch, dst, low_dst, 2),
            encode_rr(alu::XOR, xor_dst, dst, low_dst),
            encode_halt(),
        ] {
            code.extend_from_slice(&word.to_le_bytes());
        }
        vm.load_program(&code)
            .unwrap_or_else(|e| panic!("seed={SEED:#x} case={case} load={e:?}"));
        vm.reset().unwrap();
        vm.set_trace_mode(TraceMode::PcOnly);
        vm.set_gas_limit(gas);
        vm.set_register(xor_dst.into(), 0xdead_beef);
        vm.set_register(x.into(), a);
        vm.set_register(y.into(), b);
        let mut expected: [u64; REGISTER_COUNT] = std::array::from_fn(|i| vm.register(i));
        let (low, high) = product(a, b, op);
        expected[usize::from(low_dst)] = low;
        if dst != 0 {
            expected[usize::from(dst)] = high;
        }
        let (lhs, rhs) = (expected[usize::from(dst)], expected[usize::from(low_dst)]);
        let taken = match branch {
            control::BEQ => lhs == rhs,
            control::BNE => lhs != rhs,
            control::BLT => (lhs ^ SIGN) < (rhs ^ SIGN),
            control::BGE => (lhs ^ SIGN) >= (rhs ^ SIGN),
            control::BLTU => lhs < rhs,
            control::BGEU => lhs >= rhs,
            _ => unreachable!(),
        };
        paths[variant][usize::from(taken)] += 1;

        if !taken && gas == 8 && xor_dst != 0 {
            expected[usize::from(xor_dst)] = lhs ^ rhs;
        }
        check_execution(&mut vm, gas, taken, &expected, case);
    }
    assert!(paths.iter().flatten().all(|&n| n > 0));
    assert_eq!(paths.iter().flatten().sum::<u32>(), count);
    let taken = paths.iter().map(|pair| pair[1]).sum::<u32>();
    let faults = if gas == 7 { count - taken } else { 0 };
    println!(
        "scalar/control seed={SEED:#x} programs={count} gas={gas} taken={taken} out_of_gas={faults}"
    );
}

// The two products cost three each. Branch and XOR cost one each, and HALT
// completes a cycle for free. The PC log includes an attempted unpaid XOR,
// even though that instruction cannot complete a cycle or change a register.
fn check_execution(
    vm: &mut IVM,
    gas: u64,
    taken: bool,
    expected: &[u64; REGISTER_COUNT],
    case: u32,
) {
    let result = vm.run();
    let trace: &[u64];
    let terminal = if !taken && gas == 7 {
        assert!(
            matches!(result, Err(VMError::Trap(VmTrap::OutOfGas))),
            "seed={SEED:#x} case={case} result={result:?}"
        );
        trace = &[0, 4, 8, 12];
        (12, 0, 3)
    } else {
        result.unwrap_or_else(|e| panic!("seed={SEED:#x} case={case} run={e:?}"));
        if taken {
            trace = &[0, 4, 8, 16];
            (20, gas - 7, 4)
        } else {
            trace = &[0, 4, 8, 12, 16];
            (20, gas - 8, 5)
        }
    };
    assert_eq!(
        (vm.pc(), vm.remaining_gas(), vm.get_cycle_count()),
        terminal,
        "seed={SEED:#x} case={case}"
    );
    assert_eq!(vm.trace_pcs(), trace, "seed={SEED:#x} case={case}");
    assert_eq!(
        &std::array::from_fn(|i| vm.register(i)),
        expected,
        "seed={SEED:#x} case={case}"
    );
}

#[test]
fn multiply_branch_seeded_guest_differential() {
    run_programs(4_096, 8);
}

#[test]
fn multiply_branch_exact_gas_boundary() {
    run_programs(4_096, 7);
}

#[test]
#[ignore = "Million-program scalar/control corpus"]
fn multiply_branch_million_programs() {
    run_programs(1_000_000, 8);
}
