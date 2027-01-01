//! Prepay the exact arrays and wire strings of a native execution scope or a new capture,
//! and the scratch every walk of a capture's closure needs.
//! The selection and operation leave the scope before their allocation owners do.
//! These owners are local to execution and never enter the canonical State table.

use std::{alloc::Layout, fmt};

use iroha_allocation::{
    AllocationBudget, AllocationCharge, AllocationRefusal, ChargedBuffer, ChargedBufferError,
};
use iroha_data_model::runtime::{
    definition::{BindingV1, DefinitionId, DefinitionLookup, RootSelectionV1},
    obligation::{CompletionCaptureV1, ExecutionScratch, ExecutionSelectionStorage},
};

use super::Error;
use crate::sumeragi::amx::NativeAmxAdmissionError;

fn overflow() -> Error {
    NativeAmxAdmissionError::from(AllocationRefusal::DemandOverflow).into()
}

/// Keep a scratch refusal apart from every rejection the walk itself can return.
fn refuse(error: ChargedBufferError) -> Error {
    NativeAmxAdmissionError::from(error).into()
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

/// A new capture is materialized in three arrays where a selection has four.
struct CaptureStorage<'a>(Storage<'a>);

impl ExecutionSelectionStorage for CaptureStorage<'_> {
    type Error = Error;

    fn dependency_scratch(&self) -> Option<ExecutionScratch<'_, Error>> {
        self.0.dependency_scratch()
    }

    fn begin(&mut self, bindings: usize) -> Result<(), Error> {
        // Host profiles, terminal bindings and nested bindings.
        self.0.start(3, bindings)
    }

    fn array<T>(&mut self, len: usize) -> Result<Vec<T>, Error> {
        self.0.array(len)
    }
}

/// A new capture followed in drop order by the exact charges of its layouts.
#[derive(Debug)]
pub(super) struct Captured {
    /// The capture, which nothing has published yet.
    pub(super) capture: CompletionCaptureV1,
    /// Kept beside the capture until a row takes it or the attempt ends.
    pub(super) charges: Charges,
}

/// Capture new native work with its walk, its indexes and the capture itself in one pool.
pub(super) fn capture(
    canonical: &RootSelectionV1,
    definitions: &impl DefinitionLookup,
    terminal: &[&str],
    height: u64,
    budget: &AllocationBudget,
) -> Result<Captured, Error> {
    let mut storage = CaptureStorage(Storage {
        budget,
        charges: None,
    });
    let capture = CompletionCaptureV1::capture_native_with(
        canonical,
        definitions,
        terminal,
        height,
        &mut storage,
    )?;
    Ok(Captured {
        capture,
        charges: storage.0.finish(),
    })
}

/// Why `successor` does not preserve the capture, with the closure it walks in the pool.
pub(super) fn broken_by(
    capture: &CompletionCaptureV1,
    predecessor: &RootSelectionV1,
    successor: &RootSelectionV1,
    definitions: &impl DefinitionLookup,
    budget: &AllocationBudget,
) -> Result<Option<String>, Error> {
    let storage = Storage {
        budget,
        charges: None,
    };
    capture.broken_by_with(predecessor, successor, definitions, &storage)
}

/// Add the capture's closure to the sorted pins of the captures before it. After a refusal
/// the pins are incomplete and must be dropped.
pub(super) fn pin(
    pins: &mut ChargedBuffer<DefinitionId>,
    capture: &CompletionCaptureV1,
    definitions: &impl DefinitionLookup,
    budget: &AllocationBudget,
) -> Result<(), Error> {
    let scratch: ExecutionScratch<'_, Error> = (budget, refuse);
    capture.extend_closure(definitions, pins, scratch)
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
