//! One deterministic private function may be factored out of an oversized
//! exact execution. Its entire interpretation is arbitrary in the caller.
//! The bytecode driver must separately validate its body at the actual frame.

use super::{Durable, Failure, Machine, Modelled, State, TypedFunction, Unsupported, Value};
use crate::verify::bytecode::PrivateFrame;

pub(super) struct Invocation<'p> {
    pub(super) helper: &'p TypedFunction,
    target: usize,
    snapshot: Durable,
    source_seen: bool,
    frame: Option<PrivateFrame>,
}

impl<'p> Machine<'p> {
    pub(in crate::verify) fn enumeration_limit(reason: &Unsupported) -> bool {
        reason == &Self::retry_limit() || reason == &Self::outcome_limit()
    }

    pub(in crate::verify) fn fresh_machine(&self) -> Self {
        let mut machine = Self::new(self.program, self.effectful.clone());
        machine.execute_exactly();
        machine
    }

    pub(in crate::verify) fn read_only(&self, function: &TypedFunction) -> bool {
        !self.effectful.contains(&function.name) && !self.list_mutators.contains(&function.name)
    }

    /// Same exit joins and bounded checks as the ordinary final retry.
    /// Never carry a premise or arena identifier out of the failed attempt.
    pub(in crate::verify) fn retry_private(
        &mut self,
        function: &'p TypedFunction,
        helper: &'p TypedFunction,
        target: usize,
    ) -> Modelled<State> {
        *self = self.fresh_machine();
        self.join_exits = true;
        self.source_retry = true;
        self.join_breaks = true;
        let entry = self.entry_state(function)?;
        self.private = Some(Invocation {
            helper,
            target,
            snapshot: entry.durable.clone(),
            source_seen: false,
            frame: None,
        });
        self.run_exactly(function, entry.clone())?;
        self.checks.clear();
        Ok(entry)
    }

    pub(in crate::verify) fn private_proof(
        &self,
    ) -> Modelled<Option<(&'p TypedFunction, usize, PrivateFrame)>> {
        let Some(inv) = &self.private else {
            return Ok(None);
        };
        match (inv.source_seen, inv.frame) {
            (true, Some(frame)) => Ok(Some((inv.helper, inv.target, frame))),
            _ => Err(Unsupported::new(
                "the private call was not observed on both sides",
            )),
        }
    }

    pub(in crate::verify) fn is_private_target(&self, target: usize) -> bool {
        self.private.as_ref().is_some_and(|p| p.target == target)
    }

    pub(in crate::verify) fn private_call(
        &mut self,
        target: usize,
        frame: PrivateFrame,
        state: &mut State,
        arguments: &[Value],
    ) -> Modelled<Value> {
        let Some(inv) = &mut self.private else {
            return Err(Unsupported::new("unexpected private call"));
        };
        // A speculative path may demand an extra validation. It cannot
        // authorize an unchecked frame, even after the path is discarded.
        if inv.target != target || inv.frame.is_some_and(|seen| seen != frame) {
            return Err(Unsupported::new(
                "the private call changed target or caller layout",
            ));
        }
        inv.frame = Some(frame);
        self.apply_private(state, arguments)
    }

    pub(super) fn source_private(
        &mut self,
        state: &mut State,
        arguments: &[Value],
    ) -> Modelled<Value> {
        let Some(inv) = &mut self.private else {
            return Err(Unsupported::new("missing private call"));
        };
        inv.source_seen = true;
        self.apply_private(state, arguments)
    }

    fn apply_private(&mut self, state: &mut State, arguments: &[Value]) -> Modelled<Value> {
        let Some(inv) = &self.private else {
            return Err(Unsupported::new("missing private function"));
        };
        if !self.is_exact()
            || state.durable != inv.snapshot
            || !state.commit.is_empty()
            || !state.lists.is_empty()
            || !state.handles.is_empty()
            || arguments.len() != inv.helper.param_types.len()
            || !arguments.iter().all(|v| matches!(v, Value::Scalar(_)))
        {
            return Err(Unsupported::new(
                "a private summary requires the unchanged entry snapshot and numeric inputs",
            ));
        }
        let ty = inv
            .helper
            .ret_ty
            .as_ref()
            .ok_or_else(|| Unsupported::new("no private result"))?;
        let mut inputs = Vec::with_capacity(arguments.len());
        for value in arguments {
            value.leaves(&mut self.arena, &mut inputs)?;
        }
        // One fixed target and snapshot per arena. Separate namespaces
        // from imported calls. The condition precedes all output facts.
        let pred = self.arena.predicate("accepts:private");
        let accepted = self.arena.pred(pred, inputs.clone());
        self.condition(
            state,
            accepted,
            Failure::NestedCall {
                binding: None,
                inputs,
            },
        );
        self.opaque(state, "private:output", arguments, ty)
    }
}
