//! Convert only the operand shapes in the sealed source. For each word,
//! decode the current representation again and require the exact source
//! operands. This is a byte-level check, not an execution equivalence proof.
use super::Checked;
use ivm_abi::{encoding::wide as pack, instruction::wide as isa};

const EXTENDED_SYSCALL: u8 = 0x62;

fn word(raw: u32) -> Checked<u32> {
    use isa::{arithmetic::*, control::*, memory::*, system::SCALL};
    let [op, a, b, c] = raw.to_be_bytes();
    let regs = |r: u8| usize::from(r) < isa::REGISTER_COUNT;
    let ab = regs(a) && regs(b);
    let imm = i16::from(c.cast_signed());
    let syscall = raw & 0x00ff_ffff;
    let new = match op {
        ADD | AND | SEQ | SNE | MUL if ab && regs(c) => pack::encode_rr(op, a, b, c),
        ADDI | XORI if ab => pack::encode_ri(op, a, b, imm),
        JALR if (a, b, c) == (0, 1, 0) => pack::encode_ri(op, a, b, imm),
        LOAD64 if ab => pack::encode_load(op, a, b, imm),
        STORE64 if ab => pack::encode_store(op, a, b, imm),
        LDLIT | LDI64 if regs(a) => pack::encode_literal(op, a, u16::from_be_bytes([b, c])),
        BEQ | BNE | BLT if ab => pack::encode_branch(op, a, b, imm),
        JAL if a <= 1 => pack::encode_jump(op, a, i32::from(i16::from_be_bytes([b, c]))),
        JMP | JALS => pack::encode_offset24(op, (raw << 8).cast_signed() >> 8),
        HALT => pack::encode_halt(),
        SCALL if syscall <= 255 => pack::encode_scall(syscall),
        EXTENDED_SYSCALL if (256..=isa::SYSCALL_NUMBER_MAX).contains(&syscall) => {
            pack::encode_scall(syscall)
        }
        _ => return Err(1501),
    };
    isa::validate_word(new).map_err(|_| 1502u32)?;
    let source = match isa::opcode(new) {
        ADD | AND | SEQ | SNE | MUL => {
            let (op, a, b, c) = pack::decode_rr(new);
            [op, a, b, c]
        }
        op @ (ADDI | XORI | JALR | LOAD64 | STORE64 | BEQ | BNE | BLT) => {
            let (op, a, b, imm) = match op {
                STORE64 => pack::decode_store(new),
                LOAD64 => pack::decode_load(new),
                BEQ | BNE | BLT => pack::decode_branch(new),
                _ => pack::decode_ri(new),
            };
            [op, a, b, i8::try_from(imm).map_err(|_| 1503u32)? as u8]
        }
        LDLIT | LDI64 => {
            let (op, a, idx) = pack::decode_literal(new);
            let [b, c] = idx.to_be_bytes();
            [op, a, b, c]
        }
        JAL => {
            let (op, a, offset) = pack::decode_jump(new);
            let [b, c] = i16::try_from(offset).map_err(|_| 1503u32)?.to_be_bytes();
            [op, a, b, c]
        }
        JMP | JALS => {
            let (op, offset) = pack::decode_offset24(new);
            let [_, a, b, c] = offset.to_be_bytes();
            [op, a, b, c]
        }
        HALT => [HALT, 0, 0, 0],
        SCALL => {
            let id = pack::decode_scall(new);
            let [_, a, b, c] = id.to_be_bytes();
            [if id <= 255 { SCALL } else { EXTENDED_SYSCALL }, a, b, c]
        }
        _ => return Err(1503),
    };
    if raw.to_be_bytes() != source {
        return Err(1503);
    }
    Ok(new)
}

pub(super) fn project(input: &[u8], baseline: bool) -> Checked<Vec<u8>> {
    if input.is_empty() || !input.len().is_multiple_of(4) {
        return Err(1500);
    }
    let mut bytes = Vec::with_capacity(input.len());
    for (i, chunk) in input.as_chunks::<4>().0.iter().enumerate() {
        let raw = u32::from_le_bytes(*chunk);
        let new = if baseline {
            word(raw)?
        } else {
            isa::validate_word(raw).map_err(|_| 1502u32)?;
            raw
        };
        if let Some(delta) = isa::direct_transfer_offset(new) {
            let dest = i64::try_from(i)
                .ok()
                .and_then(|i| i.checked_add(delta))
                .ok_or(1504u32)?;
            if !usize::try_from(dest).is_ok_and(|dest| dest < input.len() / 4) {
                return Err(1504);
            }
        }
        bytes.extend_from_slice(&new.to_le_bytes());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use isa::{arithmetic::*, control::*, memory::*, system::SCALL};
    #[test]
    fn preserves_operand_order_sign_and_extended_syscalls() {
        for (old, new) in [
            (
                [STORE64, 1, 31, 128],
                pack::encode_store(STORE64, 1, 31, -128),
            ),
            ([JAL, 1, 255, 255], pack::encode_jump(JAL, 1, -1)),
            (
                [LDLIT, 31, 255, 255],
                pack::encode_literal(LDLIT, 31, u16::MAX),
            ),
            ([EXTENDED_SYSCALL, 0, 1, 0], pack::encode_scall(256)),
        ] {
            assert_eq!(word(u32::from_be_bytes(old)), Ok(new));
        }
    }
    #[test]
    fn rejects_unreviewed_or_ambiguous_forms_and_jumps() {
        for form in [
            [STORE64, 32, 1, 0],
            [ADD, 1, 1, 32],
            [HALT, 0, 0, 1],
            [JAL, 2, 0, 0],
            [JALR, 0, 1, 1],
            [SCALL, 0, 1, 0],
            [EXTENDED_SYSCALL, 0, 0, 1],
            [255; 4],
        ] {
            assert!(word(u32::from_be_bytes(form)).is_err());
        }
        assert_eq!(project(&[1, 0, 0, JAL], true), Err(1504));
        assert_eq!(project(&[255, 255, 255, JMP], true), Err(1504));
        assert_eq!(project(&[0; 3], false), Err(1500));
        assert_eq!(project(&[], true), Err(1500));
    }
}
