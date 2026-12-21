//! Symbolic execution of one public entry of an admitted artifact.
//!
//! Every path of the entry is followed to its end: a return, an application rejection or a trap. A
//! conditional fault is recorded as a check, exactly like in the source executor. An instruction,
//! access or host call outside the model stops the whole function; a path is never dropped.

mod blocks;
mod loops;
mod private;
mod rows;
mod shape;
use crate::verify::exec::upper_len;
mod returns;
#[cfg(test)]
mod selector_tests;
mod stores;

use super::{
    super::{
        exec::{Check, Failure, Machine, decided},
        state::State,
        value::{Modelled, Unsupported, Value},
    },
    image::{Image, Op, Rrr, arithmetic, control},
    layout::Layout,
    word::{Access, Frame, Handle, REGISTERS, Region, Space, Table, WORD, Word},
};
use ivm_abi::{pointer_abi::PointerType, syscalls};
use kotodama_verify::term::{FormulaId, FormulaNode, Poly};
use std::collections::{BTreeMap, HashMap};

/// Unfinished paths and non-rejecting endpoints of one function.
const MAX_PATHS: usize = 1_024;
/// Include short paths ending in a named contract error in the total
/// budget. Every rejection still has a comparison obligation.
const MAX_TOTAL_PATHS: usize = 4_096;
/// Instructions executed for one function over all paths.
const MAX_STEPS: usize = 2_000_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Joining {
    Separate,
    Reads,
    Blocks,
    Stores,
    Returns,
}

impl Joining {
    fn retry(self, steps: usize) -> Option<Self> {
        match self {
            Self::Separate => Some(Self::Reads),
            Self::Reads => Some(Self::Blocks),
            // Reserve the remaining instructions for the most complete
            // pass once the first three attempts used half the budget.
            Self::Blocks if steps >= MAX_STEPS / 2 => Some(Self::Returns),
            Self::Blocks => Some(Self::Stores),
            Self::Stores => Some(Self::Returns),
            Self::Returns => None,
        }
    }
}

fn branch_taken(op: u8, holds: bool) -> bool {
    matches!(op, control::BEQ | control::BLT | control::BLTU) == holds
}

/// Locate the two starts of a forward conditional. A direct C10
/// branch falls through to the adjacent word. A longer branch can
/// instead skip one unlinked jump. This only supplies scheduling hints.
/// Neither successor is assumed taken or removed from the trace.
fn forward_arms(code: &[Op], at: usize) -> Option<(usize, usize)> {
    let Op::Branch {
        target: Some(target),
        ..
    } = *code.get(at)?
    else {
        return None;
    };
    let (left, right) = match code.get(at + 1)? {
        Op::Jump {
            link: 0,
            target: Some(other),
        } if target == at + 2 => (target, *other),
        _ => (at + 1, target),
    };
    (left < right && right < code.len()).then_some((left, right))
}

/// A short-circuit row guard materializes the flag in two instructions.
/// Count from the arm, since a direct branch has no intervening jump.
/// Both arms must still execute to this point with compatible frames.
fn row_guard_meeting(code: &[Op], at: usize, end: usize) -> bool {
    forward_arms(code, at).is_some_and(|(left, _)| end == left + 2)
        && matches!(code.get(end), Some(Op::Branch { .. }))
}

/// A literal selector can steer an entire loop. Keeping its two paths
/// avoids rediscovering the same choice through arithmetic in each helper.
/// This is only a scheduling hint. Execute every instruction on both paths.
fn literal_selector(code: &[Op], at: usize) -> bool {
    let Some((left, right)) = forward_arms(code, at) else {
        return false;
    };
    matches!(
        (&code[left], &code[right..]),
        (Op::LiteralPointer { rd, .. },
         [Op::LiteralPointer { rd: other, .. },
          Op::Jump { link: 0, target: Some(end) }, ..])
            if rd == other && *end == left + 1
    )
}

/// A short-circuit branch whose literal arm supplies the next test.
/// Recognizing a pattern only chooses between two exhaustive schedules.
fn boolean_selector(code: &[Op], at: usize) -> bool {
    let Some((left, right)) = forward_arms(code, at) else {
        return false;
    };
    let [
        Op::Immediate {
            rd,
            rs1: 0,
            imm: literal @ (0 | 1),
            ..
        },
        Op::Immediate {
            rd: out,
            rs1,
            imm: 0,
            ..
        },
        Op::Branch { lhs, rhs: 0, .. },
        ..,
    ] = &code[left..]
    else {
        return false;
    };
    let test = left + 2;
    if rd != rs1 || lhs != out || right <= test {
        return false;
    }
    let rest = &code[right..];
    let Some(length) = rest
        .iter()
        .take(24)
        .position(|op| matches!(op,Op::Jump{link:0,target:Some(end)} if *end == test))
    else {
        return false;
    };
    // Keep an equality against a literal, or the head of an OR
    // containing a call or another short-circuit decision.
    matches!(
        code.get(at.saturating_sub(2)..at),
        Some([
            Op::LiteralPointer { .. },
            Op::Syscall(syscalls::SYSCALL_INT_EQ)
        ])
    ) || (*literal == 1
        && (rest[..length]
            .iter()
            .any(|op| matches!(op, Op::Jump { link: 1, .. }))
            || matches!(
                forward_arms(code, test).and_then(|(next, _)| code.get(next..next + 3)),
                Some([
                    Op::Immediate {
                        rs1: 0,
                        imm: 0 | 1,
                        ..
                    },
                    Op::Immediate { imm: 0, .. },
                    Op::Branch { .. }
                ])
            )))
}

fn path_limit(paths: usize, rejects: usize, join_reads: bool) -> Option<usize> {
    if !join_reads || paths - rejects > MAX_PATHS {
        (paths > MAX_PATHS).then_some(MAX_PATHS)
    } else {
        (paths > MAX_TOTAL_PATHS).then_some(MAX_TOTAL_PATHS)
    }
}

/// Why an instruction did not complete.
pub(super) enum Stop {
    /// The model does not cover it.
    Unsupported(String),
    /// The machine traps here on every continuation of this path.
    Trap(String),
    /// The path must be split on this formula first; the instruction has had no effect.
    Fork(FormulaId),
    /// The kernel proved that no input reaches this path: these of its facts are contradictory.
    Unreachable {
        reason: String,
        facts: Vec<FormulaId>,
    },
}

impl From<Unsupported> for Stop {
    fn from(reason: Unsupported) -> Self {
        Self::Unsupported(reason.0)
    }
}

pub(super) type Stepped<T> = Result<T, Stop>;

pub(super) fn unsupported<T>(reason: impl Into<String>) -> Stepped<T> {
    Err(Stop::Unsupported(reason.into()))
}

pub(super) fn trap<T>(reason: impl Into<String>) -> Stepped<T> {
    Err(Stop::Trap(reason.into()))
}

/// How one path ends.
#[derive(Clone, Debug)]
pub(super) enum End {
    /// The root invocation returned this value.
    Return {
        state: Box<State>,
        present: BTreeMap<String, bool>,
        value: Value,
    },
    /// The contract rejected with a nominal error.
    Reject {
        path: Vec<FormulaId>,
        identity: String,
        code: Poly,
        at: usize,
    },
    /// The machine trapped.
    Trap {
        path: Vec<FormulaId>,
        reason: String,
        at: usize,
    },
    /// No input reaches this path: its facts are contradictory. The comparison proves it again.
    Unreachable {
        path: Vec<FormulaId>,
        reason: String,
        at: usize,
    },
}

/// One execution state.
#[derive(Clone, Debug)]
pub(super) struct Path {
    pub(super) state: State,
    /// Declared scalars that exist.
    pub(super) present: BTreeMap<String, bool>,
    registers: Vec<Word>,
    pub(super) regions: Vec<Region>,
    pub(super) frames: Vec<Frame>,
    pub(super) at: usize,
    /// A read whose option layout is awaiting a branch decision. This is a
    /// symbolic value, never a shared machine allocation or a second read.
    pub(super) pending_query: Option<Box<Value>>,
    /// Maximum fork prefix used only to specialize source replays.
    replay_at: usize,
    /// Decisions this path has taken.
    forks: Vec<FormulaId>,
}

impl Path {
    fn assume_fork(&mut self, fact: FormulaId) {
        self.state.path.push(fact);
        self.forks.push(fact);
    }

    /// A value used by a typed operation, as opposed to a local word copy.
    pub(super) fn observed<'w>(&self, word: &'w Word) -> Stepped<&'w Word> {
        let word = word.resolve(&self.forks).map_err(Stop::Fork)?;
        if matches!(word, Word::OpaqueRegister(_)) {
            return unsupported("a private register is observed outside its proven ABI");
        }
        Ok(word)
    }

    pub(super) fn get(&self, register: usize) -> Stepped<&Word> {
        self.observed(&self.registers[register])
    }

    pub(super) fn set(&mut self, register: usize, word: Word) {
        // Register zero is wired to zero.
        if register != 0 {
            self.registers[register] = word;
        }
    }

    pub(super) fn allocate(&mut self, access: Access, bytes: i64) -> usize {
        self.regions.push(Region::new(access, bytes));
        self.regions.len() - 1
    }
}

/// What an instruction did.
enum Flow {
    Next,
    Jump(usize),
    End(Box<End>),
}

/// Something a path meets, with the decisions that lead there.
pub(super) struct Reached<T> {
    pub(super) forks: Vec<FormulaId>,
    pub(super) what: T,
}

/// Result of executing one entry.
pub(super) struct Run {
    /// Each derived branch is checked as a separate single-premise implication.
    pub(super) reductions: BTreeMap<(FormulaId, FormulaId), usize>,
    pub(super) ends: Vec<Reached<End>>,
    pub(super) checks: Vec<Reached<Check>>,
}

/// Byte offsets from the caller's stack pointer at a private call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::verify) struct PrivateFrame {
    pub(in crate::verify) arg_offset: i64,
    pub(in crate::verify) result_offset: i64,
    pub(in crate::verify) caller_bytes: i64,
}

/// Executor of one entry.
pub(super) struct Executor<'m, 'p> {
    pub(super) machine: &'m mut Machine<'p>,
    pub(super) image: &'m Image,
    /// Final retry for short-circuit selectors and converging read arms.
    selectors: bool,
    /// Layouts of the arguments and the result of every callable, as far as they are modelled.
    callables: Vec<Modelled<(Vec<Layout>, Layout)>>,
    by_entry: HashMap<usize, usize>,
    reductions: BTreeMap<(FormulaId, FormulaId), usize>,
    /// Identifier literals of the source: pointer type, canonical payload, value.
    pub(super) identifiers: Vec<(PointerType, Vec<u8>, Poly)>,
    /// Present only in a standalone proof of a private callable.
    private_frame: Option<PrivateFrame>,
}

/// Conversion of a table length.
fn signed(value: usize) -> Stepped<i64> {
    i64::try_from(value).map_err(|_| Stop::Unsupported("a table is too large".to_owned()))
}

impl<'m, 'p> Executor<'m, 'p> {
    pub(super) fn new(machine: &'m mut Machine<'p>, image: &'m Image) -> Self {
        let mut callables = Vec::new();
        let mut by_entry = HashMap::new();
        for (position, callable) in image.interface.callables.iter().enumerate() {
            let layouts = Layout::of_call(&callable.arguments.nodes).and_then(|arguments| {
                let mut results = Layout::of_call(&callable.results.nodes)?;
                match (results.pop(), results.is_empty()) {
                    (Some(result), true) => Ok((arguments, result)),
                    _ => Err(Unsupported::new("a callable has no single result")),
                }
            });
            callables.push(layouts);
            if let Some(index) = image.index(callable.entry_pc) {
                by_entry.insert(index, position);
            }
        }
        Self {
            machine,
            image,
            callables,
            by_entry,
            reductions: BTreeMap::new(),
            selectors: false,
            identifiers: Vec::new(),
            private_frame: None,
        }
    }

    /// Once a comparison has split this expression, let later tests
    /// against other constants use the ordinary joins. The monomial
    /// comparison never implies a branch outcome.
    fn separate_boolean(&self, path: &Path, formula: FormulaId) -> bool {
        if !boolean_selector(&self.image.code, path.at) {
            return false;
        }
        let positive = |id| match self.machine.arena.formula(id) {
            FormulaNode::Not(inner) => self.machine.arena.formula(*inner),
            node => node,
        };
        let FormulaNode::Eq(current) = positive(formula) else {
            return true;
        };
        !path.forks.iter().any(|&id| {
            matches!(positive(id),FormulaNode::Eq(earlier) if current.monomials().eq(earlier.monomials()))
        })
    }

    /// Execute the entry at `pc` from the source's entry state.
    pub(super) fn run(
        mut self,
        pc: u64,
        entry: &State,
        arguments: &[Value],
        present: BTreeMap<String, bool>,
    ) -> Modelled<Run> {
        let start = self
            .image
            .index(pc)
            .ok_or_else(|| Unsupported::new("the entry is outside the instruction stream"))?;
        // The host materializes every argument into allocations of its own.
        let arguments = arguments
            .iter()
            .map(|value| Machine::contents(entry, value))
            .collect::<Modelled<Vec<_>>>()?;
        let arguments = arguments.as_slice();
        let mut state = entry.clone();
        state.locals.clear();
        state.handles.clear();
        let path = Path {
            state,
            present,
            registers: {
                let mut registers = vec![Word::Unspecified; REGISTERS];
                registers[0] = Word::Const(0);
                registers
            },
            regions: Vec::new(),
            frames: Vec::new(),
            at: start,
            pending_query: None,
            replay_at: usize::MAX,
            forks: Vec::new(),
        };
        let mut checks = Vec::new();
        let initial = path;
        // Replay must use the same private return policy as the entry run.
        let mut joining = if self.machine.source_retry {
            Joining::Returns
        } else {
            Joining::Separate
        };
        #[cfg(test)]
        if self.machine.guarded_returns {
            joining = Joining::Returns;
            self.machine.join_exits = true;
            self.selectors |= self.machine.join_deletes;
        }
        self.selectors |= self.machine.join_effects;
        let mut waiting = vec![(initial.clone(), true)];
        let mut ends = Vec::new();
        let mut rejects = 0;
        let mut steps = 0_usize;
        let mut meetings = self.row_meetings();
        let mut held = Vec::new();
        loop {
            if waiting.is_empty() && !held.is_empty() {
                self.gather_rows(std::mem::take(&mut held), &mut waiting);
                meetings.clear();
            }
            let Some((mut path, root)) = waiting.pop() else {
                break;
            };
            let join_reads = joining != Joining::Separate;
            if let Some(limit) = path_limit(
                waiting.len() + ends.len() + held.len() + 1,
                rejects,
                join_reads,
            ) {
                // Separate paths specialize source arithmetic to the exact
                // operand types and decisions at a fault. Keep that precision
                // unless enumeration itself is incomplete. Only then restart
                // the entire entry, adding read joins, short arithmetic,
                // conditional stores and finally private returns. All attempts share one instruction
                // budget. Never retry after comparison has begun.
                // A source retry already starts with private returns.
                // If that still overflows, try meeting inside a frame as
                // well. Reuse neither completed paths nor partial checks.
                let segments = joining == Joining::Returns
                    && self.machine.source_retry
                    && !self.machine.guarded_returns
                    && !self.machine.join_effects;
                // Short-circuit tests can hide a selector used throughout
                // a loop. Try separating it at the original test and
                // meeting the nested reads before their common suffix.
                let selectors = joining == Joining::Returns
                    && self.machine.source_retry
                    && self.machine.guarded_returns
                    && !self.selectors
                    && !self.machine.join_breaks;
                if let Some(next) = joining
                    .retry(steps)
                    .or((segments || selectors).then_some(Joining::Returns))
                {
                    // If even the store pass overflowed and at most half
                    // the budget remains, combine the final private calls
                    // with conditional deletions in this single retry.
                    self.machine.join_deletes = joining == Joining::Stores
                        && next == Joining::Returns
                        && steps >= MAX_STEPS / 2;
                    self.selectors = selectors || self.machine.join_deletes;
                    self.machine.guarded_returns = self.selectors
                        || segments
                        || (joining == Joining::Blocks && next == Joining::Returns);
                    joining = next;
                    self.machine.join_exits = joining == Joining::Returns;
                    waiting.clear();
                    held.clear();
                    meetings = self.row_meetings();
                    checks.clear();
                    ends.clear();
                    rejects = 0;
                    waiting.push((initial.clone(), true));
                    continue;
                }
                return Err(Unsupported::new(format!(
                    "the bytecode has more than {limit} paths"
                )));
            }
            if root {
                match self.enter_root(&mut path, arguments) {
                    Ok(()) => {}
                    Err(Stop::Fork(formula)) => {
                        self.split(&path, formula, &mut |path| waiting.push((path, true)));
                        continue;
                    }
                    Err(Stop::Unsupported(reason)) => return Err(Unsupported::new(reason)),
                    Err(Stop::Trap(reason)) => {
                        ends.push(Reached {
                            forks: path.forks[..path.replay_at.min(path.forks.len())].to_vec(),
                            what: End::Trap {
                                path: path.state.path,
                                reason,
                                at: start,
                            },
                        });
                        continue;
                    }
                    Err(Stop::Unreachable { reason, facts }) => {
                        ends.push(Reached {
                            forks: path.forks[..path.replay_at.min(path.forks.len())].to_vec(),
                            what: End::Unreachable {
                                path: facts,
                                reason,
                                at: start,
                            },
                        });
                        continue;
                    }
                }
            }
            loop {
                if meetings.contains_key(&path.at) {
                    meetings.retain(|pc, _| *pc == path.at);
                    held.push(path);
                    break;
                }
                steps += 1;
                if steps > MAX_STEPS {
                    return Err(Unsupported::new(format!(
                        "the bytecode executes more than {MAX_STEPS} instructions"
                    )));
                }
                let at = path.at;
                let known = self.machine.checks.len();
                let prior_forks = path.forks.len();
                let flow = match self.image.code.get(at).copied() {
                    Some(op) => self.step(&mut path, op),
                    None => trap("execution leaves the instruction stream"),
                };
                for mut check in self.machine.checks.split_off(known) {
                    check.site = Some(format!("instruction {at}"));
                    checks.push(Reached {
                        forks: path.forks[..prior_forks.min(path.replay_at)].to_vec(),
                        what: check,
                    });
                }
                match flow {
                    Ok(Flow::Next) => path.at = at + 1,
                    Ok(Flow::Jump(target)) => path.at = target,
                    Ok(Flow::End(end)) => {
                        rejects += usize::from(matches!(&*end, End::Reject { .. }));
                        ends.push(Reached {
                            forks: path.forks[..path.replay_at.min(path.forks.len())].to_vec(),
                            what: *end,
                        });
                        break;
                    }
                    Err(Stop::Fork(formula)) => {
                        // Source traversal has a separate outcome for each
                        // length. Preserve the same distinction through the
                        // final iterations instead of merging stores under
                        // different keys into one conditional map.
                        if self.machine.track_rows
                            && let Some(Op::Branch { lhs, rhs, .. }) = self.image.code.get(at)
                            && let (Ok(Word::Const(_)), Ok(Word::Number(n))) =
                                (path.get(*lhs), path.get(*rhs))
                            && upper_len(&self.machine.arena, n).is_some_and(|k| k <= 64)
                        {
                            self.split(&path, formula, &mut |path| waiting.push((path, false)));
                            break;
                        }
                        if self.machine.join_breaks
                            && let Some(joined) = self.join_breaks(
                                &path,
                                formula,
                                &mut steps,
                                &mut waiting,
                                &mut checks,
                            )
                        {
                            path = joined;
                            continue;
                        }
                        if self.machine.source_retry
                            && !self.machine.join_effects
                            && (literal_selector(&self.image.code, at)
                                || self.selectors && self.separate_boolean(&path, formula))
                        {
                            self.split(&path, formula, &mut |path| waiting.push((path, false)));
                            break;
                        }
                        if join_reads
                            && matches!(
                                self.image.code.get(at),
                                Some(Op::Syscall(syscalls::SYSCALL_STATE_GET))
                            )
                            && path.get(10).is_ok()
                            && let Some(joined) = self.join_read(&path, formula, &mut steps)
                        {
                            path = joined;
                            continue;
                        }
                        if matches!(joining, Joining::Stores | Joining::Returns)
                            && let Some(joined) = self.join_store(&path, formula, &mut steps)
                        {
                            path = joined;
                            continue;
                        }
                        if matches!(
                            joining,
                            Joining::Blocks | Joining::Stores | Joining::Returns
                        ) && let Some(joined) =
                            self.join_block(&path, formula, &mut steps, &mut waiting, &mut checks)
                        {
                            path = joined;
                            continue;
                        }
                        if joining == Joining::Returns
                            && let Some(joined) = self.join_return(
                                &path,
                                formula,
                                &mut steps,
                                &mut checks,
                                &mut waiting,
                            )
                        {
                            path = joined;
                            continue;
                        }
                        self.split(&path, formula, &mut |path| waiting.push((path, false)));
                        break;
                    }
                    Err(Stop::Trap(reason)) => {
                        ends.push(Reached {
                            forks: path.forks[..path.replay_at.min(path.forks.len())].to_vec(),
                            what: End::Trap {
                                path: path.state.path,
                                reason,
                                at,
                            },
                        });
                        break;
                    }
                    Err(Stop::Unreachable { reason, facts }) => {
                        ends.push(Reached {
                            forks: path.forks[..path.replay_at.min(path.forks.len())].to_vec(),
                            what: End::Unreachable {
                                path: facts,
                                reason,
                                at,
                            },
                        });
                        break;
                    }
                    Err(Stop::Unsupported(reason)) => {
                        return Err(Unsupported::new(format!("instruction {at}: {reason}")));
                    }
                }
            }
        }
        Ok(Run {
            ends,
            checks,
            reductions: self.reductions,
        })
    }

    fn split(&mut self, path: &Path, formula: FormulaId, push: &mut dyn FnMut(Path)) {
        let negated = self.machine.arena.not(formula);
        for fact in [negated, formula] {
            let mut next = path.clone();
            next.assume_fork(fact);
            // Keep leading dispatch choices at calls. A speculative fork
            // already resolved by a join is not a split. Later decisions
            // must not specialize terms inside earlier guarded writes.
            // Every VM check and result retains its full path.
            if self.machine.track_rows
                && !matches!(self.image.code.get(path.at), Some(Op::Jump { link: 1, .. }))
            {
                next.replay_at = next.replay_at.min(path.forks.len());
            }
            push(next);
        }
    }

    /// Execute a short read on *both* sides of map membership. Only follow
    /// local instructions, decoding, allocation and map deletion, up to
    /// any other effect or call. A trap, another split or a long arm leaves the normal path
    /// explorer in charge. Count speculative instructions against its budget.
    fn read_arm(
        &mut self,
        path: &mut Path,
        fact: FormulaId,
        steps: &mut usize,
        end: Option<usize>,
    ) -> Option<()> {
        path.state.path.push(fact);
        for distance in 0..96 {
            // Do not speculate past the enclosing local join. Both arms
            // must still agree at exactly the same program counter.
            if end == Some(path.at) {
                return (path.state.path.pop() == Some(fact)).then_some(());
            }
            let op = *self.image.code.get(path.at)?;
            match op {
                // A private getter may converge at the instruction that
                // copies the selected result into its caller's table.
                // Join *before* it. The real store still checks the address
                // and forces any unresolved word choice on the normal path.
                Op::Store { base, offset, .. } => {
                    let (space, address) =
                        effective_address(path.get(base).ok()?, offset, &path.frames).ok()?;
                    if path.frames.last()?.results.index(space, address).is_some() {
                        return (path.state.path.pop() == Some(fact)).then_some(());
                    }
                }
                Op::Syscall(syscalls::SYSCALL_STATE_GET) if distance == 0 => {}
                Op::Syscall(
                    syscalls::SYSCALL_STATE_VALUE_DECODE
                    | syscalls::SYSCALL_STATE_DEL
                    | syscalls::SYSCALL_ALLOC
                    | syscalls::SYSCALL_INPUT_PUBLISH_TLV,
                )
                | Op::Register(_)
                | Op::Immediate { .. }
                | Op::Load { .. }
                | Op::LiteralPointer { .. }
                | Op::LiteralWord { .. }
                | Op::Branch { .. }
                | Op::Jump { link: 0, .. } => {}
                _ => {
                    return (path.state.path.pop() == Some(fact)).then_some(());
                }
            }
            *steps += 1;
            if *steps > MAX_STEPS {
                return None;
            }
            let before = self.machine.checks.len();
            let flow = self.step(path, op);
            if self.machine.checks.len() != before {
                self.machine.checks.truncate(before);
                return None;
            }
            path.at = match flow.ok()? {
                Flow::Next => path.at + 1,
                Flow::Jump(target) => target,
                Flow::End(_) => return None,
            };
        }
        None
    }

    /// At a common instruction, select scalar results with the membership
    /// formula. Keep incompatible scratch registers as delayed decisions,
    /// never as one arm's value. The arms allocate disjoint regions. Existing
    /// memory outside the current spill slots, frame metadata, facts and
    /// non-map state must agree at the join.
    fn join_read(&mut self, path: &Path, yes: FormulaId, steps: &mut usize) -> Option<Path> {
        self.join_read_to(path, yes, steps, None).or_else(|| {
            // A membership lookup can rejoin at the branch consuming
            // the Boolean tag, before attempting to materialize a payload.
            if !self.machine.private_lists {
                return None;
            }
            let at = path.at;
            let branch = (at + 1..at + 10)
                .find(|pc| matches!(self.image.code.get(*pc), Some(Op::Branch { .. })))?;
            if !matches!(
                self.image.code.get(branch - 1),
                Some(Op::Immediate {
                    op: arithmetic::XORI,
                    imm: 1,
                    ..
                })
            ) {
                return None;
            }
            self.join_read_to(path, yes, steps, Some(branch))
        })
    }

    fn join_read_to(
        &mut self,
        path: &Path,
        yes: FormulaId,
        steps: &mut usize,
        end: Option<usize>,
    ) -> Option<Path> {
        let no = self.machine.arena.not(yes);
        let mut a = path.clone();
        self.read_arm(&mut a, yes, steps, end)?;
        let mut b = path.clone();
        b.regions
            .extend_from_slice(&a.regions[path.regions.len()..]);
        self.read_arm(&mut b, no, steps, end)?;
        if a.at != b.at
            || a.state.path != path.state.path
            || b.state.path != path.state.path
            || a.state.commit != path.state.commit
            || b.state.commit != path.state.commit
            || a.present != b.present
            || a.pending_query != b.pending_query
            || a.regions != b.regions[..a.regions.len()]
        {
            return None;
        }
        // Register pressure can put the result in a local stack slot,
        // written by different instructions on the two paths. Select only
        // compatible envelopes. When joining effects, retain other choices
        // until read, exactly as for registers. The
        // final equality also checks for extra slots, caller memory, and
        // writes to protected result tables.
        let left = &mut a.frames.last_mut()?.words;
        let right = &mut b.frames.last_mut()?.words;
        for (offset, x) in left {
            let y = right.get_mut(offset)?;
            if x != y {
                *x = if self.machine.join_effects {
                    self.join_word(yes, no, x.clone(), y)
                } else {
                    self.select_scalar(yes, x, y)?
                };
                *y = x.clone();
            }
        }
        if a.frames != b.frames {
            return None;
        }
        if a.state != b.state {
            // A remove decodes the old value and deletes on its present
            // arm. Select what was actually deleted on each arm, using
            // the checked syscall's key. Do not assume it was the key we
            // read. Keep the position as well as the presence and leaves.
            let left = std::mem::take(&mut a.state.durable.maps);
            let mut right = std::mem::take(&mut b.state.durable.maps);
            if a.state != b.state || left.len() != right.len() {
                return None;
            }
            for (name, map) in left {
                let other = right.get_mut(&name)?;
                if map != *other {
                    *other =
                        super::super::state::SymMap::ite(&mut self.machine.arena, yes, &map, other);
                }
            }
            b.state.durable.maps = right;
        }
        self.join_registers(yes, no, a.registers, &mut b.registers);
        Some(b)
    }

    fn join_registers(
        &mut self,
        yes: FormulaId,
        no: FormulaId,
        left: Vec<Word>,
        right: &mut [Word],
    ) {
        for (left, right) in left.into_iter().zip(right) {
            if left == *right {
                continue;
            }
            *right = self.join_word(yes, no, left, right);
        }
    }

    fn join_word(&mut self, yes: FormulaId, no: FormulaId, left: Word, right: &Word) -> Word {
        if matches!(left, Word::MaybeUnset) || matches!(right, Word::MaybeUnset) {
            return Word::MaybeUnset;
        }
        if let Some(word) = self.join_flags(no, &left, right) {
            return word;
        }
        self.select_scalar(yes, &left, right)
            .unwrap_or_else(|| Word::Choice {
                yes,
                no,
                arms: std::rc::Rc::new((left, right.clone())),
            })
    }

    // ----- formulas -----------------------------------------------------------------------------

    /// Truth of a formula on this path, if the path decides it.
    pub(super) fn decided(&self, path: &Path, formula: FormulaId) -> Option<bool> {
        // Even on an inconsistent prefix, concrete comparisons used to
        // decode an option must follow the actual tag.
        match self.machine.arena.formula(formula) {
            FormulaNode::True => Some(true),
            FormulaNode::False => Some(false),
            // The chosen arm can be an entire short-circuit guard, which
            // atom evaluation alone cannot recover.
            FormulaNode::Not(inner) if path.state.path.contains(inner) => Some(false),
            _ => decided(&self.machine.arena, &path.state.path, formula),
        }
    }

    /// Keep a derived branch decision in the source replay as well. The
    /// comparison separately proves every decision, including any made on
    /// speculative arms later discarded, using only the recorded premise.
    fn branch_value(&mut self, path: &mut Path, condition: FormulaId) -> Stepped<bool> {
        if let Some(holds) = self.decided(path, condition) {
            return Ok(holds);
        }
        if !self.machine.guarded_returns {
            return Err(Stop::Fork(condition));
        }
        // Small private selectors often return an arithmetic conditional
        // also computed earlier in the caller. Prefer a joined result in
        // the first 32 instructions to keep both expressions identical.
        if let Some(frame) = path.frames.last()
            && frame.return_to.is_some()
            && !matches!(
                self.callables.get(frame.callable),
                Some(Ok((_, Layout::Unit { .. })))
            )
            && self
                .image
                .interface
                .callables
                .get(frame.callable)
                .and_then(|f| self.image.index(f.entry_pc))
                .is_some_and(|pc| path.at.saturating_sub(pc) < 32)
        {
            return Err(Stop::Fork(condition));
        }
        let Some((fact, holds)) = self.implied_bound(path, condition) else {
            return Err(Stop::Fork(condition));
        };
        let conclusion = if holds {
            condition
        } else {
            self.machine.arena.not(condition)
        };
        self.reductions.insert((fact, conclusion), path.at);
        path.assume_fork(conclusion);
        Ok(holds)
    }

    /// Candidate reductions for repeated comparisons of the same polynomial
    /// with a constant, including the case where the sides were exchanged.
    fn implied_bound(&self, path: &Path, condition: FormulaId) -> Option<(FormulaId, bool)> {
        let atom = |f| match self.machine.arena.formula(f) {
            FormulaNode::Not(inner) => (*inner, false),
            _ => (f, true),
        };
        let (query, positive) = atom(condition);
        let FormulaNode::Le(q) = self.machine.arena.formula(query) else {
            return None;
        };
        let negative = q.neg();
        for &fact in path.state.path.iter().rev() {
            let (prior, holds) = atom(fact);
            let FormulaNode::Le(p) = self.machine.arena.formula(prior) else {
                continue;
            };
            if p.monomials().eq(q.monomials())
                && let Some(delta) = q.sub(p).as_constant()
            {
                if holds && !delta.is_positive() {
                    return Some((fact, positive));
                }
                if !holds && !delta.is_negative() {
                    return Some((fact, !positive));
                }
            } else if p.monomials().eq(negative.monomials())
                && let Some(delta) = q.add(p).as_constant()
            {
                if holds && delta.is_positive() {
                    return Some((fact, !positive));
                }
                if !holds && !delta.is_positive() {
                    return Some((fact, positive));
                }
            }
        }
        None
    }

    /// Truth of a formula; splits the path when it does not decide it.
    pub(super) fn decide(&self, path: &Path, formula: FormulaId) -> Stepped<bool> {
        self.decided(path, formula).ok_or(Stop::Fork(formula))
    }

    /// A word that holds a truth value.
    pub(super) fn truth(&mut self, formula: FormulaId) -> Word {
        if formula == self.machine.arena.truth() {
            Word::Const(1)
        } else if formula == self.machine.arena.falsity() {
            Word::Const(0)
        } else {
            Word::Bool(formula)
        }
    }

    /// The number a word holds, when it is an unsigned number.
    fn number(&mut self, word: &Word) -> Option<Poly> {
        match word {
            Word::Const(value) => i64::try_from(*value).ok().map(Poly::int),
            Word::Bool(formula) => {
                Some(self.machine.arena.ite(*formula, Poly::int(1), Poly::zero()))
            }
            Word::Number(poly) => Some(poly.clone()),
            _ => None,
        }
    }

    /// Whether two words are equal.
    fn same(&mut self, a: &Word, b: &Word) -> Stepped<FormulaId> {
        Ok(match (a, b) {
            (Word::Const(a), Word::Const(b)) => self.machine.arena.boolean(a == b),
            (Word::Bool(f), Word::Const(c)) | (Word::Const(c), Word::Bool(f)) => match c {
                0 => self.machine.arena.not(*f),
                1 => *f,
                _ => self.machine.arena.falsity(),
            },
            (Word::Bool(a), Word::Bool(b)) => self.machine.arena.iff(*a, *b),
            (Word::Number(_), Word::Number(_) | Word::Const(_) | Word::Bool(_))
            | (Word::Const(_) | Word::Bool(_), Word::Number(_)) => {
                match (self.number(a), self.number(b)) {
                    (Some(a), Some(b)) => self.machine.arena.eq(&a, &b),
                    // A number below `2^63` is not a larger constant.
                    _ => self.machine.arena.falsity(),
                }
            }
            (pointer, Word::Const(0)) | (Word::Const(0), pointer) if pointer.is_pointer() => {
                self.machine.arena.falsity()
            }
            (Word::Address(a, x), Word::Address(b, y)) if a == b => {
                self.machine.arena.boolean(x == y)
            }
            _ => return unsupported("the addresses of two objects are compared"),
        })
    }

    /// Whether a word is below another.
    fn below(&mut self, a: &Word, b: &Word, signed: bool) -> Stepped<FormulaId> {
        // A nonnegative index at the structural upper bound cannot
        // enter another iteration. Both words fit in a signed register.
        if self.machine.track_rows
            && let (Word::Const(n), Word::Number(len)) = (a, b)
            && *n <= 64
            && upper_len(&self.machine.arena, len).is_some_and(|k| k <= *n as usize)
        {
            return Ok(self.machine.arena.falsity());
        }
        if self.machine.private_lists
            && let (Word::Number(len), Word::Const(n)) = (a, b)
            && *n <= 64
            && upper_len(&self.machine.arena, len).is_some_and(|k| k < *n as usize)
        {
            return Ok(self.machine.arena.truth());
        }

        if let (Word::Const(a), Word::Const(b)) = (a, b) {
            let below = if signed {
                a.cast_signed() < b.cast_signed()
            } else {
                a < b
            };
            return Ok(self.machine.arena.boolean(below));
        }
        // Numbers and truth values are below `2^63`, where both orders agree.
        match (self.number(a), self.number(b)) {
            (Some(a), Some(b)) => Ok(self.machine.arena.lt(&a, &b)),
            _ => unsupported("the order of two addresses is used"),
        }
    }

    // ----- memory -------------------------------------------------------------------------------

    /// Load one word with the checks the machine makes.
    pub(super) fn load(&self, path: &Path, space: Space, offset: i64) -> Stepped<Word> {
        if offset % WORD != 0 {
            return trap("a load is not aligned");
        }
        let Some(frame) = path.frames.last() else {
            return unsupported("memory is read outside a call");
        };
        if space == Space::Stack && (frame.base..frame.top).contains(&offset) {
            return match frame.words.get(&offset) {
                Some(Word::MaybeUnset) => unsupported("reading a possibly unset local"),
                Some(word) => Ok(word.clone()),
                None => trap("an uninitialized stack word is read"),
            };
        }
        if let Some(table) = frame.arguments
            && table.index(space, offset).is_some()
        {
            return self.table_word(path, path.frames.len() - 1, space, offset);
        }
        if path
            .frames
            .iter()
            .any(|frame| reserved(frame, space, offset))
        {
            return trap("a call table or a foreign frame is read");
        }
        match space {
            Space::Stack => trap("memory outside the frame is read"),
            Space::Region(region) => {
                let region = &path.regions[region];
                if !(0..region.bytes).contains(&offset) {
                    return unsupported("a load outside its allocation");
                }
                if region.list.is_some() && offset >= 16 {
                    return unsupported("a sealed list payload is read");
                }
                match region.words.get(&offset) {
                    Some(word) => word.resolve(&path.forks).cloned().map_err(Stop::Fork),
                    None => unsupported("heap memory that was never written is read"),
                }
            }
        }
    }

    /// A word of an argument table that belongs to the callers of frame `below`.
    fn table_word(&self, path: &Path, below: usize, space: Space, offset: i64) -> Stepped<Word> {
        let word = match space {
            Space::Stack => path.frames[..below]
                .iter()
                .rev()
                .find(|frame| (frame.base..frame.top).contains(&offset))
                .and_then(|frame| frame.words.get(&offset)),
            Space::Region(region) => {
                if path.regions[region].list.is_some() {
                    return unsupported("a sealed heap is used as a call table");
                }
                path.regions[region].words.get(&offset)
            }
        };
        match word {
            Some(Word::MaybeUnset) => unsupported("reading a possibly unset argument"),
            Some(word) => word.resolve(&path.forks).cloned().map_err(Stop::Fork),
            None => trap("an uninitialized argument word is read"),
        }
    }

    pub(super) fn store(
        &self,
        path: &mut Path,
        space: Space,
        offset: i64,
        word: Word,
    ) -> Stepped<()> {
        if offset % WORD != 0 {
            return trap("a store is not aligned");
        }
        let Some(frame) = path.frames.last_mut() else {
            return unsupported("memory is written outside a call");
        };
        if space == Space::Stack && (frame.base..frame.top).contains(&offset) {
            frame.words.insert(offset, word);
            return Ok(());
        }
        if let Some(index) = frame.results.index(space, offset) {
            frame.written.insert(index, word);
            return Ok(());
        }
        if path
            .frames
            .iter()
            .any(|frame| reserved(frame, space, offset))
        {
            return trap("a call table or a foreign frame is written");
        }
        match space {
            Space::Stack => trap("memory outside the frame is written"),
            Space::Region(region) => {
                let region = &mut *path.regions[region];
                if region.access != Access::Heap {
                    return unsupported("host memory is written");
                }
                if !(0..region.bytes).contains(&offset) {
                    return unsupported("a store outside its allocation");
                }
                if let Some(shape) = region.list.as_mut() {
                    let Some(Word::Number(len)) = region.words.get(&0) else {
                        return unsupported("a sealed list has no length");
                    };
                    if offset != 0
                        || word != Word::Number(len.add(&Poly::int(1)))
                        || shape.written != shape.fields.len()
                    {
                        return unsupported("a sealed length update without a complete next row");
                    }
                    shape.written = 0;
                }
                region.words.insert(offset, word);
                Ok(())
            }
        }
    }

    // ----- values -------------------------------------------------------------------------------

    /// Decide every sum tag and list length of a value, which must be decided before it is laid
    /// out. Splits the path, without any effect, at the first one it does not decide.
    fn settle(&mut self, path: &Path, layout: &Layout, value: &Value) -> Stepped<()> {
        match (layout, value) {
            (Layout::Product(layouts), Value::Product(fields)) => {
                for (layout, field) in layouts.iter().zip(fields) {
                    self.settle(path, layout, field)?;
                }
            }
            (Layout::Option(some), Value::Option { some: tag, payload }) => {
                if self.decide(path, *tag)? {
                    self.settle(path, some, payload)?;
                }
            }
            (
                Layout::Result(ok, error),
                Value::Result {
                    ok: tag,
                    value,
                    error: failure,
                },
            ) => {
                if self.decide(path, *tag)? {
                    self.settle(path, ok, value)?;
                } else {
                    self.settle(path, error, failure)?;
                }
            }
            (Layout::List { element, capacity }, Value::List { len, items }) => {
                let active = self.length(path, len, *capacity)?;
                for item in items.iter().take(active) {
                    self.settle(path, element, item)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Length of list contents, one path per length up to the capacity.
    pub(super) fn length(&mut self, path: &Path, len: &Poly, capacity: u8) -> Stepped<usize> {
        let active = match len.as_constant() {
            Some(constant) if constant.is_integer() => u64::try_from(constant.numer()).ok(),
            Some(_) => None,
            None => Some(self.enumerated(path, len, u64::from(capacity))?),
        };
        active
            .filter(|active| *active <= u64::from(capacity))
            .and_then(|active| usize::try_from(active).ok())
            .ok_or_else(|| Stop::Unsupported("a list is longer than its capacity".to_owned()))
    }

    /// Lay a value out, allocating its sums and lists.
    pub(super) fn encode(
        &mut self,
        path: &mut Path,
        layout: &Layout,
        value: &Value,
        out: &mut Vec<Word>,
    ) -> Stepped<()> {
        self.settle(path, layout, value)?;
        self.encode_decided(path, layout, value, out)
    }

    /// A successful asset definition query allocates two independent,
    /// fixed-width optional leaves. Their tags need not be decided just
    /// because another field was read. In particular the description
    /// must not multiply the paths of every precision check. Only the
    /// outer tag decides which allocations exist.
    pub(super) fn encode_definition(
        &mut self,
        path: &mut Path,
        layout: &Layout,
        value: &Value,
        out: &mut Vec<Word>,
    ) -> Stepped<()> {
        let (Layout::Option(view), Value::Option { some, payload }) = (layout, value) else {
            return unsupported("an asset definition read is not optional");
        };
        if !self.decide(path, *some)? {
            out.push(self.sum(path, layout, false, None)?);
            return Ok(());
        }
        let (Layout::Product(kinds), Value::Product(fields)) = (view.as_ref(), payload.as_ref())
        else {
            return unsupported("an asset definition read is not a record");
        };
        if kinds.len() != 7 || fields.len() != 7 || layout.payload_capacity() != 7 {
            return unsupported("an asset definition read does not occupy seven words");
        }
        let mut words = vec![Word::Const(1)];
        for (kind, field) in kinds.iter().zip(fields) {
            match (kind, field) {
                (Layout::Pointer(kind), Value::Scalar(value)) => {
                    words.push(Word::scalar(*kind, value.clone()));
                }
                (Layout::Option(inner), Value::Option { some, payload }) => {
                    let (Layout::Pointer(kind), Value::Scalar(value)) =
                        (inner.as_ref(), payload.as_ref())
                    else {
                        return unsupported("an asset definition option is not a pointer");
                    };
                    let pointer = Word::scalar(*kind, value.clone());
                    let (tag, payload) = match self.decided(path, *some) {
                        Some(true) => (Word::Const(1), pointer),
                        Some(false) => (Word::Const(0), Word::Const(0)),
                        None => (
                            self.truth(*some),
                            Word::Choice {
                                yes: *some,
                                no: self.machine.arena.not(*some),
                                arms: std::rc::Rc::new((pointer, Word::Const(0))),
                            },
                        ),
                    };
                    let region = path.allocate(Access::Heap, 2 * WORD);
                    path.regions[region].words.insert(0, tag);
                    path.regions[region].words.insert(WORD, payload);
                    words.push(Word::Address(Space::Region(region), 0));
                }
                _ => return unsupported("unexpected field in an asset definition read"),
            }
        }
        let region = path.allocate(Access::Heap, 8 * WORD);
        for (index, word) in words.into_iter().enumerate() {
            path.regions[region]
                .words
                .insert(signed(index)? * WORD, word);
        }
        out.push(Word::Address(Space::Region(region), 0));
        Ok(())
    }

    fn encode_decided(
        &mut self,
        path: &mut Path,
        layout: &Layout,
        value: &Value,
        out: &mut Vec<Word>,
    ) -> Stepped<()> {
        match (layout, value) {
            (Layout::Unit { .. }, Value::Unit) => out.push(Word::Const(0)),
            (Layout::Unit { .. }, Value::Product(fields)) if fields.is_empty() => {
                out.push(Word::Const(0));
            }
            (Layout::Bool, Value::Bool(formula)) => {
                let word = match self.decided(path, *formula) {
                    Some(value) => Word::Const(u64::from(value)),
                    None => self.truth(*formula),
                };
                out.push(word);
            }
            (Layout::Code(_), Value::Scalar(code)) => out.push(number_word(code)),
            (Layout::Pointer(kind), Value::Scalar(value)) => {
                out.push(Word::scalar(*kind, value.clone()));
            }
            // The machine has checked the cursor's key schema.
            (Layout::Cursor(key), Value::Scalar(value)) => out.push(Word::handle(Handle::Cursor {
                key: *key,
                value: value.clone(),
            })),
            (Layout::Product(layouts), Value::Product(fields)) if layouts.len() == fields.len() => {
                for (layout, field) in layouts.iter().zip(fields) {
                    self.encode_decided(path, layout, field, out)?;
                }
            }
            (Layout::Option(_), Value::Option { some, payload }) => {
                let tag = self.decide(path, *some)?;
                let payload = tag.then_some(payload.as_ref());
                out.push(self.sum(path, layout, tag, payload)?);
            }
            (Layout::Result(..), Value::Result { ok, value, error }) => {
                let tag = self.decide(path, *ok)?;
                let payload = if tag { value } else { error };
                out.push(self.sum(path, layout, tag, Some(payload.as_ref()))?);
            }
            (Layout::List { element, capacity }, Value::List { len, items }) => {
                out.push(self.list(path, element, *capacity, len, items)?);
            }
            _ => return unsupported("a value does not fit its layout"),
        }
        Ok(())
    }

    /// Allocate one list as the machine does: the header and the active elements are written,
    /// the inactive slots are left as the heap gives them.
    fn list(
        &mut self,
        path: &mut Path,
        element: &Layout,
        capacity: u8,
        len: &Poly,
        items: &[Value],
    ) -> Stepped<Word> {
        let active = self.length(path, len, capacity)?;
        let Some(items) = items.get(..active) else {
            return unsupported("a list has fewer slots than its length");
        };
        let mut words = vec![
            Word::Const(u64::try_from(active).unwrap_or(u64::MAX)),
            Word::Const(u64::from(capacity)),
        ];
        for item in items {
            self.encode_decided(path, element, item, &mut words)?;
        }
        let region = path.allocate(Access::Heap, Layout::list_bytes(element, capacity)?);
        for (index, word) in words.into_iter().enumerate() {
            let offset = signed(index)? * WORD;
            path.regions[region].words.insert(offset, word);
        }
        Ok(Word::Address(Space::Region(region), 0))
    }

    /// Allocate one sum.
    fn sum(
        &mut self,
        path: &mut Path,
        layout: &Layout,
        tag: bool,
        payload: Option<&Value>,
    ) -> Stepped<Word> {
        let mut words = vec![Word::Const(u64::from(tag))];
        if let (Some(layout), Some(payload)) = (layout.branch(tag), payload) {
            self.encode_decided(path, layout, payload, &mut words)?;
        }
        let bytes = (1 + signed(layout.payload_capacity())?) * WORD;
        let region = path.allocate(Access::Heap, bytes);
        for (index, word) in words.into_iter().enumerate() {
            let offset = signed(index)? * WORD;
            path.regions[region].words.insert(offset, word);
        }
        Ok(Word::Address(Space::Region(region), 0))
    }

    /// Read a value back, with the checks the machine makes at a typed boundary.
    pub(super) fn decode(
        &mut self,
        path: &mut Path,
        layout: &Layout,
        words: &mut dyn Iterator<Item = Word>,
    ) -> Stepped<Value> {
        if let Layout::Product(fields) = layout {
            return Ok(Value::Product(
                fields
                    .iter()
                    .map(|field| self.decode(path, field, words))
                    .collect::<Stepped<_>>()?,
            ));
        }
        let Some(word) = words.next() else {
            return unsupported("a value has too few words");
        };
        if word == Word::Unspecified {
            return unsupported("an unspecified word is used as a value");
        }
        Ok(match layout {
            Layout::Unit { product } => match word {
                Word::Const(0) if *product => Value::Product(Vec::new()),
                Word::Const(0) => Value::Unit,
                Word::Const(_) => return trap("a unit word is not zero"),
                _ => return unsupported("a unit word is an address"),
            },
            Layout::Bool => match word {
                Word::Const(value @ (0 | 1)) => Value::Bool(self.machine.arena.boolean(value == 1)),
                Word::Bool(formula) => Value::Bool(formula),
                Word::Const(_) => return trap("a Boolean word is neither zero nor one"),
                _ => return unsupported("a Boolean word is an address"),
            },
            Layout::Code(codes) => {
                let Some(code) = self.number(&word) else {
                    return unsupported("a code word is not a number");
                };
                let cases = codes
                    .iter()
                    .map(|known| self.machine.arena.eq(&code, &Poly::int(i64::from(*known))))
                    .collect();
                let known = self.machine.arena.or(cases);
                match self.decided(path, known) {
                    Some(false) => return trap("a code is not declared"),
                    Some(true) => {}
                    None => {
                        let fault = Failure::Fault("a code is declared".to_owned());
                        self.machine.condition(&mut path.state, known, fault);
                    }
                }
                Value::Scalar(code)
            }
            Layout::Pointer(kind) => match word {
                Word::Handle(handle) => match self.scalar(&handle, *kind)? {
                    Some(value) => Value::Scalar(value),
                    None => return trap("a pointer has another type"),
                },
                Word::Address(..) => {
                    return unsupported("a raw address is used as a typed pointer");
                }
                Word::Const(0) => return trap("a typed pointer is null"),
                _ => return unsupported("a typed pointer is not a pointer"),
            },
            Layout::Cursor(key) => match word {
                Word::Handle(handle) => match handle.as_ref() {
                    Handle::Cursor { key: found, value } if found == key => {
                        Value::Scalar(value.clone())
                    }
                    Handle::Cursor { .. } => return trap("a cursor is one of another key schema"),
                    Handle::Scalar { kind, .. } | Handle::Literal { kind, .. }
                        if *kind != PointerType::NoritoBytes =>
                    {
                        return trap("a cursor has another pointer type");
                    }
                    _ => return unsupported("bytes not known to be a cursor are used as one"),
                },
                Word::Address(..) => {
                    return unsupported("a raw address is used as a typed pointer");
                }
                Word::Const(0) => return trap("a typed pointer is null"),
                _ => return unsupported("a typed pointer is not a pointer"),
            },
            Layout::Option(some) => {
                let (tag, words) = self.read_sum(path, layout, &word)?;
                let payload = if tag {
                    self.decode(path, some, &mut words.into_iter())?
                } else {
                    some.placeholder(&mut self.machine.arena)
                };
                Value::Option {
                    some: self.machine.arena.boolean(tag),
                    payload: Box::new(payload),
                }
            }
            Layout::Result(ok, error) => {
                let (tag, words) = self.read_sum(path, layout, &word)?;
                let (value, error) = if tag {
                    (
                        self.decode(path, ok, &mut words.into_iter())?,
                        error.placeholder(&mut self.machine.arena),
                    )
                } else {
                    (
                        ok.placeholder(&mut self.machine.arena),
                        self.decode(path, error, &mut words.into_iter())?,
                    )
                };
                Value::Result {
                    ok: self.machine.arena.boolean(tag),
                    value: Box::new(value),
                    error: Box::new(error),
                }
            }
            Layout::List { element, capacity } => {
                let (active, words) = self.read_list(path, element, *capacity, &word)?;
                let mut words = words.into_iter();
                let mut items = Vec::with_capacity(usize::from(*capacity));
                for _ in 0..active {
                    items.push(self.decode(path, element, &mut words)?);
                }
                for _ in active..usize::from(*capacity) {
                    items.push(element.placeholder(&mut self.machine.arena));
                }
                Value::List {
                    len: Poly::int(signed(active)?),
                    items,
                }
            }
            Layout::Product(_) => return unsupported("a nested product"),
        })
    }

    /// Length and active element words of a list, with the checks the machine makes: the whole
    /// allocation is on the heap, the header names the capacity of the type, and the length is
    /// within it. Inactive slots are not read.
    fn read_list(
        &mut self,
        path: &Path,
        element: &Layout,
        capacity: u8,
        word: &Word,
    ) -> Stepped<(usize, Vec<Word>)> {
        let Word::Address(Space::Region(region), 0) = word else {
            return match word {
                Word::Address(..) => unsupported("a list does not start at its allocation"),
                Word::Const(0) => trap("a list is null"),
                _ => unsupported("a list is not a heap allocation"),
            };
        };
        let allocation = &path.regions[*region];
        if allocation.list.is_some() {
            return unsupported("a sealed list escapes or is read as a sum");
        }
        if allocation.access != Access::Heap {
            return unsupported("a list outside the heap");
        }
        if allocation.bytes < Layout::list_bytes(element, capacity)? {
            return unsupported("a list reaches past its allocation");
        }
        // The heap is zero where nothing was written.
        let at = |index: i64| {
            allocation
                .words
                .get(&(index * WORD))
                .cloned()
                .unwrap_or(Word::Const(0))
        };
        match at(1) {
            Word::Const(found) if found == u64::from(capacity) => {}
            Word::Const(_) => return trap("a list header names another capacity"),
            _ => return unsupported("a list capacity is not constant"),
        }
        let len = at(0);
        let active = match &len {
            Word::Const(len) if *len > u64::from(capacity) => {
                return trap("a list is longer than its capacity");
            }
            Word::Const(len) => usize::try_from(*len).unwrap_or(usize::MAX),
            Word::Number(_) | Word::Bool(_) => {
                let Some(len) = self.number(&len) else {
                    return unsupported("a list length is not a number");
                };
                let within = self.machine.arena.le(&len, &Poly::int(i64::from(capacity)));
                if !self.decide(path, within)? {
                    return trap("a list is longer than its capacity");
                }
                self.length(path, &len, capacity)?
            }
            _ => return unsupported("a list length is not a number"),
        };
        let width = signed(element.width())?;
        let words = (0..signed(active)? * width)
            .map(|index| at(2 + index))
            .collect();
        Ok((active, words))
    }

    /// Tag and active payload words of a sum.
    fn read_sum(&self, path: &Path, layout: &Layout, word: &Word) -> Stepped<(bool, Vec<Word>)> {
        let Word::Address(Space::Region(region), 0) = word else {
            return match word {
                Word::Address(..) => unsupported("a sum does not start at its allocation"),
                Word::Const(0) => trap("a sum is null"),
                _ => unsupported("a sum is not a heap allocation"),
            };
        };
        let allocation = &path.regions[*region];
        if allocation.list.is_some() {
            return unsupported("a sealed list escapes or is read as a sum");
        }
        if allocation.access != Access::Heap {
            return unsupported("a sum outside the heap");
        }
        let capacity = signed(layout.payload_capacity())?;
        if allocation.bytes < (1 + capacity) * WORD {
            return unsupported("a sum reaches past its allocation");
        }
        // The heap is zero where nothing was written.
        let at = |index: i64| -> Stepped<Word> {
            allocation
                .words
                .get(&(index * WORD))
                .unwrap_or(&Word::Const(0))
                .resolve(&path.forks)
                .cloned()
                .map_err(Stop::Fork)
        };
        let tag = match at(0)? {
            Word::Const(0) => false,
            Word::Const(1) => true,
            Word::Bool(formula) => self.decide(path, formula)?,
            Word::Const(_) => return trap("a sum tag is neither zero nor one"),
            _ => return unsupported("a sum tag is not a truth value"),
        };
        let active = signed(layout.branch(tag).map_or(0, Layout::width))?;
        for index in active..capacity {
            match at(1 + index)? {
                Word::Const(0) => {}
                Word::Const(_) => return trap("an inactive payload word is not zero"),
                word if word.is_pointer() => return trap("an inactive payload word is not zero"),
                _ => return unsupported("an inactive payload word is not constant"),
            }
        }
        Ok((
            tag,
            (0..active)
                .map(|index| at(1 + index))
                .collect::<Stepped<_>>()?,
        ))
    }

    // ----- calls --------------------------------------------------------------------------------

    fn callable(&self, position: usize) -> Stepped<(Vec<Layout>, Layout)> {
        match &self.callables[position] {
            Ok(layouts) => Ok(layouts.clone()),
            Err(reason) => unsupported(reason.0.clone()),
        }
    }

    /// Install the argument and result tables and enter the root activation.
    fn enter_root(&mut self, path: &mut Path, arguments: &[Value]) -> Stepped<()> {
        if let Some(frame) = self.private_frame {
            return self.enter_private(path, arguments, frame);
        }
        let Some(position) = self.by_entry.get(&path.at).copied() else {
            return unsupported("the entry is not a callable");
        };
        let (layouts, result) = self.callable(position)?;
        if layouts.len() != arguments.len() {
            return unsupported("the entry takes another number of arguments");
        }
        for (layout, value) in layouts.iter().zip(arguments) {
            self.settle(path, layout, value)?;
        }
        let mut words = Vec::new();
        for (layout, value) in layouts.iter().zip(arguments) {
            self.encode(path, layout, value, &mut words)?;
        }
        let count = signed(words.len())?;
        let arguments = (count != 0).then(|| {
            let region = path.allocate(Access::Arguments, count * WORD);
            Table {
                space: Space::Region(region),
                start: 0,
                words: count,
            }
        });
        if let Some(Table {
            space: Space::Region(region),
            ..
        }) = arguments
        {
            for (index, word) in words.into_iter().enumerate() {
                let offset = signed(index)? * WORD;
                path.regions[region].words.insert(offset, word);
            }
        }
        let width = signed(result.width())?;
        let region = path.allocate(Access::Results, width * WORD);
        let results = Table {
            space: Space::Region(region),
            start: 0,
            words: width,
        };
        path.set(
            10,
            arguments.map_or(Word::Const(0), |table| Word::Address(table.space, 0)),
        );
        path.set(11, Word::Const(count.unsigned_abs()));
        path.set(12, Word::Address(results.space, 0));
        path.set(13, Word::Const(width.unsigned_abs()));
        path.set(31, Word::Address(Space::Stack, 0));
        path.set(1, Word::Return(None));
        let frame_bytes = i64::from(self.image.interface.callables[position].frame_bytes);
        path.frames.push(Frame {
            callable: position,
            top: 0,
            base: -frame_bytes,
            words: BTreeMap::new(),
            arguments,
            results,
            written: BTreeMap::new(),
            return_to: None,
        });
        Ok(())
    }

    /// Enter a private callable.
    fn call(&mut self, path: &mut Path, target: usize) -> Stepped<Vec<Value>> {
        let Some(position) = self.by_entry.get(&target).copied() else {
            return trap("a call to something that is not callable");
        };
        let (layouts, result) = self.callable(position)?;
        let Some(parent) = path.frames.last().cloned() else {
            return unsupported("a call outside a call");
        };
        let frame_bytes = i64::from(self.image.interface.callables[position].frame_bytes);
        let count = signed(layouts.iter().map(Layout::width).sum())?;
        let width = signed(result.width())?;
        let (Word::Const(given), Word::Const(capacity)) = (path.get(11)?, path.get(13)?) else {
            return unsupported("the size of a call table is not constant");
        };
        if *given != count.unsigned_abs() || *capacity != width.unsigned_abs() {
            return trap("a call table has another size");
        }
        let Word::Address(Space::Stack, top) = *path.get(31)? else {
            return unsupported("the stack pointer is not a stack address");
        };
        if top != parent.base {
            return trap("the stack pointer is not at the frame boundary");
        }
        let Word::Address(result_space, result_start) = *path.get(12)? else {
            return unsupported("a result table is not an address");
        };
        let results = Table {
            space: result_space,
            start: result_start,
            words: width,
        };
        let arguments = match (count, path.get(10)?) {
            (0, Word::Const(0)) => None,
            (0, Word::Address(..)) => return trap("an empty argument table has an address"),
            (_, Word::Address(space, start)) => Some(Table {
                space: *space,
                start: *start,
                words: count,
            }),
            _ => return unsupported("an argument table is not an address"),
        };
        let inside = |table: &Table| {
            table.space == Space::Stack
                && table.start % WORD == 0
                && table.start >= parent.base
                && table.start + table.words * WORD <= parent.top
        };
        if !inside(&results)
            || arguments.is_some_and(|table| !inside(&table) || table.overlaps(&results))
        {
            return trap("a call table is not inside the calling frame");
        }
        let mut words = Vec::new();
        if let Some(table) = arguments {
            for index in 0..table.words {
                match parent.words.get(&(table.start + index * WORD)) {
                    Some(Word::MaybeUnset) => {
                        return unsupported("reading a possibly unset argument");
                    }
                    Some(word) => words.push(path.observed(word)?.clone()),
                    None => return trap("an argument word is not initialized"),
                }
            }
        }
        // The machine checks the type of every argument word.
        let mut words = words.into_iter();
        let values = layouts
            .iter()
            .map(|layout| self.decode(path, layout, &mut words))
            .collect::<Stepped<Vec<_>>>()?;
        path.frames.push(Frame {
            callable: position,
            top,
            base: top - frame_bytes,
            words: BTreeMap::new(),
            arguments,
            results,
            written: BTreeMap::new(),
            return_to: Some(path.at + 1),
        });
        path.set(1, Word::Return(Some(path.at + 1)));
        Ok(values)
    }

    /// Leave the active call.
    fn leave(&mut self, path: &mut Path) -> Stepped<Flow> {
        let Some(frame) = path.frames.last().cloned() else {
            return unsupported("a return outside a call");
        };
        match path.get(1)? {
            Word::Return(target) if *target == frame.return_to => {}
            Word::Return(_) => return trap("a return to another address"),
            _ => return unsupported("the return address is not known"),
        }
        let (_, result) = self.callable(frame.callable)?;
        let Word::Const(count) = *path.get(11)? else {
            return unsupported("the result count is not constant");
        };
        if count != frame.results.words.unsigned_abs() {
            return trap("the result table has another size");
        }
        match *path.get(10)? {
            Word::Address(space, start) if space == frame.results.space => {
                if start != frame.results.start {
                    return trap("the result table has moved");
                }
            }
            _ => return unsupported("the result table is not known"),
        }
        match *path.get(31)? {
            Word::Address(Space::Stack, top) if top == frame.top => {}
            Word::Address(Space::Stack, _) => return trap("the stack pointer is not restored"),
            _ => return unsupported("the stack pointer is not known"),
        }
        let mut words = Vec::new();
        for index in 0..frame.results.words {
            match frame.written.get(&index) {
                Some(word) => words.push(word.clone()),
                None => return trap("a result word is not written"),
            }
        }
        let value = if frame.return_to.is_some() && path.regions.iter().any(|r| r.list.is_some()) {
            self.validate_shape(path, &result, &mut words.clone().into_iter())?;
            Value::Unit
        } else {
            self.decode(path, &result, &mut words.clone().into_iter())?
        };
        path.frames.pop();
        if self.private_frame.is_some() && path.frames.len() == 1 {
            self.check_private_exit(path, &frame)?;
            // This is the exit of the helper being proved. No synthetic
            // caller continuation runs or contributes a check.
            return Ok(Flow::End(Box::new(End::Return {
                state: Box::new(path.state.clone()),
                present: path.present.clone(),
                value,
            })));
        }
        match path.frames.last_mut() {
            None => Ok(Flow::End(Box::new(End::Return {
                state: Box::new(path.state.clone()),
                present: path.present.clone(),
                value,
            }))),
            Some(parent) => {
                for (index, word) in words.into_iter().enumerate() {
                    let offset = frame.results.start + signed(index)? * WORD;
                    parent.words.insert(offset, word);
                }
                match frame.return_to {
                    Some(target) => Ok(Flow::Jump(target)),
                    None => unsupported("a nested call has no return address"),
                }
            }
        }
    }

    // ----- instructions -------------------------------------------------------------------------

    fn step(&mut self, path: &mut Path, op: Op) -> Stepped<Flow> {
        match op {
            Op::Register(op) => {
                self.register(path, op)?;
                Ok(Flow::Next)
            }
            Op::Immediate { op, rd, rs1, imm } => {
                self.immediate(path, op, rd, rs1, imm)?;
                Ok(Flow::Next)
            }
            Op::Load { rd, base, offset } => {
                let (space, address) = effective_address(path.get(base)?, offset, &path.frames)?;
                let word = if self.machine.track_rows
                    && let Space::Region(i) = space
                    && path.regions[i].list.is_some()
                    && address >= 16
                {
                    self.load_slot(path, i, address)?
                } else {
                    self.load(path, space, address)?
                };
                path.set(rd, word);
                Ok(Flow::Next)
            }
            Op::Store {
                value,
                base,
                offset,
            } => {
                if let Word::Slot(i, len, delta) = path.get(base)?.clone() {
                    let w = path.get(value)?.clone();
                    let at = checked_offset(delta, offset)?;
                    self.write_slot(path, i, len, at, &w)?;
                    return Ok(Flow::Next);
                }
                let (space, address) = effective_address(path.get(base)?, offset, &path.frames)?;
                // A local spill copies bits without inspecting them. Preserve
                // both alternatives until a register, call or syscall actually
                // consumes the word. Results and heap writes are still strict.
                let local = space == Space::Stack
                    && path
                        .frames
                        .last()
                        .is_some_and(|frame| (frame.base..frame.top).contains(&address));
                let word = if local {
                    path.registers[value].clone()
                } else {
                    path.get(value)?.clone()
                };
                self.store(path, space, address, word)?;
                Ok(Flow::Next)
            }
            Op::LiteralPointer { rd, index } => match self.image.literals.get(index) {
                Some(super::image::Literal::Pointer { kind, payload }) => {
                    let handle = Handle::Literal {
                        kind: *kind,
                        payload: payload.clone(),
                    };
                    path.set(rd, Word::handle(handle));
                    Ok(Flow::Next)
                }
                _ => trap("a literal index is invalid"),
            },
            Op::LiteralWord { rd, index } => match self.image.literals.get(index) {
                Some(super::image::Literal::Word(word)) => {
                    path.set(rd, Word::Const(*word));
                    Ok(Flow::Next)
                }
                _ => trap("a literal index is invalid"),
            },
            Op::Branch {
                op,
                lhs,
                rhs,
                target,
            } => {
                let (a, b) = (path.get(lhs)?.clone(), path.get(rhs)?.clone());
                let condition = match op {
                    control::BEQ | control::BNE => self.same(&a, &b)?,
                    control::BLT | control::BGE => self.below(&a, &b, true)?,
                    control::BLTU | control::BGEU => self.below(&a, &b, false)?,
                    _ => return unsupported("an unknown branch"),
                };
                let holds = self.branch_value(path, condition)?;
                if branch_taken(op, holds) {
                    self.jump(target)
                } else {
                    Ok(Flow::Next)
                }
            }
            Op::Jump { link, target } => {
                match link {
                    0 => {}
                    1 => match target {
                        Some(target) => {
                            let inputs = self.call(path, target)?;
                            // Keep the check for failure on this instruction.
                            // Speculative joins capture it just as they do
                            // numeric checks, or discard the whole attempt.
                            // Never summarize a standalone proof's callees.
                            if self.private_frame.is_none()
                                && self.machine.is_private_target(target)
                            {
                                let frame = self.get_private_frame(path)?;
                                let value = self.machine.private_call(
                                    target,
                                    frame,
                                    &mut path.state,
                                    &inputs,
                                )?;
                                return self.replay_private(path, target, frame, &value);
                            }
                        }
                        None => return trap("a call leaves the instruction stream"),
                    },
                    _ => return trap("a call links through another register"),
                }
                self.jump(target)
            }
            Op::JumpRegister { link, base, offset } => {
                if (link, base, offset) == (0, 1, 0) {
                    self.leave(path)
                } else {
                    trap("an indirect jump that is not a return")
                }
            }
            Op::Syscall(number) if self.private_frame.is_some() && !private::read_only(number) => {
                unsupported("a private helper uses an unreviewed host operation")
            }
            Op::Syscall(number) => match self.syscall(path, number)? {
                None => Ok(Flow::Next),
                Some(end) => Ok(Flow::End(Box::new(end))),
            },
            Op::Halt => trap("execution reaches a halt instruction"),
        }
    }

    fn jump(&self, target: Option<usize>) -> Stepped<Flow> {
        match target {
            Some(target) if target < self.image.code.len() => Ok(Flow::Jump(target)),
            _ => trap("a jump leaves the instruction stream"),
        }
    }

    fn register(&mut self, path: &mut Path, op: Rrr) -> Stepped<()> {
        use arithmetic as a;
        let Rrr { op, rd, rs1, rs2 } = op;
        let (x, y) = (path.get(rs1)?.clone(), path.get(rs2)?.clone());
        let word = match (&x, &y, op) {
            (Word::Number(len), Word::Const(stride), a::MUL)
                if self.machine.private_lists
                    && *stride <= 4096
                    && upper_len(&self.machine.arena, len).is_some_and(|k| k <= 64) =>
            {
                Word::Number(len.mul(&Poly::int(*stride as i64)))
            }
            (Word::Number(len), Word::Const(1), a::ADD)
                if self.machine.private_lists
                    && upper_len(&self.machine.arena, len).is_some_and(|k| k < 64) =>
            {
                Word::Number(len.add(&Poly::int(1)))
            }
            (Word::Address(Space::Region(i), 0), Word::Number(delta), a::ADD)
                if path.regions[*i].list.is_some() =>
            {
                let r = &path.regions[*i];
                let Some(Word::Number(len)) = r.words.get(&0) else {
                    return unsupported("bad list header");
                };
                if &len.mul(&Poly::int(
                    (r.list.as_ref().unwrap().fields.len() * 8) as i64,
                )) != delta
                {
                    return unsupported("bad list stride");
                }
                if !upper_len(&self.machine.arena, len).is_some_and(|n| {
                    n < 64
                        && n < ((r.bytes - 16) as usize
                            / (r.list.as_ref().unwrap().fields.len() * 8))
                }) {
                    return unsupported("a conditional row exceeds capacity");
                }
                Word::Slot(*i, len.clone(), 0)
            }
            (Word::Slot(i, len, offset), Word::Const(k), a::ADD) if *k <= 4096 => {
                let next = checked_offset(*offset, *k as i64)?;
                let Some(shape) = &path.regions[*i].list else {
                    return unsupported("a conditional address has no list");
                };
                if next > 16 + (shape.fields.len() as i64 - 1) * 8 {
                    return unsupported("a conditional address leaves its row");
                }
                Word::Slot(*i, len.clone(), next)
            }
            _ => match op {
                a::SEQ | a::SNE => {
                    let same = self.same(&x, &y)?;
                    let formula = if op == a::SEQ {
                        same
                    } else {
                        self.machine.arena.not(same)
                    };
                    self.truth(formula)
                }
                a::SLT | a::SLTU => {
                    let below = self.below(&x, &y, op == a::SLT)?;
                    self.truth(below)
                }
                a::CMOV => {
                    let zero = self.same(&y, &Word::Const(0))?;
                    if self.decide(path, zero)? {
                        return Ok(());
                    }
                    x
                }
                a::AND | a::OR | a::XOR
                    if !matches!((&x, &y), (Word::Const(_), Word::Const(_))) =>
                {
                    self.logic(op, &x, &y)?
                }
                a::ADD => add(&x, &y, &path.frames, &path.regions)?,
                _ => match (&x, &y) {
                    (Word::Const(x), Word::Const(y)) => Word::Const(compute(op, *x, *y)?),
                    _ => return unsupported("arithmetic on a word that is not constant"),
                },
            },
        };
        path.set(rd, word);
        Ok(())
    }

    fn immediate(
        &mut self,
        path: &mut Path,
        op: u8,
        rd: usize,
        rs1: usize,
        imm: i64,
    ) -> Stepped<()> {
        use arithmetic as a;
        let x = path.get(rs1)?.clone();
        let imm = Word::Const(imm.cast_unsigned());
        let word = match op {
            a::ADDI => add(&x, &imm, &path.frames, &path.regions)?,
            a::ANDI | a::ORI | a::XORI => {
                let op = match op {
                    a::ANDI => a::AND,
                    a::ORI => a::OR,
                    _ => a::XOR,
                };
                match (&x, &imm) {
                    (Word::Const(x), Word::Const(y)) => Word::Const(compute(op, *x, *y)?),
                    _ => self.logic(op, &x, &imm)?,
                }
            }
            a::CMOVI => {
                let zero = self.same(&x, &Word::Const(0))?;
                if self.decide(path, zero)? {
                    return Ok(());
                }
                imm
            }
            _ => return unsupported("an immediate operation"),
        };
        path.set(rd, word);
        Ok(())
    }

    /// Bitwise operations on truth values.
    fn logic(&mut self, op: u8, x: &Word, y: &Word) -> Stepped<Word> {
        use arithmetic as a;
        let bit = |word: &Word| match word {
            Word::Const(0) => Some(false),
            Word::Const(1) => Some(true),
            _ => None,
        };
        let formula = match (x, y) {
            (Word::Bool(x), Word::Bool(y)) => match op {
                a::AND => self.machine.arena.and(vec![*x, *y]),
                a::OR => self.machine.arena.or(vec![*x, *y]),
                _ => {
                    let same = self.machine.arena.iff(*x, *y);
                    self.machine.arena.not(same)
                }
            },
            (Word::Bool(x), constant) | (constant, Word::Bool(x)) => {
                let Some(bit) = bit(constant) else {
                    return unsupported("a bitwise operation on a truth value");
                };
                match (op, bit) {
                    (a::AND, true) | (a::OR | a::XOR, false) => *x,
                    (a::AND, false) => self.machine.arena.falsity(),
                    (a::OR, true) => self.machine.arena.truth(),
                    _ => self.machine.arena.not(*x),
                }
            }
            _ => return unsupported("a bitwise operation on a word that is not constant"),
        };
        Ok(self.truth(formula))
    }
}

/// Relative offsets must fit the model even when machine arithmetic wraps.
pub(super) fn checked_offset(start: i64, delta: i64) -> Stepped<i64> {
    start
        .checked_add(delta)
        .ok_or_else(|| Stop::Unsupported("an address overflows".to_owned()))
}

/// Constants wrap. A symbolic address is known nonzero only while it stays
/// within its allocation or the live stack, including their end pointers.
/// Loads and stores separately check access to the entire addressed word.
fn add(x: &Word, y: &Word, frames: &[Frame], regions: &[Region]) -> Stepped<Word> {
    Ok(match (x, y) {
        (Word::Const(x), Word::Const(y)) => Word::Const(x.wrapping_add(*y)),
        (word, Word::Const(0)) | (Word::Const(0), word) => word.clone(),
        (Word::Address(space, start), Word::Const(delta))
        | (Word::Const(delta), Word::Address(space, start)) => {
            let offset = checked_offset(*start, delta.cast_signed())?;
            let inside = match *space {
                Space::Stack if offset > 0 => return Ok(Word::DisplacedStack(offset)),
                Space::Stack => frames
                    .last()
                    .is_some_and(|frame| (frame.base..=0).contains(&offset)),
                Space::Region(index) => regions
                    .get(index)
                    .is_some_and(|region| (0..=region.bytes).contains(&offset)),
            };
            if !inside {
                return unsupported("address arithmetic leaves the live stack or allocation");
            }
            Word::Address(*space, offset)
        }
        _ => return unsupported("addition of words that are not constant"),
    })
}

/// Large frames use a temporary base above the stack top followed by
/// a negative displacement. Never treat that temporary as non-null.
fn effective_address(base: &Word, delta: i64, frames: &[Frame]) -> Stepped<(Space, i64)> {
    match *base {
        Word::Address(space, start) => Ok((space, checked_offset(start, delta)?)),
        Word::DisplacedStack(start) => {
            let address = checked_offset(start, delta)?;
            if frames
                .last()
                .is_some_and(|frame| (frame.base..0).contains(&address))
            {
                Ok((Space::Stack, address))
            } else {
                unsupported("a displaced stack address leaves the live stack")
            }
        }
        _ => not_an_address(base),
    }
}

/// A load or store through something that is not a heap or stack address.
fn not_an_address<T>(word: &Word) -> Stepped<T> {
    match word {
        Word::Const(_) => unsupported("a constant is used as an address"),
        Word::Handle(_) => unsupported("the bytes of a typed envelope are accessed"),
        _ => unsupported("a word that is not an address is dereferenced"),
    }
}

/// A word that holds an unsigned number.
pub(super) fn number_word(value: &Poly) -> Word {
    match value
        .as_constant()
        .filter(|value| value.is_integer())
        .and_then(|value| u64::try_from(value.numer()).ok())
    {
        Some(constant) => Word::Const(constant),
        None => Word::Number(value.clone()),
    }
}

/// Whether an address belongs to a call table or stack frame of the activation.
fn reserved(frame: &Frame, space: Space, offset: i64) -> bool {
    (space == Space::Stack && (frame.base..frame.top).contains(&offset))
        || frame
            .arguments
            .is_some_and(|table| table.index(space, offset).is_some())
        || frame.results.index(space, offset).is_some()
}

/// Concrete semantics of the register operations.
fn compute(op: u8, x: u64, y: u64) -> Stepped<u64> {
    use arithmetic as a;
    let (sx, sy) = (x.cast_signed(), y.cast_signed());
    let shift = u32::try_from(y & 0x3f).unwrap_or(0);
    let wide = |value: i128| u64::try_from(value & i128::from(u64::MAX)).unwrap_or(0);
    Ok(match op {
        a::ADD => x.wrapping_add(y),
        a::SUB => x.wrapping_sub(y),
        a::AND => x & y,
        a::OR => x | y,
        a::XOR => x ^ y,
        a::SLL => x << shift,
        a::SRL => x >> shift,
        a::SRA => (sx >> shift).cast_unsigned(),
        a::NOT => !x,
        a::NEG => x.wrapping_neg(),
        a::MUL => x.wrapping_mul(y),
        a::MULH => wide((i128::from(sx) * i128::from(sy)) >> 64),
        a::MULHU => u64::try_from((u128::from(x) * u128::from(y)) >> 64).unwrap_or(0),
        a::DIV => match sx.checked_div(sy) {
            Some(value) => value.cast_unsigned(),
            None => return trap("division of register words"),
        },
        a::REM => match sx.checked_rem(sy) {
            Some(value) => value.cast_unsigned(),
            None => return trap("remainder of register words"),
        },
        a::DIVU => match x.checked_div(y) {
            Some(value) => value,
            None => return trap("division of register words"),
        },
        a::REMU => match x.checked_rem(y) {
            Some(value) => value,
            None => return trap("remainder of register words"),
        },
        a::MIN => sx.min(sy).cast_unsigned(),
        a::MAX => sx.max(sy).cast_unsigned(),
        _ => return unsupported(format!("register operation {op:#04x}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_pass_shares_the_remaining_instruction_budget() {
        assert!(Joining::Blocks.retry(MAX_STEPS / 2 - 1) == Some(Joining::Stores));
        assert!(Joining::Blocks.retry(MAX_STEPS / 2) == Some(Joining::Returns));
        assert!(Joining::Returns.retry(MAX_STEPS).is_none());
    }

    #[test]
    fn completed_rejections_only_extend_the_second_path_budget() {
        assert_eq!(path_limit(1024, 0, false), None);
        assert_eq!(path_limit(1025, 1, false), Some(1024));
        assert_eq!(path_limit(1025, 0, true), Some(1024));
        assert_eq!(path_limit(1025, 1, true), None);
        assert_eq!(path_limit(4096, 3072, true), None);
        assert_eq!(path_limit(4096, 3071, true), Some(1024));
        assert_eq!(path_limit(4097, 4096, true), Some(4096));
    }

    #[test]
    fn stack_arithmetic_keeps_frame_boundaries_and_caller_tables() {
        let frame = |top, base| Frame {
            callable: 0,
            top,
            base,
            words: BTreeMap::new(),
            arguments: None,
            results: Table {
                space: Space::Stack,
                start: top,
                words: 0,
            },
            written: BTreeMap::new(),
            return_to: None,
        };
        let frames = [frame(0, -32), frame(-32, -160)];
        let sp = |offset| Word::Address(Space::Stack, offset);
        let shift = |start, delta: i64, depth: usize| {
            add(
                &sp(start),
                &Word::Const(delta.cast_unsigned()),
                &frames[..depth],
                &[],
            )
        };
        assert_eq!(shift(0, -32, 1).ok(), Some(sp(-32)));
        assert_eq!(shift(-32, -128, 2).ok(), Some(sp(-160)));
        assert_eq!(shift(-160, 128, 2).ok(), Some(sp(-32)));
        assert_eq!(shift(-32, 8, 2).ok(), Some(sp(-24)));
        assert_eq!(shift(-32, 32, 1).ok(), Some(sp(0)));
        let base = shift(-160, 256, 2).ok().expect("temporary");
        assert!(!base.is_pointer());
        assert_eq!(
            effective_address(&base, -128, &frames).ok(),
            Some((Space::Stack, -32))
        );
        for delta in [0, -96, -257, i64::MAX] {
            assert!(matches!(
                effective_address(&base, delta, &frames),
                Err(Stop::Unsupported(_))
            ));
        }
        for (start, delta) in [(-32, -1), (-32, i64::MIN)] {
            assert!(matches!(shift(start, delta, 1), Err(Stop::Unsupported(_))));
        }
    }

    #[test]
    fn address_arithmetic_cannot_escape_its_region() {
        let ptr = |offset| Word::Address(Space::Region(0), offset);
        for access in [
            Access::Heap,
            Access::ReadOnly,
            Access::Arguments,
            Access::Results,
        ] {
            let regions = [Region::new(access, 16)];
            let shift = |start, delta: i64| {
                add(
                    &Word::Const(delta.cast_unsigned()),
                    &ptr(start),
                    &[],
                    &regions,
                )
            };
            assert_eq!(shift(0, 8).ok(), Some(ptr(8)));
            assert_eq!(shift(8, 8).ok(), Some(ptr(16)));
            assert_eq!(shift(16, -16).ok(), Some(ptr(0)));
            for (start, delta) in [(0, -1), (0, -0x10_0000), (16, 1), (8, i64::MAX)] {
                assert!(matches!(shift(start, delta), Err(Stop::Unsupported(_))));
            }
        }
        assert_eq!(
            add(&Word::Const(u64::MAX), &Word::Const(1), &[], &[]).ok(),
            Some(Word::Const(0))
        );
    }

    #[test]
    fn register_operations_follow_the_machine() {
        let value = |op, x: u64, y: u64| match compute(op, x, y) {
            Ok(value) => Some(value),
            Err(Stop::Trap(_)) => None,
            Err(_) => panic!("modelled"),
        };
        use arithmetic as a;
        assert_eq!(value(a::ADD, u64::MAX, 2), Some(1));
        assert_eq!(value(a::SUB, 0, 1), Some(u64::MAX));
        assert_eq!(value(a::SLL, 1, 65), Some(2));
        assert_eq!(value(a::SRA, u64::MAX, 5), Some(u64::MAX));
        assert_eq!(value(a::MULHU, u64::MAX, u64::MAX), Some(u64::MAX - 1));
        assert_eq!(value(a::MULH, u64::MAX, u64::MAX), Some(0));
        assert_eq!(value(a::MULH, 1 << 63, 2), Some(u64::MAX));
        assert_eq!(
            value(a::DIV, 7_u64.wrapping_neg(), 2),
            Some(3_u64.wrapping_neg())
        );
        assert_eq!(value(a::DIV, 1, 0), None);
        assert_eq!(value(a::DIV, 1 << 63, u64::MAX), None);
        assert_eq!(value(a::MIN, u64::MAX, 1), Some(u64::MAX));
    }

    #[test]
    fn numbers_stay_constants_when_they_are() {
        assert_eq!(number_word(&Poly::int(3)), Word::Const(3));
        assert!(matches!(number_word(&Poly::int(-1)), Word::Number(_)));
    }
}
