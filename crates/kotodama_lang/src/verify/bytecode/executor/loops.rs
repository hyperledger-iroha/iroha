//! Execute bounded early exits to a common continuation. A backward jump is
//! only a hint. No assumption about the loop bound or its contents is added.

use super::{
    Check, Executor, Flow, FormulaId, MAX_STEPS, Op, Path, Reached, State, Stop, branch_taken,
    syscalls,
};
use crate::verify::exec::MAX_UNROLLED;

struct Exit {
    path: Path,
    leave: FormulaId,
    stay: FormulaId,
    prefix: usize,
    forks: usize,
}

impl Executor<'_, '_> {
    /// A counted loop and an early break both jump to the same instruction.
    /// Preserve the regular path explorer if any speculative step fails.
    pub(super) fn join_breaks(
        &mut self,
        path: &Path,
        yes: FormulaId,
        steps: &mut usize,
        waiting: &mut Vec<(Path, bool)>,
        checks: &mut Vec<Reached<Check>>,
    ) -> Option<Path> {
        let at = path.at;
        let code = &self.image.code;
        let Op::Branch {
            op,
            lhs,
            rhs,
            target: Some(target),
        } = *code.get(at)?
        else {
            return None;
        };
        // A short branch can reach the exit directly. In the long
        // form a branch skips an unconditional jump to the exit.
        let direct = target != at + 2;
        let (body, exit) = if direct {
            (at + 1, target)
        } else {
            let Op::Jump {
                link: 0,
                target: Some(exit),
            } = *code.get(at + 1)?
            else {
                return None;
            };
            (target, exit)
        };
        if exit <= body
            || exit - body > 192
            || !code.get(at.saturating_sub(12)..at)?.iter().any(|op| {
                matches!(op, Op::Jump { link: 0, target: Some(t) }
                    | Op::Branch { target: Some(t), .. } if *t == exit)
            })
            || !code
                .get(body..exit)?
                .iter()
                .any(|op| matches!(op, Op::Jump { link: 0, target: Some(t) } if *t < at))
        {
            return None;
        }
        let height = path.frames.len();
        let start = *steps;
        let mut arm = path.clone();
        let mut alternates = Vec::new();
        let mut faults = Vec::new();
        let mut exits = Vec::new();
        let mut condition = Some(yes);
        loop {
            if *steps - start >= 32_768 || *steps >= MAX_STEPS || arm.frames.len() < height {
                return None;
            }
            if let Some(formula) = condition.take() {
                // A pending word choice is not a branch decision.
                arm.get(lhs).ok()?;
                arm.get(rhs).ok()?;
                if exits.len() >= MAX_UNROLLED || *steps + 3 > MAX_STEPS {
                    return None;
                }
                let no = self.machine.arena.not(formula);
                let (stay, leave) = if branch_taken(op, true) != direct {
                    (formula, no)
                } else {
                    (no, formula)
                };
                let mut stopped = arm.clone();
                stopped.assume_fork(leave);
                // Execute the entire exit, including any long jump. No
                // check may be dropped by the speculative execution.
                let before = self.machine.checks.len();
                *steps += 1;
                let branch = self.step(&mut stopped, self.image.code[at]);
                let jumped = if direct {
                    matches!(branch, Ok(Flow::Jump(pc)) if pc == exit)
                } else {
                    stopped.at = at + 1;
                    *steps += 1;
                    matches!(branch, Ok(Flow::Next))
                        && matches!(self.step(&mut stopped, self.image.code[at + 1]),
                            Ok(Flow::Jump(pc)) if pc == exit)
                };
                if !jumped || self.machine.checks.len() != before {
                    self.machine.checks.truncate(before);
                    return None;
                }
                stopped.at = exit;
                exits.push(Exit {
                    path: stopped,
                    leave,
                    stay,
                    prefix: arm.state.path.len(),
                    forks: arm.forks.len(),
                });
                arm.assume_fork(stay);
            }
            if arm.at == exit && arm.frames.len() == height {
                break;
            }
            let pc = arm.at;
            let ins = *self.image.code.get(pc)?;
            *steps += 1;
            let before = self.machine.checks.len();
            let prior = arm.forks.len();
            let flow = self.step(&mut arm, ins);
            for mut check in self.machine.checks.split_off(before) {
                check.site = Some(format!("instruction {pc}"));
                faults.push(Reached {
                    forks: arm.forks[..prior].to_vec(),
                    what: check,
                });
            }
            match flow {
                Ok(Flow::Next) => arm.at += 1,
                Ok(Flow::Jump(next)) => arm.at = next,
                Err(Stop::Fork(f)) if pc == at && arm.frames.len() == height => condition = Some(f),
                Err(Stop::Fork(f)) => {
                    if let Op::Branch { op, lhs, rhs, .. } = ins
                        && self.error_stub(pc + 1)
                    {
                        arm.get(lhs).ok()?;
                        arm.get(rhs).ok()?;
                        let no = self.machine.arena.not(f);
                        let (stay, other) = if branch_taken(op, true) {
                            (f, no)
                        } else {
                            (no, f)
                        };
                        // Replay the original instruction on both arms, even
                        // when the predicted rejection actually returns.
                        let mut alternate = arm.clone();
                        alternate.assume_fork(other);
                        alternates.push((alternate, false));
                        arm.assume_fork(stay);
                    } else if matches!(ins, Op::Syscall(syscalls::SYSCALL_STATE_GET))
                        && arm.get(10).is_ok()
                        && let Some(joined) = self.join_read(&arm, f, steps)
                    {
                        arm = joined;
                    } else if let Some(joined) = self.join_store(&arm, f, steps) {
                        arm = joined;
                    } else if let Some(joined) =
                        self.join_block(&arm, f, steps, &mut alternates, &mut faults)
                    {
                        arm = joined;
                    } else if arm.frames.len() > height
                        && let Some(joined) =
                            self.join_return(&arm, f, steps, &mut faults, &mut alternates)
                    {
                        arm = joined;
                    } else {
                        return None;
                    }
                }
                _ => return None,
            }
        }
        // Fold from the innermost split out. Existing allocations cannot
        // change. Only the continuing arm can allocate any new regions.
        for Exit {
            path: mut stopped,
            leave,
            stay,
            prefix,
            forks,
        } in exits.into_iter().rev()
        {
            if stopped.state.commit != path.state.commit
                || arm.state.commit != path.state.commit
                || stopped.state.durable != path.state.durable
                || arm.state.durable != path.state.durable
                || stopped.state.handles != arm.state.handles
                || stopped.state.lists != arm.state.lists
                || !arm.regions.starts_with(&stopped.regions)
                || stopped.present != arm.present
                || stopped.pending_query != arm.pending_query
                || !arm.state.path.starts_with(&stopped.state.path[..prefix])
                || !arm.forks.starts_with(&stopped.forks[..forks])
                || arm.state.path.get(prefix) != Some(&stay)
                || arm.forks.get(forks) != Some(&stay)
            {
                return None;
            }
            self.join_frame(leave, stay, &mut stopped, &mut arm)?;
            arm.state = State::merge(
                &mut self.machine.arena,
                leave,
                (prefix, path.state.commit.len()),
                &stopped.state,
                &arm.state,
            )
            .ok()?;
            self.join_registers(leave, stay, stopped.registers, &mut arm.registers);
            arm.forks.truncate(forks);
        }
        checks.extend(faults);
        waiting.extend(alternates);
        Some(arm)
    }
}
