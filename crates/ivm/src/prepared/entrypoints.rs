//! Fixed entrypoint indexes and bounded one-pass reachability scratch.

use super::PreparedControlFlow;
use crate::error::{VmDeferral, VmTrap};
use crate::{
    VMError,
    cache_memory::OwnedAllocation,
    error::ExecutionDeferral,
    execution_memory::{ExecutionBuffer, ExecutionMemoryLease, ExecutionMemoryPlan},
    ivm_cache::ValidatedInstructions,
    metadata::EmbeddedEntrypointDescriptor,
};
use iroha_allocation::{AllocationBudget, ChargedBufferError, PrepaidBufferError};

enum Fixed<T> {
    Local(OwnedAllocation<T>),
    Funded(ExecutionBuffer<T>),
}
impl<T: Copy + Default> Fixed<T> {
    fn new(len: usize, budget: Option<&AllocationBudget>) -> Result<Self, VMError> {
        let Some(budget) = budget else {
            return OwnedAllocation::try_filled_copy(len, T::default()).map(Self::Local);
        };
        let plan = ExecutionMemoryPlan::array::<T>(len)
            .map_err(|cause| VMError::Deferred(VmDeferral::AllocationDeferred(cause)))?;
        let mut lease = ExecutionMemoryLease::reserve(budget, plan)
            .map_err(|cause| VMError::Deferred(VmDeferral::AllocationDeferred(cause)))?;
        let mut values = ExecutionBuffer::new(len, &mut lease).map_err(|error| match error {
            PrepaidBufferError::Allocation(ChargedBufferError::Admission(error)) => {
                VMError::Deferred(VmDeferral::AllocationDeferred(error))
            }
            PrepaidBufferError::Allocation(ChargedBufferError::Allocator { .. })
            | PrepaidBufferError::Reservation(_) => VMError::Deferred(
                VmDeferral::ExecutionDeferred(ExecutionDeferral::AllocationUnavailable),
            ),
        })?;
        for _ in 0..len {
            values.push_reserved(T::default());
        }
        Ok(Self::Funded(values))
    }
}
impl<T> Fixed<T> {
    fn values(&self) -> &[T] {
        match self {
            Self::Local(values) => values,
            Self::Funded(values) => values.as_slice(),
        }
    }
    fn values_mut(&mut self) -> &mut [T] {
        match self {
            Self::Local(values) => values,
            Self::Funded(values) => values.as_mut_slice(),
        }
    }
    fn try_retain(&self) -> bool {
        match self {
            Self::Local(values) => values.try_retain(),
            Self::Funded(values) => values.try_retain(),
        }
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct EntrypointIndex {
    pub(super) descriptor_index: usize,
    pub(super) absolute_pc: u64,
    pub(super) requires_private_inputs: bool,
}

pub(super) struct Entrypoints(Fixed<EntrypointIndex>);
impl Entrypoints {
    pub(super) fn prepare(
        descriptors: &[EmbeddedEntrypointDescriptor],
        instructions: ValidatedInstructions<'_>,
        graph: &PreparedControlFlow,
        instruction_entry_pc: u64,
        budget: Option<&AllocationBudget>,
    ) -> Result<Self, VMError> {
        let mut entries = Fixed::new(descriptors.len(), budget)?;
        let private_inputs = if descriptors.is_empty() {
            None
        } else {
            Some(PrivateInputReach::new(instructions, graph, budget)?)
        };
        for (index, descriptor) in descriptors.iter().enumerate() {
            entries.values_mut()[index] = EntrypointIndex {
                descriptor_index: index,
                absolute_pc: instruction_entry_pc
                    .checked_add(descriptor.entry_pc)
                    .ok_or(VMError::Trap(VmTrap::DecodeError))?,
                requires_private_inputs: private_inputs
                    .as_ref()
                    .and_then(|reach| {
                        reach.reaches_private_input(instructions, descriptor.entry_pc)
                    })
                    .ok_or(VMError::Trap(VmTrap::DecodeError))?,
            };
        }
        // Sorting moves inline indexes only. Names stay with their immutable
        // metadata owner; no String clone or sorting buffer is allocated.
        entries.values_mut().sort_unstable_by(|left, right| {
            descriptors[left.descriptor_index]
                .name
                .cmp(&descriptors[right.descriptor_index].name)
        });
        if entries.values().windows(2).any(|pair| {
            descriptors[pair[0].descriptor_index].name == descriptors[pair[1].descriptor_index].name
        }) {
            return Err(VMError::Trap(VmTrap::DecodeError));
        }
        Ok(Self(entries))
    }
    pub(super) fn get(
        &self,
        descriptors: &[EmbeddedEntrypointDescriptor],
        name: &str,
    ) -> Option<&EntrypointIndex> {
        let index = self
            .0
            .values()
            .binary_search_by(|entry| descriptors[entry.descriptor_index].name.as_str().cmp(name))
            .ok()?;
        self.0.values().get(index)
    }
    pub(super) fn len(&self) -> usize {
        self.0.values().len()
    }
    pub(super) fn try_retain(&self) -> bool {
        self.0.try_retain()
    }
}

/// Scratch of one instruction. Links hold an instruction index plus one; zero is none.
#[derive(Clone, Copy, Default)]
struct Visit {
    reaches_private_input: bool,
    /// Slot `n` holds the `n`th instruction that was marked.
    queued_link: u32,
    /// Latest instruction that transfers here.
    first_source: u32,
    /// Next instruction with the same transfer target as this one.
    next_source: u32,
}

/// Every instruction that can reach a private input, marked in one backward pass.
///
/// A forward walk per entrypoint repeats all code that entrypoints share.
struct PrivateInputReach(Fixed<Visit>);
impl PrivateInputReach {
    fn new(
        instructions: ValidatedInstructions<'_>,
        graph: &PreparedControlFlow,
        budget: Option<&AllocationBudget>,
    ) -> Result<Self, VMError> {
        let invalid = || VMError::Trap(VmTrap::DecodeError);
        let link = |index: usize| {
            u32::try_from(index)
                .ok()
                .and_then(|index| index.checked_add(1))
                .ok_or_else(invalid)
        };
        let successors = |index: usize| {
            let op = instructions.get(index).ok_or_else(invalid)?;
            let node = graph.node(op.pc).ok_or_else(invalid)?;
            Ok::<_, VMError>((op, node.successors()))
        };
        let mut visits = Fixed::<Visit>::new(instructions.len(), budget)?;
        let slots = visits.values_mut();
        let (mut head, mut tail) = (0, 0);
        for index in 0..slots.len() {
            let (op, targets) = successors(index)?;
            if crate::instruction::wide::decoded_syscall_number(op.inst)
                == Some(crate::syscalls::SYSCALL_GET_PRIVATE_INPUT)
            {
                mark(slots, &mut tail, link(index)?);
            }
            let mut linked = false;
            for pc in targets {
                let target = instructions.index_of(*pc).ok_or_else(invalid)?;
                // An instruction finds the one before it without a link.
                if target == index + 1 {
                    continue;
                }
                // The only other successor of an instruction is its transfer target.
                if std::mem::replace(&mut linked, true) {
                    return Err(invalid());
                }
                slots[index].next_source = slots[target].first_source;
                slots[target].first_source = link(index)?;
            }
        }
        while head < tail {
            let index = slots[head].queued_link as usize - 1;
            head += 1;
            let (op, _) = successors(index)?;
            if let Some(previous) = index.checked_sub(1)
                && successors(previous)?.1.contains(&op.pc)
            {
                mark(slots, &mut tail, link(previous)?);
            }
            let mut source = slots[index].first_source;
            while source != 0 {
                mark(slots, &mut tail, source);
                source = slots[source as usize - 1].next_source;
            }
        }
        Ok(Self(visits))
    }

    fn reaches_private_input(
        &self,
        instructions: ValidatedInstructions<'_>,
        pc: u64,
    ) -> Option<bool> {
        let index = instructions.index_of(pc)?;
        Some(self.0.values().get(index)?.reaches_private_input)
    }
}

/// Mark on enqueue: every instruction enters the queue at most once.
fn mark(slots: &mut [Visit], tail: &mut usize, link: u32) {
    let visit = &mut slots[link as usize - 1];
    if !std::mem::replace(&mut visit.reaches_private_input, true) {
        slots[*tail].queued_link = link;
        *tail += 1;
    }
}

#[cfg(test)]
mod tests;
