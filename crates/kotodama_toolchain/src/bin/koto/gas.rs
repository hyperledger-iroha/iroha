//! Static execution-gas bounds for prepared, non-ZK calls with no host or child calls.
//!
//! Strict contract return integrity makes the outer return terminal even if guest code
//! overwrites the link register. Generic instruction images lack that property.

use super::{BuildError, KotoError, artifact_error, verify_build_contract_artifact};
use ivm::{call_gas, gas};
use ivm_abi::{
    call::{CallTypeNodeV1 as Node, EmbeddedCallableV1},
    entrypoint::EntrypointValueKindV1,
    instruction::wide::{self, OperandFormat as Format, control},
};
use norito::json::Value;
use std::fmt;

type Bound = Result<u64, &'static str>;
const OVERFLOW: &str = "gas bound exceeds u64";

/// Check one step against the already established bounds for its strict successors.
/// A trap before completion can only shorten a path. Both branch arms must be bounded.
fn step(word: u32, suffix: &[Bound]) -> Bound {
    let opcode = wide::opcode(word);
    let cost = gas::cost_of(word).ok_or("unpriced opcode")?;
    let next = || {
        suffix
            .first()
            .copied()
            .ok_or("fallthrough leaves the image")?
    };
    let jump = || {
        let offset = wide::direct_transfer_offset(word).ok_or("unknown jump")?;
        let index = usize::try_from(offset)
            .ok()
            .and_then(|n| n.checked_sub(1))
            .ok_or("backward or cyclic control flow")?;
        suffix.get(index).copied().ok_or("jump leaves the image")?
    };
    let rest = match wide::validate_word(word).map_err(|_| "invalid instruction")? {
        Format::Syscall => return Err("host calls have dynamic gas"),
        Format::Branch => next()?.max(jump()?),
        Format::Jal if wide::rd(word) == 0 => jump()?,
        Format::Offset24 if opcode == control::JMP => jump()?,
        Format::Jal | Format::Offset24 => return Err("linked calls require a child frame"),
        Format::Immediate if opcode == control::JALR => {
            if (wide::rd(word), wide::rs1(word), wide::imm14(word)) != (0, 1, 0) {
                return Err("unrecognized indirect transfer");
            }
            0
        }
        Format::NoOperands => return Err("expected an outer contract return"),
        Format::Immediate
        | Format::Register2
        | Format::Register3
        | Format::RotateImmediate
        | Format::Store
        | Format::Literal => next()?,
    };
    cost.checked_add(rest).ok_or(OVERFLOW)
}

/// Include the result reservation, root frame and both call-table validations.
/// Input acquisition and argument decoding are external to this prepared-call bound.
fn boundary(call: &EmbeddedCallableV1) -> Bound {
    let mut validation = 0_u64;
    for node in call.arguments.nodes.iter().chain(&call.results.nodes) {
        let amount = match node {
            Node::Tuple(_) => call_gas::NODE,
            Node::Struct { fields, .. } if !fields.is_empty() => call_gas::NODE,
            Node::Unit
            | Node::Enum(_)
            | Node::Error(_)
            | Node::Leaf(EntrypointValueKindV1::Bool) => {
                call_gas::NODE.checked_add(call_gas::WORD).ok_or(OVERFLOW)?
            }
            _ => return Err("call tables must contain only inline booleans, enums or unit"),
        };
        validation = validation.checked_add(amount).ok_or(OVERFLOW)?;
    }
    let words = call.result_word_count().ok_or("invalid result schema")?;
    let reservation = u64::try_from(words)
        .ok()
        .and_then(|n| n.checked_mul(call_gas::WORD))
        .ok_or(OVERFLOW)?;
    call_gas::frame(call.frame_bytes, words)
        .map_err(|_| OVERFLOW)?
        .checked_add(reservation)
        .and_then(|amount| amount.checked_add(validation))
        .ok_or(OVERFLOW)
}

struct Entry {
    name: String,
    bound: Bound,
}

fn bounds(image: &[u8]) -> Result<Vec<Entry>, String> {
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
    // Backward induction in instruction order. Unsupported words outside the
    // reachable region of a public entry have no bearing on that entry's bound.
    let mut costs = vec![Err("unvisited instruction"); words.len()];
    for (pc, bytes) in words.iter().enumerate().rev() {
        costs[pc] = step(u32::from_le_bytes(*bytes), &costs[pc + 1..]);
    }
    let interface = admitted.contract_interface;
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
                body.checked_add(boundary(&interface.callables[callable])?)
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
    limit: u64,
    entries: Result<Vec<Entry>, String>,
}

impl GasReport {
    pub(super) fn check(image: Option<&[u8]>, limit: u64) -> Self {
        let entries = image
            .ok_or_else(|| "no compared image".to_owned())
            .and_then(bounds);
        Self { limit, entries }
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
        let detail = self.entries.as_ref().err();
        checkers.push(norito::json!({
            "name": "ivm-gas", "version": "1", "status": status,
            "scope": "prepared_root_execution", "limit": limit, "schedule_hash": schedule,
            "entries": rows, "detail": detail,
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
        write!(
            f,
            "  prepared IVM execution gas (excluding input preparation), limit {}",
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

pub(super) fn check_build(source: &str, image: &[u8], limit: u64) -> Result<(), BuildError> {
    let report = GasReport::check(Some(image), limit);
    if !report.passed() {
        return Err(artifact_error("E_GAS_BOUND", format!("{source}\n{report}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ivm_abi::encoding::wide::{
        encode_branch, encode_jump, encode_offset24, encode_ri, encode_scall,
    };
    use kotodama_lang::compiler::Compiler;

    #[test]
    fn gas_recurrence_checks_every_edge_and_refuses_unbounded_paths() {
        let ret = encode_ri(control::JALR, 0, 1, 0);
        assert_eq!(step(ret, &[]), Ok(2));
        let branch = encode_branch(control::BNE, 2, 0, 2);
        assert_eq!(step(branch, &[Ok(10), Ok(20)]), Ok(21));
        assert_eq!(step(branch, &[Ok(20), Ok(10)]), Ok(21));
        assert!(step(branch, &[Ok(20), Err("syscall")]).is_err());
        assert!(step(branch, &[Err("syscall"), Ok(20)]).is_err());
        assert!(step(branch, &[Ok(u64::MAX), Ok(0)]).is_err());
        for jump in [
            encode_jump(control::JAL, 0, 2),
            encode_offset24(control::JMP, 2),
        ] {
            assert_eq!(step(jump, &[Err("unreachable"), Ok(3)]), Ok(5));
        }
        for word in [
            encode_jump(control::JAL, 0, -1),
            encode_jump(control::JAL, 1, 1),
            encode_offset24(control::JALS, 1),
            encode_offset24(control::JMP, 0),
            encode_offset24(control::JMP, 2),
            encode_branch(control::BEQ, 0, 0, -1),
            encode_ri(control::JALR, 0, 2, 0),
            encode_scall(ivm::syscalls::SYSCALL_STATE_GET),
            u32::MAX,
        ] {
            assert!(step(word, &[Ok(12)]).is_err(), "{word:#x}");
        }
    }

    #[test]
    fn gas_bound_matches_real_vm_for_a_straight_line_boolean_entry() {
        let image = Compiler::new().compile_source(
            "seiyaku Flags { view fn active() authorize(anyone) -> bool ensures(result) { true } }"
        ).unwrap();
        let entries = bounds(&image).unwrap();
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
        check_build("flags.ko", &image, gas).unwrap();
        let error = check_build("flags.ko", &image, gas - 1).unwrap_err();
        assert!(error.to_string().contains("E_GAS_BOUND"), "{error}");
    }

    #[test]
    fn gas_bound_rejects_dynamic_work_even_with_an_unlimited_cap() {
        for source in [
            "seiyaku Big { view fn read() authorize(anyone) -> int ensures(result == 42) { 42 } }",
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
