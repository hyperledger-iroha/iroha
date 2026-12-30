//! Prepay the exact arrays and wire strings installed in a native execution scope.
//! The selection and operation leave the scope before their allocation owners do.
//! These owners are local to execution and never enter the canonical State table.

use std::{alloc::Layout, fmt};

use iroha_allocation::{
    AllocationBudget, AllocationCharge, AllocationRefusal, ChargedBuffer, ChargedBufferError,
};
use iroha_data_model::runtime::{
    definition::{BindingV1, DefinitionLookup, RootSelectionV1},
    obligation::{CompletionCaptureV1, ExecutionScratch, ExecutionSelectionStorage},
};

use super::Error;
use crate::sumeragi::amx::NativeAmxAdmissionError;

fn overflow() -> Error {
    NativeAmxAdmissionError::from(AllocationRefusal::DemandOverflow).into()
}

/// Holds the exact nested charges, including the backing array of the charges themselves.
pub(crate) struct Charges(ChargedBuffer<AllocationCharge>);

impl fmt::Debug for Charges {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Charges")
            .field("layouts", &self.0.as_slice().len())
            .finish()
    }
}

struct Storage<'a> {
    budget: &'a AllocationBudget,
    charges: Option<Charges>,
}

impl Storage<'_> {
    fn start(&mut self, arrays: usize, wires: usize) -> Result<(), Error> {
        let count = arrays.checked_add(wires).ok_or_else(overflow)?;
        self.charges = Some(Charges(
            ChargedBuffer::new(count, self.budget).map_err(NativeAmxAdmissionError::from)?,
        ));
        Ok(())
    }

    fn finish(self) -> Charges {
        let charges = self.charges.expect("started before materialization");
        debug_assert_eq!(charges.0.as_slice().len(), charges.0.capacity());
        charges
    }

    fn bindings(&mut self, bindings: &[BindingV1]) -> Result<Vec<BindingV1>, Error> {
        let mut copy = self.array(bindings.len())?;
        for binding in bindings {
            let mut bytes = self.array(binding.wire_id.len())?;
            bytes.extend_from_slice(binding.wire_id.as_bytes());
            copy.push(BindingV1 {
                wire_id: String::from_utf8(bytes).expect("copied a valid wire ID"),
                interface: binding.interface,
                implementation: binding.implementation,
            });
        }
        Ok(copy)
    }
}

impl ExecutionSelectionStorage for Storage<'_> {
    type Error = Error;

    fn dependency_scratch(&self) -> Option<ExecutionScratch<'_, Error>> {
        Some((self.budget, |error| {
            NativeAmxAdmissionError::from(error).into()
        }))
    }

    fn begin(&mut self, bindings: usize) -> Result<(), Error> {
        // Active definitions, storage, bindings and restrictions. Completion closures
        // are always empty in an ephemeral context and have no backing allocation.
        self.start(4, bindings)
    }

    fn array<T>(&mut self, len: usize) -> Result<Vec<T>, Error> {
        let layout = Layout::array::<T>(len).map_err(|_| overflow())?;
        let charge = self
            .budget
            .try_reserve(layout)
            .map_err(NativeAmxAdmissionError::from)?
            .try_split(layout)
            .expect("reserved the exact layout");
        let mut values = Vec::new();
        values.try_reserve_exact(len).map_err(|_| {
            NativeAmxAdmissionError::from(ChargedBufferError::Allocator {
                requested_bytes: layout.size(),
            })
        })?;
        self.charges
            .as_mut()
            .expect("started before materialization")
            .0
            .push_reserved(charge);
        Ok(values)
    }
}

/// An original execution selection followed in drop order by its exact layout charges.
#[derive(Debug)]
pub(crate) struct Context {
    /// Selection installed only while the corresponding native scope is active.
    pub(crate) selection: RootSelectionV1,
    _charges: Charges,
}

pub(super) fn context(
    canonical: &RootSelectionV1,
    definitions: &impl DefinitionLookup,
    capture: &CompletionCaptureV1,
    budget: &AllocationBudget,
) -> Result<Context, Error> {
    let mut storage = Storage {
        budget,
        charges: None,
    };
    let selection = capture.execution_selection_with(canonical, definitions, &mut storage)?;
    Ok(Context {
        selection,
        _charges: storage.finish(),
    })
}

/// Copy only the capture chosen after all authoritative owners agree. Its three arrays
/// and the terminal and nested wire strings share the same scope as the selection.
pub(super) fn operation(
    capture: &CompletionCaptureV1,
    budget: &AllocationBudget,
) -> Result<(CompletionCaptureV1, Charges), Error> {
    let mut storage = Storage {
        budget,
        charges: None,
    };
    let wires = capture
        .terminal
        .len()
        .checked_add(capture.nested.len())
        .ok_or_else(overflow)?;
    storage.start(3, wires)?;
    let mut hosts = storage.array(capture.host_profiles.len())?;
    hosts.extend_from_slice(&capture.host_profiles);
    let copy = CompletionCaptureV1 {
        kernel: capture.kernel,
        commitment_profile: capture.commitment_profile,
        services_profile: capture.services_profile,
        host_profiles: hosts,
        terminal: storage.bindings(&capture.terminal)?,
        default_implementation: capture.default_implementation,
        nested: storage.bindings(&capture.nested)?,
    };
    Ok((copy, storage.finish()))
}
