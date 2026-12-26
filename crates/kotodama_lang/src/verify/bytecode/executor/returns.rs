//! Last fallback for private helpers with several exits. Run both arms
//! through the ordinary ABI checks and meet at the caller's next instruction.
//! For a repeated conditional update, the final pass can also meet inside
//! the same frame. Both arms must execute all the way to the meeting point.

use super::super::syscalls::is_numeric;
use super::{
    Check, Executor, Flow, FormulaId, FormulaNode, MAX_STEPS, Op, Path, Reached, State, Stop, Word,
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

#[derive(Clone, Copy)]
enum Meeting {
    Caller,
    Local(usize),
}

impl Executor<'_, '_> {
    /// Retries that can combine several conditional updates in one path.
    pub(super) fn segments(&self) -> bool {
        super::super::compare::segmented(self.machine)
    }

    /// A conditional remove can converge when it inspects the option tag.
    /// This is only a hint for read_arm. Both paths must independently
    /// reach the same instruction, with the usual state and frame checks.
    fn delete_meeting(&self, at: usize) -> Option<usize> {
        if !self.machine.join_deletes {
            return None;
        }
        let code = &self.image.code;
        let del = (at + 1..=at + 24)
            .find(|&pc| matches!(code.get(pc), Some(Op::Syscall(syscalls::SYSCALL_STATE_DEL))))?;
        (del + 1..=del + 4).find(|&pc| matches!(code.get(pc), Some(Op::Load { offset: 0, .. })))
    }

    /// Look for a jump around an out-of-line else arm. These bounds limit
    /// speculation only. An incorrect hint fails the join or still executes
    /// both arms up to the same instruction in the same frame.
    fn local_meeting(&self, at: usize) -> Option<usize> {
        if !self.segments() {
            return None;
        }
        let code = &self.image.code;
        let (left, right) = super::forward_arms(code, at)?;
        if right - at > 512 {
            return None;
        }
        // A multi-result helper can compute two related updates with
        // nested calls in its else arm. Meet before using the pair, so
        // later arithmetic still sees both original guarded quantities.
        let compound = self.machine.join_breaks
            || self.selectors
                && code
                    .get(right..)?
                    .iter()
                    .take(16)
                    .any(|op| matches!(op, Op::Syscall(syscalls::SYSCALL_STATE_GET)));
        for op in code
            .get(right..)?
            .iter()
            .take(if compound { 48 } else { 24 })
        {
            match *op {
                Op::Jump {
                    link: 0,
                    target: Some(end),
                } if end > left && end < right => return Some(end),
                Op::Jump {
                    link: 0,
                    target: Some(end),
                } if compound && end < right => break,
                Op::JumpRegister { .. } if self.machine.join_effects => return None,
                Op::Jump { link: 1, .. } if self.selectors => continue,
                Op::Jump { .. } | Op::Branch { .. } if compound => continue,
                Op::Jump { .. } | Op::Branch { .. } => return None,
                _ => {}
            }
        }
        self.machine.join_breaks.then_some(right)
    }

    /// A short arm ending at a common backward jump target often
    /// leaves a loop. Keep that arm for independent execution. The hint
    /// never asserts reachability or rejection.
    fn looks_exit(&self, pc: usize) -> bool {
        if !self.machine.repeated_calls {
            return false;
        }
        let code = &self.image.code;
        code.get(pc..).is_some_and(|tail| {
            tail.iter()
                .take(2048)
                .filter(|op| matches!(op, Op::Jump { link: 0, target: Some(t) } if *t == pc))
                .take(4)
                .count()
                == 4
        })
    }

    /// Which edge leaves the loop? C10 can put the exit on either
    /// side of the branch. True means taken, false means fallthrough.
    fn short_leave(&self, pc: usize) -> Option<bool> {
        if !self.machine.repeated_calls {
            return None;
        }
        let code = &self.image.code;
        let Op::Branch {
            target: Some(t), ..
        } = *code.get(pc)?
        else {
            return None;
        };
        [true, false].into_iter().find(|&taken| {
            let start = if taken { t } else { pc + 1 };
            for op in code.get(start..).unwrap_or_default().iter().take(16) {
                match op {
                    Op::Jump {
                        link: 0,
                        target: Some(end),
                    } => return *end < pc && self.looks_exit(*end),
                    Op::Branch { .. } | Op::Jump { .. } | Op::JumpRegister { .. } => return false,
                    _ => {}
                }
            }
            false
        })
    }

    /// Find a nearby common continuation, including out-of-line arms.
    /// Distances, call fallthroughs and the error-stub test are hints only.
    /// The executor checks both real traces, including calls, and retains
    /// every alternative even if a supposed error stub does not reject.
    fn common_continuation(&self, at: usize) -> Option<usize> {
        let code = &self.image.code;
        let Op::Branch {
            target: Some(yes), ..
        } = *code.get(at)?
        else {
            return None;
        };
        if self.error_stub(at + 1) {
            return None;
        }
        let scan = |start: usize| {
            let mut todo = std::collections::VecDeque::from([(start, 0usize)]);
            let mut dist = std::collections::BTreeMap::new();
            while let Some((pc, n)) = todo.pop_front() {
                if pc == at || dist.contains_key(&pc) || pc.abs_diff(at) > 2048 {
                    continue;
                }
                if dist.len() >= 1500 {
                    break;
                }
                let Some(instr) = code.get(pc) else {
                    continue;
                };
                dist.insert(pc, n);
                match instr {
                    Op::Branch {
                        target: Some(t), ..
                    } => {
                        todo.push_back((*t, n + 1));
                        if !self.error_stub(pc + 1) {
                            todo.push_back((pc + 1, n + 1));
                        }
                    }
                    Op::Jump {
                        link: 0,
                        target: Some(t),
                    } => {
                        if *t >= pc || !self.looks_exit(*t) {
                            todo.push_back((*t, n + 1))
                        }
                    }
                    Op::JumpRegister { .. } => {}
                    _ => todo.push_back((pc + 1, n + 1)),
                }
            }
            dist
        };
        let a = scan(yes);
        let b = scan(at + 1);
        a.iter()
            .filter_map(|(&pc, cost)| b.get(&pc).map(|n| (*cost + *n, pc)))
            .min()
            .map(|(_, pc)| pc)
    }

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
            // The longer window can include two conditional transfers.
            // All speculative instructions still consume MAX_STEPS.
            remaining: if self.machine.join_effects {
                6144
            } else {
                4096
            },
            alternates: Vec::new(),
            checks: Vec::new(),
        };
        let joined = self.returning_arms(path, yes, 0, &mut attempt)?;
        if (self.machine.join_breaks || self.selectors) && path.frames.last()?.results.words == 1 {
            // A sign test after a loop can repeat a branch that selected
            // the loop's input (e.g. abs(x) followed by a reciprocal).
            // Specializing the entire source to the final sign would
            // change every earlier conditional term. Replay both source
            // arms under the decisions preceding the join. Each bytecode
            // check still carries its full, arm-specific prefix.
            for check in &mut attempt.checks {
                check.forks.truncate(path.forks.len());
            }
        }
        if self.selectors {
            // A compound fork can specialize conditional operands inside
            // an earlier calculation. Replay all source outcomes before
            // that fork. Only the replay key shrinks, never check.prefix.
            for check in &mut attempt.checks {
                if let Some(pos) = check
                    .forks
                    .iter()
                    .enumerate()
                    .skip(path.forks.len())
                    .find_map(|(i, &f)| {
                        matches!(self.machine.arena.formula(f), FormulaNode::And(_)).then_some(i)
                    })
                {
                    check.forks.truncate(pos);
                }
            }
        }
        // Replay from the outer dispatch decision. All forks remain
        // available to the VM while resolving conditional words. Every
        // check and terminal path still carries its original path facts.
        if self.machine.repeated_calls {
            for alt in &mut attempt.alternates {
                alt.replay_at = alt.replay_at.min(path.forks.len());
            }
            for check in &mut attempt.checks {
                check.forks.truncate(path.forks.len());
            }
        }
        // Branch decisions inside an optional append can specialize
        // quantities from an earlier iteration. Compare every source
        // outcome under the outer prefix, retaining the full VM path.
        if self.machine.private_lists {
            for check in &mut attempt.checks {
                check.forks.truncate(path.forks.len());
            }
        }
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
        if depth >= 8 {
            return None;
        }
        let meeting = if self.machine.join_effects {
            // A conditional stack word can fork at its load immediately
            // before the branch. Re-execute the load on both arms.
            let point = if matches!(self.image.code[path.at], Op::Load { .. }) {
                path.at + 1
            } else {
                path.at
            };
            // Prefer the caller for private selectors except when one arm
            // jumps directly to the continuation (a guarded statement).
            self.common_continuation(point)
                // A short-circuit list guard can meet at the next
                // branch, after two instructions materializing a flag.
                .filter(|end| {
                    path.frames.len() == 1
                        || (self.machine.track_rows
                            && super::row_guard_meeting(&self.image.code, point, *end))
                        || matches!(self.image.code.get(point),
                            Some(Op::Branch { target: Some(n), .. }) if n == end)
                        || matches!(self.image.code.get(point + 1),
                            Some(Op::Jump { link: 0, target: Some(n) }) if n == end)
                })
                .or_else(|| self.local_meeting(point))
        } else {
            self.local_meeting(path.at)
        }
        .filter(|_| !self.machine.join_breaks || frame.results.words > 1)
        .map_or(Meeting::Caller, Meeting::Local);
        let resume = match meeting {
            Meeting::Local(end) => end,
            Meeting::Caller if frame.results.words == 1 => frame.return_to?,
            Meeting::Caller => return None,
        };
        match self.image.code[path.at] {
            Op::Branch { lhs, rhs, .. } => {
                // A branch can also request resolution of a pending word choice.
                path.get(lhs).ok()?;
                path.get(rhs).ok()?;
            }
            Op::Load { .. }
                if self.machine.join_effects && matches!(meeting, Meeting::Local(_)) => {}
            _ => return None,
        }
        let no = self.machine.arena.not(yes);
        let mut a = path.clone();
        a.assume_fork(yes);
        self.through_arm(&mut a, resume, meeting, depth, attempt)?;
        if !a.regions.starts_with(&path.regions) && !self.machine.private_lists {
            return None;
        }
        // Keep allocations disjoint. No existing region may be modified.
        let mut b = path.clone();
        b.regions
            .extend_from_slice(&a.regions[path.regions.len()..]);
        b.assume_fork(no);
        self.through_arm(&mut b, resume, meeting, depth, attempt)?;

        if matches!(meeting, Meeting::Local(_)) {
            // A temporary local may be written in just one arm of a
            // conditional in the current frame. Never give its value to the other
            // arm. Loads and argument-table reads reject the marker and
            // only a subsequent store can replace it. Preserve the full
            // frame comparison, including protected result tables.
            if self.selectors
                && a.frames.len() == b.frames.len()
                && (self.machine.join_effects || a.frames.len() == 1)
            {
                let left = &mut a.frames.last_mut()?.words;
                let right = &mut b.frames.last_mut()?.words;
                for offset in left.keys() {
                    right.entry(*offset).or_insert(Word::MaybeUnset);
                }
                for offset in right.keys() {
                    left.entry(*offset).or_insert(Word::MaybeUnset);
                }
            }
            self.join_frame(yes, no, &mut a, &mut b)?;
        } else {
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
                *x = match self.join_flags(no, x, y) {
                    Some(word) => word,
                    None => self.select_scalar(yes, x, y)?,
                };
                *y = x.clone();
            }
        }
        if a.frames != b.frames
            || !a.state.path.starts_with(&path.state.path)
            || !b.state.path.starts_with(&path.state.path)
            || !a.state.commit.starts_with(&path.state.commit)
            || !b.state.commit.starts_with(&path.state.commit)
            || a.state.handles != b.state.handles
            || (!self.machine.join_effects
                && (a.state.commit != path.state.commit
                    || b.state.commit != path.state.commit
                    || a.state.durable.ledger != path.state.durable.ledger
                    || b.state.durable.ledger != path.state.durable.ledger))
            || a.present != b.present
            || a.pending_query != b.pending_query
            || !b.regions[path.regions.len()..].starts_with(&a.regions[path.regions.len()..])
        {
            return None;
        }
        let flip = matches!(meeting, Meeting::Local(_))
            || matches!(self.machine.arena.formula(yes), FormulaNode::Not(_));
        if self.machine.private_lists {
            self.merge_shape(&path.regions, &a, &mut b, if flip { no } else { yes }, flip)?;
        } else if !b.regions.starts_with(&path.regions) {
            return None;
        }
        let (guard, on, off) = if flip { (no, &b, &a) } else { (yes, &a, &b) };
        let marks = (path.state.path.len(), path.state.commit.len());
        b.state =
            State::merge(&mut self.machine.arena, guard, marks, &on.state, &off.state).ok()?;
        self.join_registers(yes, no, a.registers, &mut b.registers);
        b.forks.truncate(path.forks.len());
        Some(b)
    }

    fn through_arm(
        &mut self,
        arm: &mut Path,
        resume: usize,
        meeting: Meeting,
        depth: usize,
        attempt: &mut Attempt<'_>,
    ) -> Option<()> {
        let height = arm.frames.len();
        let first = arm.at;
        let mut advanced = false;
        let end = (self.selectors && matches!(meeting, Meeting::Local(_))).then_some(resume);
        while arm.frames.len() >= height {
            // Retain the exit decision of a loop in the standalone
            // helper. Abandon only the speculative join on a back edge.
            if self.private_frame.is_some() && height == 2 && arm.frames.len() == height {
                if advanced && arm.at <= first {
                    return None;
                }
                advanced |= arm.at != first;
            }
            if matches!(meeting, Meeting::Local(_))
                && arm.frames.len() == height
                && arm.at == resume
            {
                return Some(());
            }
            attempt.remaining = attempt.remaining.checked_sub(1)?;
            *attempt.steps += 1;
            if *attempt.steps > MAX_STEPS {
                return None;
            }
            let at = arm.at;
            let op = *self.image.code.get(at)?;
            if let Op::Syscall(number) = op
                && !is_numeric(number)
                && !(self.machine.join_effects
                    && self.machine.repeated_calls
                    && number == syscalls::SYSCALL_CALL_CONTRACT)
                && !(self.machine.join_effects
                    && matches!(
                        number,
                        syscalls::SYSCALL_TLV_EQ
                            | syscalls::SYSCALL_TRANSFER_ASSET_SCOPED
                            | syscalls::SYSCALL_GET_AUTHORITY
                            | syscalls::SYSCALL_SYSVAR_AUTHORITY
                    ))
                && !(self.machine.join_deletes
                    && matches!(
                        number,
                        syscalls::SYSCALL_SYSVAR_BLOCK_HEIGHT
                            | syscalls::SYSCALL_INT_FROM_I64
                            | syscalls::SYSCALL_INT_FROM_U64
                            | syscalls::SYSCALL_STATE_DEL
                    ))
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
                    let leaves = self.short_leave(at);
                    if (self.machine.guarded_returns
                        || self.machine.join_breaks
                        || self.machine.join_effects)
                        && let Op::Branch { op, lhs, rhs, .. } = op
                        && (self.error_stub(at + 1) || leaves.is_some())
                    {
                        arm.get(lhs).ok()?;
                        arm.get(rhs).ok()?;
                        let no = self.machine.arena.not(formula);
                        let (stay, other) = if super::branch_taken(op, true) {
                            (formula, no)
                        } else {
                            (no, formula)
                        };
                        let (stay, other) = if leaves == Some(true) {
                            (other, stay)
                        } else {
                            (stay, other)
                        };
                        let mut alternate = arm.clone();
                        alternate.assume_fork(other);
                        attempt.alternates.push(alternate);
                        arm.assume_fork(stay);
                        continue;
                    }
                    if matches!(op, Op::Syscall(syscalls::SYSCALL_STATE_GET))
                        && arm.get(10).is_ok()
                        && let Some(joined) = self.join_read_to(
                            arm,
                            formula,
                            attempt.steps,
                            if arm.frames.len() == height {
                                end
                            } else {
                                None
                            },
                        )
                    {
                        *arm = joined;
                    } else if let Some(joined) = self.join_store_to(
                        arm,
                        formula,
                        attempt.steps,
                        end.filter(|_| arm.frames.len() == height),
                    ) {
                        *arm = joined;
                    } else if self.segments()
                        && matches!(op, Op::Syscall(syscalls::SYSCALL_STATE_GET))
                        && arm.get(10).is_ok()
                        && (1..=if self.machine.join_deletes { 32 } else { 8 })
                            .any(|n| self.error_stub(at + n))
                    {
                        // Preserve the conditional deletion in later reads.
                        // Re-split on the original membership immediately
                        // after both arms reach the option tag. If they do
                        // not meet, split at STATE_GET itself as usual.
                        // Either continuation can still return or fail.
                        if let Some(tag) = self.delete_meeting(at)
                            && let Some(joined) =
                                self.join_read_to(arm, formula, attempt.steps, Some(tag))
                        {
                            *arm = joined;
                        }
                        let mut other = arm.clone();
                        other.assume_fork(self.machine.arena.not(formula));
                        attempt.alternates.push(other);
                        arm.assume_fork(formula);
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
        (matches!(meeting, Meeting::Caller) && arm.at == resume && arm.frames.len() + 1 == height)
            .then_some(())
    }
}
