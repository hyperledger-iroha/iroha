//! Immutable workflow bytes retain their original shared physical allocation custody.
//!
//! This owner pays for byte backing and its shared control allocation. Journal metadata,
//! serializer scratch, account keys and cryptographic providers have independent owners.
//! A borrowed slice never transfers custody, and cloning retains the same allocation.

use std::{alloc::Layout, fmt, io, ops::Deref};

use iroha_allocation::{
    AllocationBudget, AllocationRefusal, ChargedBuffer, ChargedBufferError, ChargedShared,
    PrepaidBufferError, PrepaidSharedError,
};

/// Local refusal before workflow bytes can escape their original allocation owner.
#[derive(Debug, thiserror::Error)]
pub enum WorkflowBytesError {
    /// The exact operation exceeds its existing byte ceiling.
    #[error("workflow bytes are {actual}, maximum {maximum}")]
    TooLarge {
        /// Requested bytes.
        actual: usize,
        /// Original operation ceiling.
        maximum: usize,
    },
    /// An existing allocation belongs to a different caller pool.
    #[error("workflow bytes belong to a different allocation pool")]
    ForeignPool,
    /// Original shared physical capacity was unavailable.
    #[error(transparent)]
    Admission(#[from] AllocationRefusal),
    /// An admitted byte backing could not be allocated.
    #[error(transparent)]
    Buffer(#[from] ChargedBufferError),
    /// The original parent cannot supply the exact byte backing.
    #[error(transparent)]
    PrepaidBuffer(#[from] PrepaidBufferError),
    /// An admitted shared control allocation could not be constructed.
    #[error(transparent)]
    Shared(#[from] PrepaidSharedError),
    /// Writing the bounded byte backing failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The encoded frame length differed from the amount reserved.
    #[error(transparent)]
    Codec(#[from] norito::Error),
    /// Canonical counting or writing refused within its original observed scope.
    #[error(transparent)]
    Encoding(#[from] norito::core::DecodeAttemptError),
}

/// Immutable exact bytes sharing the original charged backing and control allocation.
///
/// There is no raw-value extraction, mutable slice, growth, or uncharged constructor.
/// A clone allocates nothing and returns no credit until the final owner is dropped.
#[derive(Clone)]
pub struct WorkflowBytes(ChargedShared<ChargedBuffer<u8>>);

impl WorkflowBytes {
    /// Exact requested physical byte and control layouts for a fresh copy.
    /// # Errors
    /// Refuses unrepresentable geometry before admission or copying.
    pub fn allocation_bytes(length: usize) -> Result<usize, WorkflowBytesError> {
        let body = Layout::array::<u8>(length).map_err(|_| AllocationRefusal::DemandOverflow)?;
        body.size()
            .checked_add(ChargedShared::<ChargedBuffer<u8>>::allocation_layout().size())
            .ok_or(AllocationRefusal::DemandOverflow.into())
    }

    /// Admit and copy one immutable source without borrowing another owner's credit.
    /// # Errors
    /// Refuses the original ceiling, pool shortage, arithmetic or physical allocator.
    pub fn copy_from(
        bytes: &[u8],
        maximum: usize,
        budget: &AllocationBudget,
    ) -> Result<Self, WorkflowBytesError> {
        Self::produce(bytes.len(), maximum, budget, |destination| {
            destination.append(bytes).map_err(Into::into)
        })
    }

    /// Move an existing charged buffer into shared custody without copying its bytes.
    ///
    /// The byte backing must already belong to this original pool. Its independent
    /// charge remains live while admitting the exact new shared control allocation.
    /// # Errors
    /// Refuses a foreign pool, original byte ceiling, or shared-control admission.
    pub fn from_buffer(
        bytes: ChargedBuffer<u8>,
        maximum: usize,
        budget: &AllocationBudget,
    ) -> Result<Self, WorkflowBytesError> {
        Self::check_length(bytes.as_slice().len(), maximum)?;
        if !bytes.belongs_to(budget) {
            return Err(WorkflowBytesError::ForeignPool);
        }
        let mut reservation =
            budget.try_reserve(ChargedShared::<ChargedBuffer<u8>>::allocation_layout())?;
        ChargedShared::from_reservation(bytes, &mut reservation)
            .map(Self)
            .map_err(|(bytes, error)| {
                drop(bytes);
                error.into()
            })
    }

    /// Stream the sole canonical frame into exact original-pool output backing.
    ///
    /// This covers output storage. Any scratch inside the value's serializer remains
    /// the serializer's separate ownership obligation; no output-sized Vec is created.
    /// # Errors
    /// Refuses canonical counting/writing, original frame ceiling or physical funding.
    pub fn encode<T: norito::NoritoSerialize>(
        value: &T,
        maximum: usize,
        budget: &AllocationBudget,
    ) -> Result<Self, WorkflowBytesError> {
        let length = norito::core::classify_decode_attempt(|| norito::canonical_frame_len(value))?;
        Self::produce(length, maximum, budget, |destination| {
            norito::core::classify_decode_attempt(|| {
                norito::core::write_canonical_to_writer(value, &mut BufferWriter(destination))
            })?;
            Ok(())
        })
    }

    fn produce(
        length: usize,
        maximum: usize,
        budget: &AllocationBudget,
        fill: impl FnOnce(&mut ChargedBuffer<u8>) -> Result<(), WorkflowBytesError>,
    ) -> Result<Self, WorkflowBytesError> {
        Self::check_length(length, maximum)?;
        // Both physical allocations are admitted before either is created. A
        // partial failure drops the actual backing before returning its credit.
        let mut reservation = budget.try_reserve_bytes(Self::allocation_bytes(length)?)?;
        let shell = ChargedShared::<ChargedBuffer<u8>>::reserve_from(&mut reservation)?;
        let mut bytes = ChargedBuffer::from_reservation(length, &mut reservation)?;
        fill(&mut bytes)?;
        if bytes.as_slice().len() != length {
            return Err(norito::Error::LengthMismatch.into());
        }
        Ok(Self(shell.initialize(bytes)))
    }

    fn check_length(length: usize, maximum: usize) -> Result<(), WorkflowBytesError> {
        if length > maximum {
            return Err(WorkflowBytesError::TooLarge {
                actual: length,
                maximum,
            });
        }
        Ok(())
    }

    /// Whether both original physical allocations belong to the supplied shared pool.
    #[must_use]
    pub fn belongs_to(&self, budget: &AllocationBudget) -> bool {
        self.0.belongs_to(budget) && self.0.deref().belongs_to(budget)
    }

    /// Borrow exact immutable bytes while their original allocation remains retained.
    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        self.0.as_slice()
    }

    /// Whether two handles retain the same original shared byte allocation.
    #[must_use]
    pub fn ptr_eq(left: &Self, right: &Self) -> bool {
        ChargedShared::ptr_eq(&left.0, &right.0)
    }
}

struct BufferWriter<'a>(&'a mut ChargedBuffer<u8>);
impl io::Write for BufferWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.append(bytes)?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Deref for WorkflowBytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        self.as_slice()
    }
}
impl AsRef<[u8]> for WorkflowBytes {
    fn as_ref(&self) -> &[u8] {
        self.as_slice()
    }
}
impl fmt::Debug for WorkflowBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WorkflowBytes")
            .field("length", &self.len())
            .finish_non_exhaustive()
    }
}
impl PartialEq for WorkflowBytes {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}
impl Eq for WorkflowBytes {}

#[cfg(test)]
mod tests;
