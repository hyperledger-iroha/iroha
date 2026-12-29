//! Check raw integer loops for V1 state page unpacking and integer reductions.
//!
//! Unpacking uses the scan count in r12. Reduction uses fresh allocation.
//! The list length in guest memory can be modified and is never a premise.

use super::{Flow, Pricing, Scope, Step, destination, step};
use ivm::syscalls::{
    SYSCALL_ALLOC, SYSCALL_BUILD_PATH_KEY_NORITO, SYSCALL_INPUT_PUBLISH_TLV, SYSCALL_INT_ADD,
    SYSCALL_STATE_GET, SYSCALL_STATE_MAP_KEY_AT, SYSCALL_STATE_SCAN, SYSCALL_STATE_VALUE_DECODE,
    SYSCALL_STATE_VALUE_ENCODE,
};
use ivm_abi::{
    encoding::wide::{encode_branch, encode_ri, encode_scall},
    instruction::wide::{
        self,
        arithmetic::{ADD, ADDI, MUL},
        control::{BEQ, BGE, JAL, JMP},
        memory::{LDLIT, LOAD64, STORE64},
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fact {
    Unknown,
    Zero,
    One,
    Count,
}

/// Recover a smaller literal request only if all paths into the scan agree.
/// The one permitted join skips publication of an absent cursor. Both arms
/// preserve r12, and a successful INPUT_PUBLISH_TLV writes only r10.
fn requested_limit(
    mut pc: usize,
    words: &[[u8; 4]],
    joins: &[bool],
    unique_jump: &[Option<usize>],
) -> Option<u64> {
    let word = |at: usize| u32::from_le_bytes(words[at]);
    let mut source = 12;
    for _ in 0..32 {
        if joins[pc] {
            let start = pc.checked_sub(4)?;
            if unique_jump[pc] != Some(start)
                || joins[start..pc].contains(&true)
                || source == 10
                || source == 11
                || word(start) != encode_branch(BEQ, 11, 0, 4)
                || word(start + 1) != encode_ri(ADDI, 10, 11, 0)
                || word(start + 2) != encode_scall(SYSCALL_INPUT_PUBLISH_TLV)
                || word(start + 3) != encode_ri(ADDI, 11, 10, 0)
            {
                return None;
            }
            pc = start;
        }
        pc = pc.checked_sub(1)?;
        let current = word(pc);
        match wide::opcode(current) {
            ADDI if wide::rd(current) == source => {
                source = wide::rs1(current);
                if source == 0 {
                    return u64::try_from(wide::imm14(current)).ok().filter(|&n| n != 0);
                }
                if wide::imm14(current) != 0 {
                    return None;
                }
            }
            ADDI | LDLIT if wide::rd(current) != source => {}
            _ if current == encode_scall(SYSCALL_INPUT_PUBLISH_TLV) && source != 10 => {}
            _ => return None,
        }
    }
    None
}

/// Follow the scan result through exact register copies and the list allocation.
/// A direct entry at the scan is safe. An entry after the scan could forge r12.
fn initial_registers(
    head: usize,
    words: &[[u8; 4]],
    joins: &[bool],
) -> Option<(usize, [Fact; 32])> {
    let scan = (head.saturating_sub(64)..head)
        .rev()
        .find(|&pc| u32::from_le_bytes(words[pc]) == encode_scall(SYSCALL_STATE_SCAN))?;
    let mut registers = [Fact::Unknown; 32];
    registers[0] = Fact::Zero;
    registers[12] = Fact::Count;
    for pc in scan + 1..head {
        if joins[pc] {
            return None;
        }
        let word = u32::from_le_bytes(words[pc]);
        match wide::opcode(word) {
            ADDI if wide::rd(word) != 0 => {
                let src = registers[wide::rs1(word)];
                registers[wide::rd(word)] = match (src, wide::imm14(word)) {
                    (value, 0) => value,
                    (Fact::Zero, 1) => Fact::One,
                    _ => Fact::Unknown,
                };
            }
            STORE64 => {}
            _ if word == encode_scall(SYSCALL_ALLOC) => registers[10..=15].fill(Fact::Unknown),
            _ => return None,
        }
    }
    Some((scan, registers))
}

/// Bound a straight-line integer reduction independently of its guest length.
/// The caller checked a unique unconditional backedge, no internal joins, and
/// the sole exit at the BGE guard. Each completed iteration publishes at least
/// one fresh integer TLV. Neither allocator can rewind within this instruction
/// subset. A normal return also pays for the last guard.
fn reduction(
    head: usize,
    tail: usize,
    exit: usize,
    words: &[[u8; 4]],
    joins: &[bool],
    pricing: Pricing<'_>,
) -> Option<Step> {
    use iroha_primitives::numeric_abi::NUMERIC_POINTER_ENVELOPE_OVERHEAD_V1;
    use ivm::Memory;
    use ivm_abi::numeric::{NUMERIC_FAILURE_MODE_REGISTER, NUMERIC_FAILURE_TRAP};

    let trap = encode_ri(
        ADDI,
        u8::try_from(NUMERIC_FAILURE_MODE_REGISTER).ok()?,
        0,
        i16::try_from(NUMERIC_FAILURE_TRAP).ok()?,
    );
    let mut iteration = 0_u64;
    let mut bytes = 0_u64;
    for pc in head..=tail {
        let current = u32::from_le_bytes(words[pc]);
        if (head + 1..tail).contains(&pc) {
            match wide::opcode(current) {
                ADDI | ADD | MUL | LDLIT | LOAD64 => {}
                _ if current == encode_scall(SYSCALL_INT_ADD)
                    && u32::from_le_bytes(words[pc - 1]) == trap =>
                {
                    // A failed status-mode add can return without allocating.
                    // Trapping mode can only continue after publication.
                    bytes = bytes.checked_add(NUMERIC_POINTER_ENVELOPE_OVERHEAD_V1 as u64)?;
                }
                _ => return None,
            }
        }
        iteration = iteration.checked_add(step(pc, words, joins, &[], pricing).ok()?.own)?;
    }
    let maximum = Memory::INPUT_SIZE
        .checked_add(Memory::HEAP_MAX_SIZE)?
        .checked_div(bytes)?;
    let last = step(head, words, joins, &[], pricing).ok()?.own;
    Some(Step {
        flow: Flow::Continue(exit),
        own: iteration.checked_mul(maximum)?.checked_add(last)?,
    })
}

/// Validate the common guard, backedge and entry conditions before choosing a rank.
pub(super) fn summarize(
    head: usize,
    tail: usize,
    words: &[[u8; 4]],
    joins: &[bool],
    unique_jump: &[Option<usize>],
    pricing: Pricing<'_>,
) -> Option<Step> {
    let word = |pc: usize| u32::from_le_bytes(words[pc]);
    if pricing.scope != Scope::Returned
        || wide::opcode(word(head)) != BGE
        || !(3..=256).contains(&tail.checked_sub(head)?)
        || joins[head + 1..=tail].contains(&true)
    {
        return None;
    }
    let exit = destination(head, word(head))?;
    let back = word(tail);
    if exit <= tail
        || exit >= words.len()
        || destination(tail, back)? != head
        || !(wide::opcode(back) == JMP || (wide::opcode(back) == JAL && wide::rd(back) == 0))
    {
        return None;
    }
    if (head + 1..tail).any(|pc| word(pc) == encode_scall(SYSCALL_INT_ADD)) {
        return reduction(head, tail, exit, words, joins, pricing);
    }
    // Unpacking increments a zero-based index up to an unchanged scan count.
    let index = wide::branch_lhs(word(head));
    let count = wide::branch_rhs(word(head));
    let add = word(tail - 2);
    let copy = word(tail - 1);
    let unit = wide::rs2(add);
    let saved = [index, count, unit];
    let (scan, initial) = initial_registers(head, words, joins)?;
    if saved.iter().any(|&r| r == 0 || (10..=15).contains(&r))
        || initial[index] != Fact::Zero
        || initial[count] != Fact::Count
        || initial[unit] != Fact::One
        || wide::opcode(add) != ADD
        || wide::rs1(add) != index
        || wide::rd(add) == 0
        || saved.contains(&wide::rd(add))
        || wide::opcode(copy) != ADDI
        || wide::rd(copy) != index
        || wide::rs1(copy) != wide::rd(add)
        || wide::imm14(copy) != 0
    {
        return None;
    }
    // Only r10..r15 can be outputs of these host calls. Stores cannot
    // influence the rank, and the schema proof still checks every codec call.
    let mut iteration = 0_u64;
    for pc in head..=tail {
        let current = word(pc);
        if (head + 1..tail - 2).contains(&pc) {
            match wide::opcode(current) {
                STORE64 => {}
                ADDI | ADD | MUL | LDLIT | LOAD64 if !saved.contains(&wide::rd(current)) => {}
                _ if [
                    SYSCALL_STATE_MAP_KEY_AT,
                    SYSCALL_STATE_VALUE_ENCODE,
                    SYSCALL_STATE_VALUE_DECODE,
                    SYSCALL_BUILD_PATH_KEY_NORITO,
                    SYSCALL_STATE_GET,
                ]
                .iter()
                .any(|&n| current == encode_scall(n)) => {}
                _ => return None,
            }
        }
        iteration = iteration.checked_add(step(pc, words, joins, &[], pricing).ok()?.own)?;
    }
    let final_test = step(head, words, joins, &[], pricing).ok()?.own;
    let maximum = ivm::state_scan::MAX_STATE_SCAN_CANDIDATES_V1 as u64;
    let count = requested_limit(scan, words, joins, unique_jump)
        .map_or(maximum, |limit| limit.min(maximum));
    Some(Step {
        flow: Flow::Continue(exit),
        own: iteration.checked_mul(count)?.checked_add(final_test)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ivm_abi::encoding::wide::{encode_offset24, encode_rr, encode_store};

    #[test]
    fn limit_requires_dominance_even_across_conditional_cursor_publication() {
        let words = [
            encode_ri(ADDI, 23, 0, 2),
            encode_ri(ADDI, 12, 23, 0),
            encode_branch(BEQ, 11, 0, 4),
            encode_ri(ADDI, 10, 11, 0),
            encode_scall(SYSCALL_INPUT_PUBLISH_TLV),
            encode_ri(ADDI, 11, 10, 0),
            encode_scall(SYSCALL_STATE_SCAN),
        ]
        .map(u32::to_le_bytes);
        let mut joins = [false; 7];
        joins[6] = true;
        let mut direct = [None; 7];
        direct[6] = Some(2);
        assert_eq!(requested_limit(6, &words, &joins, &direct), Some(2));
        assert_eq!(requested_limit(6, &words, &joins, &[None; 7]), None);
        for entry in 1..6 {
            let mut alternate = joins;
            alternate[entry] = true;
            assert_eq!(requested_limit(6, &words, &alternate, &direct), None);
        }
        let mut write = words;
        write[5] = encode_ri(ADDI, 12, 0, 64).to_le_bytes();
        assert_eq!(requested_limit(6, &write, &joins, &direct), None);
    }

    #[test]
    fn authenticated_page_count_and_each_register_of_the_rank_are_required() {
        let code = [
            encode_scall(SYSCALL_STATE_SCAN),
            encode_ri(ADDI, 5, 12, 0),
            encode_ri(ADDI, 4, 0, 0),
            encode_ri(ADDI, 23, 0, 1),
            encode_branch(BGE, 4, 5, 5),
            encode_store(STORE64, 9, 4, 0),
            encode_rr(ADD, 22, 4, 23),
            encode_ri(ADDI, 4, 22, 0),
            encode_offset24(JMP, -4),
            encode_ri(ADDI, 6, 0, 0),
        ];
        let check = |code: [u32; 10], extra: usize| {
            let mut joins = [false; 10];
            joins[4] = true;
            joins[extra] = true;
            let pricing = Pricing {
                scope: Scope::Returned,
                ..Pricing::default()
            };
            summarize(
                4,
                8,
                &code.map(u32::to_le_bytes),
                &joins,
                &[None; 10],
                pricing,
            )
        };
        let bound = check(code, 0).unwrap();
        let price = |&w: &u32| ivm::gas::cost_of(w).unwrap();
        assert_eq!(
            bound.own,
            64 * code[4..9].iter().map(price).sum::<u64>() + price(&code[4])
        );
        assert!(matches!(bound.flow, Flow::Continue(9)));
        for entry in [1, 2, 3, 5, 6, 7, 8] {
            assert!(check(code, entry).is_none());
        }
        for (at, replacement) in [
            (0, encode_scall(SYSCALL_STATE_GET)),
            // r13 counts examined keys, including deleted entries.
            (1, encode_ri(ADDI, 5, 13, 0)),
            (1, encode_ri(ADDI, 5, 12, 1)),
            (2, encode_ri(ADDI, 4, 3, 0)),
            (3, encode_ri(ADDI, 23, 0, 0)),
            (4, encode_branch(BGE, 5, 4, 5)),
            (5, encode_ri(LOAD64, 4, 9, 0)),
            (5, encode_ri(ADDI, 5, 5, 1)),
            (5, encode_ri(ADDI, 23, 0, 0)),
            (5, encode_scall(SYSCALL_STATE_SCAN)),
            (6, encode_rr(ADD, 5, 4, 23)),
            (6, encode_rr(ADD, 22, 4, 4)),
            (7, encode_ri(ADDI, 4, 22, -1)),
            (8, encode_offset24(JMP, -3)),
        ] {
            let mut altered = code;
            altered[at] = replacement;
            assert!(check(altered, 0).is_none(), "accepted mutation at {at}");
        }
    }

    #[test]
    fn integer_reduction_uses_fresh_bytes_instead_of_the_guest_count() {
        use iroha_primitives::numeric_abi::NUMERIC_POINTER_ENVELOPE_OVERHEAD_V1;
        use ivm::Memory;
        let code = [
            encode_branch(BGE, 8, 24, 6),
            encode_ri(ADDI, 14, 0, 0),
            encode_scall(SYSCALL_INT_ADD),
            encode_ri(ADDI, 14, 0, 0),
            encode_scall(SYSCALL_INT_ADD),
            encode_offset24(JMP, -5),
            encode_ri(wide::control::JALR, 0, 1, 0),
        ];
        let check = |code: [u32; 7], scope, alternate: usize| {
            let mut joins = [false; 7];
            joins[alternate] = true;
            summarize(
                0,
                5,
                &code.map(u32::to_le_bytes),
                &joins,
                &[None; 7],
                Pricing {
                    scope,
                    ..Pricing::default()
                },
            )
        };
        let price = check(code, Scope::Returned, 0).unwrap();
        let bytes = Memory::INPUT_SIZE + Memory::HEAP_MAX_SIZE;
        let iterations = bytes / (2 * NUMERIC_POINTER_ENVELOPE_OVERHEAD_V1 as u64);
        assert!(matches!(price.flow, Flow::Continue(6)));
        assert_eq!(price.own, (1 + 2 * (1 + 5 + 2_116) + 2) * iterations + 1);
        assert!(check(code, Scope::Execution, 0).is_none());
        for join in 1..=5 {
            assert!(check(code, Scope::Returned, join).is_none());
        }
        for (pc, replacement) in [
            (1, encode_ri(ADDI, 14, 0, 1)),
            (1, encode_ri(ADDI, 14, 3, 0)),
            (2, encode_scall(SYSCALL_ALLOC)),
            (2, encode_scall(SYSCALL_STATE_GET)),
            (2, encode_ri(wide::control::JALR, 0, 1, 0)),
            (3, encode_offset24(JMP, 2)),
            (3, encode_store(STORE64, 8, 24, 0)),
            (5, encode_offset24(JMP, -4)),
        ] {
            let mut changed = code;
            changed[pc] = replacement;
            assert!(
                check(changed, Scope::Returned, 0).is_none(),
                "replacement at {pc}"
            );
        }
        let mut no_allocation = code;
        no_allocation[2] = code[1];
        no_allocation[4] = code[1];
        assert!(check(no_allocation, Scope::Returned, 0).is_none());
    }
}
