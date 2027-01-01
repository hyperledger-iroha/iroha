//! Fixed entrypoint indexes and bounded reusable reachability scratch.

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
        let mut scratch = Reachability::new(
            if descriptors.is_empty() {
                0
            } else {
                instructions.len()
            },
            budget,
        )?;
        for (index, descriptor) in descriptors.iter().enumerate() {
            entries.values_mut()[index] = EntrypointIndex {
                descriptor_index: index,
                absolute_pc: instruction_entry_pc
                    .checked_add(descriptor.entry_pc)
                    .ok_or(VMError::Trap(VmTrap::DecodeError))?,
                requires_private_inputs: scratch.reaches_private_input(
                    instructions,
                    graph,
                    descriptor.entry_pc,
                )?,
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

#[derive(Clone, Copy, Default)]
struct Visit {
    discovered: bool,
    queued_index: usize,
}

struct Reachability(Fixed<Visit>);
impl Reachability {
    fn new(instructions: usize, budget: Option<&AllocationBudget>) -> Result<Self, VMError> {
        Fixed::new(instructions, budget).map(Self)
    }
    fn reaches_private_input(
        &mut self,
        instructions: ValidatedInstructions<'_>,
        graph: &PreparedControlFlow,
        entry_pc: u64,
    ) -> Result<bool, VMError> {
        let slots = self.0.values_mut();
        let entry = instructions
            .index_of(entry_pc)
            .ok_or(VMError::Trap(VmTrap::DecodeError))?;
        let start = slots
            .get_mut(entry)
            .ok_or(VMError::Trap(VmTrap::DecodeError))?;
        // The scratch belongs to this one immutable graph. Only a completed
        // negative search leaves marks: every marked node and every successor
        // has then been checked and cannot reach a private input.
        if start.discovered {
            return Ok(false);
        }
        start.discovered = true;
        slots[0].queued_index = entry;
        let (mut head, mut tail) = (0, 1);
        while head < tail {
            let index = slots[head].queued_index;
            head += 1;
            let op = instructions
                .get(index)
                .ok_or(VMError::Trap(VmTrap::DecodeError))?;
            let syscall = crate::instruction::wide::decoded_syscall_number(op.inst);
            if syscall == Some(crate::syscalls::SYSCALL_GET_PRIVATE_INPUT) {
                // A positive search may have queued unchecked branches. Clear
                // all marks before the next root, including older negative ones.
                slots.fill(Visit::default());
                return Ok(true);
            }
            for pc in graph
                .node(op.pc)
                .ok_or(VMError::Trap(VmTrap::DecodeError))?
                .successors()
            {
                let next = instructions
                    .index_of(*pc)
                    .ok_or(VMError::Trap(VmTrap::DecodeError))?;
                if !slots[next].discovered {
                    // Mark on enqueue: every instruction enters the queue once,
                    // even for loops, shared joins and duplicate successors.
                    slots[next].discovered = true;
                    slots
                        .get_mut(tail)
                        .ok_or(VMError::Trap(VmTrap::DecodeError))?
                        .queued_index = next;
                    tail += 1;
                }
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests;
