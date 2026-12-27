//! Export the ABI V1 opcode, control transfer, and syscall tables used in the
//! independent Makoto admission checks. All rows come from the current IVM ISA.
use std::{fmt::Write as _, fs, path::Path};

use ivm_abi::{
    encoding::wide as enc,
    instruction::wide::{self as isa, control},
    syscalls as abi,
};

use super::Result;

pub(super) fn write(output: &Path) -> Result<()> {
    let mut opcodes = String::from("opcode\tvalid\tformat\treserved_mask\n");
    for op in 0..=u8::MAX {
        let format = isa::operand_format(op);
        let mask = format.map_or(0, |operand| operand.reserved_mask());
        writeln!(
            opcodes,
            "0x{op:02x}\t{}\t{format:?}\t0x{mask:06x}",
            isa::is_valid_opcode(op)
        )?;
    }
    fs::write(output.join("opcodes.tsv"), opcodes)?;

    let mut syscalls = String::from("number\taccess\tname\tword\n");
    // Enumerate the sorted list used by is_syscall_allowed, without walking
    // the whole 24-bit instruction space.
    for &number in abi::abi_syscall_list() {
        let name = abi::syscall_name(number).ok_or("missing ABI V1 syscall name")?;
        writeln!(
            syscalls,
            "0x{number:06x}\t{:?}\t{name}\t0x{:08x}",
            abi::syscall_access(number),
            enc::encode_scall(number)
        )?;
    }
    fs::write(output.join("syscalls.tsv"), syscalls)?;

    let mut controls = String::from("opcode\tname\tword\tdirect_transfer_offset\tindirect\n");
    for (name, word) in [
        ("BEQ", enc::encode_branch(control::BEQ, 1, 2, -3)),
        ("BNE", enc::encode_branch(control::BNE, 1, 2, -3)),
        ("BLT", enc::encode_branch(control::BLT, 1, 2, -3)),
        ("BGE", enc::encode_branch(control::BGE, 1, 2, -3)),
        ("BLTU", enc::encode_branch(control::BLTU, 1, 2, -3)),
        ("BGEU", enc::encode_branch(control::BGEU, 1, 2, -3)),
        ("JAL", enc::encode_jump(control::JAL, 1, -300)),
        ("JALR", enc::encode_ri(control::JALR, 0, 1, 0)),
        ("HALT", enc::encode_halt()),
        ("JMP", enc::encode_offset24(control::JMP, -70_000)),
        ("JALS", enc::encode_offset24(control::JALS, -70_000)),
    ] {
        let op = isa::opcode(word);
        writeln!(
            controls,
            "0x{op:02x}\t{name}\t0x{word:08x}\t{:?}\t{}",
            isa::direct_transfer_offset(word),
            isa::is_indirect_transfer(op)
        )?;
    }
    fs::write(output.join("control.tsv"), controls)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exported_tables_cover_the_full_instruction_and_syscall_inventory() -> Result<()> {
        let dir = tempfile::tempdir()?;
        write(dir.path())?;
        let opcodes = fs::read_to_string(dir.path().join("opcodes.tsv"))?;
        assert_eq!(opcodes.lines().skip(1).count(), 256);
        let syscalls = fs::read_to_string(dir.path().join("syscalls.tsv"))?;
        assert_eq!(
            syscalls.lines().skip(1).count(),
            abi::abi_syscall_list().len()
        );
        for (&id, row) in abi::abi_syscall_list().iter().zip(syscalls.lines().skip(1)) {
            let word = row.rsplit_once('\t').unwrap().1.trim_start_matches("0x");
            assert_eq!(
                isa::decoded_syscall_number(u32::from_str_radix(word, 16)?),
                Some(id)
            );
        }
        let controls = fs::read_to_string(dir.path().join("control.tsv"))?;
        assert!(
            controls
                .lines()
                .any(|row| row.contains("\tJALR\t") && row.ends_with("\tNone\ttrue"))
        );
        assert!(
            controls
                .lines()
                .any(|row| row.contains("\tJALS\t") && row.ends_with("\tSome(-70000)\tfalse"))
        );
        Ok(())
    }
}
