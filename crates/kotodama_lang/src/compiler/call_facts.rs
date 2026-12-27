//! Compile-time facts about the parameters of private functions.
//!
//! A private function runs only when a call in the same program reaches it, so its parameter has a
//! fact exactly when every call passes an argument that has that fact. The argument can be a
//! parameter of the caller, which has a fact only under the same rule. Each function is therefore
//! decided after all of its callers. No fact is ever assumed first and withdrawn later, so none can
//! outlive the fact it was derived from, and declaration order cannot change a result.

use super::{AccessSets, LiteralPointerFact, StatePathHint, ir};
use std::collections::{BTreeSet, HashMap, HashSet};

/// One temporary of one function, by function index.
type Key = (usize, ir::Temp);

/// One direct call: the index of the calling function and the argument temporaries.
type Site<'a> = (usize, &'a [ir::Temp]);

/// Fact maps of the whole program. Code generation reads the literal ones; the state-path,
/// instruction-access and authority ones only shape the manifest's access hints.
pub(super) struct Facts<'a> {
    pub(super) literals: &'a mut HashMap<Key, String>,
    pub(super) literal_kinds: &'a mut HashMap<Key, ir::DataRefKind>,
    pub(super) string_literals: &'a mut HashSet<Key>,
    pub(super) state_paths: &'a mut HashMap<Key, StatePathHint>,
    pub(super) instruction_access: &'a mut HashMap<Key, AccessSets>,
    pub(super) authority: &'a mut HashSet<Key>,
}

impl Facts<'_> {
    /// Record what every call in `sites` proves about argument `position` of the called function.
    fn decide(&mut self, parameter: Key, position: usize, sites: &[Site<'_>]) {
        let arguments = || {
            sites
                .iter()
                .map(|(caller, arguments)| Some((*caller, *arguments.get(position)?)))
        };
        if let Some(fact) = agreed(arguments().map(|argument| self.literal(argument?))) {
            self.literals.insert(parameter, fact.raw);
            self.literal_kinds.insert(parameter, fact.kind);
            if fact.is_string_literal {
                self.string_literals.insert(parameter);
            }
        }
        if let Some(path) =
            agreed(arguments().map(|argument| self.state_paths.get(&argument?).cloned()))
        {
            self.state_paths.insert(parameter, path);
        }
        if agreed(arguments().map(|argument| self.authority.contains(&argument?).then_some(())))
            .is_some()
        {
            self.authority.insert(parameter);
        }
        // Any call may be the one that runs, so the parameter needs the accesses of all of them.
        let access = arguments().try_fold(AccessSets::default(), |mut all, argument| {
            all.union_with(self.instruction_access.get(&argument?)?);
            Some(all)
        });
        if let Some(access) = access
            && !sites.is_empty()
        {
            self.instruction_access.insert(parameter, access);
        }
    }
    fn literal(&self, key: Key) -> Option<LiteralPointerFact> {
        Some(LiteralPointerFact {
            raw: self.literals.get(&key)?.clone(),
            kind: *self.literal_kinds.get(&key)?,
            is_string_literal: self.string_literals.contains(&key),
        })
    }
}

/// The value that every item holds, or `None` when there is no item, one is unknown, or two differ.
fn agreed<T: PartialEq>(mut facts: impl Iterator<Item = Option<T>>) -> Option<T> {
    let first = facts.next()??;
    facts
        .all(|fact| fact.as_ref() == Some(&first))
        .then_some(first)
}

/// Give each private parameter the facts that all of its calls prove.
///
/// `parameters` holds the temporary that receives each parameter, by function index and position.
/// `external` names the functions that something other than a call in this program can start; an
/// outside caller chooses their arguments, so they get no facts. Neither does a temporary in
/// `redefined`, nor a function on a call cycle or called from one.
pub(super) fn propagate(
    program: &ir::Program,
    parameters: &HashMap<(usize, usize), ir::Temp>,
    external: &BTreeSet<String>,
    redefined: &HashSet<Key>,
    facts: &mut Facts<'_>,
) {
    let functions = &program.functions;
    let index_by_name: HashMap<&str, usize> = functions
        .iter()
        .enumerate()
        .map(|(index, function)| (function.name.as_str(), index))
        .collect();
    let mut sites: Vec<Vec<Site<'_>>> = vec![Vec::new(); functions.len()];
    let mut callees: Vec<Vec<usize>> = vec![Vec::new(); functions.len()];
    for (caller, function) in functions.iter().enumerate() {
        for instruction in function.blocks.iter().flat_map(|block| &block.instrs) {
            if let ir::Instr::Call { callee, args, .. } | ir::Instr::CallMulti { callee, args, .. } =
                instruction
                && let Some(&callee) = index_by_name.get(callee.as_str())
            {
                sites[callee].push((caller, args.as_slice()));
                callees[caller].push(callee);
            }
        }
    }
    let mut undecided_calls: Vec<usize> = sites.iter().map(Vec::len).collect();
    let mut ready: Vec<usize> = (0..functions.len())
        .filter(|&function| undecided_calls[function] == 0)
        .collect();
    while let Some(function) = ready.pop() {
        if !external.contains(&functions[function].name) {
            for position in 0..functions[function].params.len() {
                if let Some(&temporary) = parameters.get(&(function, position))
                    && !redefined.contains(&(function, temporary))
                {
                    facts.decide((function, temporary), position, &sites[function]);
                }
            }
        }
        for &callee in &callees[function] {
            undecided_calls[callee] -= 1;
            if undecided_calls[callee] == 0 {
                ready.push(callee);
            }
        }
    }
}

#[cfg(test)]
mod tests;
