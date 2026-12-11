//! Shorten C10 conditional branches once all block targets have concrete addresses.

use super::*;

/// Test the signed word displacement after removing this branch's own jump. Removing
/// additional words between the endpoints can only decrease the absolute displacement.
pub(super) fn fits(jump_at: usize, target: usize) -> bool {
    let branch_at = jump_at - 4;
    if target > jump_at {
        (target - jump_at) / 4 <= IMM14_MAX as usize
    } else {
        target <= branch_at && (branch_at - target) / 4 <= IMM14_MIN.unsigned_abs() as usize
    }
}

/// The emitter nominates only the private second word of a structured conditional.
/// No label, entrypoint or call can enter that word. All relative instructions and
/// debug/literal PCs must still use the same original-to-final address map.
pub(super) fn compact(
    mut code: Vec<u8>,
    relocations: Vec<ControlRelocation>,
    removed_jumps: Vec<usize>,
) -> Result<(Vec<u8>, CodeOffsetMap), String> {
    let mut read = 0;
    let mut write = 0;
    for &jump_at in &removed_jumps {
        code.copy_within(read..jump_at, write);
        write += jump_at - read;
        read = jump_at + 4;
    }
    let len = code.len() - removed_jumps.len() * 4;
    code.copy_within(read.., write);
    code.truncate(len);

    let map = CodeOffsetMap {
        islands: Vec::new(),
        removed_jumps,
    };
    let mut jumps = map.removed_jumps.iter().copied().peekable();
    let mut relocations = relocations.into_iter();
    while let Some(relocation) = relocations.next() {
        let source = map.compacted(relocation.at);
        match relocation.kind {
            ControlRelocationKind::Conditional(word) => {
                let paired = jumps.next_if_eq(&(relocation.at + 4)).is_some();
                let target = if paired {
                    let jump = relocations
                        .next()
                        .expect("compiler-emitted conditional jump");
                    debug_assert_eq!(jump.at, relocation.at + 4);
                    debug_assert!(matches!(
                        jump.kind,
                        ControlRelocationKind::Transfer(TransferKind::Jump)
                    ));
                    debug_assert_eq!(relocation.target, relocation.at + 8);
                    jump.target
                } else {
                    relocation.target
                };
                patch_conditional(
                    Isa::C10,
                    &mut code,
                    source,
                    map.compacted(target),
                    word,
                    paired,
                )?;
            }
            ControlRelocationKind::Transfer(TransferKind::Jump) => patch_jump_transfer(
                Isa::C10,
                &mut code,
                source,
                map.compacted(relocation.target),
            )?,
            ControlRelocationKind::Transfer(TransferKind::Call) => patch_call_transfer(
                Isa::C10,
                &mut code,
                source,
                map.compacted(relocation.target),
            )?,
        }
    }
    debug_assert!(jumps.next().is_none());
    Ok((code, map))
}

#[cfg(test)]
mod tests {
    use super::*;
    use instruction::wide::control::*;

    #[test]
    fn shortening_accepts_both_exact_endpoints() {
        let branch = (1 + usize::from(IMM14_MIN.unsigned_abs())) * 4;
        let jump = branch + 4;
        let lowest = branch - 4 * usize::from(IMM14_MIN.unsigned_abs());
        let highest = jump + 4 * IMM14_MAX as usize;
        assert!(fits(jump, lowest));
        assert!(!fits(jump, lowest - 4));
        assert!(fits(jump, highest));
        assert!(!fits(jump, highest + 4));
        assert!(!fits(jump, jump));
        assert!(fits(jump, branch));
    }

    #[test]
    fn out_of_range_edge_keeps_its_jump_while_a_near_edge_shrinks() {
        let isa = Isa::C10;
        // The first jump is still too far even after the second pair shrinks.
        let target = (IMM14_MAX as usize + 3) * 4;
        let mut code = Vec::new();
        push_word(&mut code, isa.encode_branch(BNE, 2, 0, 2));
        push_word(&mut code, isa.encode_jal(0, (target - 4) as i32).unwrap());
        push_word(&mut code, isa.encode_branch(BEQ, 3, 0, 2));
        push_word(&mut code, isa.encode_jal(0, -12).unwrap());
        let literal_at = code.len();
        let literals = LiteralPool::new(isa);
        emit_i64_literal_load(&mut code, &literals, 13, -7);
        code.resize(target + 4, 0);
        write_word(&mut code, target, isa.encode_halt());
        assert!(!fits(4, target));
        let (code, map) = relax_control_transfers_with_trampolines(
            isa,
            code,
            &[],
            vec![12],
            TRAMPOLINE_HOP_BYTES,
        )
        .unwrap();
        let word = |at| u32::from_le_bytes(code[at..at + 4].try_into().unwrap());
        assert_eq!(word(0), isa.encode_branch(BNE, 2, 0, 2));
        assert_eq!(word(4), isa.encode_jal(0, (target - 8) as i32).unwrap());
        assert_eq!(word(8), isa.encode_branch(BNE, 3, 0, -2));
        assert_eq!(map.instruction(literal_at), literal_at - 4);
        assert_eq!(
            word(map.instruction(literal_at)),
            isa.encode_literal(instruction::wide::memory::LDI64, 13, 0)
        );
        assert_eq!(word(map.entry(target)), isa.encode_halt());
    }

    #[test]
    fn a_deferred_transfer_keeps_its_neighboring_branch_pair() {
        let isa = Isa::C10;
        let mut code = Vec::new();
        push_word(&mut code, isa.encode_branch(BNE, 4, 5, 2));
        push_word(&mut code, isa.encode_jal(0, 12).unwrap());
        let at = reserve_word(&mut code);
        let first_literal = code.len();
        let literals = LiteralPool::new(isa);
        for _ in 0..30 {
            emit_literal_load(
                &mut code,
                &literals,
                12,
                DataKey::Pointer(crate::ir::DataRefKind::Name, "fee".into()),
            );
        }
        let target = code.len();
        push_word(&mut code, isa.encode_halt());
        let deferred = [DeferredTransfer {
            at,
            target,
            kind: TransferKind::Jump,
        }];
        let (code, map) =
            relax_control_transfers_with_trampolines(isa, code, &deferred, vec![4], 32).unwrap();
        assert!(!map.islands.is_empty());
        assert!(map.removed_jumps.is_empty());
        let expected = isa.encode_literal(instruction::wide::memory::LDLIT, 12, 0);
        for old_pc in (first_literal..target).step_by(4) {
            let pc = map.instruction(old_pc);
            assert_eq!(&code[pc..pc + 4], &expected.to_le_bytes());
        }
        assert_eq!(&code[0..4], &isa.encode_branch(BNE, 4, 5, 2).to_le_bytes());
        assert_eq!(&code[4..8], &isa.encode_jal(0, 12).unwrap().to_le_bytes());
    }

    #[test]
    fn both_edges_and_crossing_calls_follow_the_same_pc_map() {
        let isa = Isa::C10;
        for (opcode, inverse) in [
            (BEQ, BNE),
            (BNE, BEQ),
            (BLT, BGE),
            (BGE, BLT),
            (BLTU, BGEU),
            (BGEU, BLTU),
        ] {
            // A forward call crosses two removable jumps. A fixed skip (word 3)
            // and a backward jump in the other conditional cross one each.
            let words = [
                isa.encode_jal(1, 28).unwrap(),
                isa.encode_branch(opcode, 2, 3, 2),
                isa.encode_jal(0, 20).unwrap(),
                isa.encode_branch(BEQ, 8, 0, 3),
                isa.encode_branch(inverse, 4, 5, 2),
                isa.encode_jal(0, -16).unwrap(),
                isa.encode_addi(2, 0, 1).unwrap(),
                isa.encode_halt(),
            ];
            let original = words
                .iter()
                .flat_map(|word| word.to_le_bytes())
                .collect::<Vec<_>>();
            let relocations = scan_control_relocations(isa, &original, &[]).unwrap();
            let (code, map) = compact(original, relocations, vec![8, 20]).unwrap();
            assert_eq!(
                code.as_slice(),
                [
                    isa.encode_jal(1, 20).unwrap(),
                    isa.encode_branch(inverse, 2, 3, 4),
                    isa.encode_branch(BEQ, 8, 0, 2),
                    isa.encode_branch(opcode, 4, 5, -2),
                    words[6],
                    words[7],
                ]
                .map(u32::to_le_bytes)
                .as_flattened()
            );
            // The original fallthrough (12), taken target (28), literal/statement PC
            // (24) and exclusive function end (32) all map to surviving boundaries.
            assert_eq!([12, 28, 24, 32].map(|pc| map.entry(pc)), [8, 20, 16, 24]);
            assert_eq!(map.instruction(24), 16);
        }
    }
}
