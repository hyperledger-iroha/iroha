//! The admitted artifact as one decoded instruction stream.
//!
//! Both engines are decoded into one instruction type. Nothing the compiler keeps to itself is
//! used: only the artifact bytes, after the ordinary admission check.

use ivm_abi::{
    IvmEngine,
    baseline::instruction::wide as baseline,
    instruction::wide as c10,
    metadata::{
        EmbeddedContractInterfaceV1, LiteralDirectory, ParsedProgramMetadata, ProgramMetadata,
        ValidatedLiteral,
    },
    pointer_abi::PointerType,
};

/// A register-register operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Rrr {
    pub(super) op: u8,
    pub(super) rd: usize,
    pub(super) rs1: usize,
    pub(super) rs2: usize,
}

/// One decoded instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Op {
    /// Two-operand (or unary, with `rs2 = 0`) arithmetic.
    Register(Rrr),
    /// Arithmetic with an immediate.
    Immediate {
        op: u8,
        rd: usize,
        rs1: usize,
        imm: i64,
    },
    Load {
        rd: usize,
        base: usize,
        offset: i64,
    },
    Store {
        value: usize,
        base: usize,
        offset: i64,
    },
    /// `LDLIT`: a typed literal pointer.
    LiteralPointer {
        rd: usize,
        index: usize,
    },
    /// `LDI64`: a 64-bit scalar literal.
    LiteralWord {
        rd: usize,
        index: usize,
    },
    Branch {
        op: u8,
        lhs: usize,
        rhs: usize,
        target: Option<usize>,
    },
    /// `JAL`, `JMP` and `JALS`: direct transfer with an optional link register.
    Jump {
        link: usize,
        target: Option<usize>,
    },
    /// `JALR`.
    JumpRegister {
        link: usize,
        base: usize,
        offset: i64,
    },
    Syscall(u32),
    Halt,
    /// An admitted instruction outside the modelled set.
    Other {
        word: u32,
    },
}

/// One literal-table entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Literal {
    /// A pointer-ABI envelope.
    Pointer {
        kind: PointerType,
        payload: Vec<u8>,
    },
    Word(u64),
}

/// The decoded artifact.
pub(super) struct Image {
    pub(super) code: Vec<Op>,
    /// Literal entries in table order.
    pub(super) literals: Vec<Literal>,
    pub(super) interface: EmbeddedContractInterfaceV1,
}

/// Opcode numbers that both engines share with one meaning.
pub(super) use c10::{arithmetic, control};

fn words(value: Option<usize>, offset: i64) -> Option<usize> {
    value
        .and_then(|at| i64::try_from(at).ok())
        .and_then(|at| usize::try_from(at + offset).ok())
}

fn decode_c10(at: usize, word: u32) -> Option<Op> {
    use c10::OperandFormat as F;
    let op = c10::opcode(word);
    let here = Some(at);
    Some(match c10::validate_word(word).ok()? {
        F::Register3 | F::Register2 => Op::Register(Rrr {
            op,
            rd: c10::rd(word),
            rs1: c10::rs1(word),
            rs2: c10::rs2(word),
        }),
        F::Immediate if op == c10::memory::LOAD64 => Op::Load {
            rd: c10::rd(word),
            base: c10::rs1(word),
            offset: i64::from(c10::imm14(word)),
        },
        F::Immediate if op == control::JALR => Op::JumpRegister {
            link: c10::rd(word),
            base: c10::rs1(word),
            offset: i64::from(c10::imm14(word)),
        },
        F::Immediate => Op::Immediate {
            op,
            rd: c10::rd(word),
            rs1: c10::rs1(word),
            imm: i64::from(c10::imm14(word)),
        },
        F::RotateImmediate => Op::Immediate {
            op,
            rd: c10::rd(word),
            rs1: c10::rs1(word),
            imm: i64::from(c10::rotate_amount(word)),
        },
        F::Store => Op::Store {
            value: c10::store_value(word),
            base: c10::store_base(word),
            offset: i64::from(c10::imm14(word)),
        },
        F::Branch => Op::Branch {
            op,
            lhs: c10::branch_lhs(word),
            rhs: c10::branch_rhs(word),
            target: words(here, i64::from(c10::imm14(word))),
        },
        F::Jal => Op::Jump {
            link: c10::rd(word),
            target: words(here, i64::from(c10::jal_offset(word))),
        },
        F::Offset24 => Op::Jump {
            link: usize::from(op == control::JALS),
            target: words(here, i64::from(c10::imm24(word))),
        },
        F::Syscall => Op::Syscall(c10::syscall_number(word)),
        F::Literal if op == c10::memory::LDLIT => Op::LiteralPointer {
            rd: c10::rd(word),
            index: c10::literal_index(word),
        },
        F::Literal => Op::LiteralWord {
            rd: c10::rd(word),
            index: c10::literal_index(word),
        },
        F::NoOperands => Op::Halt,
    })
}

fn decode_baseline(at: usize, word: u32) -> Option<Op> {
    use baseline::{arithmetic as a, control as c, memory as m, system as s};
    let op = baseline::opcode(word);
    let (rd, rs1, rs2) = (baseline::rd(word), baseline::rs1(word), baseline::rs2(word));
    let imm = i64::from(baseline::imm8(word));
    let here = Some(at);
    if !baseline::is_valid_opcode(op) {
        return None;
    }
    Some(match op {
        a::ADD..=a::MAX | a::ABS..=a::MEAN => Op::Register(Rrr { op, rd, rs1, rs2 }),
        a::ADDI..=a::ROTR_IMM => Op::Immediate { op, rd, rs1, imm },
        m::LOAD64 => Op::Load {
            rd,
            base: rs1,
            offset: imm,
        },
        m::STORE64 => Op::Store {
            base: rd,
            value: rs1,
            offset: imm,
        },
        m::LDLIT => Op::LiteralPointer {
            rd,
            index: baseline::literal_index(word),
        },
        m::LDI64 => Op::LiteralWord {
            rd,
            index: baseline::literal_index(word),
        },
        c::BEQ..=c::BGEU => Op::Branch {
            op,
            lhs: rd,
            rhs: rs1,
            target: words(here, imm),
        },
        c::JAL => Op::Jump {
            link: rd,
            target: words(here, i64::from(baseline::imm16(word))),
        },
        c::JMP => Op::Jump {
            link: 0,
            target: words(here, i64::from(baseline::imm24(word))),
        },
        c::JALS => Op::Jump {
            link: 1,
            target: words(here, i64::from(baseline::imm24(word))),
        },
        c::JALR => Op::JumpRegister {
            link: rd,
            base: rs1,
            offset: imm,
        },
        c::HALT => Op::Halt,
        s::SCALL => Op::Syscall(word & 0xff),
        s::SYSTEM => Op::Syscall(word & 0x00ff_ffff),
        _ => Op::Other { word },
    })
}

impl Image {
    /// Admit and decode a deployable artifact.
    pub(super) fn load(artifact: &[u8]) -> Result<Self, String> {
        let admitted =
            ivm_artifact_admission::verify_contract_artifact_with_declared_profile(artifact)
                .map_err(|error| format!("the artifact is not admitted: {error}"))?;
        let engine = admitted.profile.engine();
        let parsed = ProgramMetadata::parse_for_profile(artifact, admitted.profile)
            .map_err(|error| format!("the artifact metadata is invalid: {error}"))?;
        let code = artifact
            .get(parsed.code_offset..)
            .ok_or("the executable stream is out of range")?;
        let mut decoded = Vec::with_capacity(code.len() / 4);
        for (at, bytes) in code.chunks_exact(4).enumerate() {
            let word = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            let op = match engine {
                IvmEngine::C10 => decode_c10(at, word),
                IvmEngine::Baseline => decode_baseline(at, word),
            };
            decoded.push(op.ok_or_else(|| format!("instruction {at} ({word:#010x}) is invalid"))?);
        }
        Ok(Self {
            code: decoded,
            literals: literals(artifact, &parsed)?,
            interface: admitted.contract_interface,
        })
    }

    /// Instruction index of an executable-stream byte offset.
    pub(super) fn index(&self, pc: u64) -> Option<usize> {
        if !pc.is_multiple_of(4) {
            return None;
        }
        usize::try_from(pc / 4)
            .ok()
            .filter(|index| *index < self.code.len())
    }
}

fn literals(artifact: &[u8], parsed: &ParsedProgramMetadata) -> Result<Vec<Literal>, String> {
    let directory = LiteralDirectory::validate(
        artifact,
        parsed.header_len,
        parsed.literal_section,
        parsed.syscall_policy,
    )
    .map_err(|error| format!("the literal table is invalid: {error}"))?;
    Ok(directory
        .iter()
        .map(|literal| match literal {
            ValidatedLiteral::Pointer {
                type_id, payload, ..
            } => Literal::Pointer {
                kind: type_id,
                payload: payload.to_vec(),
            },
            ValidatedLiteral::I64(word) => Literal::Word(word),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ivm_abi::{baseline::encoding::wide as from_baseline, encoding::wide as from_c10};

    #[test]
    fn both_engines_decode_to_the_same_instructions() {
        use c10::{arithmetic as a, control as c, memory as m};
        let pairs = [
            (
                from_c10::encode_rr(a::ADD, 3, 4, 5),
                from_baseline::encode_rr(a::ADD, 3, 4, 5),
            ),
            (
                from_c10::encode_ri(a::ADDI, 3, 4, -7),
                from_baseline::encode_ri(a::ADDI, 3, 4, -7),
            ),
            (
                from_c10::encode_load(m::LOAD64, 3, 31, 16),
                from_baseline::encode_load(m::LOAD64, 3, 31, 16),
            ),
            (
                from_c10::encode_store(m::STORE64, 31, 3, -8),
                from_baseline::encode_store(m::STORE64, 31, 3, -8),
            ),
            (
                from_c10::encode_literal(m::LDLIT, 3, 9),
                from_baseline::encode_literal(m::LDLIT, 3, 9),
            ),
            (
                from_c10::encode_literal(m::LDI64, 3, 9),
                from_baseline::encode_literal(m::LDI64, 3, 9),
            ),
            (
                from_c10::encode_branch(c::BNE, 3, 4, -5),
                from_baseline::encode_branch(c::BNE, 3, 4, -5),
            ),
            (
                from_c10::encode_jump(c::JAL, 1, 6),
                from_baseline::encode_jump(c::JAL, 1, 6),
            ),
            (
                from_c10::encode_offset24(c::JMP, 6),
                from_baseline::encode_offset24(c::JMP, 6),
            ),
            (
                from_c10::encode_offset24(c::JALS, -6),
                from_baseline::encode_offset24(c::JALS, -6),
            ),
            (
                from_c10::encode_ri(c::JALR, 0, 1, 0),
                from_baseline::encode_rr(c::JALR, 0, 1, 0),
            ),
            (
                from_c10::encode_scall(0x0001_0105),
                from_baseline::encode_syscallx(0x0001_0105),
            ),
            (from_c10::encode_halt(), from_baseline::encode_halt()),
        ];
        for (c10, frozen) in pairs {
            let expected = decode_c10(100, c10);
            assert!(expected.is_some(), "{c10:#010x}");
            assert_eq!(expected, decode_baseline(100, frozen), "{c10:#010x}");
        }
        assert_eq!(
            decode_c10(100, from_c10::encode_branch(c::BEQ, 3, 4, -5)),
            Some(Op::Branch {
                op: c::BEQ,
                lhs: 3,
                rhs: 4,
                target: Some(95),
            })
        );
        // A target before the stream, and words that are not instructions.
        assert_eq!(words(Some(2), -5), None);
        assert_eq!(decode_c10(0, 0xff00_0000), None);
        assert_eq!(decode_baseline(0, 0xff00_0000), None);
    }
}
