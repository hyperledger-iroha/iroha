//! A checked ranking argument for a counted loop with a single entry and exit target.
//!
//! Work from admitted instructions and literal data. Source annotations and
//! asserted compiler trip counts cannot authorize a bytecode backedge.

use super::{Flow, Pricing, Step, add, destination, step};
use ivm::syscalls::{
    SYSCALL_INPUT_PUBLISH_TLV, SYSCALL_INT_ADD, SYSCALL_INT_LT, SYSCALL_TRANSFER_ASSET_SCOPED,
    is_numeric_v1_syscall,
};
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

/// Follow the sole index write backwards through register copies. Parallel
/// moves may save the result in a temporary and shuffle unrelated registers.
/// A complete iteration must copy the successful trapping INT_ADD result.
/// No edge can enter the middle of this sequence.
fn increment(first: usize, pc: usize, index: u8, words: &[[u8; 4]], ints: &[Option<u64>]) -> bool {
    let word = |at: usize| u32::from_le_bytes(words[at]);
    let mut source = usize::from(index);
    for at in (first..=pc).rev() {
        let current = word(at);
        if wide::opcode(current) == ADDI && wide::imm14(current) == 0 {
            if wide::rd(current) == source {
                source = wide::rs1(current);
                if source == 0 {
                    return false;
                }
            }
            continue;
        }
        return source == 10
            && current == encode_scall(SYSCALL_INT_ADD)
            && at - first >= 5
            && word(at - 5) == encode_ri(ADDI, 10, index, 0)
            && constant(word(at - 4), 11, ints) == Some(1)
            && word(at - 3) == encode_ri(ADDI, 12, 0, 0)
            && word(at - 2) == encode_ri(ADDI, 13, 0, 0)
            && word(at - 1) == encode_ri(ADDI, 14, 0, 0);
    }
    false
}

pub(super) fn summarize(
    head: usize,
    tail: usize,
    words: &[[u8; 4]],
    joins: &[bool],
    ints: &[Option<u64>],
) -> Option<Step> {
    if tail >= words.len() || tail < head + 11 || joins[head + 1..=tail].contains(&true) {
        return None;
    }
    let word = |pc: usize| u32::from_le_bytes(words[pc]);
    let index = u8::try_from(wide::rs1(word(head))).ok()?;
    let branch = word(head + 3);
    // The exit may follow out-of-line join blocks. The taken guard goes
    // directly there. The unconditional backedge prevents fallthrough.
    // Other paths into the intervening blocks still pay for those blocks.
    let exit = destination(head + 3, branch)?;
    let back = word(tail);
    if !matches!(index, 2..=9 | 16..=30)
        || !initialized(head, usize::from(index), words, joins, ints)
        || word(head) != encode_ri(ADDI, 10, index, 0)
        || word(head + 2) != encode_scall(SYSCALL_INT_LT)
        || wide::opcode(branch) != control::BEQ
        || wide::branch_lhs(branch) != 10
        || wide::branch_rhs(branch) != 0
        || exit <= tail
        || exit >= words.len()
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
            // Numeric calls write r10/r11. Publication only reuses owned
            // bytes or makes a fresh allocation and writes r10. Core queues
            // a scoped transfer without writing guest registers or memory.
            // All preserve the saved index and its immutable envelope.
            match wide::validate_word(current).ok()? {
                // Taking a break pays only a prefix of this iteration. The
                // same continuation is already charged by the guard.
                Format::Branch if destination(pc, current) == Some(exit) => {}
                Format::Syscall => {
                    let number = wide::syscall_number(current);
                    if !is_numeric_v1_syscall(number)
                        && !matches!(
                            number,
                            SYSCALL_INPUT_PUBLISH_TLV | SYSCALL_TRANSFER_ASSET_SCOPED
                        )
                    {
                        return None;
                    }
                }
                Format::Immediate if wide::opcode(current) == control::JALR => return None,
                Format::Immediate
                | Format::Register2
                | Format::Register3
                | Format::RotateImmediate
                | Format::Literal => {
                    if wide::rd(current) == usize::from(index) {
                        if advanced || !increment(head + 4, pc, index, words, ints) {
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

#[cfg(test)]
mod tests {
    use ivm_abi::encoding::wide::{encode_branch, encode_jump, encode_literal, encode_offset24};

    use super::{
        super::{Bound, Pricing, costs},
        *,
    };

    #[test]
    fn guard_follows_the_taken_exit_past_join_blocks() {
        // The preheader branches to a cold block after the backedge. It
        // must pay that block before the loop, never on the taken exit.
        let ret = encode_ri(control::JALR, 0, 1, 0);
        let mut code = [
            encode_branch(control::BNE, 3, 0, 14),
            encode_literal(LDLIT, 24, 0),
            encode_ri(ADDI, 10, 24, 0),
            encode_literal(LDLIT, 11, 1),
            encode_scall(SYSCALL_INT_LT),
            encode_branch(control::BEQ, 10, 0, 11),
            encode_ri(ADDI, 10, 24, 0),
            encode_literal(LDLIT, 11, 2),
            encode_ri(ADDI, 12, 0, 0),
            encode_ri(ADDI, 13, 0, 0),
            encode_ri(ADDI, 14, 0, 0),
            encode_scall(SYSCALL_INT_ADD),
            encode_ri(ADDI, 24, 10, 0),
            encode_jump(control::JAL, 0, -11),
            encode_ri(ADDI, 4, 5, 0),
            encode_offset24(control::JMP, -14),
            ret,
        ];
        let price = |code: &[u32], count: u64, other: Option<usize>| {
            let mut frames: Vec<Option<Bound>> = vec![None; code.len()];
            frames[0] = Some(Ok(0));
            if let Some(pc) = other {
                frames[pc] = Some(Ok(0));
            }
            let words: Vec<_> = code.iter().map(|word| word.to_le_bytes()).collect();
            costs(
                &words,
                &frames,
                Pricing::default(),
                &[Some(0), Some(count), Some(1)],
            )
        };
        for n in [0, 1, 3, 900] {
            let rates = price(&code, n, None);
            assert_eq!(rates[2], Ok(4_181 * n + 2_052 + 2));
            assert_eq!(rates[14], Ok(rates[1].unwrap() + 3));
            assert_eq!(rates[0], Ok(rates[14].unwrap() + 1));
        }
        for pc in 2..=13 {
            assert!(price(&code, 3, Some(pc))[0].is_err());
        }
        assert!(price(&code, u64::MAX, None)[0].is_err());
        for dest in [0, 1, 2, 3, 5, 12, 13, 14, 15, 17, 18] {
            let mut changed = code;
            changed[5] = encode_branch(control::BEQ, 10, 0, dest - 5);
            assert!(price(&changed, 3, None)[0].is_err(), "destination {dest}");
        }
        for (pc, replacement) in [
            (0, encode_branch(control::BNE, 3, 0, 9)),
            (12, encode_ri(ADDI, 24, 10, 1)),
            (13, encode_jump(control::JAL, 1, -11)),
            (13, encode_ri(ADDI, 4, 5, 0)),
            (15, encode_offset24(control::JMP, -13)),
            (15, encode_offset24(control::JMP, -6)),
            (16, encode_offset24(control::JMP, -15)),
        ] {
            let mut changed = code;
            changed[pc] = replacement;
            assert!(price(&changed, 3, None)[0].is_err(), "replacement at {pc}");
        }
        code[14] = encode_scall(ivm::syscalls::SYSCALL_STATE_GET);
        let rates = price(&code, 3, None);
        assert!(rates[0].is_err());
        assert!(rates[2].is_ok());
    }

    #[test]
    fn transfer_and_break_preserve_the_saved_index_and_common_exit() {
        use ivm_abi::{encoding::wide::encode_store, instruction::wide::memory::STORE64};

        let code = |index| {
            [
                encode_literal(LDLIT, index, 0),
                encode_ri(ADDI, 10, index, 0),
                encode_literal(LDLIT, 11, 1),
                encode_scall(SYSCALL_INT_LT),
                encode_branch(control::BEQ, 10, 0, 14),
                encode_scall(SYSCALL_INPUT_PUBLISH_TLV),
                encode_scall(SYSCALL_TRANSFER_ASSET_SCOPED),
                encode_branch(control::BNE, 4, 5, 11),
                encode_ri(ADDI, 10, index, 0),
                encode_literal(LDLIT, 11, 2),
                encode_ri(ADDI, 12, 0, 0),
                encode_ri(ADDI, 13, 0, 0),
                encode_ri(ADDI, 14, 0, 0),
                encode_scall(SYSCALL_INT_ADD),
                encode_ri(ADDI, index, 10, 0),
                encode_offset24(control::JMP, -14),
                encode_ri(ADDI, 4, 5, 0),
                encode_ri(ADDI, 5, 4, 0),
                encode_ri(control::JALR, 0, 1, 0),
            ]
        };
        let check = |words: [u32; 19]| {
            summarize(
                1,
                15,
                &words.map(u32::to_le_bytes),
                &[false; 19],
                &[Some(0), Some(3), Some(1)],
            )
        };
        for index in 0..32 {
            let price = check(code(index));
            if matches!(index, 2..=9 | 16..=30) {
                let summary = price.unwrap();
                assert!(matches!(summary.flow, Flow::Continue(18)));
                assert_eq!(
                    summary.own,
                    3 * (4_181 + 5 + 16 + 1_048_576 + 5 + 180 + 1) + 2_052
                );
            } else {
                assert!(price.is_none(), "index r{index}");
            }
        }
        for (pc, replacement) in [
            (5, encode_store(STORE64, 5, 4, 0)),
            (5, encode_ri(ADDI, 8, 10, 0)),
            (6, encode_scall(ivm::syscalls::SYSCALL_ALLOC)),
            (7, encode_branch(control::BNE, 4, 5, 9)),
            (7, encode_branch(control::BNE, 4, 5, 10)),
            (7, encode_offset24(control::JMP, 11)),
        ] {
            let mut words = code(8);
            words[pc] = replacement;
            assert!(check(words).is_none(), "replacement at {pc}");
        }
    }

    #[test]
    fn delayed_increment_requires_an_unbroken_copy_from_the_result() {
        let copy = |dst, src| encode_ri(ADDI, dst, src, 0);
        let check = |suffix: &[u32], first: usize| {
            let words: Vec<_> = [
                copy(10, 9),
                encode_literal(LDLIT, 11, 0),
                copy(12, 0),
                copy(13, 0),
                copy(14, 0),
                encode_scall(SYSCALL_INT_ADD),
            ]
            .into_iter()
            .chain(suffix.iter().copied())
            .map(u32::to_le_bytes)
            .collect();
            increment(first, words.len() - 1, 9, &words, &[Some(1)])
        };
        let moves = [copy(22, 10), copy(23, 8), copy(9, 22)];
        assert!(check(&moves, 0));
        assert!(check(&[copy(22, 10), copy(10, 8), copy(9, 22)], 0));
        assert!(!check(&moves, 1));
        for suffix in [
            [copy(22, 10), copy(22, 8), copy(9, 22)],
            [copy(0, 10), copy(23, 8), copy(9, 0)],
            [copy(22, 11), copy(23, 8), copy(9, 22)],
            [copy(22, 10), encode_ri(ADDI, 23, 8, 1), copy(9, 22)],
            [
                copy(22, 10),
                encode_branch(control::BEQ, 10, 0, 2),
                copy(9, 22),
            ],
            [copy(22, 10), encode_scall(SYSCALL_INT_ADD), copy(9, 22)],
            [copy(22, 10), copy(23, 8), encode_ri(ADDI, 9, 22, 1)],
        ] {
            assert!(!check(&suffix, 0), "{suffix:?}");
        }
    }
}
