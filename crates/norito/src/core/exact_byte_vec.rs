/// Exact output of the bounded frame writer. Only the complete bytes can be
/// borrowed. Field order releases the allocation before the admission owner,
/// including when the second serialization pass fails or unwinds.
pub struct BoundedFrame<Owner> {
    bytes: Vec<u8>,
    _owner: Owner,
}
impl<Owner> BoundedFrame<Owner> {
    /// Borrow the complete header, alignment padding and payload.
    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        &self.bytes
    }
}

/// Failure of the counted frame writer or of the caller's output admission.
#[derive(Debug, thiserror::Error)]
pub enum BoundedFrameError<E> {
    /// Original encoding error, including logical limits and allocator failures.
    #[error(transparent)]
    Encoding(#[from] BoundedEncodeError),
    /// The caller refused the exact output layout before allocation.
    #[error(transparent)]
    Admission(E),
}
impl<E> From<Error> for BoundedFrameError<E> {
    fn from(error: Error) -> Self {
        Self::Encoding(BoundedEncodeError::Serialization(error))
    }
}

fn exact_byte_vec_with_capacity<Owner, E>(
    bytes: usize,
    admit: impl FnOnce(Layout) -> Result<Owner, E>,
) -> Result<BoundedFrame<Owner>, BoundedFrameError<E>> {
    let layout = std::alloc::Layout::array::<u8>(bytes)
        .map_err(|_| BoundedEncodeError::AllocationFailed { bytes })?;
    reserve_decode_allocation(layout.size())?;
    let owner = admit(layout).map_err(BoundedFrameError::Admission)?;
    Ok(BoundedFrame {
        bytes: try_exact_vec(bytes).map_err(|_| BoundedEncodeError::AllocationFailed { bytes })?,
        _owner: owner,
    })
}
