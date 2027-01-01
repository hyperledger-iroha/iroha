//! What every entrypoint can reach, computed in one pass over the program.
//!
//! An image can declare thousands of entrypoints that call one helper filling the
//! rest of the image. A walk per entrypoint visits, and remembers, that helper once
//! for each of them. Here instructions that reach each other share one set of facts,
//! and a set is completed from the sets after it, so each edge is followed once.

use super::{direct_control_flow_target, is_terminal_contract_abort};
use crate::DecodedOp;
use ivm_abi::{instruction::wide, metadata::EmbeddedEntrypointDescriptor};
use std::collections::BTreeSet;

const NONE: u32 = u32::MAX;

/// Effects and entrypoint isolation of one entrypoint.
pub(super) struct EntrypointReach {
    /// Every syscall number on some path.
    pub(super) syscalls: BTreeSet<u32>,
    /// Whether some path enters the body of a different entrypoint.
    pub(super) another_entrypoint: bool,
}

/// Facts shared by all instructions of one strongly connected component.
#[derive(Clone, Copy)]
struct Facts {
    /// Two distinct reachable entrypoint instructions decide isolation.
    entrypoints: [u32; 2],
    /// Some path takes an edge that does not lead to an instruction.
    unresolved: bool,
}

impl Facts {
    fn add_entrypoint(&mut self, index: u32) {
        if index == NONE || self.entrypoints[0] == index {
            return;
        }
        if self.entrypoints[0] == NONE {
            self.entrypoints[0] = index;
        } else if self.entrypoints[1] == NONE {
            self.entrypoints[1] = index;
        }
    }
}

/// Reachability facts for one decoded program and its declared entrypoints.
pub(super) struct ProgramReachability<'a> {
    decoded: &'a [DecodedOp],
    /// Sorted distinct syscall numbers; their positions index the bit sets.
    syscalls: Vec<u32>,
    /// Component of each instruction, or [`NONE`] if no entrypoint reaches it.
    components: Vec<u32>,
    facts: Vec<Facts>,
    /// `syscall_words()` words per component.
    syscall_bits: Vec<u64>,
}

impl<'a> ProgramReachability<'a> {
    pub(super) fn new(
        decoded: &'a [DecodedOp],
        entrypoints: &[EmbeddedEntrypointDescriptor],
    ) -> Self {
        let syscalls: BTreeSet<u32> = decoded
            .iter()
            .filter_map(|op| wide::decoded_syscall_number(op.inst))
            .collect();
        let mut program = Self {
            decoded,
            syscalls: syscalls.into_iter().collect(),
            components: vec![NONE; decoded.len()],
            facts: Vec::new(),
            syscall_bits: Vec::new(),
        };
        let mut is_entrypoint = vec![false; decoded.len()];
        let roots: Vec<usize> = entrypoints
            .iter()
            .filter_map(|entrypoint| program.position(entrypoint.entry_pc))
            .collect();
        for &root in &roots {
            is_entrypoint[root] = true;
        }
        program.close_components(&roots, &is_entrypoint);
        program
    }

    /// Facts of the entrypoint at `entry_pc`.
    ///
    /// `None` means that some path has no next instruction. The caller walks the
    /// entrypoint to name the first such edge.
    pub(super) fn reach_from(&self, entry_pc: u64) -> Option<EntrypointReach> {
        let component = self.components[self.position(entry_pc)?] as usize;
        let facts = self.facts[component];
        if facts.unresolved {
            return None;
        }
        let words = self.syscall_words();
        let bits = &self.syscall_bits[component * words..][..words];
        Some(EntrypointReach {
            syscalls: self
                .syscalls
                .iter()
                .enumerate()
                .filter(|(index, _)| bits[index / 64] & (1 << (index % 64)) != 0)
                .map(|(_, number)| *number)
                .collect(),
            // The entrypoint itself is one of the reachable entrypoints.
            another_entrypoint: facts.entrypoints[1] != NONE,
        })
    }

    fn syscall_words(&self) -> usize {
        self.syscalls.len().div_ceil(64)
    }

    /// Position of the instruction at `pc` in the contiguous decoded stream.
    fn position(&self, pc: u64) -> Option<usize> {
        let first = self.decoded.first()?.pc;
        let index = usize::try_from(pc.checked_sub(first)? / 4).ok()?;
        (self.decoded.get(index)?.pc == pc).then_some(index)
    }

    /// Next instructions of `op` and whether one of its edges has none.
    fn successors(&self, op: &DecodedOp) -> ([u32; 2], bool) {
        let (transfers, falls_through) = if is_terminal_contract_abort(op) {
            (false, false)
        } else {
            match wide::opcode(op.inst) {
                wide::control::HALT => (false, false),
                wide::control::BEQ
                | wide::control::BNE
                | wide::control::BLT
                | wide::control::BGE
                | wide::control::BLTU
                | wide::control::BGEU
                | wide::control::JALS => (true, true),
                wide::control::JAL => (true, wide::rd(op.inst) != 0),
                wide::control::JMP => (true, false),
                wide::control::JALR => {
                    let (_, rd, base, immediate) = ivm_abi::encoding::wide::decode_ri(op.inst);
                    let returns = rd == 0 && base == 1 && immediate == 0;
                    return ([NONE; 2], !returns);
                }
                _ => (false, true),
            }
        };
        let mut unresolved = false;
        let mut edge = |taken: bool, target: Option<u64>| {
            if !taken {
                return NONE;
            }
            let next = target
                .and_then(|pc| self.position(pc))
                .and_then(|index| u32::try_from(index).ok());
            unresolved |= next.is_none();
            next.unwrap_or(NONE)
        };
        let next = [
            edge(transfers, direct_control_flow_target(op)),
            edge(falls_through, op.pc.checked_add(4)),
        ];
        (next, unresolved)
    }

    /// Tarjan's algorithm with an explicit stack. A component closes only after
    /// every component it leads to, whose facts are complete by then.
    fn close_components(&mut self, roots: &[usize], is_entrypoint: &[bool]) {
        let words = self.syscall_words();
        let mut order = vec![NONE; self.decoded.len()];
        let mut low = vec![NONE; self.decoded.len()];
        let mut visited = 0_u32;
        let mut open: Vec<usize> = Vec::new();
        let mut path: Vec<(usize, usize)> = Vec::new();
        for &root in roots {
            if order[root] == NONE {
                path.push((root, 0));
            }
            while let Some((node, edge)) = path.last_mut() {
                let (node, next) = (*node, *edge);
                *edge += 1;
                if next == 0 {
                    order[node] = visited;
                    low[node] = visited;
                    visited += 1;
                    open.push(node);
                }
                if next < 2 {
                    let target = self.successors(&self.decoded[node]).0[next];
                    if target == NONE {
                        continue;
                    }
                    let target = target as usize;
                    if order[target] == NONE {
                        path.push((target, 0));
                    } else if self.components[target] == NONE {
                        low[node] = low[node].min(order[target]);
                    }
                    continue;
                }
                path.pop();
                if let Some(&(parent, _)) = path.last() {
                    low[parent] = low[parent].min(low[node]);
                }
                if low[node] == order[node] {
                    let mut members = open.len();
                    while members > 0 {
                        members -= 1;
                        if open[members] == node {
                            break;
                        }
                    }
                    self.close(&open[members..], words, is_entrypoint);
                    open.truncate(members);
                }
            }
        }
    }

    fn close(&mut self, members: &[usize], words: usize, is_entrypoint: &[bool]) {
        // At most one component per instruction, which already has a `u32` index.
        let component = self.facts.len();
        let mut facts = Facts {
            entrypoints: [NONE; 2],
            unresolved: false,
        };
        let start = component * words;
        self.syscall_bits.resize(start + words, 0);
        for &member in members {
            self.components[member] = component as u32;
        }
        for &member in members {
            let op = self.decoded[member];
            if is_entrypoint[member] {
                facts.add_entrypoint(member as u32);
            }
            if let Some(index) = wide::decoded_syscall_number(op.inst)
                .and_then(|number| self.syscalls.binary_search(&number).ok())
            {
                self.syscall_bits[start + index / 64] |= 1 << (index % 64);
            }
            let (next, unresolved) = self.successors(&op);
            facts.unresolved |= unresolved;
            for target in next.into_iter().filter(|target| *target != NONE) {
                let after = self.components[target as usize] as usize;
                if after == component {
                    continue;
                }
                let reached = self.facts[after];
                facts.unresolved |= reached.unresolved;
                for entrypoint in reached.entrypoints {
                    facts.add_entrypoint(entrypoint);
                }
                for word in 0..words {
                    let bits = self.syscall_bits[after * words + word];
                    self.syscall_bits[start + word] |= bits;
                }
            }
        }
        self.facts.push(facts);
    }
}
