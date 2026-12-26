//! A checked ranking argument for a single-entry, straight-line counted loop.
//!
//! Work from admitted instructions and literal data. Source annotations and
//! asserted compiler trip counts cannot authorize a bytecode backedge.

use super::{Flow, Pricing, Step, add, destination, step};
use ivm::syscalls::{SYSCALL_INT_ADD, SYSCALL_INT_LT, is_numeric_v1_syscall};
use ivm_abi::{
    encoding::wide::{encode_ri, encode_scall},
    instruction::wide::{self, OperandFormat as Format, arithmetic::ADDI, control, memory::LDLIT},
};

fn constant(word: u32, register: usize, ints: &[Option<u64>]) -> Option<u64> {
    if wide::opcode(word) == LDLIT && wide::rd(word) == register {
        return ints.get(wide::literal_index(word)).copied().flatten();
    }
    None
}

/// A single direct backedge targets the test and no call or jump may enter
/// the body or bypass the initialization. The initial value is literal zero.
fn initialized(
    head: usize,
    index: usize,
    words: &[[u8; 4]],
    joins: &[bool],
    ints: &[Option<u64>],
) -> bool {
    for pc in (head.saturating_sub(32)..head).rev() {
        let word = u32::from_le_bytes(words[pc]);
        if wide::rd(word) == index {
            return constant(word, index, ints) == Some(0);
        }
        if joins[pc] || !matches!(wide::opcode(word), ADDI | LDLIT) {
            return false;
        }
    }
    false
}

/// The index has exactly one writer per iteration. It must receive the
/// immediate result of checked addition by literal one in trapping mode.
fn increment(pc: usize, index: u8, words: &[[u8; 4]], ints: &[Option<u64>]) -> bool {
    let word = |offset| u32::from_le_bytes(words[pc - offset]);
    pc >= 6
        && word(6) == encode_ri(ADDI, 10, index, 0)
        && constant(word(5), 11, ints) == Some(1)
        && word(4) == encode_ri(ADDI, 12, 0, 0)
        && word(3) == encode_ri(ADDI, 13, 0, 0)
        && word(2) == encode_ri(ADDI, 14, 0, 0)
        && word(1) == encode_scall(SYSCALL_INT_ADD)
        && word(0) == encode_ri(ADDI, index, 10, 0)
}

pub(super) fn summarize(
    head: usize,
    tail: usize,
    words: &[[u8; 4]],
    joins: &[bool],
    ints: &[Option<u64>],
) -> Option<Step> {
    let exit = tail.checked_add(1)?;
    if exit >= words.len() || tail < head + 11 || joins[head + 1..=tail].contains(&true) {
        return None;
    }
    let word = |pc: usize| u32::from_le_bytes(words[pc]);
    let index = u8::try_from(wide::rs1(word(head))).ok()?;
    let branch = word(head + 3);
    let back = word(tail);
    if !(16..=30).contains(&index)
        || !initialized(head, usize::from(index), words, joins, ints)
        || word(head) != encode_ri(ADDI, 10, index, 0)
        || word(head + 2) != encode_scall(SYSCALL_INT_LT)
        || wide::opcode(branch) != control::BEQ
        || wide::branch_lhs(branch) != 10
        || wide::branch_rhs(branch) != 0
        || destination(head + 3, branch) != Some(exit)
        || !(wide::opcode(back) == control::JMP
            || (wide::opcode(back) == control::JAL && wide::rd(back) == 0))
        || destination(tail, back) != Some(head)
    {
        return None;
    }
    let count = constant(word(head + 1), 11, ints)?;
    let mut advanced = false;
    let mut iteration = 0;
    let mut last_test = 0;
    for pc in head..=tail {
        let current = word(pc);
        if (head + 4..tail).contains(&pc) {
            // Numeric operations only publish fresh allocations and write
            // r10/r11. No stores may modify an existing index envelope.
            match wide::validate_word(current).ok()? {
                Format::Syscall if is_numeric_v1_syscall(wide::syscall_number(current)) => {}
                Format::Immediate if wide::opcode(current) == control::JALR => return None,
                Format::Immediate
                | Format::Register2
                | Format::Register3
                | Format::RotateImmediate
                | Format::Literal => {
                    if wide::rd(current) == usize::from(index) {
                        if advanced || pc < head + 10 || !increment(pc, index, words, ints) {
                            return None;
                        }
                        advanced = true;
                    }
                }
                _ => return None,
            }
        }
        // No frame transitions are admitted, so no child table is needed.
        let gas = step(pc, words, joins, &[], Pricing::default()).ok()?.own;
        iteration = add(iteration, gas).ok()?;
        if pc == head + 3 {
            last_test = iteration;
        }
    }
    if !advanced {
        return None;
    }
    Some(Step {
        flow: Flow::Continue(exit),
        own: iteration.checked_mul(count)?.checked_add(last_test)?,
    })
}
