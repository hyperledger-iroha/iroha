//! Checked C10 emission and decoding helpers for the Kotodama compiler.

pub(super) use c10_encoding::{
    encode_branch, encode_halt, encode_literal, encode_offset24, encode_ri, encode_rr, encode_scall,
};
pub(super) use c10_isa::{
    IMM14_MIN, JAL_OFFSET_MAX, imm14 as branch_offset, imm24, jal_offset, rd,
};
use ivm_abi::{encoding::wide as c10_encoding, instruction::wide as c10_isa};

/// Narrow `value` to the immediate field, if it fits.
pub(super) fn fit_imm(value: i64) -> Option<i16> {
    i16::try_from(value)
        .ok()
        .filter(|value| (c10_isa::IMM14_MIN..=c10_isa::IMM14_MAX).contains(value))
}

/// Clamp `value` to the immediate field (one step of a chunked addition).
pub(super) fn chunk_immediate(value: i64) -> i16 {
    fit_imm(value.clamp(i64::from(c10_isa::IMM14_MIN), i64::from(c10_isa::IMM14_MAX)))
        .expect("a clamped immediate fits the immediate field")
}

/// Encode the function return `JALR x0, x1, 0`.
pub(super) fn encode_return() -> u32 {
    c10_encoding::encode_ri(c10_isa::control::JALR, 0, 1, 0)
}

/// Encode `rd = rs1 + imm`, refusing an immediate outside the field.
pub(super) fn encode_addi(rd: u8, rs1: u8, imm: i16) -> Result<u32, String> {
    if fit_imm(i64::from(imm)).is_none() {
        return Err(format!(
            "encode_addi immediate {imm} exceeds the signed 14-bit field; use emit_addi for chunked emission"
        ));
    }
    Ok(encode_ri(c10_isa::arithmetic::ADDI, rd, rs1, imm))
}

/// Encode a 64-bit load `rd <- [rs1 + imm]`, refusing a displacement outside the field.
pub(super) fn encode_load64(rd: u8, rs1: u8, imm: i16) -> Result<u32, String> {
    if fit_imm(i64::from(imm)).is_none() {
        return Err(format!(
            "encode_load64_rv displacement {imm} exceeds the signed 14-bit field; use emit_load64"
        ));
    }
    Ok(c10_encoding::encode_load(
        c10_isa::memory::LOAD64,
        rd,
        rs1,
        imm,
    ))
}

/// Encode a 64-bit store `[rs1 + imm] <- rs2`, refusing a displacement outside the field.
pub(super) fn encode_store64(rs1: u8, rs2: u8, imm: i16) -> Result<u32, String> {
    if fit_imm(i64::from(imm)).is_none() {
        return Err(format!(
            "encode_store64_rv displacement {imm} exceeds the signed 14-bit field; use emit_store64"
        ));
    }
    Ok(c10_encoding::encode_store(
        c10_isa::memory::STORE64,
        rs1,
        rs2,
        imm,
    ))
}

/// Encode a conditional branch whose `funct3` selects the condition and whose `imm` is a
/// word-aligned byte offset.
pub(super) fn encode_branch_rv(funct3: u8, rs1: u8, rs2: u8, imm: i16) -> Result<u32, String> {
    if (imm & 0x3) != 0 {
        return Err(format!(
            "encode_branch_rv requires word-aligned offset, got {imm}"
        ));
    }
    let offset_words = imm / 4;
    let op = match funct3 {
        0x0 => c10_isa::control::BEQ,
        0x1 => c10_isa::control::BNE,
        0x4 => c10_isa::control::BLT,
        0x5 => c10_isa::control::BGE,
        0x6 => c10_isa::control::BLTU,
        0x7 => c10_isa::control::BGEU,
        other => {
            return Err(format!("unsupported branch funct3 {other}"));
        }
    };
    Ok(encode_branch(op, rs1, rs2, offset_words))
}

/// Encode `JAL` with link register `rd` and a word-aligned byte offset `imm`.
pub(super) fn encode_jal(rd: u8, imm: i32) -> Result<u32, String> {
    if (imm % 4) != 0 {
        return Err(format!(
            "encode_jal requires word-aligned offset, got {imm}"
        ));
    }
    let offset_words = imm / 4;
    if !(c10_isa::JAL_OFFSET_MIN..=c10_isa::JAL_OFFSET_MAX).contains(&offset_words) {
        return Err(format!(
            "encode_jal offset {imm} exceeds the signed 19-bit word range"
        ));
    }
    Ok(c10_encoding::encode_jump(
        c10_isa::control::JAL,
        rd,
        offset_words,
    ))
}

/// Compared registers of a conditional branch.
pub(super) fn branch_registers(word: u32) -> (u8, u8) {
    let (lhs, rhs) = (c10_isa::branch_lhs(word), c10_isa::branch_rhs(word));
    (
        u8::try_from(lhs).expect("decoded branch register fits u8"),
        u8::try_from(rhs).expect("decoded branch register fits u8"),
    )
}

/// Syscall number of a system-call word, or `None` for any other word.
pub(super) fn syscall_number(word: u32) -> Option<u32> {
    let opcode = c10_isa::opcode(word);
    (opcode == c10_isa::system::SCALL).then(|| c10_isa::syscall_number(word))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_immediate_limits_match_instruction_fields() {
        for value in [-8192, 8191] {
            assert_eq!(fit_imm(value), Some(value as i16));
            assert!(encode_addi(1, 1, value as i16).is_ok());
        }
        assert_eq!(fit_imm(-8193), None);
        assert_eq!(fit_imm(8192), None);
        assert_eq!(chunk_immediate(i64::MIN), -8192);
        assert_eq!(chunk_immediate(i64::MAX), 8191);
        assert_eq!(chunk_immediate(1_000), 1_000);
        assert!(encode_addi(1, 1, 8192).is_err());
        assert_eq!(syscall_number(encode_halt()), None);
    }

    #[test]
    fn c10_words_are_the_consolidated_encoders() {
        assert_eq!(
            encode_addi(1, 1, 7).unwrap(),
            c10_encoding::encode_ri(c10_isa::arithmetic::ADDI, 1, 1, 7)
        );
        assert_eq!(encode_scall(0x20), c10_encoding::encode_scall(0x20));
        assert_eq!(syscall_number(encode_scall(0x123)), Some(0x123));
        assert_eq!(
            encode_return(),
            c10_encoding::encode_ri(c10_isa::control::JALR, 0, 1, 0)
        );
        let branch = encode_branch_rv(0x4, 3, 4, 4 * 2_000).unwrap();
        assert_eq!(branch_offset(branch), 2_000);
        assert_eq!(branch_registers(branch), (3, 4));
    }
}
