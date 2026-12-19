# IVM instruction set

All [ABI V1 host profiles](../../../specs/runtime/ivm_host_profiles.md) use one
[program header](../../../specs/ivm_header.md) and one instruction format.
The ABI digest binds each encoding, the register count, the privacy-tag join
and the fault mapping. The authoritative opcode definitions and operand checks
live in [ivm_abi](../../ivm_abi/src/instruction.rs).

IVM admits 58 opcodes covering scalar arithmetic, 64-bit memory access, typed literals, control flow and host calls. Hashing and signature verification are syscalls, and the instruction set contains no vector, cryptographic or zero-knowledge opcodes. Every opcode byte not listed in this section is unassigned and is rejected with `InvalidOpcode` carrying that byte, both at artifact admission and at runtime.

- Mode bits: `ZK` is the only program-header mode bit. It enables privacy tags, private-memory tracking and trace padding; it gates no opcode. A header with any other mode bit is rejected.
- Pointer-ABI: no opcode dereferences a Norito TLV pointer. `LDLIT` yields a prevalidated literal pointer; syscalls consume pointers under the pointer-ABI documented in `syscalls.md`/`tlv_examples.md`.
- Control flow: `JALR` adds its signed 14-bit immediate to the register base with 64-bit two's-complement wrapping, then masks the low two bits of the target so control transfers are 4-byte aligned. `JAL` carries `rd` plus a signed 19-bit word offset. `JMP` and `JALS` use the whole low 24 bits as a signed word offset; `JALS` writes its return address to `r1`. Deployable artifacts carrying a `CNTR` interface additionally enforce protected returns: direct calls linking `r1` push the expected return PC onto a host-protected stack, and only canonical `JALR r0, r1, 0` returns may pop it. A mismatch, noncanonical indirect transfer or `HALT` traps `ControlFlowViolation` and a depth above 1,024 traps `CallDepthExceeded`, before the target executes. At invocation start the VM captures the aligned initial `r1`; an empty protected stack must return to that exact captured address, which must also be a `HALT` instruction or the host's end-of-code sentinel. Raw code loaded with `IVM::load_code` retains the general opcode semantics for low-level tests and tooling, and each load installs the default non-ZK execution profile independently of the previously loaded image.

## Encoding

Every instruction is one 32-bit little-endian word. Bits 31..24 hold the primary opcode; the
remaining 24 bits are laid out by the opcode's operand format. There are 32 general-purpose
registers, so every register field is five bits wide. Helpers in `encoding::wide` and
`instruction::wide` are the canonical encoders/decoders (`instruction::wide::OperandFormat`,
`operand_format`, `validate_word`), and all code emission in the Kotodama compiler and reference
tooling uses them exclusively. The encoders reject out-of-range registers and immediates instead of
truncating them.

| Format | Opcodes | Bits 23..19 | Bits 18..14 | Bits 13..0 |
|---|---|---|---|---|
| Register3 | ALU, compare, MUL*, DIV*, REM*, ROTL/ROTR, MIN/MAX, DIV_CEIL, GCD, MEAN, CMOV | `rd` | `rs1` | `rs2` in 13..9; 8..0 zero |
| Register2 | NOT, NEG, POPCNT, CLZ, CTZ, ISQRT, ABS | `rd` | `rs1` | zero |
| Immediate | ADDI, ANDI, ORI, XORI, CMOVI, LOAD64, JALR | `rd` | `rs1`/base | signed `imm14` |
| RotateImmediate | ROTL_IMM, ROTR_IMM | `rd` | `rs1` | amount in 5..0; 13..6 zero |
| Store | STORE64 | value | base | signed byte displacement |
| Branch | BEQ, BNE, BLT, BGE, BLTU, BGEU | left | right | signed word offset |
| Jal | JAL | `rd` | signed 19-bit word offset in 18..0 | |
| Offset24 | JMP, JALS | signed 24-bit word offset in 23..0 | | |
| Syscall | SCALL | 24-bit syscall number in 23..0 | | |
| Literal | LDLIT, LDI64 | `rd` | 18..16 zero; `u16` index in 15..0 | |
| NoOperands | HALT | zero | zero | zero |

Every bit a format does not assign is reserved and must be zero. Admission rejects a word with a
reserved bit set (`DecodeError`), so each admitted instruction has exactly one encoding. Branch and
direct-transfer offsets are expressed in instruction words relative to the instruction itself. The
format table, register count, ZK tag rule and instruction fault mapping are bound into the ABI
descriptor hash.

## Operand conventions

- Immediate variants replace `rs2` with a signed 14-bit immediate.
- ZK mode joins privacy tags: a two-source result is private when either source is private.
  Branch operands, DIV/DIVU/REM/REMU/DIV_CEIL/ABS operands, memory bases, JALR bases and CMOV/CMOVI
  conditions must be public.
- Faults: a zero divisor traps `Numeric(DivisionByZero)`; `i64::MIN / -1`, `REM(i64::MIN, -1)`,
  `ABS(i64::MIN)` and a ceiling quotient above `i64::MAX` trap `Numeric(RegisterIntegerOverflow)`.
  ADD/SUB/MUL/NEG/shifts/rotates wrap without faulting.
- `SCALL` (`0x60`) carries the 24-bit syscall number in bits 23..0; there is no other syscall
  encoding.
- `HALT` is the only zero-gas opcode. Gas is the only execution budget: the caller supplies it and
  nested invocations draw from the parent's remaining gas; the header `max_cycles` field is only
  the ZK trace bound and never converts into gas.
