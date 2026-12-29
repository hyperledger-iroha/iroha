//! Linear-scan register allocator and stack frame layout for Kotodama IR.
use super::ir::{BasicBlock, Function, Instr, Label, Temp, Terminator};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BinaryHeap, HashMap, HashSet},
};
mod dead_operands;
#[cfg(test)]
mod liveness_tests;
mod rematerialized;
#[cfg(test)]
pub(crate) use dead_operands::with_conservative_host_operands;
#[cfg(test)]
pub(crate) use rematerialized::with_literal_homes;

/// Physical homes of a function's materialized temporaries.
/// Numeric literal references whose every use reloads the canonical literal
/// table have no home; their IR and literal validation remain intact.
#[derive(Debug, PartialEq)]
pub struct Allocation {
    /// Mapping from IR temporaries to physical registers.
    pub regs: HashMap<Temp, usize>,
    /// Mapping from spilled temporaries to stack offsets.
    pub stack: HashMap<Temp, usize>,
    /// Total frame size in bytes (16-byte aligned).
    pub frame_size: usize,
}
/// One register-resident slice of a temporary whose canonical home is a spill slot.
///
/// Split segments are read-only: code generation reloads the spill slot at
/// `start`, uses `register` through `end`, and keeps every definition writing
/// the canonical stack home. This makes control-flow joins and loop-carried
/// multi-definition temporaries safe without inserting edge copies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SplitSegment {
    temp: Temp,
    register: usize,
    start: usize,
    end: usize,
    use_count: usize,
}
/// Reload scheduled at the beginning of a split live segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SplitReload {
    /// Spilled temporary whose canonical stack home is reloaded.
    pub(crate) temp: Temp,
    /// Physical register holding this segment.
    pub(crate) register: usize,
}
/// Internal code-generation plan combining stable stack homes with split ranges.
///
/// The public [`Allocation`] shape remains the canonical home-location view.
/// Code generation uses this plan to give frequently reused spilled values a
/// deterministic second chance at a register after peak pressure has passed.
#[derive(Debug, PartialEq)]
pub(crate) struct AllocationPlan {
    home: Allocation,
    used_register_mask: u32,
    segments: HashMap<Temp, Vec<SplitSegment>>,
    reloads: BTreeMap<usize, Vec<SplitReload>>,
}
impl std::ops::Deref for AllocationPlan {
    type Target = Allocation;
    fn deref(&self) -> &Self::Target {
        &self.home
    }
}
impl AllocationPlan {
    /// Return the register containing `temp` at a source-use position.
    pub(crate) fn register_for_use(&self, temp: Temp, position: usize) -> Option<usize> {
        if let Some(segments) = self.segments.get(&temp) {
            let insertion = segments.partition_point(|segment| segment.start <= position);
            if let Some(segment) = insertion
                .checked_sub(1)
                .and_then(|index| segments.get(index))
                && position <= segment.end
            {
                return Some(segment.register);
            }
        }
        self.home.regs.get(&temp).copied()
    }
    /// Return deterministic spill reloads required before `position` executes.
    pub(crate) fn reloads_at(&self, position: usize) -> &[SplitReload] {
        self.reloads.get(&position).map_or(&[], Vec::as_slice)
    }
    /// Whether a final home or split segment uses this physical IVM register.
    pub(crate) fn uses_register(&self, register: u8) -> bool {
        self.used_register_mask & (1 << register) != 0
    }
    /// Enumerate the callee-save frame slots in ascending register order.
    pub(crate) fn saved_registers(&self) -> Vec<u8> {
        let mut mask = self.used_register_mask & !CALLER_MASK;
        let mut saved = Vec::with_capacity(mask.count_ones() as usize);
        while mask != 0 {
            saved.push(mask.trailing_zeros() as u8);
            mask &= mask - 1;
        }
        saved
    }

    /// Reconstruct the register set independently for structural test controls.
    #[cfg(test)]
    pub(crate) fn used_registers(&self) -> Vec<usize> {
        let mut registers = self
            .home
            .regs
            .values()
            .copied()
            .collect::<std::collections::BTreeSet<_>>();
        for segments in self.segments.values() {
            registers.extend(segments.iter().map(|segment| segment.register));
        }
        registers.into_iter().collect()
    }
    #[cfg(test)]
    fn split_segments(&self, temp: Temp) -> &[SplitSegment] {
        self.segments.get(&temp).map_or(&[], Vec::as_slice)
    }
    #[cfg(test)]
    pub(crate) fn first_split_register(&self, temp: Temp) -> Option<usize> {
        self.segments
            .get(&temp)
            .and_then(|segments| segments.first())
            .map(|segment| segment.register)
    }
    #[cfg(test)]
    fn saved_reload_count(&self) -> usize {
        self.segments
            .values()
            .flatten()
            .map(|segment| segment.use_count.saturating_sub(1))
            .sum()
    }
}
/// Registers r10-r22 are clobbered by calls, syscalls, and fixed-register operations.
pub const CALLER_CLOBBERED_REGS: [usize; 13] = [10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22];
/// Maximum number of recursively flattened argument words in the V1 call ABI.
pub const MAX_ARGUMENT_VALUES: usize = ivm_abi::call::MAX_CALL_WORDS_V1;
/// r10 carries a syscall result or a completed call-table address.
pub const RET_REG: usize = 10;
/// ABI limit for flattened values in a result table.
pub const MAX_RETURN_VALUES: usize = ivm_abi::call::MAX_CALL_WORDS_V1;
/// r31 acts as the stack pointer.
pub const SP_REG: usize = 31;
// Pool of allocatable registers (see policy above)
const ALLOC_POOL: &[usize] = &[2, 3, 4, 5, 6, 7, 8, 9, 23, 24];
const PRESERVED_MASK: u32 = register_mask(ALLOC_POOL);
const CALLER_MASK: u32 = register_mask(&CALLER_CLOBBERED_REGS);

const fn register_mask(registers: &[usize]) -> u32 {
    let mut mask = 0;
    let mut index = 0;
    while index < registers.len() {
        mask |= 1u32 << registers[index];
        index += 1;
    }
    mask
}
#[derive(Clone, Copy, Debug)]
struct Interval {
    temp: Temp,
    start: usize,
    end: usize,
}
fn instruction_preserves_argument_registers(instruction: &Instr) -> bool {
    // The wrapping operations work on whole `int` values and are host calls.
    matches!(
        instruction,
        Instr::Const { .. }
            | Instr::StringConst { .. }
            | Instr::DataRef { .. }
            | Instr::LoadVar { .. }
            | Instr::Copy { .. }
            | Instr::TuplePack { .. }
            | Instr::TupleGet { .. }
            | Instr::Binary { .. }
            | Instr::Unary { .. }
            | Instr::Min { .. }
            | Instr::Max { .. }
            | Instr::Abs { .. }
            | Instr::DivCeil { .. }
            | Instr::Gcd { .. }
            | Instr::Mean { .. }
            | Instr::Isqrt { .. }
            | Instr::Pubkgen { .. }
            | Instr::Valcom { .. }
            | Instr::PointerFromString { .. }
            | Instr::Load64Imm { .. }
            | Instr::Load64 { .. }
            | Instr::Store64Imm { .. }
            | Instr::Store64 { .. }
            | Instr::MapLoadPair { .. }
            | Instr::MapGet { .. }
            | Instr::MapSet { .. }
    )
}
/// Caller-saved register exclusions shared by the home and split allocation passes.
#[derive(Debug, Default)]
struct ArgumentRegisterClobbers {
    /// Union of all live-across values (including virtual tuple members) and
    /// operands that a clobber might overwrite before consuming them.
    forbidden_homes: HashSet<Temp>,
    /// Sorted instruction positions; a reload cannot span one of these.
    positions: Vec<usize>,
    /// At its final use a split may reach a clobber, provided the source was staged.
    unstaged_uses: HashSet<(usize, Temp)>,
}
impl ArgumentRegisterClobbers {
    /// Test the half-open range: the reload is consumed before any clobber at `end`.
    fn crosses(&self, start: usize, end: usize) -> bool {
        let next = self.positions.partition_point(|&position| position < start);
        self.positions
            .get(next)
            .is_some_and(|&position| position < end)
    }

    fn allows_split(&self, candidate: SplitCandidate) -> bool {
        !self.crosses(candidate.start, candidate.end)
            && !self
                .unstaged_uses
                .contains(&(candidate.end, candidate.temp))
    }
}
fn update_tuple_definitions<'a>(
    tuple_defs: &mut HashMap<Temp, &'a [Temp]>,
    instruction: &'a Instr,
) {
    match instruction {
        Instr::TuplePack { dest, items } => {
            tuple_defs.insert(*dest, items);
        }
        Instr::Copy { dest, src } => {
            if let Some(&items) = tuple_defs.get(src) {
                tuple_defs.insert(*dest, items);
            } else {
                tuple_defs.remove(dest);
            }
        }
        Instr::TupleGet { dest, tuple, index } => {
            let child_items = tuple_defs
                .get(tuple)
                .and_then(|items| items.get(*index))
                .and_then(|item| tuple_defs.get(item))
                .copied();
            if let Some(items) = child_items {
                tuple_defs.insert(*dest, items);
            } else {
                tuple_defs.remove(dest);
            }
        }
        _ => {}
    }
}
fn extend_virtual_tuple_liveness(live: &mut HashSet<Temp>, tuple_defs: &HashMap<Temp, &[Temp]>) {
    if tuple_defs.is_empty() {
        return;
    }
    let mut pending = live.iter().copied().collect::<Vec<_>>();
    while let Some(tuple) = pending.pop() {
        if let Some(&items) = tuple_defs.get(&tuple) {
            for item in items {
                if live.insert(*item) {
                    pending.push(*item);
                }
            }
        }
    }
}
fn collect_argument_register_clobbers(
    function: &Function,
    block_ends: &[usize],
    live_in: &[HashSet<Temp>],
    label_to_idx: &HashMap<Label, usize>,
    tuple_defs: &HashMap<Temp, &[Temp]>,
) -> ArgumentRegisterClobbers {
    let mut clobbers = ArgumentRegisterClobbers::default();
    let mut pending = HashSet::new();
    for (block, &end) in function.blocks.iter().zip(block_ends).rev() {
        let Some(first_clobber) = block
            .instrs
            .iter()
            .position(|instr| !instruction_preserves_argument_registers(instr))
        else {
            continue;
        };
        pending.clear();
        for successor in block_successors(block, label_to_idx) {
            pending.extend(live_in[successor].iter().copied());
        }
        let start = end - block.instrs.len();
        visit_terminator_uses(&block.terminator, |temp| {
            pending.insert(temp);
        });
        // After recording a live range at its first encountered clobber, its
        // membership in the union is permanent. Drain it rather than snapshot
        // the same range at every earlier clobber. New uses seed fresh ranges.
        for (idx, instruction) in block.instrs.iter().enumerate().skip(first_clobber).rev() {
            visit_instr_defs(instruction, |temp| {
                pending.remove(&temp);
            });
            let is_clobber = !instruction_preserves_argument_registers(instruction);
            let position = start + idx;
            if is_clobber {
                clobbers.forbidden_homes.extend(pending.drain());
                clobbers.positions.push(position);
            }
            let unstaged =
                is_clobber && !dead_operands::operands_staged_before_clobber(instruction);
            visit_instr_uses(instruction, |temp| {
                pending.insert(temp);
                if unstaged {
                    clobbers.unstaged_uses.insert((position, temp));
                }
            });
        }
    }
    clobbers.positions.reverse();
    // Tuple reachability distributes over union. Only live-across values
    // imply live fields; an unstaged operand alone excludes its own home.
    extend_virtual_tuple_liveness(&mut clobbers.forbidden_homes, tuple_defs);
    clobbers
        .forbidden_homes
        .extend(clobbers.unstaged_uses.iter().map(|&(_, temp)| temp));
    clobbers
}
/// Whether a direct function call can overwrite the return-address register.
pub(crate) fn has_internal_calls(function: &Function) -> bool {
    function.blocks.iter().any(|block| {
        block
            .instrs
            .iter()
            .any(|instruction| matches!(instruction, Instr::Call { .. } | Instr::CallMulti { .. }))
    })
}
/// Allocate registers for a function using a single-pass linear scan.
pub fn allocate(func: &Function) -> Allocation {
    let (intervals, clobbers) = collect_allocation_inputs(func);
    allocate_intervals(func, &intervals, &clobbers)
}
/// Allocate canonical homes, then fill post-pressure register holes with
/// read-only slices of frequently reused spills.
pub(crate) fn allocate_with_splitting(func: &Function) -> AllocationPlan {
    let (intervals, clobbers) = collect_allocation_inputs(func);
    let home = allocate_intervals(func, &intervals, &clobbers);
    let mut used_register_mask = home
        .regs
        .values()
        .fold(0_u32, |mask, &reg| mask | (1 << reg));
    let split_segments =
        build_split_segments(func, &intervals, &home, used_register_mask, &clobbers);
    let mut segments: HashMap<Temp, Vec<SplitSegment>> = HashMap::new();
    let mut reloads: BTreeMap<usize, Vec<SplitReload>> = BTreeMap::new();
    for segment in split_segments {
        used_register_mask |= 1 << segment.register;
        segments.entry(segment.temp).or_default().push(segment);
        reloads.entry(segment.start).or_default().push(SplitReload {
            temp: segment.temp,
            register: segment.register,
        });
    }
    for temp_segments in segments.values_mut() {
        temp_segments.sort_unstable_by_key(|segment| (segment.start, segment.end));
    }
    for position_reloads in reloads.values_mut() {
        position_reloads.sort_unstable_by_key(|reload| (reload.register, reload.temp.0));
    }
    if crate::dev_env::debug_regalloc_enabled() {
        let mut ordered = segments.values().flatten().copied().collect::<Vec<_>>();
        ordered.sort_unstable_by_key(|segment| (segment.start, segment.temp.0, segment.register));
        for segment in ordered {
            eprintln!(
                "  split {:?} start {} end {} uses {} => reg {}",
                segment.temp, segment.start, segment.end, segment.use_count, segment.register
            );
        }
    }
    AllocationPlan {
        home,
        used_register_mask,
        segments,
        reloads,
    }
}
fn collect_allocation_inputs(func: &Function) -> (Vec<Interval>, ArgumentRegisterClobbers) {
    let mut intervals: HashMap<Temp, Interval> = HashMap::new();
    let mut tuple_defs = HashMap::new();
    let mut position: usize = 0;
    let block_count = func.blocks.len();
    let mut label_to_idx: HashMap<Label, usize> = HashMap::new();
    let live_in = if let [block] = func.blocks.as_slice()
        && matches!(
            block.terminator,
            Terminator::Return(_) | Terminator::Return2(..) | Terminator::ReturnN(_)
        ) {
        // A returning singleton has no edges that can query a successor's live-in set.
        Vec::new()
    } else {
        for (idx, block) in func.blocks.iter().enumerate() {
            label_to_idx.insert(block.label, idx);
        }
        let mut block_uses = Vec::with_capacity(block_count);
        let mut block_defs = Vec::with_capacity(block_count);
        let mut predecessors = vec![Vec::new(); block_count];
        for (index, block) in func.blocks.iter().enumerate() {
            let (uses, defs) = block_uses_defs(block);
            block_uses.push(uses);
            block_defs.push(defs);
            for successor in block_successors(block, &label_to_idx) {
                predecessors[successor].push(index);
            }
        }
        compute_live_in(block_uses, &block_defs, &predecessors)
    };
    let mut block_end_pos: Vec<usize> = Vec::with_capacity(block_count);
    for block in &func.blocks {
        for instr in &block.instrs {
            visit_instr_uses(instr, |temp| add_use(&mut intervals, temp, position));
            visit_instr_defs(instr, |dest| add_def(&mut intervals, dest, position));
            update_tuple_definitions(&mut tuple_defs, instr);
            position = position.saturating_add(1);
        }
        visit_terminator_uses(&block.terminator, |temp| {
            add_use(&mut intervals, temp, position)
        });
        block_end_pos.push(position);
        position = position.saturating_add(1);
    }
    for (block_idx, block) in func.blocks.iter().enumerate() {
        for succ in block_successors(block, &label_to_idx) {
            if succ <= block_idx {
                let end_pos = block_end_pos[block_idx];
                for temp in &live_in[succ] {
                    intervals
                        .entry(*temp)
                        .and_modify(|iv| {
                            if iv.end < end_pos {
                                iv.end = end_pos;
                            }
                        })
                        .or_insert(Interval {
                            temp: *temp,
                            start: end_pos,
                            end: end_pos,
                        });
                }
            }
        }
    }
    let clobbers = collect_argument_register_clobbers(
        func,
        &block_end_pos,
        &live_in,
        &label_to_idx,
        &tuple_defs,
    );
    extend_tuple_intervals(&mut intervals, tuple_defs);
    let mut interval_list: Vec<Interval> = intervals.into_values().collect();
    let rematerialized = rematerialized::numeric_literal_homes(func);
    interval_list.retain(|interval| !rematerialized.contains(&interval.temp));
    // The map yields one interval per temporary, so this key is unique.
    interval_list.sort_unstable_by_key(|iv| (iv.start, iv.temp.0));
    (interval_list, clobbers)
}
fn take_preferred_free_register(free: &mut u32, allowed: u32) -> Option<usize> {
    let eligible = *free & allowed;
    if eligible == 0 {
        return None;
    }
    // Prefer caller-saved homes, then the highest register within the class.
    let caller = eligible & CALLER_MASK;
    let preferred = if caller != 0 { caller } else { eligible };
    let register = preferred.ilog2() as usize;
    *free &= !(1u32 << register);
    Some(register)
}
fn allocate_intervals(
    func: &Function,
    interval_list: &[Interval],
    clobbers: &ArgumentRegisterClobbers,
) -> Allocation {
    let mut allocation = Allocation {
        regs: HashMap::new(),
        stack: HashMap::new(),
        frame_size: 0,
    };
    let mut active: Vec<(usize, Temp, usize)> = Vec::new();
    let mut free_regs = PRESERVED_MASK | CALLER_MASK;
    let mut spilled = HashSet::new();
    for interval in interval_list.iter().copied() {
        expire_old_intervals(interval.start, &mut active, &mut free_regs);
        let allowed = if clobbers.forbidden_homes.contains(&interval.temp) {
            PRESERVED_MASK
        } else {
            PRESERVED_MASK | CALLER_MASK
        };
        if let Some(reg) = take_preferred_free_register(&mut free_regs, allowed) {
            allocation.regs.insert(interval.temp, reg);
            active.push((interval.end, interval.temp, reg));
            continue;
        }
        if let Some((idx, _, _, _)) = active
            .iter()
            .enumerate()
            .filter_map(|(index, (end, temp, register))| {
                (allowed & (1u32 << *register) != 0).then_some((index, *end, *temp, *register))
            })
            .max_by_key(|(_, end, temp, register)| (*end, temp.0, *register))
        {
            let (spill_end, spill_temp, spill_reg) = active[idx];
            if spill_end > interval.end {
                spilled.insert(spill_temp);
                allocation.regs.remove(&spill_temp);
                active[idx] = (interval.end, interval.temp, spill_reg);
                allocation.regs.insert(interval.temp, spill_reg);
                continue;
            }
        }
        spilled.insert(interval.temp);
    }
    let (stack, mut next_slot) = assign_spill_slots(interval_list, &spilled);
    allocation.stack = stack;
    if !next_slot.is_multiple_of(16) {
        next_slot += 16 - (next_slot % 16);
    }
    allocation.frame_size = next_slot;
    if crate::dev_env::debug_regalloc_enabled() {
        eprintln!(
            "[regalloc] function {} frame {}",
            func.name, allocation.frame_size
        );
        for interval in interval_list {
            let reg = allocation.regs.get(&interval.temp).copied();
            let stack = allocation.stack.get(&interval.temp).copied();
            eprintln!(
                "  temp {:?} start {} end {} => reg {:?} stack {:?}",
                interval.temp, interval.start, interval.end, reg, stack
            );
        }
    }
    allocation
}
const MAX_SPLIT_USE_GAP: usize = 8;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SplitCandidate {
    temp: Temp,
    start: usize,
    end: usize,
    use_count: usize,
}
fn ranges_overlap(
    left_start: usize,
    left_end: usize,
    right_start: usize,
    right_end: usize,
) -> bool {
    left_start <= right_end && right_start <= left_end
}
fn split_candidate_uses<F: FnMut(Temp)>(instruction: &Instr, mut visit: F) {
    match instruction {
        Instr::Binary { left, right, .. }
        | Instr::WrappingBinary { left, right, .. }
        | Instr::NumericBinary { left, right, .. }
        | Instr::NumericCompare { left, right, .. } => {
            visit(*left);
            visit(*right);
        }
        Instr::NumericRound {
            dividend,
            multiplier,
            divisor,
            scale,
            mode,
            ..
        } => {
            visit(*dividend);
            if let Some(multiplier) = multiplier {
                visit(*multiplier);
            }
            visit(*divisor);
            visit(*scale);
            visit(*mode);
        }
        Instr::Unary { operand, .. } | Instr::WrappingNeg { operand, .. } => visit(*operand),
        Instr::IntFromI64 { value, .. }
        | Instr::IntFromU64 { value, .. }
        | Instr::IntToI64 { value, .. }
        | Instr::IntToU64 { value, .. }
        | Instr::NumericConvert { value, .. }
        | Instr::NumericTryConvert { value, .. }
        | Instr::NumericNeg { value, .. } => visit(*value),
        Instr::DecimalToInt { value, mode, .. } => {
            visit(*value);
            if let Some(mode) = mode {
                visit(*mode);
            }
        }
        Instr::Min { a, b, .. }
        | Instr::Max { a, b, .. }
        | Instr::Gcd { a, b, .. }
        | Instr::Mean { a, b, .. } => {
            visit(*a);
            visit(*b);
        }
        Instr::DivCeil { num, denom, .. } => {
            visit(*num);
            visit(*denom);
        }
        Instr::Abs { src, .. }
        | Instr::Isqrt { src, .. }
        | Instr::Pubkgen { src, .. }
        | Instr::Load64Imm { base: src, .. } => visit(*src),
        Instr::Load64 { address, .. } => visit(*address),
        Instr::Store64Imm { base, value, .. } => {
            visit(*base);
            visit(*value);
        }
        Instr::Store64 { address, value } => {
            visit(*address);
            visit(*value);
        }
        Instr::Valcom { value, blind, .. } | Instr::PrivateNumericValcom { value, blind, .. } => {
            visit(*value);
            visit(*blind);
        }
        Instr::DirectHelperSyscall { args, .. }
        | Instr::Call { args, .. }
        | Instr::CallMulti { args, .. } => {
            for temp in args {
                visit(*temp);
            }
        }
        Instr::CoreQueryGet { key, .. } => visit(*key),
        Instr::StateScan {
            base, after, limit, ..
        } => {
            visit(*base);
            visit(*after);
            visit(*limit);
        }
        Instr::CoreQueryPage {
            account,
            offset,
            limit,
            ..
        } => {
            if let Some(account) = account {
                visit(*account);
            }
            visit(*offset);
            visit(*limit);
        }
        Instr::MapGet { map, key, .. } => {
            visit(*map);
            visit(*key);
        }
        Instr::MapLoadPair { map, .. } => visit(*map),
        Instr::MapSet { map, key, value } => {
            visit(*map);
            visit(*key);
            visit(*value);
        }
        _ => {}
    }
}
fn split_candidate_terminator_uses<F: FnMut(Temp)>(terminator: &Terminator, mut visit: F) {
    match terminator {
        Terminator::Return(Some(temp)) => visit(*temp),
        Terminator::Return(None) | Terminator::Jump(_) => {}
        Terminator::Return2(left, right) => {
            visit(*left);
            visit(*right);
        }
        Terminator::ReturnN(values) => {
            for temp in values {
                visit(*temp);
            }
        }
        Terminator::Branch { cond, .. } => visit(*cond),
    }
}
fn fused_relational_operands(block: &BasicBlock) -> Option<(Temp, Temp)> {
    let Terminator::Branch { cond, .. } = &block.terminator else {
        return None;
    };
    let Some(Instr::Binary {
        dest,
        op,
        left,
        right,
    }) = block.instrs.last()
    else {
        return None;
    };
    if *dest == *cond
        && matches!(
            op,
            super::ast::BinaryOp::Lt
                | super::ast::BinaryOp::Le
                | super::ast::BinaryOp::Gt
                | super::ast::BinaryOp::Ge
        )
    {
        Some((*left, *right))
    } else {
        None
    }
}
/// Find every temp reachable from a literal-like definition through a copy or
/// pointer conversion. A temp can have multiple definitions after SSA destruction.
fn rematerializable_temps(blocks: &[BasicBlock]) -> HashSet<Temp> {
    let instructions = || blocks.iter().flat_map(|block| &block.instrs);
    let mut reached = instructions()
        .filter_map(|instruction| match instruction {
            Instr::Const { dest, .. }
            | Instr::StringConst { dest, .. }
            | Instr::DataRef { dest, .. }
            | Instr::TuplePack { dest, .. } => Some(*dest),
            _ => None,
        })
        .collect::<HashSet<_>>();
    if reached.is_empty() {
        return reached;
    }
    let aliases = || {
        instructions().filter_map(|instruction| match instruction {
            Instr::Copy { src, dest } | Instr::PointerFromString { src, dest, .. } => {
                Some((*src, *dest))
            }
            _ => None,
        })
    };
    let mut saw_unresolved = false;
    let mut recheck = false;
    for (src, dest) in aliases() {
        if reached.contains(&src) {
            if reached.insert(dest) && saw_unresolved {
                recheck = true;
            }
        } else if src != dest && !reached.contains(&dest) {
            saw_unresolved = true;
        }
    }
    // Ordered chains and unseeded components need no edge storage. Build
    // adjacency only if a later definition actually unlocked an earlier copy.
    if !recheck || !aliases().any(|(src, dest)| reached.contains(&src) && !reached.contains(&dest))
    {
        return reached;
    }
    let mut dependents = HashMap::<Temp, Vec<Temp>>::new();
    let mut worklist = Vec::new();
    for (src, dest) in aliases() {
        if src == dest || reached.contains(&dest) {
            continue;
        }
        if reached.contains(&src) {
            worklist.push(dest);
        } else {
            dependents.entry(src).or_default().push(dest);
        }
    }
    while let Some(temp) = worklist.pop() {
        if reached.insert(temp)
            && let Some(users) = dependents.remove(&temp)
        {
            worklist.extend(users);
        }
    }
    reached
}
fn collect_split_candidates(
    func: &Function,
    home: &Allocation,
    clobbers: &ArgumentRegisterClobbers,
) -> Vec<SplitCandidate> {
    let mut candidates = Vec::new();
    let mut position = 0usize;
    let mut clobber_positions = clobbers.positions.iter().copied().peekable();
    let mut last_clobber = None;
    // Uses arrive in position order. A clobber at the current use can end its cluster.
    let mut crosses_clobber = |start, end| {
        while let Some(position) = clobber_positions.next_if(|&position| position < end) {
            last_clobber = Some(position);
        }
        last_clobber.is_some_and(|position| position >= start)
    };
    // Code generation may materialize these values directly at a use site.
    let rematerializable = rematerializable_temps(&func.blocks);
    for block in &func.blocks {
        let mut open = HashMap::<Temp, SplitCandidate>::new();
        let fused = fused_relational_operands(block);
        // The terminator occupies the next position after the last instruction.
        for index in 0..=block.instrs.len() {
            let mut record_use = |temp| {
                if !home.stack.contains_key(&temp) || rematerializable.contains(&temp) {
                    return;
                }
                let cluster = open.entry(temp).or_insert(SplitCandidate {
                    temp,
                    start: position,
                    end: position,
                    use_count: 0,
                });
                if position != cluster.end
                    && (position - cluster.end > MAX_SPLIT_USE_GAP
                        || crosses_clobber(cluster.start, position))
                {
                    if cluster.use_count >= 2 {
                        candidates.push(*cluster);
                    }
                    cluster.start = position;
                    cluster.use_count = 0;
                }
                cluster.end = position;
                cluster.use_count += 1;
            };
            if let Some(instruction) = block.instrs.get(index) {
                if fused.is_none() || index + 1 != block.instrs.len() {
                    split_candidate_uses(instruction, &mut record_use);
                }
                // A read in this instruction still uses the old stack value.
                visit_instr_defs(instruction, |temp| {
                    if let Some(cluster) = open.remove(&temp)
                        && cluster.use_count >= 2
                    {
                        candidates.push(cluster);
                    }
                });
            } else if let Some((left, right)) = fused {
                record_use(left);
                record_use(right);
            } else {
                split_candidate_terminator_uses(&block.terminator, record_use);
            }
            position = position.saturating_add(1);
        }
        // Each control-flow path starts from its own stack home. Priority order
        // is established after every block has contributed its complete ranges.
        candidates.extend(open.into_values().filter(|cluster| cluster.use_count >= 2));
    }
    candidates
}
fn build_split_segments(
    func: &Function,
    intervals: &[Interval],
    home: &Allocation,
    home_register_mask: u32,
    clobbers: &ArgumentRegisterClobbers,
) -> Vec<SplitSegment> {
    if home.stack.is_empty() {
        return Vec::new();
    }
    let mut candidates = collect_split_candidates(func, home, clobbers);
    if candidates.is_empty() {
        return Vec::new();
    }
    // Reusing a preserved register that already has a home interval avoids
    // adding prologue/epilogue traffic merely to save reloads. Caller-saved
    // holes are always available to clobber-local segments.
    let preserved_register_pool = ALLOC_POOL
        .iter()
        .rev()
        .copied()
        .filter(|register| home_register_mask & (1 << register) != 0)
        .collect::<Vec<_>>();
    let mut occupied: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
    for interval in intervals {
        if let Some(register) = home.regs.get(&interval.temp).copied() {
            occupied
                .entry(register)
                .or_default()
                .push((interval.start, interval.end));
        }
    }
    candidates.sort_unstable_by(|left, right| {
        right
            .use_count
            .cmp(&left.use_count)
            .then_with(|| {
                left.end
                    .saturating_sub(left.start)
                    .cmp(&right.end.saturating_sub(right.start))
            })
            .then_with(|| left.start.cmp(&right.start))
            .then_with(|| left.temp.0.cmp(&right.temp.0))
    });
    let mut segments = Vec::new();
    for candidate in candidates {
        let can_use_argument_register = clobbers.allows_split(candidate);
        let register_pool = CALLER_CLOBBERED_REGS
            .iter()
            .rev()
            .filter(|_| can_use_argument_register)
            .copied()
            .chain(preserved_register_pool.iter().copied());
        let register = register_pool.into_iter().find(|register| {
            occupied.get(register).is_none_or(|ranges| {
                ranges.iter().all(|(start, end)| {
                    !ranges_overlap(candidate.start, candidate.end, *start, *end)
                })
            })
        });
        let Some(register) = register else {
            continue;
        };
        occupied
            .entry(register)
            .or_default()
            .push((candidate.start, candidate.end));
        segments.push(SplitSegment {
            temp: candidate.temp,
            register,
            start: candidate.start,
            end: candidate.end,
            use_count: candidate.use_count,
        });
    }
    segments
}
fn assign_spill_slots(
    intervals: &[Interval],
    spilled: &HashSet<Temp>,
) -> (HashMap<Temp, usize>, usize) {
    let mut slots = HashMap::with_capacity(spilled.len());
    let mut active = BinaryHeap::<Reverse<(usize, usize)>>::new();
    let mut free_slots: BinaryHeap<Reverse<usize>> = BinaryHeap::new();
    let mut next_slot = 0usize;
    for interval in intervals
        .iter()
        .filter(|interval| spilled.contains(&interval.temp))
    {
        // Intervals include their endpoints. Release every expired slot before
        // choosing the smallest free offset, regardless of expiration order.
        while let Some(&Reverse((end, slot))) = active.peek() {
            if end >= interval.start {
                break;
            }
            active.pop();
            free_slots.push(Reverse(slot));
        }
        let slot = free_slots.pop().map_or_else(
            || {
                let slot = next_slot;
                next_slot = next_slot.saturating_add(8);
                slot
            },
            |Reverse(slot)| slot,
        );
        slots.insert(interval.temp, slot);
        active.push(Reverse((interval.end, slot)));
    }
    (slots, next_slot)
}
fn extend_tuple_intervals(
    intervals: &mut HashMap<Temp, Interval>,
    mut tuple_defs: HashMap<Temp, &[Temp]>,
) {
    // A field must stay live until the latest use of any tuple that contains it.
    // Visit the latest-ending roots first so each tuple can be expanded just once.
    let mut roots: Vec<_> = tuple_defs
        .keys()
        .map(|&tuple| (tuple, intervals[&tuple].end))
        .collect();
    roots.sort_unstable_by_key(|&(_, end)| Reverse(end));
    let mut pending = Vec::new();
    for (root, end) in roots {
        let Some(fields) = tuple_defs.remove(&root) else {
            continue;
        };
        pending.push(fields);
        while let Some(fields) = pending.pop() {
            for field in fields {
                // The IR operand scan records every TuplePack field before this pass.
                let interval = intervals.get_mut(field).expect("tuple field interval");
                interval.end = interval.end.max(end);
                if let Some(nested) = tuple_defs.remove(field) {
                    pending.push(nested);
                }
            }
        }
    }
}
fn add_def(intervals: &mut HashMap<Temp, Interval>, temp: Temp, pos: usize) {
    intervals
        .entry(temp)
        .and_modify(|iv| {
            iv.start = iv.start.min(pos);
            iv.end = iv.end.max(pos);
        })
        .or_insert(Interval {
            temp,
            start: pos,
            end: pos,
        });
}
fn add_use(intervals: &mut HashMap<Temp, Interval>, temp: Temp, pos: usize) {
    intervals
        .entry(temp)
        .and_modify(|iv| iv.end = iv.end.max(pos))
        .or_insert(Interval {
            temp,
            start: pos,
            end: pos,
        });
}
fn expire_old_intervals(
    current_start: usize,
    active: &mut Vec<(usize, Temp, usize)>,
    free_regs: &mut u32,
) {
    active.retain(|&(end, _, register)| {
        if end < current_start {
            *free_regs |= 1u32 << register;
        }
        end >= current_start
    });
}
fn block_uses_defs(block: &BasicBlock) -> (HashSet<Temp>, HashSet<Temp>) {
    let mut uses = HashSet::new();
    let mut defs = HashSet::new();
    for instr in &block.instrs {
        visit_instr_uses(instr, |temp| {
            if !defs.contains(&temp) {
                uses.insert(temp);
            }
        });
        visit_instr_defs(instr, |temp| {
            defs.insert(temp);
        });
    }
    visit_terminator_uses(&block.terminator, |temp| {
        if !defs.contains(&temp) {
            uses.insert(temp);
        }
    });
    (uses, defs)
}
fn block_successors(
    block: &BasicBlock,
    label_to_idx: &HashMap<Label, usize>,
) -> impl Iterator<Item = usize> {
    let targets = match block.terminator {
        Terminator::Jump(label) => [label_to_idx.get(&label), None],
        Terminator::Branch {
            then_bb, else_bb, ..
        } => [label_to_idx.get(&then_bb), label_to_idx.get(&else_bb)],
        Terminator::Return(_) | Terminator::Return2(_, _) | Terminator::ReturnN(_) => [None, None],
    };
    targets.into_iter().flatten().copied()
}
fn compute_live_in(
    block_uses: Vec<HashSet<Temp>>,
    block_defs: &[HashSet<Temp>],
    predecessors: &[Vec<usize>],
) -> Vec<HashSet<Temp>> {
    if block_uses.len() <= 1 {
        // Even a self-edge cannot introduce a use from another block.
        return block_uses;
    }
    let mut live_in = vec![HashSet::new(); block_uses.len()];
    let mut pending = Vec::new();
    for (block, uses) in block_uses.into_iter().enumerate() {
        for temp in uses {
            // A use before the first definition is live on entry. Follow this
            // value backwards until a definition kills it or a known path joins it.
            if live_in[block].insert(temp) {
                pending.push(block);
            }
            while let Some(next) = pending.pop() {
                for &pred in &predecessors[next] {
                    if !block_defs[pred].contains(&temp) && live_in[pred].insert(temp) {
                        pending.push(pred);
                    }
                }
            }
        }
    }
    live_in
}
pub(crate) fn visit_instr_uses<F: FnMut(Temp)>(instr: &Instr, mut f: F) {
    use Instr::*;
    match instr {
        Source(_) => {}
        Const { .. }
        | StringConst { .. }
        | LoadVar { .. }
        | MapNew { .. }
        | JsonObject { .. }
        | CreateNftsForAllUsers
        | SubscriptionBill
        | SubscriptionRecordUsage
        | DataRef { .. }
        | GetAuthority { .. }
        | SysvarAuthority { .. }
        | CurrentTimeMs { .. }
        | BlockHeight { .. }
        | BlockTimeMs { .. }
        | ChainId { .. }
        | ContractAddress { .. }
        | Entrypoint { .. }
        | NumericStatus { .. }
        | GetTriggerEvent { .. }
        | ExecutionSummary { .. }
        | TransferBatchBegin
        | TransferBatchEnd
        | CommitOutput => {}
        Binary { left, right, .. } | WrappingBinary { left, right, .. } => {
            f(*left);
            f(*right);
        }
        Unary { operand, .. } | WrappingNeg { operand, .. } => f(*operand),
        IntFromI64 { value, .. }
        | IntFromU64 { value, .. }
        | IntToI64 { value, .. }
        | IntToU64 { value, .. }
        | NumericConvert { value, .. }
        | NumericTryConvert { value, .. }
        | NumericNeg { value, .. } => f(*value),
        DecimalToInt { value, mode, .. } => {
            f(*value);
            if let Some(mode) = mode {
                f(*mode);
            }
        }
        NumericBinary { left, right, .. } | NumericCompare { left, right, .. } => {
            f(*left);
            f(*right);
        }
        NumericRound {
            dividend,
            multiplier,
            divisor,
            scale,
            mode,
            ..
        } => {
            f(*dividend);
            if let Some(multiplier) = multiplier {
                f(*multiplier);
            }
            f(*divisor);
            f(*scale);
            f(*mode);
        }
        DirectHelperSyscall { args, .. } => {
            for arg in args {
                f(*arg);
            }
        }
        Min { a, b, .. } | Max { a, b, .. } | Gcd { a, b, .. } | Mean { a, b, .. } => {
            f(*a);
            f(*b);
        }
        DivCeil { num, denom, .. } => {
            f(*num);
            f(*denom);
        }
        CallContract {
            contract,
            binding,
            payload,
            ..
        } => {
            f(*contract);
            f(*binding);
            f(*payload);
        }
        InvokeEntrypointAs {
            actor,
            entrypoint,
            payload,
            ..
        }
        | InvokeEntrypointAsMulti {
            actor,
            entrypoint,
            payload,
            ..
        } => {
            if let Some(actor) = actor {
                f(*actor);
            }
            f(*entrypoint);
            f(*payload);
        }
        ExpectRejectAs {
            actor,
            entrypoint,
            payload,
            expectation,
            ..
        } => {
            f(*actor);
            f(*entrypoint);
            f(*payload);
            f(*expectation);
        }
        ActorAccount { actor, .. } | ActorPublicKey { actor, .. } => f(*actor),
        ActorSign { actor, message, .. } => {
            f(*actor);
            f(*message);
        }
        ResolveAccountAlias { alias, .. } => f(*alias),
        Abs { src, .. } => f(*src),
        Isqrt { src, .. } => f(*src),
        Pubkgen { src, .. } => f(*src),
        Valcom { value, blind, .. } | PrivateNumericValcom { value, blind, .. } => {
            f(*value);
            f(*blind);
        }
        RegisterAsset {
            asset,
            name,
            spec,
            mintable,
            owning_domain,
        } => {
            f(*asset);
            f(*name);
            f(*spec);
            f(*mintable);
            f(*owning_domain);
        }
        TransferAsset {
            from,
            to,
            asset,
            amount,
            dataspace,
        } => {
            f(*from);
            f(*to);
            f(*asset);
            f(*amount);
            f(*dataspace);
        }
        TransferBatchAsset {
            from,
            to,
            asset,
            amount,
        } => {
            f(*from);
            f(*to);
            f(*asset);
            f(*amount);
        }
        EscrowOpenOffer {
            escrow,
            asset,
            amount,
            evidence_hashes,
        } => {
            f(*escrow);
            f(*asset);
            f(*amount);
            if let Some(evidence_hashes) = evidence_hashes {
                f(*evidence_hashes);
            }
        }
        EscrowResolveDispute {
            escrow,
            buyer_amount,
            seller_amount,
            evidence_hashes,
        } => {
            f(*escrow);
            f(*buyer_amount);
            f(*seller_amount);
            if let Some(evidence_hashes) = evidence_hashes {
                f(*evidence_hashes);
            }
        }
        EscrowAccept { escrow }
        | EscrowMarkPaymentSent { escrow }
        | EscrowRelease { escrow }
        | EscrowCancel { escrow } => f(*escrow),
        EscrowOpenDispute {
            escrow,
            evidence_hashes,
        } => {
            f(*escrow);
            if let Some(evidence_hashes) = evidence_hashes {
                f(*evidence_hashes);
            }
        }
        MintAsset {
            account,
            asset,
            amount,
        }
        | BurnAsset {
            account,
            asset,
            amount,
        } => {
            f(*account);
            f(*asset);
            f(*amount);
        }
        AssertEq { left, right } => {
            f(*left);
            f(*right);
        }
        Assert { cond } => f(*cond),
        AbortIf {
            cond,
            descriptor,
            code,
        } => {
            f(*cond);
            f(*descriptor);
            f(*code);
        }
        Info { msg } => f(*msg),
        DebugPrint { value } => f(*value),
        DebugLog { payload } => f(*payload),
        PointerFromString { src, .. } => f(*src),
        MapGet { map, key, .. } => {
            f(*map);
            f(*key);
        }
        MapLoadPair { map, .. } => f(*map),
        MapSet { map, key, value } => {
            f(*map);
            f(*key);
            f(*value);
        }
        Load64Imm { base, .. } => f(*base),
        Load64 { address, .. } => f(*address),
        Store64Imm { base, value, .. } => {
            f(*base);
            f(*value);
        }
        Store64 { address, value } => {
            f(*address);
            f(*value);
        }
        TuplePack { items, .. } => {
            for temp in items {
                f(*temp);
            }
        }
        TupleGet { tuple, .. } => f(*tuple),
        Copy { src, .. } => f(*src),
        SetExecutionDepth { value } => f(*value),
        Call { args, .. } | CallMulti { args, .. } => {
            for arg in args {
                f(*arg);
            }
        }
        SetAccountDetail {
            account,
            key,
            value,
        } => {
            f(*account);
            f(*key);
            f(*value);
        }
        CreateNft { nft, owner } => {
            f(*nft);
            f(*owner);
        }
        SetNftData { nft, key, json } => {
            f(*nft);
            f(*key);
            f(*json);
        }
        BurnNft { nft } => f(*nft),
        TransferNft { from, nft, to } => {
            f(*from);
            f(*nft);
            f(*to);
        }
        RegisterDomain { domain } | UnregisterDomain { domain } => f(*domain),
        TransferDomain { domain, to } => {
            f(*domain);
            f(*to);
        }
        RegisterAccount { account } | UnregisterAccount { account } => f(*account),
        AddSignatory { account, signatory } | RemoveSignatory { account, signatory } => {
            f(*account);
            f(*signatory);
        }
        SetAccountQuorum { account, quorum } => {
            f(*account);
            f(*quorum);
        }
        GrantPermission { account, token } | RevokePermission { account, token } => {
            f(*account);
            f(*token);
        }
        GrantContractPermission {
            account,
            permission,
        }
        | RevokeContractPermission {
            account,
            permission,
        } => {
            f(*account);
            f(*permission);
        }
        GrantRole { account, name } | RevokeRole { account, name } => {
            f(*account);
            f(*name);
        }
        UnregisterAsset { asset } => f(*asset),
        RegisterPeer { json } | UnregisterPeer { json } | CreateTrigger { json } => f(*json),
        CreateRole { name, json } => {
            f(*name);
            f(*json);
        }
        RemoveTrigger { name } | DeleteRole { name } => f(*name),
        SetTriggerEnabled { name, enabled } => {
            f(*name);
            f(*enabled);
        }
        Instr::Sm3Hash { message, .. }
        | Instr::Sha256Hash { message, .. }
        | Instr::Sha3Hash { message, .. }
        | Instr::Blake2b256Hash { message, .. }
        | Instr::Keccak256Hash { message, .. }
        | Instr::IrohaHash { message, .. } => f(*message),
        Instr::Sm2Verify {
            message,
            signature,
            public_key,
            distid,
            ..
        } => {
            f(*message);
            f(*signature);
            f(*public_key);
            if let Some(d) = distid {
                f(*d);
            }
        }
        Instr::VerifySignature {
            message,
            signature,
            public_key,
            scheme,
            ..
        } => {
            f(*message);
            f(*signature);
            f(*public_key);
            f(*scheme);
        }
        Instr::Sm4GcmSeal {
            key,
            nonce,
            aad,
            plaintext,
            ..
        } => {
            f(*key);
            f(*nonce);
            f(*aad);
            f(*plaintext);
        }
        Instr::Sm4GcmOpen {
            key,
            nonce,
            aad,
            ciphertext_and_tag,
            ..
        } => {
            f(*key);
            f(*nonce);
            f(*aad);
            f(*ciphertext_and_tag);
        }
        Instr::Sm4CcmSeal {
            key,
            nonce,
            aad,
            plaintext,
            tag_len,
            ..
        } => {
            f(*key);
            f(*nonce);
            f(*aad);
            f(*plaintext);
            if let Some(t) = tag_len {
                f(*t);
            }
        }
        Instr::Sm4CcmOpen {
            key,
            nonce,
            aad,
            ciphertext_and_tag,
            tag_len,
            ..
        } => {
            f(*key);
            f(*nonce);
            f(*aad);
            f(*ciphertext_and_tag);
            if let Some(t) = tag_len {
                f(*t);
            }
        }
        Instr::ZkVerify { payload, .. }
        | Instr::VerifyProof { payload, .. }
        | Instr::PresentX509 { payload, .. }
        | Instr::VendorExecuteInstruction { payload, .. }
        | Instr::VendorExecuteQuery { payload, .. }
        | Instr::QueryExecuteNorito { payload, .. }
        | Instr::QueryGet { key: payload, .. }
        | Instr::CoreQueryGet { key: payload, .. }
        | Instr::SmartContractLifecycle { payload, .. }
        | Instr::ZkRootsGet { payload, .. }
        | Instr::ZkVoteGetTally { payload, .. }
        | Instr::VrfEpochSeed { epoch: payload, .. }
        | Instr::SoracloudHostCall {
            request: payload, ..
        } => f(*payload),
        Instr::CoreQueryPage {
            account,
            offset,
            limit,
            ..
        } => {
            if let Some(account) = account {
                f(*account);
            }
            f(*offset);
            f(*limit);
        }
        Instr::GetAccountBalance { account, asset, .. } => {
            f(*account);
            f(*asset);
        }
        Instr::Alloc { bytes, .. } => f(*bytes),
        Instr::GrowHeap { bytes, .. } => f(*bytes),
        Instr::GetMerklePath {
            address,
            output,
            root_output,
            ..
        } => {
            f(*address);
            f(*output);
            if let Some(root_output) = root_output {
                f(*root_output);
            }
        }
        Instr::GetMerkleCompact {
            address,
            output,
            max_depth,
            root_output,
            ..
        } => {
            f(*address);
            f(*output);
            if let Some(max_depth) = max_depth {
                f(*max_depth);
            }
            if let Some(root_output) = root_output {
                f(*root_output);
            }
        }
        Instr::GetRegisterMerkleCompact {
            register_index,
            output,
            max_depth,
            root_output,
            ..
        } => {
            f(*register_index);
            f(*output);
            if let Some(max_depth) = max_depth {
                f(*max_depth);
            }
            if let Some(root_output) = root_output {
                f(*root_output);
            }
        }
        Instr::GetPrivateInput { index, .. } => f(*index),
        Instr::GetPublicInput { key, .. } => f(*key),
        StateGet { path, .. } => f(*path),
        StateSet { path, value } => {
            f(*path);
            f(*value);
        }
        StateDel { path } => f(*path),
        StateScan {
            base, after, limit, ..
        } => {
            f(*base);
            f(*after);
            f(*limit);
        }
        StateMapKeyAt {
            page, base, index, ..
        } => {
            f(*page);
            f(*base);
            f(*index);
        }
        StateValueEncode { schema, words, .. } => {
            f(*schema);
            for word in words {
                f(*word);
            }
        }
        StateHas { path, .. } | StateLen { path, .. } => f(*path),
        StateCount { prefix, .. } => f(*prefix),
        JsonDecode { blob, .. } | NameDecode { blob, .. } => f(*blob),
        TlvLen { value, .. } => f(*value),
        JsonSetInt {
            json, key, value, ..
        }
        | JsonSetAccountId {
            json, key, value, ..
        } => {
            f(*json);
            f(*key);
            f(*value);
        }
        JsonGetNumeric { json, key, .. }
        | JsonGetJson { json, key, .. }
        | JsonGetName { json, key, .. }
        | JsonGetAccountId { json, key, .. }
        | JsonGetAssetDefinitionId { json, key, .. }
        | JsonGetNftId { json, key, .. }
        | JsonGetBlobHex { json, key, .. }
        | JsonGetString { json, key, .. }
        | JsonGetBool { json, key, .. } => {
            f(*json);
            f(*key);
        }
        SchemaDecode { schema, blob, .. } => {
            f(*schema);
            f(*blob);
        }
        PointerToNorito { value, .. } => f(*value),
        PointerFromNorito { blob, .. } => f(*blob),
        StatePathFromName { name, .. } => f(*name),
        PathMapKeyNorito { base, key_blob, .. } => {
            f(*base);
            f(*key_blob);
        }
        JsonEncode { json, .. } => f(*json),
        SchemaEncode { schema, json, .. } => {
            f(*schema);
            f(*json);
        }
        SchemaInfo { schema, .. } => f(*schema),
        BuildSubmitBallotInline {
            election_id,
            ciphertext,
            nullifier,
            backend,
            proof,
            vk,
            ..
        } => {
            f(*election_id);
            f(*ciphertext);
            f(*nullifier);
            f(*backend);
            f(*proof);
            f(*vk);
        }
        PointerEq { left, right, .. } => {
            f(*left);
            f(*right);
        }
        VrfVerify { request, .. } => f(*request),
        VrfVerifyBatch { batch, .. } => f(*batch),
        AxtBegin { descriptor } => f(*descriptor),
        StageAnchoredSpend { spend } => f(*spend),
        StageAnchoredPair { pair } => f(*pair),
        AxtTouch { dsid, manifest } => {
            f(*dsid);
            if let Some(m) = manifest {
                f(*m);
            }
        }
        VerifyDsProof { dsid, proof } => {
            f(*dsid);
            if let Some(p) = proof {
                f(*p);
            }
        }
        AxtCommit => {}
    }
}
pub(crate) fn visit_terminator_uses<F: FnMut(Temp)>(term: &Terminator, mut f: F) {
    match term {
        Terminator::Return(Some(temp)) => f(*temp),
        Terminator::Return2(t0, t1) => {
            f(*t0);
            f(*t1);
        }
        Terminator::ReturnN(vals) => {
            for temp in vals {
                f(*temp);
            }
        }
        Terminator::Branch { cond, .. } => f(*cond),
        Terminator::Return(None) | Terminator::Jump(_) => {}
    }
}
fn dest_temp(instr: &Instr) -> Option<Temp> {
    match instr {
        Instr::Source(_) => None,
        Instr::PointerEq { dest, .. }
        | Instr::Const { dest, .. }
        | Instr::StringConst { dest, .. }
        | Instr::DataRef { dest, .. }
        | Instr::Binary { dest, .. }
        | Instr::WrappingBinary { dest, .. }
        | Instr::Unary { dest, .. }
        | Instr::WrappingNeg { dest, .. }
        | Instr::Min { dest, .. }
        | Instr::Max { dest, .. }
        | Instr::Abs { dest, .. }
        | Instr::DivCeil { dest, .. }
        | Instr::Gcd { dest, .. }
        | Instr::Mean { dest, .. }
        | Instr::Isqrt { dest, .. }
        | Instr::LoadVar { dest, .. }
        | Instr::Pubkgen { dest, .. }
        | Instr::Valcom { dest, .. }
        | Instr::PrivateNumericValcom { dest, .. }
        | Instr::MapNew { dest }
        | Instr::GetAuthority { dest }
        | Instr::SysvarAuthority { dest }
        | Instr::CurrentTimeMs { dest }
        | Instr::BlockHeight { dest }
        | Instr::BlockTimeMs { dest }
        | Instr::ChainId { dest }
        | Instr::ContractAddress { dest }
        | Instr::Entrypoint { dest }
        | Instr::QueryExecuteNorito { dest, .. }
        | Instr::QueryGet { dest, .. }
        | Instr::GetAccountBalance { dest, .. }
        | Instr::Alloc { dest, .. }
        | Instr::GetPublicInput { dest, .. }
        | Instr::GetPrivateInput { dest, .. }
        | Instr::ZkRootsGet { dest, .. }
        | Instr::ZkVoteGetTally { dest, .. }
        | Instr::VrfEpochSeed { dest, .. }
        | Instr::SoracloudHostCall { dest, .. }
        | Instr::ResolveAccountAlias { dest, .. }
        | Instr::GetTriggerEvent { dest }
        | Instr::ActorAccount { dest, .. }
        | Instr::ActorPublicKey { dest, .. }
        | Instr::ActorSign { dest, .. }
        | Instr::Copy { dest, .. }
        | Instr::PointerFromString { dest, .. }
        | Instr::PointerToNorito { dest, .. }
        | Instr::PointerFromNorito { dest, .. }
        | Instr::Load64Imm { dest, .. }
        | Instr::Load64 { dest, .. }
        | Instr::StateGet { dest, .. }
        | Instr::StateMapKeyAt { dest, .. }
        | Instr::StateValueEncode { dest, .. }
        | Instr::StateHas { dest, .. }
        | Instr::StateLen { dest, .. }
        | Instr::StateCount { dest, .. }
        | Instr::IntFromI64 { dest, .. }
        | Instr::IntFromU64 { dest, .. }
        | Instr::IntToI64 { dest, .. }
        | Instr::IntToU64 { dest, .. }
        | Instr::NumericConvert { dest, .. }
        | Instr::NumericTryConvert { dest, .. }
        | Instr::NumericStatus { dest }
        | Instr::NumericNeg { dest, .. }
        | Instr::NumericBinary { dest, .. }
        | Instr::NumericRound { dest, .. }
        | Instr::DecimalToInt { dest, .. }
        | Instr::NumericCompare { dest, .. }
        | Instr::DirectHelperSyscall { dest, .. } => Some(*dest),
        Instr::SchemaInfo { dest, .. } | Instr::CoreQueryGet { dest, .. } => Some(*dest),
        Instr::Sm3Hash { dest, .. }
        | Instr::Sha256Hash { dest, .. }
        | Instr::Sha3Hash { dest, .. }
        | Instr::Blake2b256Hash { dest, .. }
        | Instr::Keccak256Hash { dest, .. }
        | Instr::IrohaHash { dest, .. } => Some(*dest),
        Instr::Sm2Verify { dest, .. } => Some(*dest),
        Instr::VerifySignature { dest, .. } => Some(*dest),
        Instr::ExecutionSummary { dest } => Some(*dest),
        Instr::GrowHeap { dest, .. } => Some(*dest),
        Instr::GetMerklePath { dest, .. }
        | Instr::GetMerkleCompact { dest, .. }
        | Instr::GetRegisterMerkleCompact { dest, .. } => Some(*dest),
        Instr::VerifyProof { dest, .. } | Instr::PresentX509 { dest, .. } => Some(*dest),
        Instr::Sm4GcmSeal { dest, .. } => Some(*dest),
        Instr::Sm4GcmOpen { dest, .. } => Some(*dest),
        Instr::Sm4CcmSeal { dest, .. } => Some(*dest),
        Instr::Sm4CcmOpen { dest, .. } => Some(*dest),
        Instr::VrfVerify { dest, .. } => Some(*dest),
        Instr::VrfVerifyBatch { dest, .. } => Some(*dest),
        Instr::MapGet { dest, .. } => Some(*dest),
        Instr::TlvLen { dest, .. } => Some(*dest),
        Instr::JsonObject { dest, .. } => Some(*dest),
        Instr::JsonSetInt { dest, .. } => Some(*dest),
        Instr::JsonSetAccountId { dest, .. } => Some(*dest),
        Instr::StatePathFromName { dest, .. } | Instr::PathMapKeyNorito { dest, .. } => Some(*dest),
        Instr::JsonEncode { dest, .. } => Some(*dest),
        Instr::JsonDecode { dest, .. } => Some(*dest),
        Instr::JsonGetNumeric { dest, .. }
        | Instr::JsonGetJson { dest, .. }
        | Instr::JsonGetName { dest, .. }
        | Instr::JsonGetAccountId { dest, .. }
        | Instr::JsonGetAssetDefinitionId { dest, .. }
        | Instr::JsonGetNftId { dest, .. }
        | Instr::JsonGetBlobHex { dest, .. }
        | Instr::JsonGetString { dest, .. }
        | Instr::JsonGetBool { dest, .. } => Some(*dest),
        Instr::NameDecode { dest, .. } => Some(*dest),
        Instr::SchemaEncode { dest, .. } => Some(*dest),
        Instr::SchemaDecode { dest, .. } => Some(*dest),
        Instr::TuplePack { dest, .. } => Some(*dest),
        Instr::TupleGet { dest, .. } => Some(*dest),
        Instr::BuildSubmitBallotInline { dest, .. } => Some(*dest),
        Instr::VendorExecuteQuery { dest, .. } => Some(*dest),
        Instr::Call { dest, .. } | Instr::InvokeEntrypointAs { dest, .. } => dest.as_ref().copied(),
        Instr::GrantPermission { .. }
        | Instr::RevokePermission { .. }
        | Instr::GrantContractPermission { .. }
        | Instr::RevokeContractPermission { .. }
        | Instr::RegisterAsset { .. }
        | Instr::TransferAsset { .. }
        | Instr::TransferBatchAsset { .. }
        | Instr::EscrowOpenOffer { .. }
        | Instr::EscrowAccept { .. }
        | Instr::EscrowMarkPaymentSent { .. }
        | Instr::EscrowRelease { .. }
        | Instr::EscrowCancel { .. }
        | Instr::EscrowOpenDispute { .. }
        | Instr::EscrowResolveDispute { .. }
        | Instr::MintAsset { .. }
        | Instr::BurnAsset { .. }
        | Instr::CreateNft { .. }
        | Instr::TransferNft { .. }
        | Instr::CreateNftsForAllUsers
        | Instr::SetExecutionDepth { .. }
        | Instr::SetAccountDetail { .. }
        | Instr::RegisterDomain { .. }
        | Instr::RegisterAccount { .. }
        | Instr::AddSignatory { .. }
        | Instr::RemoveSignatory { .. }
        | Instr::SetAccountQuorum { .. }
        | Instr::UnregisterDomain { .. }
        | Instr::UnregisterAsset { .. }
        | Instr::UnregisterAccount { .. }
        | Instr::RegisterPeer { .. }
        | Instr::UnregisterPeer { .. }
        | Instr::CreateTrigger { .. }
        | Instr::RemoveTrigger { .. }
        | Instr::SetTriggerEnabled { .. }
        | Instr::CreateRole { .. }
        | Instr::DeleteRole { .. }
        | Instr::GrantRole { .. }
        | Instr::RevokeRole { .. }
        | Instr::ZkVerify { .. }
        | Instr::VendorExecuteInstruction { .. }
        | Instr::SubscriptionBill
        | Instr::SubscriptionRecordUsage
        | Instr::AssertEq { .. }
        | Instr::Assert { .. }
        | Instr::AbortIf { .. }
        | Instr::Info { .. }
        | Instr::DebugPrint { .. }
        | Instr::DebugLog { .. }
        | Instr::MapSet { .. }
        | Instr::Store64Imm { .. }
        | Instr::Store64 { .. }
        | Instr::SetNftData { .. }
        | Instr::BurnNft { .. }
        | Instr::TransferDomain { .. }
        | Instr::StateSet { .. }
        | Instr::StateDel { .. }
        | Instr::AxtBegin { .. }
        | Instr::AxtTouch { .. }
        | Instr::StageAnchoredSpend { .. }
        | Instr::StageAnchoredPair { .. }
        | Instr::VerifyDsProof { .. }
        | Instr::AxtCommit
        | Instr::TransferBatchBegin
        | Instr::TransferBatchEnd
        | Instr::CommitOutput
        | Instr::SmartContractLifecycle { .. }
        | Instr::ExpectRejectAs { .. } => None,
        Instr::CallMulti { .. }
        | Instr::CallContract { .. }
        | Instr::InvokeEntrypointAsMulti { .. }
        | Instr::MapLoadPair { .. }
        | Instr::StateScan { .. }
        | Instr::CoreQueryPage { .. } => None,
    }
}
/// Visit every temporary defined by one IR instruction.
pub(crate) fn visit_instr_defs<F: FnMut(Temp)>(instruction: &Instr, mut visit: F) {
    if let Some(dest) = dest_temp(instruction) {
        visit(dest);
    }
    match instruction {
        Instr::StateScan {
            page,
            next,
            count,
            examined,
            ..
        } => {
            visit(*page);
            visit(*next);
            visit(*count);
            visit(*examined);
        }
        Instr::MapLoadPair {
            dest_key, dest_val, ..
        } => {
            visit(*dest_key);
            visit(*dest_val);
        }
        Instr::CallMulti { dests, .. }
        | Instr::CallContract { dests, .. }
        | Instr::InvokeEntrypointAsMulti { dests, .. } => {
            for dest in dests {
                visit(*dest);
            }
        }
        Instr::CoreQueryPage {
            items_dest,
            next_offset_dest,
            ..
        } => {
            visit(*items_dest);
            visit(*next_offset_dest);
        }
        _ => {}
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{self, BasicBlock, Instr, Terminator};

    #[test]
    fn tuple_aliases_borrow_the_defining_pack_until_replaced() {
        let [field, inner, outer, copy, projection] = [0, 1, 2, 3, 4].map(Temp);
        let instructions = [
            Instr::TuplePack {
                dest: inner,
                items: vec![field, field],
            },
            Instr::TuplePack {
                dest: outer,
                items: vec![inner],
            },
            Instr::Copy {
                dest: copy,
                src: inner,
            },
            Instr::TupleGet {
                dest: projection,
                tuple: outer,
                index: 0,
            },
            Instr::TuplePack {
                dest: inner,
                items: vec![],
            },
            Instr::Copy {
                dest: copy,
                src: field,
            },
            Instr::TupleGet {
                dest: projection,
                tuple: outer,
                index: 1,
            },
        ];
        let mut definitions = HashMap::new();
        for instruction in &instructions[..5] {
            update_tuple_definitions(&mut definitions, instruction);
        }
        let Instr::TuplePack { items, .. } = &instructions[0] else {
            unreachable!()
        };
        for alias in [copy, projection] {
            assert!(std::ptr::eq(definitions[&alias], items.as_slice()));
        }
        assert!(definitions[&inner].is_empty());
        for instruction in &instructions[5..] {
            update_tuple_definitions(&mut definitions, instruction);
        }
        assert!(!definitions.contains_key(&copy));
        assert!(!definitions.contains_key(&projection));
    }

    #[test]
    fn shared_and_cyclic_tuple_fields_inherit_the_latest_reachable_end() {
        let [early, late, shared, nested, leaf, long_leaf, isolated] =
            [0, 1, 2, 3, 4, 5, 6].map(Temp);
        let fields: [(Temp, &[Temp]); 4] = [
            (early, &[shared, shared]),
            (late, &[shared]),
            (shared, &[nested, long_leaf]),
            (nested, &[shared, leaf]),
        ];
        let mut intervals = HashMap::new();
        for (temp, end) in [15, 60, 20, 10, 30, 100, 12].into_iter().enumerate() {
            add_def(&mut intervals, Temp(temp), temp);
            add_use(&mut intervals, Temp(temp), end);
        }
        extend_tuple_intervals(&mut intervals, HashMap::from(fields));
        for (temp, end) in [
            (early, 15),
            (late, 60),
            (shared, 60),
            (nested, 60),
            (leaf, 60),
            (long_leaf, 100),
            (isolated, 12),
        ] {
            let interval = intervals[&temp];
            assert_eq!((interval.start, interval.end), (temp.0, end));
        }
    }

    #[test]
    fn clobber_summary_distinguishes_live_tuple_fields_from_unstaged_operands() {
        let field = Temp(0);
        let live_tuple = Temp(1);
        let dead_field = Temp(2);
        let unstaged_tuple = Temp(3);
        let result = Temp(4);
        let function = Function {
            name: "clobber_summary".into(),
            params: vec![],
            blocks: vec![
                BasicBlock {
                    label: Label(0),
                    instrs: vec![
                        Instr::TuplePack {
                            dest: unstaged_tuple,
                            items: vec![dead_field],
                        },
                        Instr::DirectHelperSyscall {
                            dest: result,
                            syscall: 0,
                            args: vec![unstaged_tuple, unstaged_tuple],
                        },
                        Instr::TuplePack {
                            dest: live_tuple,
                            items: vec![field],
                        },
                    ],
                    terminator: Terminator::Jump(Label(1)),
                },
                BasicBlock {
                    label: Label(1),
                    instrs: vec![
                        Instr::Call {
                            dest: None,
                            callee: "callee".into(),
                            args: vec![result],
                        },
                        Instr::Call {
                            dest: Some(result),
                            callee: "callee".into(),
                            args: vec![],
                        },
                    ],
                    terminator: Terminator::Return2(live_tuple, result),
                },
            ],
            entry: Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        let (_, clobbers) = collect_allocation_inputs(&function);
        assert_eq!(clobbers.positions, [1, 4, 5]);
        assert_eq!(
            clobbers.unstaged_uses,
            [(1, unstaged_tuple)].into_iter().collect()
        );
        assert_eq!(
            clobbers.forbidden_homes,
            [field, live_tuple, unstaged_tuple].into_iter().collect()
        );
        // Exhaustively check half-open spans and the inclusive final use, even
        // for a candidate whose only uses occupy the same instruction.
        for start in 0..=6 {
            for end in start..=6 {
                let crosses = [1, 4, 5].into_iter().any(|pc| start <= pc && pc < end);
                assert_eq!(clobbers.crosses(start, end), crosses);
                for temp in [result, unstaged_tuple] {
                    let candidate = SplitCandidate {
                        temp,
                        start,
                        end,
                        use_count: 2,
                    };
                    assert_eq!(
                        clobbers.allows_split(candidate),
                        !(crosses || temp == unstaged_tuple && start <= 1 && 1 <= end)
                    );
                }
            }
        }
    }

    #[test]
    fn private_numeric_commitment_reports_each_pointer_operand_once() {
        let value = Temp(1);
        let blind = Temp(2);
        let instruction = Instr::PrivateNumericValcom {
            dest: Temp(3),
            value,
            blind,
        };
        let mut uses = Vec::new();
        visit_instr_uses(&instruction, |used| uses.push(used));
        assert_eq!(uses, vec![value, blind]);
    }
    #[test]
    fn private_numeric_instruction_visitors_preserve_aliased_uses_and_definitions() {
        let shared = Temp(1);
        let commitment_dest = Temp(2);
        let commitment = Instr::PrivateNumericValcom {
            dest: commitment_dest,
            value: shared,
            blind: shared,
        };
        let mut commitment_uses = Vec::new();
        let mut commitment_defs = Vec::new();
        visit_instr_uses(&commitment, |used| commitment_uses.push(used));
        visit_instr_defs(&commitment, |defined| commitment_defs.push(defined));
        assert_eq!(commitment_uses, vec![shared, shared]);
        assert_eq!(commitment_defs, vec![commitment_dest]);
        let private_input = Instr::GetPrivateInput {
            dest: shared,
            index: shared,
            kind: ivm_abi::private_input::PrivateInputKindV1::Quantity,
        };
        let mut private_input_uses = Vec::new();
        let mut private_input_defs = Vec::new();
        visit_instr_uses(&private_input, |used| private_input_uses.push(used));
        visit_instr_defs(&private_input, |defined| private_input_defs.push(defined));
        assert_eq!(private_input_uses, vec![shared]);
        assert_eq!(private_input_defs, vec![shared]);
    }
    #[test]
    fn rounded_decimal_conversion_reports_its_mode_operand_once() {
        let value = Temp(1);
        let mode = Temp(2);
        let instruction = Instr::DecimalToInt {
            dest: Temp(3),
            value,
            mode: Some(mode),
            op: ir::DecimalToIntOp::Round,
        };
        let mut uses = Vec::new();
        visit_instr_uses(&instruction, |used| uses.push(used));
        assert_eq!(uses, vec![value, mode]);
    }
    #[test]
    fn virtual_tuple_copy_keeps_constant_field_live_until_state_value_extraction() {
        let status = Temp(0);
        let nested_record = Temp(1);
        let record = Temp(2);
        let record_copy = Temp(3);
        let extracted_record = Temp(4);
        let extracted_status = Temp(5);
        let schema = Temp(6);
        let encoded = Temp(7);
        let function = Function {
            name: "aggregate_constant_state".into(),
            params: vec![],
            blocks: vec![BasicBlock {
                label: Label(0),
                instrs: vec![
                    Instr::DataRef {
                        dest: status,
                        kind: ir::DataRefKind::Int,
                        value: "1".into(),
                    },
                    Instr::TuplePack {
                        dest: nested_record,
                        items: vec![status],
                    },
                    Instr::TuplePack {
                        dest: record,
                        items: vec![nested_record],
                    },
                    Instr::Copy {
                        dest: record_copy,
                        src: record,
                    },
                    Instr::TupleGet {
                        dest: extracted_record,
                        tuple: record_copy,
                        index: 0,
                    },
                    Instr::TupleGet {
                        dest: extracted_status,
                        tuple: extracted_record,
                        index: 0,
                    },
                    Instr::DataRef {
                        dest: schema,
                        kind: ir::DataRefKind::NoritoBytes,
                        value: "0x00".into(),
                    },
                    Instr::StateValueEncode {
                        dest: encoded,
                        schema,
                        words: vec![extracted_status],
                    },
                ],
                terminator: Terminator::Return(Some(encoded)),
            }],
            entry: Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        let (intervals, _) = collect_allocation_inputs(&function);
        let status_interval = intervals
            .iter()
            .find(|interval| interval.temp == status)
            .expect("constant status field interval");
        assert_eq!(
            status_interval.end, 5,
            "virtual tuple copies and nested projections must keep the source field live until TupleGet materializes it"
        );
    }
    #[test]
    fn virtual_tuple_fields_needed_after_a_call_use_preserved_homes() {
        let field = Temp(0);
        let tuple = Temp(1);
        let extracted = Temp(2);
        let function = Function {
            name: "tuple_across_call".into(),
            params: vec![],
            blocks: vec![BasicBlock {
                label: Label(0),
                instrs: vec![
                    Instr::Const {
                        dest: field,
                        value: 7,
                    },
                    Instr::TuplePack {
                        dest: tuple,
                        items: vec![field],
                    },
                    Instr::Call {
                        callee: "helper".into(),
                        args: Vec::new(),
                        dest: None,
                    },
                    Instr::TupleGet {
                        dest: extracted,
                        tuple,
                        index: 0,
                    },
                ],
                terminator: Terminator::Return(Some(extracted)),
            }],
            entry: Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        let allocation = allocate(&function);
        assert!(
            ALLOC_POOL.contains(&allocation.regs[&field]),
            "a virtual tuple field materialized after the call must survive it: {allocation:#?}"
        );
    }
    #[test]
    fn reuse_registers_when_intervals_do_not_overlap() {
        let mut blocks = Vec::new();
        let mut instrs = Vec::new();
        for i in 0..35 {
            instrs.push(Instr::Const {
                dest: Temp(i),
                value: i as i64,
            });
        }
        blocks.push(BasicBlock {
            label: ir::Label(0),
            instrs,
            terminator: Terminator::Return(None),
        });
        let func = Function {
            name: "f".into(),
            params: vec![],
            blocks,
            entry: ir::Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        let alloc = allocate(&func);
        assert!(alloc.stack.is_empty());
        assert_eq!(alloc.frame_size, 0);
        for &reg in alloc.regs.values() {
            assert!(CALLER_CLOBBERED_REGS.contains(&reg));
        }
    }
    #[test]
    fn table_parameters_use_ordinary_call_local_register_allocation() {
        let parameter = Temp(0);
        let func = Function {
            name: "identity".into(),
            params: vec!["value".into()],
            blocks: vec![BasicBlock {
                label: Label(0),
                instrs: vec![Instr::LoadVar {
                    dest: parameter,
                    name: "value".into(),
                }],
                terminator: Terminator::Return(Some(parameter)),
            }],
            entry: Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        let alloc = allocate(&func);
        assert!(CALLER_CLOBBERED_REGS.contains(&alloc.regs[&parameter]));
        assert!(alloc.stack.is_empty());
        assert_eq!(alloc.frame_size, 0);
        assert!(!has_internal_calls(&func));
    }
    #[test]
    fn call_aware_allocation_preserves_only_values_live_across_the_call() {
        let carried = Temp(0);
        let argument = Temp(1);
        let call_result = Temp(2);
        let result = Temp(3);
        let function = Function {
            name: "call_aware".into(),
            params: Vec::new(),
            blocks: vec![BasicBlock {
                label: Label(0),
                instrs: vec![
                    Instr::Const {
                        dest: carried,
                        value: 7,
                    },
                    Instr::Const {
                        dest: argument,
                        value: 11,
                    },
                    Instr::Call {
                        callee: "helper".into(),
                        args: vec![argument],
                        dest: Some(call_result),
                    },
                    Instr::Binary {
                        dest: result,
                        op: crate::ast::BinaryOp::Add,
                        left: carried,
                        right: call_result,
                    },
                ],
                terminator: Terminator::Return(Some(result)),
            }],
            entry: Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        let allocation = allocate(&function);
        assert!(ALLOC_POOL.contains(&allocation.regs[&carried]));
        assert!(CALLER_CLOBBERED_REGS.contains(&allocation.regs[&argument]));
        assert!(CALLER_CLOBBERED_REGS.contains(&allocation.regs[&call_result]));
        assert!(allocation.stack.is_empty());
    }
    /// The wrapping operations are host calls, so nothing live across one may stay in a register
    /// that a host call overwrites.
    #[test]
    fn values_live_across_a_wrapping_operation_use_preserved_registers() {
        let carried = Temp(0);
        let operand = Temp(1);
        let wrapped = Temp(2);
        let result = Temp(3);
        for wrapping in [
            Instr::WrappingBinary {
                dest: wrapped,
                op: crate::ast::BinaryOp::Sub,
                left: operand,
                right: operand,
            },
            Instr::WrappingNeg {
                dest: wrapped,
                operand,
            },
        ] {
            let function = Function {
                name: "wrapping_aware".into(),
                params: Vec::new(),
                blocks: vec![BasicBlock {
                    label: Label(0),
                    instrs: vec![
                        Instr::Const {
                            dest: carried,
                            value: 7,
                        },
                        Instr::Const {
                            dest: operand,
                            value: 11,
                        },
                        wrapping,
                        Instr::Binary {
                            dest: result,
                            op: crate::ast::BinaryOp::Add,
                            left: carried,
                            right: wrapped,
                        },
                    ],
                    terminator: Terminator::Return(Some(result)),
                }],
                entry: Label(0),
                location: crate::ast::SourceLocation { line: 1, column: 1 },
            };
            let allocation = allocate(&function);
            assert!(ALLOC_POOL.contains(&allocation.regs[&carried]));
        }
    }
    #[test]
    fn table_parameters_use_preserved_registers_only_when_live_across_a_call() {
        let parameter = Temp(0);
        let call_result = Temp(1);
        let dead_at_call = Function {
            name: "dead_at_call".into(),
            params: vec!["value".into()],
            blocks: vec![BasicBlock {
                label: Label(0),
                instrs: vec![
                    Instr::LoadVar {
                        dest: parameter,
                        name: "value".into(),
                    },
                    Instr::Call {
                        callee: "helper".into(),
                        args: vec![parameter],
                        dest: Some(call_result),
                    },
                ],
                terminator: Terminator::Return(Some(call_result)),
            }],
            entry: Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        assert!(CALLER_CLOBBERED_REGS.contains(&allocate(&dead_at_call).regs[&parameter]));
        let after_call = Temp(2);
        let live_across_call = Function {
            name: "live_across_call".into(),
            params: vec!["value".into()],
            blocks: vec![BasicBlock {
                label: Label(0),
                instrs: vec![
                    Instr::LoadVar {
                        dest: parameter,
                        name: "value".into(),
                    },
                    Instr::Call {
                        callee: "helper".into(),
                        args: Vec::new(),
                        dest: Some(call_result),
                    },
                    Instr::Binary {
                        dest: after_call,
                        op: crate::ast::BinaryOp::Add,
                        left: parameter,
                        right: call_result,
                    },
                ],
                terminator: Terminator::Return(Some(after_call)),
            }],
            entry: Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        let allocation = allocate(&live_across_call);
        assert_ne!(allocation.regs[&parameter], RET_REG);
        assert!(ALLOC_POOL.contains(&allocation.regs[&parameter]));
    }
    #[test]
    fn values_between_multiple_calls_reuse_argument_registers() {
        let carried = Temp(0);
        let first_result = Temp(1);
        let second_result = Temp(2);
        let result = Temp(3);
        let function = Function {
            name: "multiple_calls".into(),
            params: Vec::new(),
            blocks: vec![BasicBlock {
                label: Label(0),
                instrs: vec![
                    Instr::Const {
                        dest: carried,
                        value: 5,
                    },
                    Instr::Call {
                        callee: "first".into(),
                        args: Vec::new(),
                        dest: Some(first_result),
                    },
                    Instr::Call {
                        callee: "second".into(),
                        args: vec![first_result],
                        dest: Some(second_result),
                    },
                    Instr::Binary {
                        dest: result,
                        op: crate::ast::BinaryOp::Add,
                        left: carried,
                        right: second_result,
                    },
                ],
                terminator: Terminator::Return(Some(result)),
            }],
            entry: Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        let allocation = allocate(&function);
        assert!(ALLOC_POOL.contains(&allocation.regs[&carried]));
        assert!(CALLER_CLOBBERED_REGS.contains(&allocation.regs[&first_result]));
        assert!(CALLER_CLOBBERED_REGS.contains(&allocation.regs[&second_result]));
        assert_eq!(allocation, allocate(&function));
    }
    #[test]
    fn loop_carried_value_uses_a_preserved_home_across_calls() {
        let carried = Temp(0);
        let call_result = Temp(1);
        let function = Function {
            name: "call_in_loop".into(),
            params: Vec::new(),
            blocks: vec![
                BasicBlock {
                    label: Label(0),
                    instrs: vec![Instr::Const {
                        dest: carried,
                        value: 1,
                    }],
                    terminator: Terminator::Jump(Label(1)),
                },
                BasicBlock {
                    label: Label(1),
                    instrs: vec![Instr::Call {
                        callee: "tick".into(),
                        args: Vec::new(),
                        dest: Some(call_result),
                    }],
                    terminator: Terminator::Branch {
                        cond: carried,
                        then_bb: Label(1),
                        else_bb: Label(2),
                    },
                },
                BasicBlock {
                    label: Label(2),
                    instrs: Vec::new(),
                    terminator: Terminator::Return(Some(carried)),
                },
            ],
            entry: Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        let allocation = allocate(&function);
        assert!(ALLOC_POOL.contains(&allocation.regs[&carried]));
        assert!(CALLER_CLOBBERED_REGS.contains(&allocation.regs[&call_result]));
    }
    #[test]
    fn join_live_value_uses_a_preserved_home_across_one_branch_call() {
        let carried = Temp(0);
        let call_result = Temp(1);
        let function = Function {
            name: "call_before_join".into(),
            params: Vec::new(),
            blocks: vec![
                BasicBlock {
                    label: Label(0),
                    instrs: vec![Instr::Const {
                        dest: carried,
                        value: 1,
                    }],
                    terminator: Terminator::Branch {
                        cond: carried,
                        then_bb: Label(1),
                        else_bb: Label(2),
                    },
                },
                BasicBlock {
                    label: Label(1),
                    instrs: vec![Instr::Call {
                        callee: "branch_call".into(),
                        args: Vec::new(),
                        dest: Some(call_result),
                    }],
                    terminator: Terminator::Jump(Label(3)),
                },
                BasicBlock {
                    label: Label(2),
                    instrs: Vec::new(),
                    terminator: Terminator::Jump(Label(3)),
                },
                BasicBlock {
                    label: Label(3),
                    instrs: Vec::new(),
                    terminator: Terminator::Return(Some(carried)),
                },
            ],
            entry: Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        let allocation = allocate(&function);
        assert!(ALLOC_POOL.contains(&allocation.regs[&carried]));
    }
    #[test]
    fn disjoint_branch_liveness_does_not_create_false_call_crossings() {
        let condition = Temp(0);
        let branch_local = Temp(1);
        let short_value = Temp(2);
        let merged = Temp(3);
        let call_result = Temp(4);
        let rhs_value = Temp(5);
        let function = Function {
            name: "disjoint_branch_call".into(),
            params: Vec::new(),
            blocks: vec![
                BasicBlock {
                    label: Label(0),
                    instrs: vec![
                        Instr::Const {
                            dest: condition,
                            value: 1,
                        },
                        Instr::Const {
                            dest: branch_local,
                            value: 0,
                        },
                    ],
                    terminator: Terminator::Branch {
                        cond: condition,
                        then_bb: Label(1),
                        else_bb: Label(3),
                    },
                },
                BasicBlock {
                    label: Label(1),
                    instrs: vec![
                        Instr::Const {
                            dest: short_value,
                            value: 0,
                        },
                        Instr::Copy {
                            dest: merged,
                            src: short_value,
                        },
                    ],
                    terminator: Terminator::Jump(Label(2)),
                },
                BasicBlock {
                    label: Label(2),
                    instrs: vec![Instr::Call {
                        callee: "relay".into(),
                        args: vec![merged],
                        dest: Some(call_result),
                    }],
                    terminator: Terminator::Return(Some(call_result)),
                },
                BasicBlock {
                    label: Label(3),
                    instrs: vec![
                        Instr::Unary {
                            dest: rhs_value,
                            op: crate::ast::UnaryOp::Not,
                            operand: branch_local,
                        },
                        Instr::Copy {
                            dest: merged,
                            src: rhs_value,
                        },
                    ],
                    terminator: Terminator::Jump(Label(2)),
                },
            ],
            entry: Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        let call_position = 6;
        let (intervals, _) = collect_allocation_inputs(&function);
        for temp in [branch_local, merged] {
            let interval = intervals
                .iter()
                .find(|interval| interval.temp == temp)
                .expect("branch-local interval");
            assert!(
                interval.start < call_position && call_position < interval.end,
                "the physical block layout must reproduce the conservative linear crossing"
            );
        }
        let allocation = allocate(&function);
        assert!(
            [branch_local, merged]
                .iter()
                .all(|temp| CALLER_CLOBBERED_REGS.contains(&allocation.regs[temp])),
            "values that cannot reach the call must stay in caller-saved registers: {allocation:#?}"
        );
        assert!(allocation.stack.is_empty(), "{allocation:#?}");
        assert_eq!(allocation.frame_size, 0);
    }
    #[test]
    fn host_call_operands_are_preserved_while_results_use_argument_registers() {
        let actor = Temp(0);
        let account = Temp(1);
        let function = Function {
            name: "host_operand".into(),
            params: Vec::new(),
            blocks: vec![BasicBlock {
                label: Label(0),
                instrs: vec![
                    Instr::Const {
                        dest: actor,
                        value: 1,
                    },
                    Instr::ActorAccount {
                        dest: account,
                        actor,
                    },
                ],
                terminator: Terminator::Return(Some(account)),
            }],
            entry: Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        let allocation = allocate(&function);
        assert!(ALLOC_POOL.contains(&allocation.regs[&actor]));
        assert!(CALLER_CLOBBERED_REGS.contains(&allocation.regs[&account]));
    }
    #[test]
    fn call_local_pressure_uses_the_full_caller_saved_window_without_spills() {
        let carried = Temp(0);
        let warmup = Temp(1);
        let arguments = (0..CALLER_CLOBBERED_REGS.len())
            .map(|index| Temp(index + 2))
            .collect::<Vec<_>>();
        let call_result = Temp(CALLER_CLOBBERED_REGS.len() + 2);
        let result = Temp(CALLER_CLOBBERED_REGS.len() + 3);
        let mut instructions = vec![
            Instr::Const {
                dest: carried,
                value: 1,
            },
            Instr::Call {
                callee: "warmup".into(),
                args: Vec::new(),
                dest: Some(warmup),
            },
        ];
        instructions.extend(
            arguments
                .iter()
                .enumerate()
                .map(|(index, temp)| Instr::Const {
                    dest: *temp,
                    value: index as i64,
                }),
        );
        instructions.push(Instr::Call {
            callee: "consume".into(),
            args: arguments.clone(),
            dest: Some(call_result),
        });
        instructions.push(Instr::Binary {
            dest: result,
            op: crate::ast::BinaryOp::Add,
            left: carried,
            right: call_result,
        });
        let function = Function {
            name: "call_pressure".into(),
            params: Vec::new(),
            blocks: vec![BasicBlock {
                label: Label(0),
                instrs: instructions,
                terminator: Terminator::Return(Some(result)),
            }],
            entry: Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        let allocation = allocate(&function);
        assert!(allocation.stack.is_empty(), "{allocation:#?}");
        assert!(ALLOC_POOL.contains(&allocation.regs[&carried]));
        assert!(
            arguments
                .iter()
                .all(|temp| CALLER_CLOBBERED_REGS.contains(&allocation.regs[temp]))
        );
        assert_eq!(allocation, allocate(&function));
    }
    #[test]
    fn spills_when_live_set_exceeds_pool() {
        let live = ALLOC_POOL.len() + CALLER_CLOBBERED_REGS.len() + 4;
        let mut blocks = Vec::new();
        let mut instrs = Vec::new();
        for i in 0..live {
            instrs.push(Instr::Const {
                dest: Temp(i),
                value: i as i64,
            });
        }
        instrs.push(Instr::TuplePack {
            dest: Temp(live),
            items: (0..live).map(Temp).collect(),
        });
        blocks.push(BasicBlock {
            label: ir::Label(0),
            instrs,
            terminator: Terminator::Return(None),
        });
        let func = Function {
            name: "g".into(),
            params: vec![],
            blocks,
            entry: ir::Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        let alloc = allocate(&func);
        assert!(
            !alloc.stack.is_empty(),
            "expected spills when live set exceeds pool"
        );
        assert!(alloc.frame_size > 0);
        assert_eq!(alloc.frame_size % 16, 0);
    }
    #[test]
    fn splits_a_long_spill_into_one_reload_for_a_reuse_cluster() {
        let reused = Temp(0);
        let mut instructions = vec![Instr::LoadVar {
            dest: reused,
            name: "reused".into(),
        }];
        for index in 1..=ALLOC_POOL.len() {
            instructions.push(Instr::Const {
                dest: Temp(index),
                value: index as i64,
            });
        }
        // These effectful uses keep every short-lived value live during the
        // definition-pressure prefix, then release all registers before the
        // repeated uses of `reused`.
        for index in 1..=ALLOC_POOL.len() {
            instructions.push(Instr::DebugPrint { value: Temp(index) });
        }
        let first_result = Temp(ALLOC_POOL.len() + 1);
        let second_result = Temp(ALLOC_POOL.len() + 2);
        let first_use_position = instructions.len();
        instructions.push(Instr::Binary {
            dest: first_result,
            op: crate::ast::BinaryOp::Add,
            left: reused,
            right: reused,
        });
        instructions.push(Instr::Binary {
            dest: second_result,
            op: crate::ast::BinaryOp::Add,
            left: reused,
            right: reused,
        });
        let function = Function {
            name: "split_reuse".into(),
            params: vec!["reused".into()],
            blocks: vec![BasicBlock {
                label: Label(0),
                instrs: instructions,
                terminator: Terminator::Return(Some(second_result)),
            }],
            entry: Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        let baseline = allocate(&function);
        assert!(
            baseline.stack.contains_key(&reused),
            "the long-lived value must be the initial spill: {baseline:#?}"
        );
        let plan = allocate_with_splitting(&function);
        let segments = plan.split_segments(reused);
        assert_eq!(segments.len(), 1, "expected one local reuse segment");
        assert_eq!(segments[0].start, first_use_position);
        assert_eq!(segments[0].end, first_use_position + 1);
        assert_eq!(segments[0].use_count, 4);
        assert!(
            CALLER_CLOBBERED_REGS.contains(&segments[0].register),
            "a clobber-local split should reuse a caller-saved hole"
        );
        assert_eq!(plan.frame_size, baseline.frame_size);
        assert_eq!(plan.reloads_at(first_use_position).len(), 1);
        assert_eq!(plan.saved_reload_count(), 3);
        let used = plan.used_registers();
        for register in 0_u8..32 {
            assert_eq!(
                plan.uses_register(register),
                used.contains(&usize::from(register))
            );
        }
        let saved: Vec<u8> = used
            .into_iter()
            .filter(|register| !CALLER_CLOBBERED_REGS.contains(register))
            .map(|register| register as u8)
            .collect();
        assert_eq!(plan.saved_registers(), saved);
        assert_eq!(
            plan.register_for_use(reused, first_use_position),
            plan.register_for_use(reused, first_use_position + 1)
        );
        assert_eq!(
            plan,
            allocate_with_splitting(&function),
            "split allocation must be deterministic"
        );
    }
    #[test]
    fn split_candidates_reload_again_after_a_definition_epoch() {
        let value = Temp(0);
        let replacement = Temp(1);
        let function = Function {
            name: "split_definition_epoch".into(),
            params: vec![],
            blocks: vec![BasicBlock {
                label: Label(0),
                instrs: vec![
                    Instr::Binary {
                        dest: Temp(2),
                        op: crate::ast::BinaryOp::Add,
                        left: value,
                        right: value,
                    },
                    Instr::Copy {
                        dest: value,
                        src: replacement,
                    },
                    Instr::Binary {
                        dest: Temp(3),
                        op: crate::ast::BinaryOp::Add,
                        left: value,
                        right: value,
                    },
                ],
                terminator: Terminator::Return(None),
            }],
            entry: Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        let home = Allocation {
            regs: HashMap::new(),
            stack: [(value, 0)].into_iter().collect(),
            frame_size: 16,
        };
        let (_, clobbers) = collect_allocation_inputs(&function);
        let mut candidates = collect_split_candidates(&function, &home, &clobbers);
        candidates.sort_unstable_by_key(|candidate| candidate.start);
        assert_eq!(
            candidates,
            vec![
                SplitCandidate {
                    temp: value,
                    start: 0,
                    end: 0,
                    use_count: 2,
                },
                SplitCandidate {
                    temp: value,
                    start: 2,
                    end: 2,
                    use_count: 2,
                },
            ],
            "a definition must terminate the prior read-only split segment"
        );
    }
    #[test]
    fn split_clusters_preserve_gap_clobber_definition_and_fused_branch_boundaries() {
        use crate::ast::BinaryOp;

        let [value, scratch, single_use, condition] = [0, 1, 2, 3].map(Temp);
        let binary = |dest, op, left, right| Instr::Binary {
            dest,
            op,
            left,
            right,
        };
        let mut instrs: Vec<_> = (0..28)
            .map(|value| Instr::Const {
                dest: scratch,
                value,
            })
            .collect();
        instrs[0] = binary(scratch, BinaryOp::Add, value, value);
        instrs[8] = binary(scratch, BinaryOp::Add, value, single_use);
        instrs[17] = binary(scratch, BinaryOp::Add, value, scratch);
        instrs[25] = Instr::Call {
            callee: "clobber".into(),
            args: vec![value],
            dest: None,
        };
        // Both reads use the old value. The new definition ends their cluster.
        instrs[26] = binary(value, BinaryOp::Add, value, value);
        instrs[27] = binary(condition, BinaryOp::Lt, value, value);
        let function = Function {
            name: "cluster_boundaries".into(),
            params: vec![],
            entry: Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
            blocks: vec![
                BasicBlock {
                    label: Label(0),
                    instrs,
                    terminator: Terminator::Branch {
                        cond: condition,
                        then_bb: Label(1),
                        else_bb: Label(2),
                    },
                },
                BasicBlock {
                    label: Label(1),
                    instrs: vec![],
                    terminator: Terminator::Return(Some(value)),
                },
                BasicBlock {
                    label: Label(2),
                    instrs: vec![],
                    terminator: Terminator::Return(None),
                },
            ],
        };
        let home = Allocation {
            regs: HashMap::new(),
            stack: HashMap::from([(value, 0), (single_use, 8)]),
            frame_size: 16,
        };
        let (_, clobbers) = collect_allocation_inputs(&function);
        assert_eq!(clobbers.positions, [25]);
        let mut spans: Vec<_> = collect_split_candidates(&function, &home, &clobbers)
            .into_iter()
            .map(|c| (c.temp, c.start, c.end, c.use_count))
            .collect();
        spans.sort_unstable_by_key(|&(temp, start, _, _)| (temp.0, start));
        assert_eq!(
            spans,
            [
                (value, 0, 8, 3),
                (value, 17, 25, 2),
                (value, 26, 26, 2),
                // The fused comparison reads its operands at the branch (28).
                // The successor's lone return use (29) forms a separate cluster.
                (value, 28, 28, 2),
            ]
        );
    }
    #[test]
    fn split_reload_segments_stop_at_internal_call_clobbers() {
        let value = Temp(0);
        let function = Function {
            name: "split_at_call".into(),
            params: Vec::new(),
            blocks: vec![BasicBlock {
                label: Label(0),
                instrs: vec![
                    Instr::Binary {
                        dest: Temp(1),
                        op: crate::ast::BinaryOp::Add,
                        left: value,
                        right: value,
                    },
                    Instr::Binary {
                        dest: Temp(2),
                        op: crate::ast::BinaryOp::Add,
                        left: value,
                        right: value,
                    },
                    Instr::Call {
                        callee: "clobber".into(),
                        args: vec![value],
                        dest: None,
                    },
                    Instr::Binary {
                        dest: Temp(3),
                        op: crate::ast::BinaryOp::Add,
                        left: value,
                        right: value,
                    },
                    Instr::Binary {
                        dest: Temp(4),
                        op: crate::ast::BinaryOp::Add,
                        left: value,
                        right: value,
                    },
                ],
                terminator: Terminator::Return(None),
            }],
            entry: Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        let home = Allocation {
            regs: HashMap::new(),
            stack: [(value, 0)].into_iter().collect(),
            frame_size: 16,
        };
        let intervals = [Interval {
            temp: value,
            start: 0,
            end: 4,
        }];
        let (_, clobbers) = collect_allocation_inputs(&function);
        let mut segments = build_split_segments(&function, &intervals, &home, 0, &clobbers);
        segments.sort_unstable_by_key(|segment| segment.start);
        assert_eq!(segments.len(), 2, "{segments:#?}");
        assert_eq!((segments[0].start, segments[0].end), (0, 2));
        assert_eq!((segments[1].start, segments[1].end), (3, 4));
        assert!(
            segments
                .iter()
                .all(|segment| CALLER_CLOBBERED_REGS.contains(&segment.register))
        );
        assert!(
            segments
                .iter()
                .all(|segment| { !(segment.start <= 2 && 2 < segment.end) })
        );
    }
    #[test]
    fn rematerialization_reaches_reverse_copies_and_only_seeded_cycles() {
        let [literal, a, b, pointer, tail, x, y] = [0, 1, 2, 3, 4, 5, 6].map(Temp);
        let mut blocks = [
            BasicBlock {
                label: Label(0),
                instrs: vec![
                    Instr::Copy {
                        dest: tail,
                        src: pointer,
                    },
                    Instr::PointerFromString {
                        dest: pointer,
                        src: b,
                        kind: ir::DataRefKind::Name,
                    },
                    Instr::Copy { dest: a, src: b },
                    Instr::Copy { dest: b, src: a },
                    Instr::Copy { dest: x, src: y },
                    Instr::Copy { dest: y, src: x },
                ],
                terminator: Terminator::Return(None),
            },
            BasicBlock {
                label: Label(1),
                instrs: vec![
                    Instr::Copy {
                        dest: a,
                        src: literal,
                    },
                    Instr::MapNew { dest: a },
                ],
                terminator: Terminator::Return(None),
            },
        ];
        assert!(rematerializable_temps(&blocks).is_empty());
        blocks[1].instrs.push(Instr::StringConst {
            dest: literal,
            value: "test".into(),
        });
        assert_eq!(
            rematerializable_temps(&blocks),
            HashSet::from([literal, a, b, pointer, tail])
        );
    }
    #[test]
    fn split_candidates_exclude_virtual_and_rematerialized_stack_homes() {
        let literal = Temp(0);
        let rematerialized_copy = Temp(1);
        let virtual_tuple = Temp(2);
        let function = Function {
            name: "split_rematerialization".into(),
            params: vec![],
            blocks: vec![BasicBlock {
                label: Label(0),
                instrs: vec![
                    Instr::Const {
                        dest: literal,
                        value: 7,
                    },
                    Instr::Copy {
                        dest: rematerialized_copy,
                        src: literal,
                    },
                    Instr::TuplePack {
                        dest: virtual_tuple,
                        items: vec![rematerialized_copy],
                    },
                    Instr::Binary {
                        dest: Temp(3),
                        op: crate::ast::BinaryOp::Add,
                        left: rematerialized_copy,
                        right: rematerialized_copy,
                    },
                    Instr::Binary {
                        dest: Temp(4),
                        op: crate::ast::BinaryOp::Add,
                        left: rematerialized_copy,
                        right: rematerialized_copy,
                    },
                ],
                terminator: Terminator::Return2(virtual_tuple, virtual_tuple),
            }],
            entry: Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        let home = Allocation {
            regs: HashMap::new(),
            stack: [(rematerialized_copy, 0), (virtual_tuple, 8)]
                .into_iter()
                .collect(),
            frame_size: 16,
        };
        let (_, clobbers) = collect_allocation_inputs(&function);
        assert!(
            collect_split_candidates(&function, &home, &clobbers).is_empty(),
            "literal copies and metadata-only tuples must never trigger stack reloads"
        );
    }
    #[test]
    fn deterministic_allocation_for_equal_start_intervals() {
        let dest0 = Temp(0);
        let dest1 = Temp(1);
        let instrs = vec![Instr::CallMulti {
            callee: "f".into(),
            args: Vec::new(),
            dests: vec![dest0, dest1],
        }];
        let block = BasicBlock {
            label: ir::Label(0),
            instrs,
            terminator: Terminator::Return(None),
        };
        let func = Function {
            name: "f".into(),
            params: vec![],
            blocks: vec![block],
            entry: ir::Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        let alloc = allocate(&func);
        let expected_first = *CALLER_CLOBBERED_REGS
            .last()
            .expect("argument register pool");
        let expected_second = CALLER_CLOBBERED_REGS[CALLER_CLOBBERED_REGS.len() - 2];
        assert_eq!(alloc.regs.get(&dest0), Some(&expected_first));
        assert_eq!(alloc.regs.get(&dest1), Some(&expected_second));
    }

    #[test]
    fn free_register_mask_matches_pool_preference_for_all_register_pairs() {
        let preference: Vec<_> = CALLER_CLOBBERED_REGS
            .iter()
            .rev()
            .chain(ALLOC_POOL.iter().rev())
            .copied()
            .collect();
        for &first in &preference {
            for &second in &preference {
                for allowed in [PRESERVED_MASK, PRESERVED_MASK | CALLER_MASK] {
                    let mut free = register_mask(&[first, second]);
                    for &expected in &preference {
                        if [first, second].contains(&expected)
                            && (allowed != PRESERVED_MASK || ALLOC_POOL.contains(&expected))
                        {
                            assert_eq!(
                                take_preferred_free_register(&mut free, allowed),
                                Some(expected)
                            );
                        }
                    }
                    assert_eq!(take_preferred_free_register(&mut free, allowed), None);
                    assert_eq!(free, register_mask(&[first, second]) & !allowed);
                }
            }
        }
    }

    #[test]
    fn home_register_eviction_and_reuse_respect_ties_and_inclusive_endpoints() {
        let function = Function {
            name: "register_pressure".into(),
            params: vec![],
            blocks: vec![],
            entry: Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        let count = ALLOC_POOL.len() + CALLER_CLOBBERED_REGS.len();
        let mut intervals: Vec<_> = (0..count)
            .map(|i| Interval {
                temp: Temp(i),
                start: 0,
                end: 10,
            })
            .collect();
        // With every register occupied, the short preserved-only interval evicts
        // the highest-numbered temporary among equally long eligible intervals.
        for (i, (start, end)) in [(1, 4), (4, 10), (5, 5)].into_iter().enumerate() {
            intervals.push(Interval {
                temp: Temp(count + i),
                start,
                end,
            });
        }
        let clobbers = ArgumentRegisterClobbers {
            forbidden_homes: (count..count + 3).map(Temp).collect(),
            ..Default::default()
        };
        let allocation = allocate_intervals(&function, &intervals, &clobbers);
        assert_eq!(allocation.regs[&Temp(count)], ALLOC_POOL[0]);
        assert_eq!(allocation.regs[&Temp(count + 2)], ALLOC_POOL[0]);
        assert_eq!(allocation.stack[&Temp(count - 1)], 0);
        assert_eq!(allocation.stack[&Temp(count + 1)], 8);
    }
    #[test]
    fn reuses_spill_slots_for_non_overlapping_pressure_phases() {
        fn pressure_phase(instrs: &mut Vec<Instr>, next_temp: &mut usize, live: usize) {
            let first = *next_temp;
            for _ in 0..live {
                let dest = Temp(*next_temp);
                *next_temp += 1;
                instrs.push(Instr::Const {
                    dest,
                    value: dest.0 as i64,
                });
            }
            let tuple = Temp(*next_temp);
            *next_temp += 1;
            instrs.push(Instr::TuplePack {
                dest: tuple,
                items: (first..first + live).map(Temp).collect(),
            });
        }
        let live = ALLOC_POOL.len() + CALLER_CLOBBERED_REGS.len() + 4;
        let mut one_phase = Vec::new();
        let mut next_temp = 0;
        pressure_phase(&mut one_phase, &mut next_temp, live);
        let one_phase = Function {
            name: "one_phase".into(),
            params: vec![],
            blocks: vec![BasicBlock {
                label: Label(0),
                instrs: one_phase,
                terminator: Terminator::Return(None),
            }],
            entry: Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        let mut two_phases = Vec::new();
        let mut next_temp = 0;
        pressure_phase(&mut two_phases, &mut next_temp, live);
        pressure_phase(&mut two_phases, &mut next_temp, live);
        let two_phases = Function {
            name: "two_phases".into(),
            params: vec![],
            blocks: vec![BasicBlock {
                label: Label(0),
                instrs: two_phases,
                terminator: Terminator::Return(None),
            }],
            entry: Label(0),
            location: crate::ast::SourceLocation { line: 1, column: 1 },
        };
        let one = allocate(&one_phase);
        let two = allocate(&two_phases);
        assert!(!one.stack.is_empty());
        assert_eq!(
            two.frame_size, one.frame_size,
            "disjoint pressure phases must share the same stack-slot high-water mark"
        );
        assert!(two.stack.len() > one.stack.len());
        assert!(
            two.stack.values().any(|slot| two
                .stack
                .values()
                .filter(|other| *other == slot)
                .count()
                > 1),
            "at least one physical spill slot should be shared by disjoint intervals"
        );
    }
    #[test]
    fn spill_slot_coloring_preserves_full_interval_overlap() {
        let long = Temp(0);
        let early = Temp(1);
        let late = Temp(2);
        let intervals = [
            Interval {
                temp: long,
                start: 0,
                end: 10,
            },
            Interval {
                temp: early,
                start: 1,
                end: 4,
            },
            Interval {
                temp: late,
                start: 5,
                end: 6,
            },
        ];
        let spilled = [long, early, late].into_iter().collect();
        let (slots, high_water) = assign_spill_slots(&intervals, &spilled);
        assert_ne!(slots[&long], slots[&early]);
        assert_eq!(slots[&early], slots[&late]);
        assert_eq!(high_water, 16);
    }
    #[test]
    fn spill_slots_reuse_the_lowest_offset_after_expiration() {
        // Slot 8 expires before slot 0. Both are free at position 4, while
        // the value ending at position 4 must keep its slot for that position.
        let lifetimes = [(0, 3), (0, 1), (0, 4), (4, 6), (4, 4), (4, 5), (5, 5)];
        let intervals: Vec<_> = lifetimes
            .into_iter()
            .enumerate()
            .map(|(i, (start, end))| Interval {
                temp: Temp(i),
                start,
                end,
            })
            .collect();
        let spilled = intervals.iter().map(|iv| iv.temp).collect();
        let (slots, high_water) = assign_spill_slots(&intervals, &spilled);
        let offsets: Vec<_> = intervals.iter().map(|iv| slots[&iv.temp]).collect();
        assert_eq!(offsets, [0, 8, 16, 0, 8, 24, 8]);
        assert_eq!(high_water, 32);
    }
}
