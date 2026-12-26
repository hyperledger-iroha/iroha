//! Last enumeration attempt for repeated, conditional state updates.
//! Meeting points are only hints. No trace is summarized by its shape.
use super::{
    Executor, Flow, FormulaId, FormulaNode, MAX_STEPS, Op, Path, State, Stop, Word,
    effective_address, syscalls,
};

const MAX_DEPTH: usize = 5;
const STORE_WINDOW: usize = 112;
const GUARD_WINDOW: usize = 7;

struct Budget<'a> {
    steps: &'a mut usize,
    remaining: usize,
}

impl Executor<'_, '_> {
    pub(super) fn join_store(
        &mut self,
        path: &Path,
        yes: FormulaId,
        steps: &mut usize,
    ) -> Option<Path> {
        self.join_store_to(path, yes, steps, None)
    }

    pub(super) fn join_store_to(
        &mut self,
        path: &Path,
        yes: FormulaId,
        steps: &mut usize,
        meeting: Option<usize>,
    ) -> Option<Path> {
        let mut budget = Budget {
            steps,
            remaining: 400,
        };
        let code = &self.image.code;
        match code.get(path.at)? {
            Op::Branch { .. } => {
                // A direct branch or a branch over a jump can skip
                // both directions of an index update. Execute both
                // paths up to the proposed end with full frame checks.
                if self.machine.join_exits
                    && let Some((start, end)) = super::forward_arms(code, path.at)
                    && end - path.at <= STORE_WINDOW
                    && code[start..end]
                        .iter()
                        .filter(|op| matches!(op, Op::Syscall(syscalls::SYSCALL_STATE_SET)))
                        .nth(1)
                        .is_some()
                    && let Some(joined) = self.join_at(path, yes, end, &mut budget, 0)
                {
                    return Some(joined);
                }
                // A selector may feed a numeric comparison before the
                // next branch. Merge its literal values before evaluating
                // that comparison, as on the source side. Otherwise the
                // first iteration can simplify the comparison on each
                // arm while later iterations test a merged integer.
                if self.machine.join_effects
                    && self.machine.repeated_calls
                    && super::literal_selector(code, path.at)
                    && let Some((left, _)) = super::forward_arms(code, path.at)
                    && let Some(joined) = self.join_at(path, yes, left + 1, &mut budget, 0)
                {
                    return Some(joined);
                }
                if let Some(guard) = self.next_guard(path.at, code.len()) {
                    // A nested selector can spill its result immediately
                    // before the enclosing arms meet. Joining at the next
                    // guard would step past the enclosing continuation.
                    let end = meeting
                        .filter(|&at| path.at < at && at < guard)
                        .unwrap_or(guard);
                    if let Some(joined) = self.join_at(path, yes, end, &mut budget, 0) {
                        return Some(joined);
                    }
                }
            }
            Op::Syscall(syscalls::SYSCALL_STATE_GET) => {}
            _ => return None,
        }
        let distance = self.image.code[path.at..]
            .iter()
            .take(STORE_WINDOW)
            .position(|op| matches!(op, Op::Syscall(syscalls::SYSCALL_STATE_SET)))?;
        self.join_at(path, yes, path.at + distance + 1, &mut budget, 0)
    }

    /// In a short-circuit expression both arms often feed a single test.
    fn next_guard(&self, at: usize, limit: usize) -> Option<usize> {
        (at + 1..limit)
            .take(GUARD_WINDOW)
            .find(|i| matches!(self.image.code[*i], Op::Branch { rhs: 0, .. }))
            .map(|end| {
                // Meet before an inverted short-circuit test. The ordinary
                // executor still evaluates the XOR and the branch.
                if self.segments()
                    && end > at + 1
                    && matches!(
                        self.image.code[end - 1],
                        Op::Immediate {
                            op: super::arithmetic::XORI,
                            imm: 1,
                            ..
                        }
                    )
                {
                    end - 1
                } else {
                    end
                }
            })
    }

    fn join_at(
        &mut self,
        path: &Path,
        yes: FormulaId,
        end: usize,
        budget: &mut Budget<'_>,
        depth: usize,
    ) -> Option<Path> {
        if depth >= MAX_DEPTH || end >= self.image.code.len() {
            return None;
        }
        let no = self.machine.arena.not(yes);
        let mut a = path.clone();
        a.assume_fork(yes);
        self.store_arm(&mut a, end, budget, depth)?;
        // The second arm cannot name the first arm's fresh regions. Reserve
        // their numbers to keep both sets of allocations live after the join.
        let mut b = path.clone();
        b.regions
            .extend_from_slice(&a.regions[path.regions.len()..]);
        b.assume_fork(no);
        self.store_arm(&mut b, end, budget, depth)?;
        if !a.state.path.starts_with(&path.state.path)
            || !b.state.path.starts_with(&path.state.path)
            || a.state.commit != path.state.commit
            || b.state.commit != path.state.commit
            || a.state.handles != b.state.handles
            || a.state.durable.ledger != path.state.durable.ledger
            || b.state.durable.ledger != path.state.durable.ledger
            || a.present != b.present
            || a.pending_query != b.pending_query
            || !b.regions.starts_with(&a.regions)
        {
            return None;
        }
        self.join_frame(yes, no, &mut a, &mut b)?;
        // Orient the conditional like a positive source guard, even when
        // the instruction tests for zero. Keep all arm-specific facts guarded.
        let skips_arm = self.machine.join_exits
            && matches!(self.image.code[path.at], Op::Branch { rhs: 0, .. })
            && (matches!(self.image.code.get(path.at + 1),
                Some(Op::Jump { link: 0, target: Some(target) }) if *target == end)
                || matches!(self.image.code[path.at],
                    Op::Branch { op: super::control::BEQ, target: Some(target), .. } if target == end));
        let flip = self.segments()
            || skips_arm
            || matches!(self.machine.arena.formula(yes), FormulaNode::Not(_));
        let (guard, on, off) = if flip { (no, &b, &a) } else { (yes, &a, &b) };
        let marks = (path.state.path.len(), path.state.commit.len());
        let state =
            State::merge(&mut self.machine.arena, guard, marks, &on.state, &off.state).ok()?;
        if let Op::Branch { lhs, rhs: 0, .. } = self.image.code[end]
            && let Some(x) = self.flag(&on.registers[lhs])
            && let Some(y) = self.flag(&off.registers[lhs])
            && x != y
        {
            let test = self.machine.arena.ite_formula(guard, x, y);
            let word = self.truth(test);
            a.set(lhs, word.clone());
            b.set(lhs, word);
        }
        b.state = state;
        b.forks.truncate(path.forks.len());
        self.join_registers(yes, no, a.registers, &mut b.registers);
        Some(b)
    }

    pub(super) fn join_frame(
        &mut self,
        yes: FormulaId,
        no: FormulaId,
        a: &mut Path,
        b: &mut Path,
    ) -> Option<()> {
        // As with registers, differing local representations are choices
        // forced on observation. Both frames must initialize the same slots.
        let left = &mut a.frames.last_mut()?.words;
        let right = &mut b.frames.last_mut()?.words;
        for (offset, x) in left {
            let y = right.get_mut(offset)?;
            if x != y {
                *x = self.join_word(yes, no, x.clone(), y);
                *y = x.clone();
            }
        }
        if a.frames != b.frames {
            return None;
        }
        Some(())
    }

    /// Preserve Boolean short-circuit structure across spills and returns.
    /// A test for zero has the source's true arm on the negative edge.
    pub(super) fn join_flags(&mut self, no: FormulaId, left: &Word, right: &Word) -> Option<Word> {
        if !self.segments() {
            return None;
        }
        let x = self.flag(left)?;
        let y = self.flag(right)?;
        let test = self.machine.arena.ite_formula(no, y, x);
        Some(self.truth(test))
    }

    fn flag(&mut self, word: &Word) -> Option<FormulaId> {
        match word {
            Word::Bool(f) => Some(*f),
            Word::Const(0) => Some(self.machine.arena.falsity()),
            Word::Const(1) => Some(self.machine.arena.truth()),
            _ => None,
        }
    }

    fn store_arm(
        &mut self,
        arm: &mut Path,
        end: usize,
        budget: &mut Budget<'_>,
        depth: usize,
    ) -> Option<()> {
        while arm.at != end {
            budget.remaining = budget.remaining.checked_sub(1)?;
            *budget.steps += 1;
            if *budget.steps > MAX_STEPS {
                return None;
            }
            let op = *self.image.code.get(arm.at)?;
            match op {
                Op::Syscall(
                    syscalls::SYSCALL_SYSVAR_BLOCK_HEIGHT
                    | syscalls::SYSCALL_INT_FROM_U64
                    | syscalls::SYSCALL_INT_FROM_I64,
                ) if self.machine.guarded_returns => {}
                Op::Store { base, offset, .. } => {
                    let (space, address) =
                        effective_address(arm.get(base).ok()?, offset, &arm.frames).ok()?;
                    if arm.frames.last()?.results.index(space, address).is_some() {
                        return None;
                    }
                }
                Op::Load { .. }
                | Op::LiteralPointer { .. }
                | Op::LiteralWord { .. }
                | Op::Register(_)
                | Op::Immediate { .. }
                | Op::Jump { link: 0, .. }
                | Op::Branch { .. }
                | Op::Syscall(
                    syscalls::SYSCALL_INT_EQ
                    | syscalls::SYSCALL_INT_NE
                    | syscalls::SYSCALL_INT_LT
                    | syscalls::SYSCALL_INT_GT
                    | syscalls::SYSCALL_INT_LE
                    | syscalls::SYSCALL_INT_GE
                    | syscalls::SYSCALL_BUILD_PATH_KEY_NORITO
                    | syscalls::SYSCALL_STATE_VALUE_ENCODE
                    | syscalls::SYSCALL_STATE_VALUE_DECODE
                    | syscalls::SYSCALL_STATE_GET
                    | syscalls::SYSCALL_STATE_SET
                    | syscalls::SYSCALL_ALLOC
                    | syscalls::SYSCALL_INPUT_PUBLISH_TLV,
                ) => {}
                _ => return None,
            }
            let before = self.machine.checks.len();
            let flow = self.step(arm, op);
            if self.machine.checks.len() != before {
                // This attempt is discarded. Ordinary execution must emit
                // and prove the check on its original path.
                self.machine.checks.truncate(before);
                return None;
            }
            match flow {
                Ok(Flow::Next) => arm.at += 1,
                Ok(Flow::Jump(pc)) => arm.at = pc,
                Err(Stop::Fork(formula)) => {
                    if matches!(op, Op::Syscall(syscalls::SYSCALL_STATE_GET))
                        && arm.get(10).is_ok()
                        && let Some(joined) = self.join_read(arm, formula, budget.steps)
                    {
                        *arm = joined;
                        continue;
                    }
                    if matches!(op, Op::Branch { .. })
                        && let Some(next) = self.next_guard(arm.at, end)
                        && let Some(joined) = self.join_at(arm, formula, next, budget, depth + 1)
                    {
                        *arm = joined;
                        continue;
                    }
                    *arm = self.join_at(arm, formula, end, budget, depth + 1)?;
                }
                _ => return None,
            }
        }
        Some(())
    }
}
