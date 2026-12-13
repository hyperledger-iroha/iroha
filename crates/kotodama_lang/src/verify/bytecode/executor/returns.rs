//! Last fallback for private helpers with several exits. Run both arms
//! through the ordinary ABI checks and meet at the caller's next instruction.
//! The caller observes either a shared result or a typed numeric conditional.

use super::super::syscalls::is_numeric;
use super::{
    Check, Executor, Flow, FormulaId, FormulaNode, MAX_STEPS, Op, Path, Reached, State, Stop,
    syscalls,
};

/// Includes nested private calls. The global instruction budget also
/// charges failed attempts and the existing bounded read and store joins.
struct Attempt<'a> {
    steps: &'a mut usize,
    remaining: usize,
    alternates: Vec<Path>,
    checks: Vec<Reached<Check>>,
}

impl Executor<'_, '_> {
    pub(super) fn join_return(
        &mut self,
        path: &Path,
        yes: FormulaId,
        steps: &mut usize,
        checks: &mut Vec<Reached<Check>>,
        waiting: &mut Vec<(Path, bool)>,
    ) -> Option<Path> {
        let mut attempt = Attempt {
            steps,
            remaining: 4096,
            alternates: Vec::new(),
            checks: Vec::new(),
        };
        let joined = self.returning_arms(path, yes, 0, &mut attempt)?;
        waiting.extend(attempt.alternates.into_iter().map(|path| (path, false)));
        checks.extend(attempt.checks);
        Some(joined)
    }

    fn returning_arms(
        &mut self,
        path: &Path,
        yes: FormulaId,
        depth: usize,
        attempt: &mut Attempt<'_>,
    ) -> Option<Path> {
        let frame = path.frames.last()?;
        let resume = frame.return_to?;
        if depth >= 8 || frame.results.words != 1 {
            return None;
        }
        let Op::Branch { lhs, rhs, .. } = self.image.code[path.at] else {
            return None;
        };
        // A branch can also request resolution of a pending word choice.
        path.get(lhs).ok()?;
        path.get(rhs).ok()?;
        let no = self.machine.arena.not(yes);
        let mut a = path.clone();
        a.assume_fork(yes);
        self.through_return(&mut a, resume, depth, attempt)?;
        if !a.regions.starts_with(&path.regions) {
            return None;
        }
        // Keep allocations disjoint. No existing region may be modified.
        let mut b = path.clone();
        b.regions
            .extend_from_slice(&a.regions[path.regions.len()..]);
        b.assume_fork(no);
        self.through_return(&mut b, resume, depth, attempt)?;

        // Both returns have decoded the result and copied it into the
        // original caller's result slot. All other caller words must agree.
        let offset = frame.results.start;
        let x = a.frames.last_mut()?.words.get_mut(&offset)?;
        let y = b.frames.last_mut()?.words.get_mut(&offset)?;
        if self.machine.guarded_returns
            && a.state.durable != b.state.durable
            && !matches!(
                self.callables.get(frame.callable)?.as_ref().ok()?.1,
                super::Layout::Unit { .. }
            )
        {
            return None;
        }
        if x != y {
            *x = self.select_scalar(yes, x, y)?;
            *y = x.clone();
        }
        if a.frames != b.frames
            || !a.state.path.starts_with(&path.state.path)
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
        let flip = matches!(self.machine.arena.formula(yes), FormulaNode::Not(_));
        let (guard, on, off) = if flip { (no, &b, &a) } else { (yes, &a, &b) };
        let marks = (path.state.path.len(), path.state.commit.len());
        b.state =
            State::merge(&mut self.machine.arena, guard, marks, &on.state, &off.state).ok()?;
        self.join_registers(yes, no, a.registers, &mut b.registers);
        b.forks.truncate(path.forks.len());
        Some(b)
    }

    fn through_return(
        &mut self,
        arm: &mut Path,
        resume: usize,
        depth: usize,
        attempt: &mut Attempt<'_>,
    ) -> Option<()> {
        let height = arm.frames.len();
        while arm.frames.len() >= height {
            attempt.remaining = attempt.remaining.checked_sub(1)?;
            *attempt.steps += 1;
            if *attempt.steps > MAX_STEPS {
                return None;
            }
            let at = arm.at;
            let op = *self.image.code.get(at)?;
            if let Op::Syscall(number) = op
                && !is_numeric(number)
                && !matches!(
                    number,
                    syscalls::SYSCALL_BUILD_PATH_KEY_NORITO
                        | syscalls::SYSCALL_STATE_VALUE_ENCODE
                        | syscalls::SYSCALL_STATE_VALUE_DECODE
                        | syscalls::SYSCALL_STATE_GET
                        | syscalls::SYSCALL_STATE_SET
                        | syscalls::SYSCALL_ALLOC
                        | syscalls::SYSCALL_INPUT_PUBLISH_TLV
                )
            {
                return None;
            }
            let before = self.machine.checks.len();
            let prior_forks = arm.forks.len();
            let flow = self.step(arm, op);
            for mut check in self.machine.checks.split_off(before) {
                check.site = Some(format!("instruction {at}"));
                attempt.checks.push(Reached {
                    forks: arm.forks[..prior_forks].to_vec(),
                    what: check,
                });
            }
            match flow {
                Ok(Flow::Next) => arm.at += 1,
                Ok(Flow::Jump(pc)) => arm.at = pc,
                Err(Stop::Fork(formula)) => {
                    // An apparent error stub is only a scheduling hint.
                    // Replay the other path from the original branch, even
                    // if the stub does not in fact reject. Publish it only
                    // when the entire return join has succeeded.
                    if self.machine.guarded_returns
                        && let Op::Branch { op, lhs, rhs, .. } = op
                        && self.error_stub(at + 1)
                    {
                        arm.get(lhs).ok()?;
                        arm.get(rhs).ok()?;
                        let no = self.machine.arena.not(formula);
                        let (stay, other) = if super::branch_taken(op, true) {
                            (formula, no)
                        } else {
                            (no, formula)
                        };
                        let mut alternate = arm.clone();
                        alternate.assume_fork(other);
                        attempt.alternates.push(alternate);
                        arm.assume_fork(stay);
                        continue;
                    }
                    if matches!(op, Op::Syscall(syscalls::SYSCALL_STATE_GET))
                        && arm.get(10).is_ok()
                        && let Some(joined) = self.join_read(arm, formula, attempt.steps)
                    {
                        *arm = joined;
                    } else if let Some(joined) = self.join_store(arm, formula, attempt.steps) {
                        *arm = joined;
                    } else {
                        // Nested calls meet at their own return address. A
                        // rejection, trap or unsupported operation aborts
                        // the entire attempt and normal splitting resumes.
                        *arm = self.returning_arms(arm, formula, depth + 1, attempt)?;
                    }
                }
                _ => return None,
            }
        }
        (arm.at == resume && arm.frames.len() + 1 == height).then_some(())
    }
}
