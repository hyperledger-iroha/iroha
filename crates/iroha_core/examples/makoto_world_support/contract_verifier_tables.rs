//! Exact verifier oracle tables, computed by the pinned Rust functions.
//!
//! `BIN OUT --verifier-tables` writes:
//! - `opcodes.tsv`: `ivm_abi::baseline::instruction::wide::is_valid_opcode` for every byte;
//! - `poseidon6.tsv`: inclusive ranges of the 24 operand bits for which
//!   `decode_poseidon6` accepts a POSEIDON6 word;
//! - `syscalls.tsv`: inclusive ranges of the syscall numbers below 2^24 that the
//!   production validation profile allows;
//! - `access.tsv`: `syscall_access` (`{:?}`) and `syscall_name` of every allowed number;
//! - `constants.tsv`: the syscall numbers the verifier names;
//! - `control.tsv`: `direct_transfer_offset` (`{:?}`) and `destination_register` of one
//!   baseline word of each control opcode, with negative offsets;
//! - `sources.txt`: the function behind each table.
//!
//! `ValidationProfile` is private to `ivm_artifact_admission::policy`. Its production
//! `allows_syscall` is exactly `is_syscall_allowed(SyscallPolicy::AbiV1, n)`; only the
//! KotoTest profile adds numbers, so this module calls that function.
use super::*;
use ivm_abi::{
    IvmEngine, SyscallPolicy,
    baseline::instruction::wide::{crypto::POSEIDON6, is_valid_opcode, system::SCALL},
    syscalls::{self as abi, SyscallAccess},
};

const SYSCALL_SPACE: u32 = 1 << 24;

pub(super) fn allowed(number: u32) -> bool {
    abi::is_syscall_allowed(SyscallPolicy::AbiV1, number)
}

pub(super) fn invalid_opcodes() -> Vec<u8> {
    (0..=u8::MAX).filter(|op| !is_valid_opcode(*op)).collect()
}

pub(super) fn poseidon6_word(operand: u32) -> u32 {
    (u32::from(POSEIDON6) << 24) | operand
}

pub(super) fn poseidon6_accepts(operand: u32) -> bool {
    enc::decode_poseidon6(poseidon6_word(operand)).is_some()
}

/// The smallest operand the decoder accepts, and the smallest it refuses.
pub(super) fn poseidon6_samples() -> (u32, u32) {
    let first = |accepted: bool| {
        (0..SYSCALL_SPACE)
            .find(|operand| poseidon6_accepts(*operand) == accepted)
            .expect("both POSEIDON6 classes occur")
    };
    (first(true), first(false))
}

/// The lowest short SCALL byte the production profile refuses.
pub(super) fn disallowed_scall_byte() -> u8 {
    (0..=u8::MAX)
        .find(|byte| !allowed(u32::from(*byte)))
        .expect("a refused SCALL byte")
}

/// The lowest allowed syscall in the access class.
pub(super) fn first_with_access(access: SyscallAccess) -> u32 {
    (0..SYSCALL_SPACE)
        .find(|number| allowed(*number) && abi::syscall_access(*number) == access)
        .expect("an allowed syscall in the access class")
}

fn ranges(mut member: impl FnMut(u32) -> bool) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::new();
    for value in 0..SYSCALL_SPACE {
        if !member(value) {
            continue;
        }
        match out.last_mut() {
            Some((_, end)) if *end + 1 == value => *end = value,
            _ => out.push((value, value)),
        }
    }
    out
}

fn range_table(rows: &[(u32, u32)]) -> String {
    let mut text = String::from("first\tlast\tcount\n");
    for (first, last) in rows {
        text.push_str(&format!(
            "0x{first:06x}\t0x{last:06x}\t{}\n",
            last - first + 1
        ));
    }
    text
}

pub(crate) fn tables(output: &Path) -> Result<()> {
    let mut opcodes = String::from("opcode\tvalid\n");
    for op in 0..=u8::MAX {
        opcodes.push_str(&format!("0x{op:02x}\t{}\n", is_valid_opcode(op)));
    }
    fs::write(output.join("opcodes.tsv"), opcodes)?;
    fs::write(
        output.join("poseidon6.tsv"),
        range_table(&ranges(poseidon6_accepts)),
    )?;
    let syscalls = ranges(allowed);
    fs::write(output.join("syscalls.tsv"), range_table(&syscalls))?;
    let mut access = String::from("number\taccess\tname\n");
    for (first, last) in &syscalls {
        for number in *first..=*last {
            access.push_str(&format!(
                "0x{number:06x}\t{:?}\t{}\n",
                abi::syscall_access(number),
                abi::syscall_name(number).unwrap_or("-")
            ));
        }
    }
    fs::write(output.join("access.tsv"), access)?;
    let mut constants = String::from("name\thex\tdecimal\n");
    for (name, value) in [
        ("SYSCALL_GET_PRIVATE_INPUT", abi::SYSCALL_GET_PRIVATE_INPUT),
        (
            "SYSCALL_PRIVATE_NUMERIC_VALCOM",
            abi::SYSCALL_PRIVATE_NUMERIC_VALCOM,
        ),
        ("SYSCALL_INPUT_PUBLISH_TLV", abi::SYSCALL_INPUT_PUBLISH_TLV),
        ("SYSCALL_CONTRACT_ABORT", abi::SYSCALL_CONTRACT_ABORT),
    ] {
        constants.push_str(&format!("{name}\t0x{value:02x}\t{value}\n"));
    }
    fs::write(output.join("constants.tsv"), constants)?;
    let mut control_rows =
        String::from("opcode\tname\tword\tdirect_transfer_offset\tdestination_register\n");
    for (op, name, word) in [
        (
            control::BEQ,
            "BEQ",
            enc::encode_branch(control::BEQ, 1, 2, -3),
        ),
        (
            control::BNE,
            "BNE",
            enc::encode_branch(control::BNE, 1, 2, -3),
        ),
        (
            control::BLT,
            "BLT",
            enc::encode_branch(control::BLT, 1, 2, -3),
        ),
        (
            control::BGE,
            "BGE",
            enc::encode_branch(control::BGE, 1, 2, -3),
        ),
        (
            control::BLTU,
            "BLTU",
            enc::encode_branch(control::BLTU, 1, 2, -3),
        ),
        (
            control::BGEU,
            "BGEU",
            enc::encode_branch(control::BGEU, 1, 2, -3),
        ),
        (control::JAL, "JAL", enc::encode_jump(control::JAL, 1, -300)),
        (control::JR, "JR", enc::encode_rr(control::JR, 0, 1, 0)),
        (
            control::JALR,
            "JALR",
            enc::encode_rr(control::JALR, 0, 1, 0),
        ),
        (control::HALT, "HALT", enc::encode_halt()),
        (
            control::JMP,
            "JMP",
            enc::encode_offset24(control::JMP, -70_000),
        ),
        (
            control::JALS,
            "JALS",
            enc::encode_offset24(control::JALS, -70_000),
        ),
    ] {
        control_rows.push_str(&format!(
            "0x{op:02x}\t{name}\t0x{word:08x}\t{:?}\t{}\n",
            IvmEngine::Baseline.direct_transfer_offset(word),
            IvmEngine::Baseline.destination_register(word)
        ));
    }
    fs::write(output.join("control.tsv"), control_rows)?;
    let sources = format!(
        "opcodes.tsv\tivm_abi::baseline::instruction::wide::is_valid_opcode(op)\n\
         poseidon6.tsv\tivm_abi::baseline::encoding::wide::decode_poseidon6(0x{POSEIDON6:02x} << 24 | operand).is_some()\n\
         syscalls.tsv\tivm_abi::syscalls::is_syscall_allowed(SyscallPolicy::AbiV1, n), the body of the private ivm_artifact_admission::policy::ValidationProfile::Production.allows_syscall\n\
         access.tsv\tivm_abi::syscalls::syscall_access(n) with {{:?}}, ivm_abi::syscalls::syscall_name(n)\n\
         constants.tsv\tivm_abi::syscalls::SYSCALL_*\n\
         control.tsv\tivm_abi::IvmEngine::Baseline.direct_transfer_offset(word), .destination_register(word)\n\
         short SCALL opcode\t0x{SCALL:02x}\n"
    );
    fs::write(output.join("sources.txt"), sources)?;
    Ok(())
}
