//! Bounded local joins for guarded arithmetic and copies. The static walk
//! only proposes a meeting point. Both sides must actually get there.
use super::super::syscalls::is_numeric;
use super::{
    Check, Executor, Flow, FormulaId, MAX_STEPS, Op, Path, Reached, State, Stop, syscalls,
};

const WINDOW: usize = 48;

/// Nothing escapes speculation unless both arms join. Replaying each
/// alternate at its original branch preserves even a malformed error exit.
#[derive(Default)]
struct Deferred {
    paths: Vec<Path>,
    checks: Vec<Reached<Check>>,
}

impl Executor<'_, '_> {
    /// Allow local word operations and typed arithmetic, never a store or
    /// call. Recognize a short guard by its error stub only as a heuristic.
    fn successor(&self, at: usize) -> Option<usize> {
        let code = &self.image.code;
        match *code.get(at)? {
            Op::Register(_)
            | Op::Immediate { .. }
            | Op::LiteralPointer { .. }
            | Op::LiteralWord { .. }
            | Op::Load { .. } => Some(at + 1),
            Op::Syscall(number) if is_numeric(number) => Some(at + 1),
            Op::Jump { link: 0, target } => target,
            Op::Branch { target, .. } if self.error_stub(at + 1) => target,
            _ => None,
        }
    }

    pub(super) fn error_stub(&self, at: usize) -> bool {
        let code = &self.image.code;
        let Some([Op::Immediate { .. }, Op::LiteralPointer { .. }, tail]) = code.get(at..at + 3)
        else {
            return false;
        };
        let start = match *tail {
            Op::Jump {
                link: 0,
                target: Some(stub),
            } => code.get(stub),
            _ => Some(tail),
        };
        matches!(
            start,
            Some(Op::Syscall(
                syscalls::SYSCALL_INPUT_PUBLISH_TLV | syscalls::SYSCALL_CONTRACT_ABORT
            ))
        )
    }

    fn meeting(&self, path: &Path) -> Option<usize> {
        let Op::Branch {
            lhs,
            rhs,
            target: Some(target),
            ..
        } = *self.image.code.get(path.at)?
        else {
            return None;
        };
        // A pending word choice can also request a fork at a branch.
        path.get(lhs).ok()?;
        path.get(rhs).ok()?;
        let trace = |start| {
            std::iter::successors(Some(start), |pc| self.successor(*pc))
                .take(WINDOW)
                .collect::<Vec<_>>()
        };
        let left = trace(target);
        let right = trace(path.at + 1);
        let end = *left.iter().find(|pc| right.contains(pc))?;
        let mut arithmetic = false;
        let mut guarded = false;
        for arm in [left, right] {
            for at in arm.into_iter().take_while(|pc| *pc != end) {
                match *self.image.code.get(at)? {
                    Op::Syscall(_) => arithmetic = true,
                    Op::Branch { .. } => guarded = true,
                    _ => {}
                }
            }
        }
        // Preserve specialization across unguarded arithmetic (for example
        // a helper that returns early). Join copies and guarded updates.
        (!arithmetic || guarded).then_some(end)
    }

    fn arm(
        &mut self,
        path: &Path,
        fact: FormulaId,
        end: usize,
        steps: &mut usize,
        deferred: &mut Deferred,
    ) -> Option<Path> {
        let mut arm = path.clone();
        arm.assume_fork(fact);
        for distance in 0..=WINDOW {
            let at = arm.at;
            if distance != 0 && at == end {
                return Some(arm);
            }
            let op = *self.image.code.get(at)?;
            let expected = if distance == 0 {
                None
            } else {
                Some(self.successor(at)?)
            };
            *steps += 1;
            if *steps > MAX_STEPS {
                return None;
            }
            let before = self.machine.checks.len();
            let prior_forks = arm.forks.len();
            let flow = self.step(&mut arm, op);
            for mut check in self.machine.checks.split_off(before) {
                check.site = Some(format!("instruction {at}"));
                deferred.checks.push(Reached {
                    forks: arm.forks[..prior_forks].to_vec(),
                    what: check,
                });
            }
            match flow {
                Ok(Flow::Next) => arm.at += 1,
                Ok(Flow::Jump(next)) => arm.at = next,
                Err(Stop::Fork(condition)) if distance > 0 => {
                    let Op::Branch {
                        lhs, rhs, op: kind, ..
                    } = op
                    else {
                        return None;
                    };
                    arm.get(lhs).ok()?;
                    arm.get(rhs).ok()?;
                    // Re-execute the original instruction under both decisions.
                    // The predicted jump is checked below on the next step.
                    let taken = super::branch_taken(kind, true);
                    let neg = self.machine.arena.not(condition);
                    let (stay, other) = if taken {
                        (condition, neg)
                    } else {
                        (neg, condition)
                    };
                    let mut alternate = arm.clone();
                    alternate.assume_fork(other);
                    deferred.paths.push(alternate);
                    arm.assume_fork(stay);
                    continue;
                }
                _ => return None,
            }
            if expected.is_some_and(|next| next != arm.at) {
                return None;
            }
        }
        None
    }

    pub(super) fn join_block(
        &mut self,
        path: &Path,
        yes: FormulaId,
        steps: &mut usize,
        waiting: &mut Vec<(Path, bool)>,
        checks: &mut Vec<Reached<Check>>,
    ) -> Option<Path> {
        let end = self.meeting(path)?;
        let no = self.machine.arena.not(yes);
        let mut deferred = Deferred::default();
        let a = self.arm(path, yes, end, steps, &mut deferred)?;
        let mut b = self.arm(path, no, end, steps, &mut deferred)?;
        // Preserve the original guard in the replay if a later sign
        // test can specialize this calculation a second time.
        if (self.machine.guarded_returns && !deferred.paths.is_empty())
            || a.frames != b.frames
            || a.regions != b.regions
            || a.present != b.present
            || a.pending_query != b.pending_query
            || !a.state.path.starts_with(&path.state.path)
            || !b.state.path.starts_with(&path.state.path)
            || a.state.commit != path.state.commit
            || b.state.commit != path.state.commit
        {
            return None;
        }
        // Arithmetic facts hold only on their originating arm. The merged
        // path must not specialize subsequent source execution to either arm.
        let marks = (path.state.path.len(), path.state.commit.len());
        b.state = State::merge(&mut self.machine.arena, yes, marks, &a.state, &b.state).ok()?;
        self.join_registers(yes, no, a.registers, &mut b.registers);
        b.forks.truncate(path.forks.len());
        checks.extend(deferred.checks);
        waiting.extend(deferred.paths.into_iter().map(|p| (p, false)));
        Some(b)
    }
}
