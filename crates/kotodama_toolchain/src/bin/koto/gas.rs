//! Static gas bounds for prepared non-ZK contracts on the production IVM host.
//!
//! Each word is priced to its next protected return. A direct call adds the
//! child's full cost to the caller's continuation. Strict return integrity
//! prevents a guest from changing the continuation by modifying r1.

use super::{BuildError, KotoError, artifact_error, verify_build_contract_artifact};
use ivm::{Memory, call_gas, gas};
use ivm_abi::{
    call::{CallTypeNodeV1 as Node, EmbeddedCallableV1},
    entrypoint::EntrypointValueKindV1,
    instruction::wide::{self, OperandFormat as Format, control},
};
use norito::json::Value;
use std::fmt;

#[path = "gas/charges.rs"]
mod charges;
#[path = "gas/counted.rs"]
mod counted;

type Bound = Result<u64, &'static str>;
const OVERFLOW: &str = "gas bound exceeds u64";

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Scope {
    #[default]
    Execution,
    Returned,
}

#[derive(Clone, Copy, Default)]
struct Pricing<'a> {
    scope: Scope,
    message_bytes: u64,
    codec_prices: &'a [Option<u64>],
}

/// Owned public envelopes must fit entirely in code, allocated heap or input.
/// Header length is charged *before* type validation, even for a malformed
/// numeric return. A well-formed numeric maximum alone would underprice traps.
fn maximum_envelope() -> u64 {
    Memory::HEAP_START
        .max(Memory::HEAP_MAX_SIZE)
        .max(Memory::INPUT_SIZE)
}

fn add(a: u64, b: u64) -> Bound {
    a.checked_add(b).ok_or(OVERFLOW)
}

/// Reverse preorder folds each V1 subtree exactly once. Sums validate only
/// their active arm and list elements reuse the complete element subtree.
fn validation(nodes: &[Node]) -> Bound {
    let mut costs = Vec::with_capacity(nodes.len());
    for node in nodes.iter().rev() {
        let first = costs
            .len()
            .checked_sub(node.child_count())
            .ok_or("missing schema child")?;
        let children = &costs[first..];
        let extra = match node {
            Node::Tuple(_) | Node::Struct { .. } if !children.is_empty() => {
                children.iter().copied().try_fold(0, add)?
            }
            Node::Option | Node::Result => add(
                2 * call_gas::WORD,
                *children.iter().max().ok_or("missing sum arm")?,
            )?,
            Node::List { capacity } => {
                let element: u64 = children[0];
                add(
                    3 * call_gas::WORD,
                    element.checked_mul(u64::from(*capacity)).ok_or(OVERFLOW)?,
                )?
            }
            Node::Unit
            | Node::Enum(_)
            | Node::Error(_)
            | Node::PendingAction
            | Node::Struct { .. }
            | Node::Leaf(EntrypointValueKindV1::Bool) => call_gas::WORD,
            Node::Leaf(_) | Node::Pointer(_) | Node::StateRoot | Node::StateCursor(_) => add(
                call_gas::WORD,
                call_gas::pointer(maximum_envelope()).map_err(|_| OVERFLOW)?,
            )?,
            Node::SecretNumeric(_) => return Err("private call tables require a ZK gas bound"),
            Node::Tuple(_) => return Err("invalid empty tuple"),
        };
        costs.truncate(first);
        costs.push(add(call_gas::NODE, extra)?);
    }
    costs.into_iter().try_fold(0, add)
}

/// Both root and child calls fund a frame and validate argument/result tables.
/// Only the prepared root pays the additional host result allocation charge.
fn boundary(call: &EmbeddedCallableV1, root: bool) -> Bound {
    let words = call.result_word_count().ok_or("invalid result schema")?;
    let mut amount = call_gas::frame(call.frame_bytes, words).map_err(|_| OVERFLOW)?;
    if root {
        let reservation = u64::try_from(words)
            .ok()
            .and_then(|n| n.checked_mul(call_gas::WORD))
            .ok_or(OVERFLOW)?;
        amount = add(amount, reservation)?;
    }
    add(
        add(amount, validation(&call.arguments.nodes)?)?,
        validation(&call.results.nodes)?,
    )
}

struct Entry {
    name: String,
    bound: Bound,
}

#[derive(Clone, Copy)]
enum Flow {
    Return,
    Continue(usize),
    Branch(usize, usize),
    Call { child: usize, resume: usize },
}

struct Step {
    flow: Flow,
    own: u64,
}

fn destination(pc: usize, word: u32) -> Option<usize> {
    pc.checked_add_signed(isize::try_from(wide::direct_transfer_offset(word)?).ok()?)
}

fn step(
    pc: usize,
    words: &[[u8; 4]],
    joins: &[bool],
    frames: &[Option<Bound>],
    pricing: Pricing<'_>,
) -> Result<Step, &'static str> {
    let word = u32::from_le_bytes(words[pc]);
    let opcode = wide::opcode(word);
    let mut own = gas::cost_of(word).ok_or("unpriced opcode")?;
    let in_image = |index: Option<usize>| {
        index
            .filter(|&i| i < words.len())
            .ok_or("edge leaves the image")
    };
    let next = || in_image(pc.checked_add(1));
    let jump = || in_image(destination(pc, word));
    let flow = match wide::validate_word(word).map_err(|_| "invalid instruction")? {
        Format::Syscall => {
            own = add(
                own,
                charges::quote(wide::syscall_number(word), pc, words, joins, pricing)?,
            )?;
            Flow::Continue(next()?)
        }
        Format::Branch => Flow::Branch(next()?, jump()?),
        Format::Jal if wide::rd(word) == 0 => Flow::Continue(jump()?),
        Format::Offset24 if opcode == control::JMP => Flow::Continue(jump()?),
        Format::Jal | Format::Offset24 => {
            if opcode == control::JAL && wide::rd(word) != 1 {
                return Err("invalid link register");
            }
            let child = jump()?;
            own = add(
                own,
                frames
                    .get(child)
                    .copied()
                    .flatten()
                    .ok_or("missing child callable")??,
            )?;
            Flow::Call {
                child,
                resume: next()?,
            }
        }
        Format::Immediate if opcode == control::JALR => {
            if (wide::rd(word), wide::rs1(word), wide::imm14(word)) != (0, 1, 0) {
                return Err("unrecognized indirect transfer");
            }
            Flow::Return
        }
        Format::NoOperands => return Err("expected a contract return"),
        Format::Immediate
        | Format::Register2
        | Format::Register3
        | Format::RotateImmediate
        | Format::Store
        | Format::Literal => Flow::Continue(next()?),
    };
    Ok(Step { flow, own })
}

/// Postorder over instruction dependencies. A backward edge into an earlier
/// helper is fine. An active ancestor means recursion or a control-flow cycle.
/// Visit each word once without recursion on the host stack.
fn costs(
    words: &[[u8; 4]],
    frames: &[Option<Bound>],
    pricing: Pricing<'_>,
    ints: &[Option<u64>],
) -> Vec<Bound> {
    let mut joins: Vec<_> = frames.iter().map(Option::is_some).collect();
    let mut backedge = vec![None; words.len()];
    for (pc, &bytes) in words.iter().enumerate() {
        if let Some(target) =
            destination(pc, u32::from_le_bytes(bytes)).filter(|&t| t < words.len())
        {
            // Only a unique direct edge to a non-callable header may be summarized.
            backedge[target] = (!joins[target] && target < pc).then_some(pc);
            joins[target] = true;
        }
    }
    let mut prices: Vec<Bound> = vec![Err("cyclic instruction dependencies"); words.len()];
    let mut seen = vec![false; words.len()];
    let mut stack = Vec::new();
    for root in 0..words.len() {
        if frames[root].is_none() || seen[root] {
            continue;
        }
        stack.push((root, None));
        while let Some((pc, pending)) = stack.pop() {
            if let Some(Step { flow, own }) = pending {
                let rest = match flow {
                    Flow::Return => Ok(0),
                    Flow::Continue(n) => prices[n],
                    Flow::Branch(a, b) => prices[a].and_then(|a| prices[b].map(|b| a.max(b))),
                    Flow::Call { child, resume } => {
                        prices[child].and_then(|c| add(c, prices[resume]?))
                    }
                };
                prices[pc] = rest.and_then(|n| add(own, n));
            } else if !seen[pc] {
                seen[pc] = true;
                let summary =
                    backedge[pc].and_then(|tail| counted::summarize(pc, tail, words, &joins, ints));
                match summary.map_or_else(|| step(pc, words, &joins, frames, pricing), Ok) {
                    Ok(current) => {
                        let flow = current.flow;
                        stack.push((pc, Some(current)));
                        match flow {
                            Flow::Return => {}
                            Flow::Continue(n) => stack.push((n, None)),
                            Flow::Branch(a, b)
                            | Flow::Call {
                                child: a,
                                resume: b,
                            } => {
                                stack.push((a, None));
                                stack.push((b, None));
                            }
                        }
                    }
                    Err(detail) => prices[pc] = Err(detail),
                }
            }
        }
    }
    prices
}

fn bounds(image: &[u8], scope: Scope) -> Result<Vec<Entry>, String> {
    let admitted = verify_build_contract_artifact(image).map_err(|e| e.to_string())?;
    if admitted.metadata.mode != 0 || admitted.metadata.max_cycles != 0 {
        return Err("ZK trace padding is outside the prepared-call gas model".into());
    }
    let code = image
        .get(admitted.code_offset..)
        .ok_or("missing instruction stream")?;
    let (words, tail) = code.as_chunks::<4>();
    if !tail.is_empty() {
        return Err("unaligned instruction stream".into());
    }
    if !matches!(
        admitted.profile,
        ivm_abi::IvmProfileId::C10_ABI_V1 | ivm_abi::IvmProfileId::C10_RUNTIME_LIFECYCLE
    ) {
        return Err("unsupported host profile".into());
    }
    let literals = ivm_abi::metadata::LiteralDirectory::validate(
        image,
        admitted.header_len,
        admitted.literal_section(),
        admitted.syscall_policy,
    )
    .map_err(|_| "invalid literal table")?;
    let ints: Vec<_> = literals
        .iter()
        .map(|literal| match literal {
            ivm_abi::metadata::ValidatedLiteral::Pointer {
                type_id: ivm::PointerType::Int,
                payload,
                ..
            } => iroha_primitives::numeric_abi::IntValueV1::decode_frame(payload)
                .ok()?
                .into_int()
                .try_to_u64(),
            _ => None,
        })
        .collect();
    let codec_prices: Vec<_> = if scope == Scope::Returned {
        literals
            .iter()
            .map(|literal| match literal {
                ivm_abi::metadata::ValidatedLiteral::Pointer {
                    type_id: ivm::PointerType::NoritoBytes,
                    payload,
                    ..
                } => charges::state_codec_price(payload),
                _ => None,
            })
            .collect()
    } else {
        Vec::new()
    };
    let interface = admitted.contract_interface;
    let mut frames = vec![None; words.len()];
    for call in &interface.callables {
        let index = usize::try_from(call.entry_pc / 4).map_err(|_| "invalid call PC")?;
        *frames.get_mut(index).ok_or("missing callable code")? = Some(boundary(call, false));
    }
    let message_bytes = interface
        .error_messages
        .iter()
        .map(|item| item.message.len() as u64)
        .max()
        .unwrap_or(0);
    let pricing = Pricing {
        scope,
        message_bytes,
        codec_prices: &codec_prices,
    };
    let costs = costs(words, &frames, pricing, &ints);
    if interface.entrypoints.is_empty() {
        return Err("no public entrypoints".into());
    }
    interface
        .entrypoints
        .iter()
        .map(|entry| {
            let callable = interface
                .callables
                .binary_search_by_key(&entry.entry_pc, |c| c.entry_pc)
                .map_err(|_| "missing callable for public entry")?;
            let pc = usize::try_from(entry.entry_pc / 4).map_err(|_| "invalid entry PC")?;
            let cost = costs
                .get(pc)
                .copied()
                .ok_or("entry outside instruction stream")?;
            let bound = cost.and_then(|body| {
                body.checked_add(boundary(&interface.callables[callable], true)?)
                    .ok_or(OVERFLOW)
            });
            Ok(Entry {
                name: entry.name.clone(),
                bound,
            })
        })
        .collect()
}

/// Result of the optional artifact check, independent of source and equivalence certificates.
pub(super) struct GasReport {
    scope: Scope,
    limit: u64,
    entries: Result<Vec<Entry>, String>,
}

impl GasReport {
    pub(super) fn check(image: Option<&[u8]>, limit: u64) -> Self {
        Self::for_scope(image, limit, Scope::Execution)
    }

    /// Bound net consumption conditional on normal root return, including Err.
    pub(super) fn check_returned(image: Option<&[u8]>, limit: u64) -> Self {
        Self::for_scope(image, limit, Scope::Returned)
    }

    fn for_scope(image: Option<&[u8]>, limit: u64, scope: Scope) -> Self {
        let entries = image
            .ok_or_else(|| "no compared image".to_owned())
            .and_then(|image| bounds(image, scope));
        Self {
            scope,
            limit,
            entries,
        }
    }

    pub(super) fn check_build(&self, source: &str) -> Result<(), BuildError> {
        if !self.passed() {
            return Err(artifact_error("E_GAS_BOUND", format!("{source}\n{self}")));
        }
        Ok(())
    }

    pub(super) fn passed(&self) -> bool {
        self.entries.as_ref().is_ok_and(|entries| {
            entries
                .iter()
                .all(|entry| entry.bound.is_ok_and(|n| n <= self.limit))
        })
    }

    pub(super) fn attach(&self, document: &mut Value) -> Result<(), KotoError> {
        let Some(Value::Array(checkers)) = document.get_mut("checkers") else {
            return Err(KotoError::Internal("missing proof checkers".into()));
        };
        let mut rows = Vec::new();
        if let Ok(entries) = &self.entries {
            for entry in entries {
                let name = &entry.name;
                rows.push(match entry.bound {
                    Ok(bound) => {
                        let status = if bound <= self.limit {
                            "checked"
                        } else {
                            "over_budget"
                        };
                        norito::json!({"name": name, "status": status, "upper_bound": bound})
                    }
                    Err(detail) => {
                        norito::json!({"name": name, "status": "unsupported", "detail": detail})
                    }
                });
            }
        }
        let status = if self.passed() { "checked" } else { "failed" };
        let schedule = gas::schedule_hash().to_string();
        let limit = self.limit;
        let native_transfer_gas = gas::NATIVE_TRANSFER_GAS;
        let state_value_codec_base = gas::STATE_VALUE_CODEC_BASE;
        let (name, scope, outcomes) = match self.scope {
            Scope::Execution => ("ivm-gas", "prepared_root_execution", "all"),
            Scope::Returned => (
                "ivm-return-gas",
                "prepared_root_return",
                "normal_return_including_err",
            ),
        };
        let detail = self.entries.as_ref().err();
        checkers.push(norito::json!({
            "name": name, "version": "1", "status": status,
            "scope": scope, "outcomes": outcomes, "limit": limit, "schedule_hash": schedule,
            "entries": rows, "detail": detail,
            "native_transfer_gas": native_transfer_gas,
            "state_value_codec_base": state_value_codec_base,
        }));
        if !self.passed() {
            let verdict = document
                .get_mut("proved")
                .ok_or_else(|| KotoError::Internal("missing proof verdict".into()))?;
            *verdict = Value::Bool(false);
        }
        Ok(())
    }
}

impl fmt::Display for GasReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let scope = match self.scope {
            Scope::Execution => "execution gas for all outcomes",
            Scope::Returned => "net gas on normal return only (including Err, excluding traps)",
        };
        write!(
            f,
            "  prepared IVM {scope}, excluding input preparation, limit {}",
            self.limit
        )?;
        match &self.entries {
            Ok(entries) => {
                for entry in entries {
                    write!(f, "\n    {}  ", entry.name)?;
                    match entry.bound {
                        Ok(n) if n <= self.limit => write!(f, "at most {n}")?,
                        Ok(n) => write!(f, "upper bound {n} exceeds the limit")?,
                        Err(reason) => write!(f, "unsupported ({reason})")?,
                    }
                }
            }
            Err(reason) => write!(f, "\n    unsupported ({reason})")?,
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ivm_abi::encoding::wide::{
        encode_branch, encode_jump, encode_offset24, encode_ri, encode_scall,
    };
    use kotodama_lang::compiler::Compiler;

    fn program_cost(code: &[u32], callables: &[(usize, u64)]) -> Bound {
        let words: Vec<_> = code.iter().map(|word| word.to_le_bytes()).collect();
        let mut frames = vec![None; words.len()];
        for &(pc, frame) in callables {
            frames[pc] = Some(Ok(frame));
        }
        costs(&words, &frames, Pricing::default(), &[])[0]
    }

    #[test]
    fn gas_recurrence_checks_every_edge_and_refuses_unbounded_paths() {
        let ret = encode_ri(control::JALR, 0, 1, 0);
        let root = &[(0, 0)];
        assert_eq!(program_cost(&[ret], root), Ok(2));
        let branch = encode_branch(control::BNE, 2, 0, 2);
        let jump = encode_offset24(control::JMP, 1);
        let read = encode_scall(ivm::syscalls::SYSCALL_STATE_GET);
        assert_eq!(program_cost(&[branch, jump, ret], root), Ok(5));
        assert_eq!(program_cost(&[branch, ret, jump, ret], root), Ok(5));
        assert!(program_cost(&[branch, read, ret], root).is_err());
        assert!(program_cost(&[branch, ret, read, ret], root).is_err());
        for jump in [
            encode_jump(control::JAL, 0, 2),
            encode_offset24(control::JMP, 2),
        ] {
            assert_eq!(program_cost(&[jump, read, ret], root), Ok(4));
        }
        for word in [
            encode_jump(control::JAL, 0, -1),
            encode_jump(control::JAL, 1, 1),
            encode_offset24(control::JALS, 1),
            encode_offset24(control::JMP, 0),
            encode_offset24(control::JMP, 2),
            encode_branch(control::BEQ, 0, 0, -1),
            encode_ri(control::JALR, 0, 2, 0),
            read,
            u32::MAX,
        ] {
            assert!(program_cost(&[word, ret], root).is_err(), "{word:#x}");
        }
    }

    #[test]
    fn private_calls_price_each_return_and_refuse_recursion_or_overflow() {
        let ret = encode_ri(control::JALR, 0, 1, 0);
        let forward = encode_offset24(control::JMP, 2);
        let call = encode_offset24(control::JALS, -1);
        let twice = [forward, ret, call, encode_jump(control::JAL, 1, -2), ret];
        let frames = &[(0, 0), (1, 80)];
        let expected = twice.iter().map(|w| gas::cost_of(*w).unwrap()).sum::<u64>()
            + 2 * 80
            + gas::cost_of(ret).unwrap();
        assert_eq!(program_cost(&twice, frames), Ok(expected));
        assert!(program_cost(&twice, &[(0, 0)]).is_err());
        assert_eq!(
            program_cost(&twice, &[(0, 0), (1, u64::MAX)]),
            Err(OVERFLOW)
        );
        let recurse = [encode_offset24(control::JALS, 0), ret];
        assert!(program_cost(&recurse, &[(0, 0)]).is_err());
    }

    #[test]
    fn maximum_active_call_schema_respects_sum_arms_and_list_repetition() {
        let unit = call_gas::NODE + call_gas::WORD;
        let sum = call_gas::NODE + 2 * call_gas::WORD;
        let list = call_gas::NODE + 3 * call_gas::WORD;
        let pair = call_gas::NODE + 2 * unit;
        let schema = [
            Node::Result,
            Node::List { capacity: 4 },
            Node::Tuple(2),
            Node::Unit,
            Node::Unit,
            Node::Option,
            Node::Unit,
        ];
        assert_eq!(
            validation(&schema),
            Ok(sum + (list + 4 * pair).max(sum + unit))
        );
        let mut nested = vec![Node::List { capacity: 64 }; 12];
        nested.push(Node::Unit);
        assert_eq!(validation(&nested), Err(OVERFLOW));
        assert!(validation(&[Node::Option]).is_err());
        assert!(
            validation(&[Node::Leaf(EntrypointValueKindV1::Int)]).unwrap() > maximum_envelope()
        );
    }

    #[test]
    fn constant_allocations_cannot_bypass_control_flow_joins() {
        let ret = encode_ri(control::JALR, 0, 1, 0);
        let alloc = encode_scall(ivm::syscalls::SYSCALL_ALLOC);
        let seed = encode_ri(wide::arithmetic::ADDI, 4, 0, 32);
        let copy = encode_ri(wide::arithmetic::ADDI, 10, 4, 0);
        let branch = encode_branch(control::BNE, 2, 0, 2);
        assert!(program_cost(&[seed, copy, alloc, ret], &[(0, 0)]).is_ok());
        assert!(program_cost(&[branch, seed, copy, alloc, ret], &[(0, 0)]).is_err());
        assert!(program_cost(&[seed, branch, copy, alloc, ret], &[(0, 0)]).is_err());
    }

    #[test]
    fn production_host_caps_and_all_staged_numeric_operations_have_prices() {
        use ivm::syscalls::*;
        let quote = |number| {
            charges::quote(
                number,
                0,
                &[],
                &[],
                Pricing {
                    message_bytes: 11,
                    ..Pricing::default()
                },
            )
        };
        for &number in abi_syscall_list()
            .iter()
            .filter(|&&n| is_numeric_v1_syscall(n))
        {
            assert!(
                quote(number).unwrap() > ivm::numeric_gas::NUMERIC_ENTRY_GAS,
                "{number:x}"
            );
        }
        assert_eq!(quote(SYSCALL_TRANSFER_ASSET_SCOPED), Ok(180));
        assert_eq!(
            quote(SYSCALL_STATE_SET),
            Ok(ivm::host::state_value_gas(
                STATE_MAX_PATH_FRAME_BYTES,
                STATE_MAX_VALUE_BYTES
            ))
        );
        assert!(quote(SYSCALL_STATE_GET).is_err());
        assert!(quote(SYSCALL_CALL_CONTRACT).is_err());
        assert!(quote(SYSCALL_CONTRACT_ABORT).unwrap() > 65536);
    }

    #[test]
    fn gas_bound_matches_real_vm_for_a_straight_line_boolean_entry() {
        let image = Compiler::new().compile_source(
            "seiyaku Flags { view fn active() authorize(anyone) -> bool ensures(result) { true } }"
        ).unwrap();
        let entries = bounds(&image, Scope::Execution).unwrap();
        assert_eq!(entries.len(), 1);
        let gas = entries[0].bound.unwrap();
        assert!(gas > 1);
        let mut vm = ivm::IVM::new(gas);
        vm.load_program(&image).unwrap();
        vm.select_entrypoint("active").unwrap();
        vm.run().unwrap();
        assert_eq!(vm.public_call_result_word(0).unwrap(), 1);
        assert_eq!(
            vm.remaining_gas(),
            0,
            "every execution debit is accounted for"
        );
        GasReport::check(Some(&image), gas)
            .check_build("flags.ko")
            .unwrap();
        let error = GasReport::check(Some(&image), gas - 1)
            .check_build("flags.ko")
            .unwrap_err();
        assert!(error.to_string().contains("E_GAS_BOUND"), "{error}");
    }

    #[test]
    fn gas_bound_rejects_dynamic_work_even_with_an_unlimited_cap() {
        for source in [
            "seiyaku Repeat { view fn run() authorize(anyone) -> int { var t = 0; for i in range(900) { if i == 10 { continue; } t += i; } t } }",
            "seiyaku Flag { state bool flag; hajimari() { flag = true; } view fn read() authorize(anyone) -> bool { flag } }",
        ] {
            let image = Compiler::new().compile_source(source).unwrap();
            let check = GasReport::check(Some(&image), u64::MAX);
            assert!(!check.passed());
            assert!(check.to_string().contains("unsupported"));
        }
        assert!(!GasReport::check(None, u64::MAX).passed());
        assert!(!GasReport::check(Some(b"invalid"), u64::MAX).passed());
    }
}

#[cfg(test)]
#[path = "gas/execution_tests.rs"]
mod execution_tests;
