// SPDX-License-Identifier: Apache-2.0
#![allow(clippy::redundant_pub_crate)]
//! CUDA bindings for the FASTPQ V1 backend.
//!
//! The GPU backend is optional – enable the `fastpq-gpu` feature and provide a CUDA toolchain
//! (SM80+) to compile the kernels. When unavailable, all entry points return
//! [`CudaBackendError::Unavailable`]. The explicit six-lane frame API propagates
//! failure and never substitutes CPU execution.
#[cfg(any(test, feature = "dev-tools"))]
use crate::bn254;
use crate::bn254::BN254_LIMBS;
#[cfg(all(test, feature = "fastpq-gpu"))]
use crate::trace::PoseidonColumnSlice;
#[cfg(feature = "fastpq-gpu")]
use crate::{
    bn254_poseidon::Bn254PoseidonBatchSlice,
    bn254_poseidon_params::{bn254_limbs_to_bytes, bn254_poseidon_width3_params},
};
use core::fmt;
#[cfg(feature = "fastpq-gpu")]
use core::{convert::TryFrom, ffi::c_void, ptr::NonNull};
/// Result alias for CUDA operations.
pub type Result<T> = core::result::Result<T, CudaBackendError>;
/// Errors surfaced by the CUDA backend wrappers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CudaBackendError {
    /// GPU support was not compiled in or deliberately skipped.
    Unavailable,
    /// The invocation failed local input validation before calling CUDA.
    InvalidInput(&'static str),
    /// The invocation was passed mismatched or out-of-bounds buffers.
    ShapeMismatch {
        /// Expected element count for the CUDA kernel invocation (saturates at `u32::MAX`).
        expected: u32,
        /// Actual number of elements supplied by the caller (saturates at `u32::MAX`).
        got: u32,
    },
    /// Underlying CUDA call returned an error code.
    #[cfg_attr(
        all(
            not(test),
            not(feature = "dev-tools"),
            any(not(feature = "fastpq-gpu"), fastpq_cuda_unavailable)
        ),
        expect(
            dead_code,
            reason = "only the linked CUDA runtime reports raw error codes"
        )
    )]
    Cuda {
        /// Raw CUDA error code forwarded from the runtime.
        code: u32,
    },
}
impl fmt::Display for CudaBackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => write!(f, "GPU backend unavailable"),
            Self::InvalidInput(message) => f.write_str(message),
            Self::ShapeMismatch { expected, got } => {
                write!(f, "buffer length mismatch (expected {expected}, got {got})")
            }
            Self::Cuda { code } => write!(f, "cudaError_t({code})"),
        }
    }
}
impl std::error::Error for CudaBackendError {}
#[cfg(all(test, feature = "fastpq-gpu"))]
const POSEIDON_STATE_WIDTH: usize = 3;
#[cfg(all(test, feature = "fastpq-gpu"))]
const POSEIDON_RATE: usize = 2;
#[cfg(feature = "fastpq-gpu")]
#[repr(C)]
#[derive(Clone, Copy)]
struct Bn254PoseidonCudaSlice {
    offset: u32,
    len: u32,
}
#[cfg(all(test, feature = "fastpq-gpu"))]
type CompletionHook = Box<dyn FnOnce(&mut [u64]) + Send>;

#[cfg(feature = "fastpq-gpu")]
pub(crate) struct PendingCudaDispatch {
    handle: Option<NonNull<c_void>>,
    output_len: usize,
    #[cfg(test)]
    wait_hook: Option<CompletionHook>,
}
#[cfg(feature = "fastpq-gpu")]
impl PendingCudaDispatch {
    fn new(handle: *mut c_void, output_len: usize) -> Result<Self> {
        let handle = NonNull::new(handle).ok_or(CudaBackendError::Unavailable)?;
        Ok(Self {
            handle: Some(handle),
            output_len,
            #[cfg(test)]
            wait_hook: None,
        })
    }

    #[cfg(test)]
    pub(crate) fn from_wait_hook(
        output_len: usize,
        wait_hook: impl FnOnce(&mut [u64]) + Send + 'static,
    ) -> Self {
        Self {
            handle: None,
            output_len,
            wait_hook: Some(Box::new(wait_hook)),
        }
    }

    fn finish(&mut self, output: &mut [u64]) -> Result<()> {
        if output.len() != self.output_len {
            return Err(CudaBackendError::ShapeMismatch {
                expected: usize_to_u32(self.output_len),
                got: usize_to_u32(output.len()),
            });
        }
        #[cfg(test)]
        if let Some(wait_hook) = self.wait_hook.take() {
            wait_hook(output);
            return Ok(());
        }
        let handle = self
            .handle
            .take()
            .expect("pending CUDA dispatch handle should be live until wait");
        native::pending_wait(handle.as_ptr(), output)
    }

    pub(crate) fn wait(mut self, output: &mut [u64]) -> Result<()> {
        self.finish(output)
    }
}
#[cfg(feature = "fastpq-gpu")]
impl Drop for PendingCudaDispatch {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = native::pending_discard(handle.as_ptr());
        }
    }
}
#[cfg(all(feature = "fastpq-gpu", not(fastpq_cuda_unavailable)))]
#[allow(unsafe_code)]
mod native {
    use super::{Bn254PoseidonCudaSlice, CudaBackendError, Result};
    use crate::bn254::BN254_LIMBS;
    #[cfg(test)]
    use crate::trace::PoseidonColumnSlice;
    use core::{ffi::c_void, ptr};
    #[link(name = "fastpq_cuda", kind = "static")]
    unsafe extern "C" {
        fn fastpq_cuda_backend_quarantined_cuda() -> i32;
        fn fastpq_pending_wait_cuda(
            handle: *mut c_void,
            output: *mut u64,
            output_len: usize,
        ) -> i32;
        #[cfg(test)]
        fn fastpq_test_wait_timeout_cuda(timeout_ms: u32) -> i32;
        fn fastpq_fft_async_submit_cuda(
            elements: *mut u64,
            column_count: usize,
            log_size: u32,
            root: u64,
            out_handle: *mut *mut c_void,
        ) -> i32;
        fn fastpq_ifft_async_submit_cuda(
            elements: *mut u64,
            column_count: usize,
            log_size: u32,
            root: u64,
            out_handle: *mut *mut c_void,
        ) -> i32;
        fn fastpq_lde_async_submit_cuda(
            coeffs: *const u64,
            column_count: usize,
            trace_log: u32,
            blowup_log: u32,
            lde_root: u64,
            coset: u64,
            out: *mut u64,
            out_handle: *mut *mut c_void,
        ) -> i32;
        #[cfg(any(test, feature = "dev-tools"))]
        fn fastpq_bn254_fft_cuda(
            elements: *mut u64,
            column_count: usize,
            log_size: u32,
            stage_twiddles: *const u64,
            stage_twiddle_len: usize,
        ) -> i32;
        #[cfg(any(test, feature = "dev-tools"))]
        fn fastpq_bn254_lde_cuda(
            coeffs: *const u64,
            column_count: usize,
            trace_log: u32,
            blowup_log: u32,
            stage_twiddles: *const u64,
            stage_twiddle_len: usize,
            coset: *const u64,
            out: *mut u64,
        ) -> i32;
        fn fastpq_digest384_hash_frames_v1_cuda(
            words: *const u64,
            word_count: usize,
            descriptors: *const u64,
            frame_count: usize,
            parameters: *const u64,
            parameter_count: usize,
            output: *mut u64,
        ) -> i32;
        fn fastpq_poseidon_permute_cuda(states: *mut u64, state_count: usize) -> i32;
        #[cfg(test)]
        fn fastpq_poseidon_hash_columns_cuda(
            payloads: *const u64,
            slices: *const PoseidonColumnSlice,
            column_count: usize,
            block_count: usize,
            out_states: *mut u64,
        ) -> i32;
        fn fastpq_bn254_poseidon_hash_words_cuda(
            words: *const u64,
            word_count: usize,
            slices: *const Bn254PoseidonCudaSlice,
            batch_count: usize,
            round_constants: *const u64,
            round_constant_len: usize,
            mds: *const u64,
            mds_len: usize,
            out_hashes: *mut u64,
        ) -> i32;
    }
    #[inline]
    fn map_cuda(code: i32) -> Result<()> {
        match code {
            0 => Ok(()),
            other => Err(CudaBackendError::Cuda {
                code: other.cast_unsigned(),
            }),
        }
    }
    pub(super) fn backend_quarantined() -> bool {
        // SAFETY: this read-only native status probe has no arguments and does
        // not access caller-owned memory.
        unsafe { fastpq_cuda_backend_quarantined_cuda() != 0 }
    }
    pub(super) fn pending_wait(handle: *mut c_void, output: &mut [u64]) -> Result<()> {
        // SAFETY: the caller passes a live handle and an output slice whose shape was validated
        // against the dispatch before crossing the FFI boundary.
        let code = unsafe { fastpq_pending_wait_cuda(handle, output.as_mut_ptr(), output.len()) };
        map_cuda(code)
    }
    pub(super) fn pending_discard(handle: *mut c_void) -> Result<()> {
        // SAFETY: a null output with zero length asks the native owner to wait and discard its
        // staged output before destroying the handle.
        let code = unsafe { fastpq_pending_wait_cuda(handle, ptr::null_mut(), 0) };
        map_cuda(code)
    }
    #[cfg(test)]
    pub(super) fn test_wait_timeout(timeout_ms: u32) -> Result<()> {
        let code = unsafe { fastpq_test_wait_timeout_cuda(timeout_ms) };
        map_cuda(code)
    }
    pub(super) fn fft_submit(
        elements: &mut [u64],
        column_count: usize,
        log_size: u32,
        root: u64,
    ) -> Result<*mut c_void> {
        let mut handle = ptr::null_mut();
        // SAFETY: the caller validated the dense buffer shape and the out-handle pointer is valid.
        let code = unsafe {
            fastpq_fft_async_submit_cuda(
                elements.as_mut_ptr(),
                column_count,
                log_size,
                root,
                &raw mut handle,
            )
        };
        map_cuda(code)?;
        Ok(handle)
    }
    pub(super) fn ifft_submit(
        elements: &mut [u64],
        column_count: usize,
        log_size: u32,
        root: u64,
    ) -> Result<*mut c_void> {
        let mut handle = ptr::null_mut();
        // SAFETY: the caller validated the dense buffer shape and the out-handle pointer is valid.
        let code = unsafe {
            fastpq_ifft_async_submit_cuda(
                elements.as_mut_ptr(),
                column_count,
                log_size,
                root,
                &raw mut handle,
            )
        };
        map_cuda(code)?;
        Ok(handle)
    }
    pub(super) fn lde_submit(
        coeffs: &[u64],
        column_count: usize,
        trace_log: u32,
        blowup_log: u32,
        lde_root: u64,
        coset: u64,
        out: &mut [u64],
    ) -> Result<*mut c_void> {
        let mut handle = ptr::null_mut();
        // SAFETY: the caller validated the dense coefficient and evaluation buffers.
        let code = unsafe {
            fastpq_lde_async_submit_cuda(
                coeffs.as_ptr(),
                column_count,
                trace_log,
                blowup_log,
                lde_root,
                coset,
                out.as_mut_ptr(),
                &raw mut handle,
            )
        };
        map_cuda(code)?;
        Ok(handle)
    }
    #[cfg(any(test, feature = "dev-tools"))]
    pub(super) fn bn254_fft(
        elements: &mut [u64],
        column_count: usize,
        log_size: u32,
        stage_twiddles: &[[u64; BN254_LIMBS]],
    ) -> Result<()> {
        let stage_twiddle_len =
            stage_twiddles
                .len()
                .checked_mul(BN254_LIMBS)
                .ok_or(CudaBackendError::InvalidInput(
                    "BN254 twiddle limb length exceeds platform limits",
                ))?;
        // SAFETY: the caller validated the dense BN254 buffer shape and twiddle table length.
        let code = unsafe {
            fastpq_bn254_fft_cuda(
                elements.as_mut_ptr(),
                column_count,
                log_size,
                stage_twiddles.as_ptr().cast::<u64>(),
                stage_twiddle_len,
            )
        };
        map_cuda(code)
    }
    #[cfg(any(test, feature = "dev-tools"))]
    pub(super) fn bn254_lde(
        coeffs: &[u64],
        column_count: usize,
        trace_log: u32,
        blowup_log: u32,
        stage_twiddles: &[[u64; BN254_LIMBS]],
        coset: &[u64; BN254_LIMBS],
        out: &mut [u64],
    ) -> Result<()> {
        let stage_twiddle_len =
            stage_twiddles
                .len()
                .checked_mul(BN254_LIMBS)
                .ok_or(CudaBackendError::InvalidInput(
                    "BN254 twiddle limb length exceeds platform limits",
                ))?;
        // SAFETY: the caller validated the dense BN254 buffers, twiddle table, and coset limbs.
        let code = unsafe {
            fastpq_bn254_lde_cuda(
                coeffs.as_ptr(),
                column_count,
                trace_log,
                blowup_log,
                stage_twiddles.as_ptr().cast::<u64>(),
                stage_twiddle_len,
                coset.as_ptr(),
                out.as_mut_ptr(),
            )
        };
        map_cuda(code)
    }
    pub(super) fn poseidon_permute(states: &mut [u64], state_count: usize) -> Result<()> {
        // SAFETY: the caller validated the state buffer width and passes a live mutable slice.
        let code = unsafe { fastpq_poseidon_permute_cuda(states.as_mut_ptr(), state_count) };
        map_cuda(code)
    }
    #[cfg(test)]
    pub(super) fn poseidon_hash_columns(
        payloads: &[u64],
        slices: &[PoseidonColumnSlice],
        column_count: usize,
        block_count: usize,
        out: &mut [u64],
    ) -> Result<()> {
        // SAFETY: the caller validated payload/slice/output lengths and passes stable slices.
        let code = unsafe {
            fastpq_poseidon_hash_columns_cuda(
                payloads.as_ptr(),
                slices.as_ptr(),
                column_count,
                block_count,
                out.as_mut_ptr(),
            )
        };
        map_cuda(code)
    }
    pub(super) fn digest384_hash_frames_v1(
        words: &[u64],
        descriptors: &[u64],
        frame_count: usize,
        output: &mut [u64],
    ) -> Result<()> {
        let parameters = crate::digest384_gpu::digest384_gpu_parameters_v1();
        // SAFETY: only the bounded canonical staging owner constructs these
        // buffers; descriptor ranges and six-word output shape are checked.
        // Native completion or quarantine takes ownership of every async copy
        // before this synchronous call returns.
        let code = unsafe {
            fastpq_digest384_hash_frames_v1_cuda(
                words.as_ptr(),
                words.len(),
                descriptors.as_ptr(),
                frame_count,
                parameters.as_ptr(),
                parameters.len(),
                output.as_mut_ptr(),
            )
        };
        map_cuda(code)
    }
    pub(super) fn bn254_poseidon_hash_words(
        words: &[u64],
        slices: &[Bn254PoseidonCudaSlice],
        round_constants: &[u64],
        mds: &[u64],
        out: &mut [u64],
    ) -> Result<()> {
        // SAFETY: the caller validated descriptor ranges and output shape and passes stable slices.
        let code = unsafe {
            fastpq_bn254_poseidon_hash_words_cuda(
                words.as_ptr(),
                words.len(),
                slices.as_ptr(),
                slices.len(),
                round_constants.as_ptr(),
                round_constants.len(),
                mds.as_ptr(),
                mds.len(),
                out.as_mut_ptr(),
            )
        };
        map_cuda(code)
    }
}
#[cfg(any(not(feature = "fastpq-gpu"), fastpq_cuda_unavailable))]
mod native {
    #[cfg(feature = "fastpq-gpu")]
    use super::Bn254PoseidonCudaSlice;
    use super::{CudaBackendError, Result};
    #[cfg(any(test, feature = "dev-tools"))]
    use crate::bn254::BN254_LIMBS;
    #[cfg(all(test, feature = "fastpq-gpu"))]
    use crate::trace::PoseidonColumnSlice;
    #[cfg(feature = "fastpq-gpu")]
    use core::ffi::c_void;
    #[cfg(any(test, feature = "fastpq-gpu"))]
    pub(super) const fn backend_quarantined() -> bool {
        false
    }
    #[cfg(feature = "fastpq-gpu")]
    pub(super) fn pending_wait(_handle: *mut c_void, _output: &mut [u64]) -> Result<()> {
        Err(CudaBackendError::Unavailable)
    }
    #[cfg(feature = "fastpq-gpu")]
    pub(super) fn pending_discard(_handle: *mut c_void) -> Result<()> {
        Err(CudaBackendError::Unavailable)
    }
    #[cfg(test)]
    pub(super) fn test_wait_timeout(_timeout_ms: u32) -> Result<()> {
        Err(CudaBackendError::Unavailable)
    }
    #[cfg(feature = "fastpq-gpu")]
    pub(super) fn fft_submit(
        _elements: &mut [u64],
        _column_count: usize,
        _log_size: u32,
        _root: u64,
    ) -> Result<*mut c_void> {
        Err(CudaBackendError::Unavailable)
    }
    #[cfg(feature = "fastpq-gpu")]
    pub(super) fn ifft_submit(
        _elements: &mut [u64],
        _column_count: usize,
        _log_size: u32,
        _root: u64,
    ) -> Result<*mut c_void> {
        Err(CudaBackendError::Unavailable)
    }
    #[cfg(feature = "fastpq-gpu")]
    pub(super) fn lde_submit(
        _coeffs: &[u64],
        _column_count: usize,
        _trace_log: u32,
        _blowup_log: u32,
        _lde_root: u64,
        _coset: u64,
        _out: &mut [u64],
    ) -> Result<*mut c_void> {
        Err(CudaBackendError::Unavailable)
    }
    #[cfg(any(test, feature = "dev-tools"))]
    pub(super) fn bn254_fft(
        _elements: &mut [u64],
        _column_count: usize,
        _log_size: u32,
        _stage_twiddles: &[[u64; BN254_LIMBS]],
    ) -> Result<()> {
        Err(CudaBackendError::Unavailable)
    }
    #[cfg(any(test, feature = "dev-tools"))]
    pub(super) fn bn254_lde(
        _coeffs: &[u64],
        _column_count: usize,
        _trace_log: u32,
        _blowup_log: u32,
        _stage_twiddles: &[[u64; BN254_LIMBS]],
        _coset: &[u64; BN254_LIMBS],
        _out: &mut [u64],
    ) -> Result<()> {
        Err(CudaBackendError::Unavailable)
    }
    #[cfg(feature = "fastpq-gpu")]
    pub(super) fn poseidon_permute(_states: &mut [u64], _state_count: usize) -> Result<()> {
        Err(CudaBackendError::Unavailable)
    }
    #[cfg(all(test, feature = "fastpq-gpu"))]
    pub(super) fn poseidon_hash_columns(
        _payloads: &[u64],
        _slices: &[PoseidonColumnSlice],
        _column_count: usize,
        _block_count: usize,
        _out: &mut [u64],
    ) -> Result<()> {
        Err(CudaBackendError::Unavailable)
    }
    #[cfg(feature = "fastpq-gpu")]
    pub(super) fn digest384_hash_frames_v1(
        _words: &[u64],
        _descriptors: &[u64],
        _frame_count: usize,
        _output: &mut [u64],
    ) -> Result<()> {
        Err(CudaBackendError::Unavailable)
    }
    #[cfg(feature = "fastpq-gpu")]
    pub(super) fn bn254_poseidon_hash_words(
        _words: &[u64],
        _slices: &[Bn254PoseidonCudaSlice],
        _round_constants: &[u64],
        _mds: &[u64],
        _out: &mut [u64],
    ) -> Result<()> {
        Err(CudaBackendError::Unavailable)
    }
}
#[cfg(feature = "fastpq-gpu")]
pub(crate) fn digest384_hash_frames_v1(
    staged: &crate::digest384_gpu::StagedDigest384V1,
    output: &mut [u64],
) -> Result<()> {
    if output.len() != staged.frame_count * 6 {
        return Err(CudaBackendError::InvalidInput(
            "six-lane CUDA output shape mismatch",
        ));
    }
    native::digest384_hash_frames_v1(
        &staged.words,
        &staged.descriptors,
        staged.frame_count,
        output,
    )
}
#[cfg(any(test, feature = "fastpq-gpu"))]
pub(crate) fn backend_quarantined() -> bool {
    native::backend_quarantined()
}
#[cfg(any(feature = "fastpq-gpu", test))]
fn validate_dense(buffer_len: usize, column_count: usize, log_size: u32) -> Result<(usize, usize)> {
    let extent = 1usize
        .checked_shl(log_size)
        .ok_or(CudaBackendError::Unavailable)?;
    let expected = column_count
        .checked_mul(extent)
        .ok_or(CudaBackendError::Unavailable)?;
    if buffer_len != expected {
        return Err(CudaBackendError::ShapeMismatch {
            expected: usize_to_u32(expected),
            got: usize_to_u32(buffer_len),
        });
    }
    Ok((extent, expected))
}
#[cfg(any(test, feature = "dev-tools"))]
fn validate_bn254_dense(
    buffer_len: usize,
    column_count: usize,
    log_size: u32,
) -> Result<(usize, usize)> {
    let extent = 1usize
        .checked_shl(log_size)
        .ok_or(CudaBackendError::Unavailable)?;
    let expected = column_count
        .checked_mul(extent)
        .and_then(|value| value.checked_mul(BN254_LIMBS))
        .ok_or(CudaBackendError::Unavailable)?;
    if buffer_len != expected {
        return Err(CudaBackendError::ShapeMismatch {
            expected: usize_to_u32(expected),
            got: usize_to_u32(buffer_len),
        });
    }
    Ok((extent, expected))
}
fn usize_to_u32(value: usize) -> u32 {
    let capped = value.min(u32::MAX as usize);
    u32::try_from(capped).unwrap_or(u32::MAX)
}
fn validate_positive_blowup(blowup_log: u32, message: &'static str) -> Result<()> {
    if blowup_log == 0 {
        return Err(CudaBackendError::InvalidInput(message));
    }
    Ok(())
}
#[cfg(feature = "fastpq-gpu")]
pub(crate) fn fastpq_fft_submit(
    elements: &mut [u64],
    column_count: usize,
    log_size: u32,
    root: u64,
) -> Result<PendingCudaDispatch> {
    validate_dense(elements.len(), column_count, log_size)?;
    PendingCudaDispatch::new(
        native::fft_submit(elements, column_count, log_size, root)?,
        elements.len(),
    )
}
#[cfg(feature = "fastpq-gpu")]
pub(crate) fn fastpq_ifft_submit(
    elements: &mut [u64],
    column_count: usize,
    log_size: u32,
    root: u64,
) -> Result<PendingCudaDispatch> {
    validate_dense(elements.len(), column_count, log_size)?;
    PendingCudaDispatch::new(
        native::ifft_submit(elements, column_count, log_size, root)?,
        elements.len(),
    )
}
#[cfg(feature = "fastpq-gpu")]
pub(crate) fn fastpq_lde_submit(
    coeffs: &[u64],
    column_count: usize,
    trace_log: u32,
    blowup_log: u32,
    lde_root: u64,
    coset: u64,
    out: &mut [u64],
) -> Result<PendingCudaDispatch> {
    validate_positive_blowup(blowup_log, "LDE requires a positive blowup factor")?;
    let (trace_len, expected_coeffs) = validate_dense(coeffs.len(), column_count, trace_log)?;
    let eval_extent_log = trace_log
        .checked_add(blowup_log)
        .ok_or(CudaBackendError::Unavailable)?;
    let (eval_len, expected_out) = validate_dense(out.len(), column_count, eval_extent_log)?;
    debug_assert_eq!(trace_len << blowup_log, eval_len);
    let _ = expected_coeffs;
    let _ = expected_out;
    PendingCudaDispatch::new(
        native::lde_submit(
            coeffs,
            column_count,
            trace_log,
            blowup_log,
            lde_root,
            coset,
            out,
        )?,
        out.len(),
    )
}
#[cfg(any(test, feature = "dev-tools"))]
/// Safe wrapper for the BN254 forward FFT (column-major canonical limbs).
///
/// # Errors
///
/// Returns [`CudaBackendError::ShapeMismatch`] when `elements` does not match the expected dense
/// canonical-limb layout, [`CudaBackendError::InvalidInput`] when `log_size` is unsupported, or
/// propagates [`CudaBackendError::Unavailable`] / [`CudaBackendError::Cuda`] from the CUDA backend.
pub fn fastpq_bn254_fft(elements: &mut [u64], column_count: usize, log_size: u32) -> Result<()> {
    validate_bn254_dense(elements.len(), column_count, log_size)?;
    bn254::validate_canonical_limbs(elements).map_err(CudaBackendError::InvalidInput)?;
    let twiddles = bn254::stage_twiddles_limbs(log_size).map_err(CudaBackendError::InvalidInput)?;
    native::bn254_fft(elements, column_count, log_size, &twiddles)
}
#[cfg(any(test, feature = "dev-tools"))]
/// Safe wrapper for the BN254 coset LDE (column-major canonical limbs).
///
/// # Errors
///
/// Returns [`CudaBackendError::ShapeMismatch`] when the coefficient or evaluation buffers do not
/// match the expected canonical-limb layout, [`CudaBackendError::InvalidInput`] when the trace
/// domain, positive blowup requirement, or coset are invalid, or propagates
/// [`CudaBackendError::Unavailable`] /
/// [`CudaBackendError::Cuda`] from the CUDA backend.
pub fn fastpq_bn254_lde(
    coeffs: &[u64],
    column_count: usize,
    trace_log: u32,
    blowup_log: u32,
    coset: [u64; BN254_LIMBS],
    out: &mut [u64],
) -> Result<()> {
    validate_positive_blowup(blowup_log, "BN254 LDE requires a positive blowup factor")?;
    let _ = validate_bn254_dense(coeffs.len(), column_count, trace_log)?;
    bn254::validate_canonical_limbs(coeffs).map_err(CudaBackendError::InvalidInput)?;
    let eval_log = trace_log
        .checked_add(blowup_log)
        .ok_or(CudaBackendError::Unavailable)?;
    let _ = validate_bn254_dense(out.len(), column_count, eval_log)?;
    let coset_scalar =
        bn254::scalar_from_canonical_limbs(&coset).map_err(CudaBackendError::InvalidInput)?;
    let canonical_coset = bn254::scalar_to_canonical_limbs(&coset_scalar);
    let twiddles = bn254::stage_twiddles_limbs(eval_log).map_err(CudaBackendError::InvalidInput)?;
    native::bn254_lde(
        coeffs,
        column_count,
        trace_log,
        blowup_log,
        &twiddles,
        &canonical_coset,
        out,
    )
}
#[cfg(feature = "fastpq-gpu")]
fn validate_poseidon_states(len: usize) -> Result<usize> {
    const STATE_WIDTH: usize = 3;
    if !len.is_multiple_of(STATE_WIDTH) {
        let expected = (len.div_ceil(STATE_WIDTH))
            .saturating_mul(STATE_WIDTH)
            .min(u32::MAX as usize);
        let expected_u32 =
            u32::try_from(expected).expect("saturated Poseidon state count must fit in u32");
        let got_u32 = u32::try_from(len.min(u32::MAX as usize))
            .expect("saturated Poseidon state count must fit in u32");
        return Err(CudaBackendError::ShapeMismatch {
            expected: expected_u32,
            got: got_u32,
        });
    }
    Ok(len / STATE_WIDTH)
}
/// Safe wrapper for the Poseidon permutation over a batch of states.
#[cfg(feature = "fastpq-gpu")]
///
/// # Errors
///
/// Returns [`CudaBackendError::ShapeMismatch`] when the input slice does not consist of whole
/// Poseidon states, or propagates [`CudaBackendError::Unavailable`] / [`CudaBackendError::Cuda`]
/// from the underlying CUDA kernels.
pub fn fastpq_poseidon_permute(states: &mut [u64]) -> Result<()> {
    if states.is_empty() {
        return Ok(());
    }
    let state_count = validate_poseidon_states(states.len())?;
    native::poseidon_permute(states, state_count)
}
#[cfg(all(test, feature = "fastpq-gpu"))]
fn checked_poseidon_slice_end(offset: usize, len: usize) -> Result<usize> {
    offset
        .checked_add(len)
        .ok_or(CudaBackendError::InvalidInput(
            "Poseidon column slice range overflows",
        ))
}
#[cfg(all(test, feature = "fastpq-gpu"))]
fn validate_poseidon_column_layout(
    payload_len: usize,
    slices: &[PoseidonColumnSlice],
    column_count: usize,
    block_count: usize,
) -> Result<()> {
    if slices.len() != column_count {
        return Err(CudaBackendError::ShapeMismatch {
            expected: usize_to_u32(column_count),
            got: usize_to_u32(slices.len()),
        });
    }
    let per_column_elements =
        block_count
            .checked_mul(POSEIDON_RATE)
            .ok_or(CudaBackendError::InvalidInput(
                "Poseidon column extent exceeds host address width",
            ))?;
    if let Some(mismatch) = slices
        .iter()
        .find(|slice| slice.len() != per_column_elements)
    {
        return Err(CudaBackendError::ShapeMismatch {
            expected: usize_to_u32(per_column_elements),
            got: usize_to_u32(mismatch.len()),
        });
    }
    let expected_payload =
        column_count
            .checked_mul(per_column_elements)
            .ok_or(CudaBackendError::InvalidInput(
                "Poseidon payload extent exceeds host address width",
            ))?;
    if payload_len != expected_payload {
        return Err(CudaBackendError::ShapeMismatch {
            expected: usize_to_u32(expected_payload),
            got: usize_to_u32(payload_len),
        });
    }
    let mut expected_offset = 0usize;
    for slice in slices {
        let end = checked_poseidon_slice_end(slice.offset(), slice.len())?;
        if end > payload_len {
            return Err(CudaBackendError::InvalidInput(
                "Poseidon column slice exceeds flattened payload buffer",
            ));
        }
        if slice.offset() != expected_offset {
            return Err(CudaBackendError::InvalidInput(
                "Poseidon column slices must be contiguous and ordered",
            ));
        }
        expected_offset = end;
    }
    Ok(())
}
#[cfg(all(test, feature = "fastpq-gpu"))]
/// Validate and dispatch a flattened batch of domain-separated Poseidon columns.
///
/// # Errors
///
/// Returns [`CudaBackendError::InvalidInput`] when any descriptor is out of bounds or the
/// descriptors are not the canonical contiguous layout, [`CudaBackendError::ShapeMismatch`] when
/// counts or extents differ, or propagates a CUDA runtime failure.
pub fn fastpq_poseidon_hash_columns(
    payloads: &[u64],
    slices: &[PoseidonColumnSlice],
    column_count: usize,
    block_count: usize,
    out: &mut [u64],
) -> Result<()> {
    if payloads.is_empty() || out.is_empty() || column_count == 0 || block_count == 0 {
        return Err(CudaBackendError::Unavailable);
    }
    validate_poseidon_column_layout(payloads.len(), slices, column_count, block_count)?;
    let expected_states = column_count
        .checked_mul(POSEIDON_STATE_WIDTH)
        .ok_or(CudaBackendError::Unavailable)?;
    if out.len() != expected_states {
        return Err(CudaBackendError::ShapeMismatch {
            expected: usize_to_u32(expected_states),
            got: usize_to_u32(out.len()),
        });
    }
    native::poseidon_hash_columns(payloads, slices, column_count, block_count, out)
}
#[cfg(feature = "fastpq-gpu")]
pub(crate) fn fastpq_bn254_poseidon_hash_words(
    words: &[u64],
    slices: &[Bn254PoseidonBatchSlice],
) -> Result<Vec<[u8; 32]>> {
    if slices.is_empty() {
        return Ok(Vec::new());
    }
    let mut cuda_slices = Vec::with_capacity(slices.len());
    for slice in slices {
        let end = slice
            .offset()
            .checked_add(slice.len())
            .ok_or(CudaBackendError::InvalidInput(
                "BN254 Poseidon slice range overflows",
            ))?;
        if end > words.len() {
            return Err(CudaBackendError::InvalidInput(
                "BN254 Poseidon slice exceeds flattened word buffer",
            ));
        }
        cuda_slices.push(Bn254PoseidonCudaSlice {
            offset: u32::try_from(slice.offset()).map_err(|_| {
                CudaBackendError::InvalidInput("BN254 Poseidon word offset exceeds u32::MAX")
            })?,
            len: u32::try_from(slice.len()).map_err(|_| {
                CudaBackendError::InvalidInput("BN254 Poseidon word length exceeds u32::MAX")
            })?,
        });
    }
    let params = bn254_poseidon_width3_params();
    let staged_words = if words.is_empty() { &[0u64][..] } else { words };
    let output_len =
        slices
            .len()
            .checked_mul(BN254_LIMBS)
            .ok_or(CudaBackendError::InvalidInput(
                "BN254 Poseidon output length overflows",
            ))?;
    let mut output = vec![0u64; output_len];
    native::bn254_poseidon_hash_words(
        staged_words,
        &cuda_slices,
        &params.round_constants,
        &params.mds,
        &mut output,
    )?;
    Ok(output
        .as_chunks::<BN254_LIMBS>()
        .0
        .iter()
        .map(|limbs| bn254_limbs_to_bytes(limbs.as_slice()))
        .collect())
}
#[cfg(test)]
mod tests {
    use super::{
        CudaBackendError, fastpq_bn254_fft, fastpq_bn254_lde, usize_to_u32, validate_bn254_dense,
        validate_dense,
    };
    #[cfg(feature = "fastpq-gpu")]
    use super::{fastpq_poseidon_hash_columns, fastpq_poseidon_permute, validate_poseidon_states};
    use crate::bn254::{
        BN254_LIMBS, canonical_to_scalars, cpu_fft, cpu_lde, sample_columns, sample_coset,
        scalar_from_canonical_limbs, scalars_to_canonical, stage_twiddles_scalars,
    };
    use iroha_zkp_halo2::Bn254Scalar;

    // Hardware qualification must opt into failing on unavailable/broken CUDA;
    // developer runs without a GPU retain the optional-backend test behavior.
    fn cuda_test_succeeded(result: super::Result<()>, required: bool, context: &str) -> bool {
        match result {
            Ok(()) => true,
            Err(err @ (CudaBackendError::Unavailable | CudaBackendError::Cuda { .. }))
                if !required =>
            {
                eprintln!("skipping {context}: {err}");
                false
            }
            Err(err) => panic!("{context} failed: {err}"),
        }
    }

    #[test]
    fn cuda_test_requirement_fails_closed_on_unavailable_or_faulted_backends() {
        assert!(cuda_test_succeeded(Ok(()), true, "test"));
        for error in [
            CudaBackendError::Unavailable,
            CudaBackendError::Cuda { code: 35 },
            CudaBackendError::Cuda { code: 700 },
        ] {
            assert!(!cuda_test_succeeded(Err(error), false, "test"));
            assert!(
                std::panic::catch_unwind(|| {
                    cuda_test_succeeded(Err(error), true, "required test")
                })
                .is_err()
            );
        }
        assert!(
            std::panic::catch_unwind(|| {
                cuda_test_succeeded(
                    Err(CudaBackendError::InvalidInput("bad input")),
                    false,
                    "test",
                )
            })
            .is_err()
        );
    }
    #[test]
    fn validate_bn254_dense_requires_full_limb_columns() {
        let err = validate_bn254_dense(3, 1, 0).expect_err("shape mismatch");
        assert_eq!(
            err,
            CudaBackendError::ShapeMismatch {
                expected: usize_to_u32(4),
                got: usize_to_u32(3),
            }
        );
    }
    #[test]
    fn validate_dense_reports_shape_mismatch_and_overflow() {
        let err = validate_dense(7, 2, 2).expect_err("shape mismatch");
        assert_eq!(
            err,
            CudaBackendError::ShapeMismatch {
                expected: 8,
                got: 7,
            }
        );
        let err = validate_dense(0, usize::MAX, 2).expect_err("overflow");
        assert_eq!(err, CudaBackendError::Unavailable);
        let err = validate_dense(0, 1, usize::BITS).expect_err("invalid shift");
        assert_eq!(err, CudaBackendError::Unavailable);
    }
    #[test]
    fn usize_to_u32_saturates_reported_lengths() {
        assert_eq!(usize_to_u32(0), 0);
        assert_eq!(usize_to_u32(u32::MAX as usize), u32::MAX);
        assert_eq!(usize_to_u32((u32::MAX as usize) + 1), u32::MAX);
        assert_eq!(usize_to_u32(usize::MAX), u32::MAX);
    }
    #[test]
    fn bn254_lde_rejects_zero_blowup_before_backend_call() {
        let bn254_coeffs = vec![0u64; BN254_LIMBS * 2];
        let mut bn254_out = vec![0u64; BN254_LIMBS * 2];
        assert_eq!(
            fastpq_bn254_lde(&bn254_coeffs, 1, 1, 0, sample_coset(), &mut bn254_out,),
            Err(CudaBackendError::InvalidInput(
                "BN254 LDE requires a positive blowup factor"
            ))
        );
    }
    #[cfg(feature = "fastpq-gpu")]
    #[test]
    fn validate_poseidon_states_reports_padded_shape() {
        assert_eq!(validate_poseidon_states(0), Ok(0));
        assert_eq!(validate_poseidon_states(3), Ok(1));
        assert_eq!(
            validate_poseidon_states(4),
            Err(CudaBackendError::ShapeMismatch {
                expected: 6,
                got: 4,
            })
        );
    }
    #[cfg(feature = "fastpq-gpu")]
    #[test]
    fn bn254_poseidon_words_rejects_out_of_bounds_slice_before_backend_call() {
        let err = super::fastpq_bn254_poseidon_hash_words(
            &[1, 2],
            &[crate::bn254_poseidon::Bn254PoseidonBatchSlice::new(1, 2)],
        )
        .expect_err("out-of-bounds slice rejected");
        assert!(matches!(err, CudaBackendError::InvalidInput(_)));
    }
    #[cfg(feature = "fastpq-gpu")]
    #[test]
    fn bn254_poseidon_words_rejects_overflowing_slice_before_backend_call() {
        let err = super::fastpq_bn254_poseidon_hash_words(
            &[],
            &[crate::bn254_poseidon::Bn254PoseidonBatchSlice::new(
                usize::MAX,
                1,
            )],
        )
        .expect_err("overflowing slice rejected");
        assert_eq!(
            err,
            CudaBackendError::InvalidInput("BN254 Poseidon slice range overflows")
        );
    }
    #[cfg(feature = "fastpq-gpu")]
    #[test]
    fn poseidon_permute_rejects_partial_state_before_backend_call() {
        let mut empty = [];
        fastpq_poseidon_permute(&mut empty).expect("empty Poseidon batch is a no-op");
        let mut partial = [1u64, 2, 3, 4, 5];
        let err = fastpq_poseidon_permute(&mut partial).expect_err("partial state rejected");
        assert_eq!(
            err,
            CudaBackendError::ShapeMismatch {
                expected: 6,
                got: 5,
            }
        );
    }
    #[cfg(feature = "fastpq-gpu")]
    #[test]
    fn poseidon_column_cuda_wrapper_rejects_adversarial_metadata_before_backend_call() {
        let domains = ["fastpq:v1:trace:column:a", "fastpq:v1:trace:column:b"];
        let columns = vec![vec![1u64, 2], vec![3u64, 4]];
        let batch = crate::trace::PoseidonColumnBatch::from_domains_and_columns(&domains, &columns)
            .expect("valid batch");
        let payloads = batch.payloads();
        let slices = batch.offsets();
        let mut out = vec![0u64; batch.columns() * 3];
        let err = fastpq_poseidon_hash_columns(
            payloads,
            slices,
            batch.columns() + 1,
            batch.block_count(),
            &mut out,
        )
        .expect_err("column count mismatch rejected");
        assert_eq!(
            err,
            CudaBackendError::ShapeMismatch {
                expected: usize_to_u32(batch.columns() + 1),
                got: usize_to_u32(batch.columns()),
            }
        );
        let err = fastpq_poseidon_hash_columns(
            &payloads[..payloads.len() - 1],
            slices,
            batch.columns(),
            batch.block_count(),
            &mut out,
        )
        .expect_err("truncated payload rejected");
        assert_eq!(
            err,
            CudaBackendError::ShapeMismatch {
                expected: usize_to_u32(payloads.len()),
                got: usize_to_u32(payloads.len() - 1),
            }
        );
        let mut short_out = vec![0u64; batch.columns() * 3 - 1];
        let err = fastpq_poseidon_hash_columns(
            payloads,
            slices,
            batch.columns(),
            batch.block_count(),
            &mut short_out,
        )
        .expect_err("short output rejected");
        assert_eq!(
            err,
            CudaBackendError::ShapeMismatch {
                expected: usize_to_u32(batch.columns() * 3),
                got: usize_to_u32(batch.columns() * 3 - 1),
            }
        );
        let err = fastpq_poseidon_hash_columns(
            payloads,
            slices,
            batch.columns(),
            batch.block_count() + 1,
            &mut out,
        )
        .expect_err("block count mismatch rejected");
        assert_eq!(
            err,
            CudaBackendError::ShapeMismatch {
                expected: usize_to_u32((batch.block_count() + 1) * 2),
                got: usize_to_u32(batch.padded_len()),
            }
        );
    }
    #[cfg(feature = "fastpq-gpu")]
    #[test]
    fn poseidon_column_cuda_wrappers_reject_every_noncanonical_slice_before_backend_call() {
        assert_eq!(
            super::checked_poseidon_slice_end(usize::MAX, 1),
            Err(CudaBackendError::InvalidInput(
                "Poseidon column slice range overflows"
            ))
        );

        let domains = [
            "fastpq:v1:trace:column:a",
            "fastpq:v1:trace:column:b",
            "fastpq:v1:trace:column:c",
        ];
        let columns = vec![vec![1u64, 2], vec![3u64, 4], vec![5u64, 6]];
        let batch = crate::trace::PoseidonColumnBatch::from_domains_and_columns(&domains, &columns)
            .expect("valid batch");
        let two_column_payload_len = batch.offsets()[1].offset() + batch.offsets()[1].len();
        let two_column_payload = &batch.payloads()[..two_column_payload_len];
        let earlier_out_of_bounds = [batch.offsets()[2], batch.offsets()[1]];
        let mut column_out = vec![0u64; 2 * 3];
        assert_eq!(
            fastpq_poseidon_hash_columns(
                two_column_payload,
                &earlier_out_of_bounds,
                2,
                batch.block_count(),
                &mut column_out,
            ),
            Err(CudaBackendError::InvalidInput(
                "Poseidon column slice exceeds flattened payload buffer"
            ))
        );

        let overlapping = [batch.offsets()[0], batch.offsets()[0], batch.offsets()[2]];
        let mut full_out = vec![0u64; 3 * 3];
        assert_eq!(
            fastpq_poseidon_hash_columns(
                batch.payloads(),
                &overlapping,
                3,
                batch.block_count(),
                &mut full_out,
            ),
            Err(CudaBackendError::InvalidInput(
                "Poseidon column slices must be contiguous and ordered"
            ))
        );

        let gapped = [batch.offsets()[0], batch.offsets()[2], batch.offsets()[2]];
        assert_eq!(
            fastpq_poseidon_hash_columns(
                batch.payloads(),
                &gapped,
                3,
                batch.block_count(),
                &mut full_out,
            ),
            Err(CudaBackendError::InvalidInput(
                "Poseidon column slices must be contiguous and ordered"
            ))
        );
    }
    #[test]
    fn cuda_backend_error_display_is_stable() {
        assert_eq!(
            CudaBackendError::Unavailable.to_string(),
            "GPU backend unavailable"
        );
        assert_eq!(
            CudaBackendError::InvalidInput("bad input").to_string(),
            "bad input"
        );
        assert_eq!(
            CudaBackendError::ShapeMismatch {
                expected: 4,
                got: 3,
            }
            .to_string(),
            "buffer length mismatch (expected 4, got 3)"
        );
        assert_eq!(
            CudaBackendError::Cuda { code: 700 }.to_string(),
            "cudaError_t(700)"
        );
    }
    #[test]
    fn fastpq_bn254_lde_rejects_invalid_coset() {
        let coeffs = vec![0u64; BN254_LIMBS << 1];
        let mut out = vec![0u64; BN254_LIMBS << 2];
        let err = fastpq_bn254_lde(
            &coeffs,
            1,
            1,
            1,
            [u64::MAX, u64::MAX, u64::MAX, u64::MAX],
            &mut out,
        )
        .expect_err("invalid coset rejected");
        assert!(matches!(err, CudaBackendError::InvalidInput(_)));
    }
    #[test]
    fn fastpq_bn254_wrappers_reject_noncanonical_inputs_before_backend_call() {
        let mut fft_elements = vec![u64::MAX; BN254_LIMBS * 2];
        let fft_error =
            fastpq_bn254_fft(&mut fft_elements, 1, 1).expect_err("noncanonical FFT input rejected");
        assert!(matches!(fft_error, CudaBackendError::InvalidInput(_)));

        let coeffs = vec![u64::MAX; BN254_LIMBS * 2];
        let mut out = vec![0u64; BN254_LIMBS * 4];
        let lde_error = fastpq_bn254_lde(&coeffs, 1, 1, 1, sample_coset(), &mut out)
            .expect_err("noncanonical LDE input rejected");
        assert!(matches!(lde_error, CudaBackendError::InvalidInput(_)));
    }
    #[test]
    fn fastpq_bn254_wrappers_reject_shape_before_backend_call() {
        let mut dense = vec![0u64; BN254_LIMBS * 2 - 1];
        let err = fastpq_bn254_fft(&mut dense, 1, 1).expect_err("shape mismatch");
        assert_eq!(
            err,
            CudaBackendError::ShapeMismatch {
                expected: usize_to_u32(BN254_LIMBS * 2),
                got: usize_to_u32(BN254_LIMBS * 2 - 1),
            }
        );
        let coeffs = vec![0u64; BN254_LIMBS * 2];
        let mut out = vec![0u64; BN254_LIMBS * 4 - 1];
        let err = fastpq_bn254_lde(&coeffs, 1, 1, 1, sample_coset(), &mut out)
            .expect_err("output shape mismatch");
        assert_eq!(
            err,
            CudaBackendError::ShapeMismatch {
                expected: usize_to_u32(BN254_LIMBS * 4),
                got: usize_to_u32(BN254_LIMBS * 4 - 1),
            }
        );
    }
    #[test]
    fn cuda_wait_timeout_harness_fails_closed_without_wedged_gpu() {
        match super::native::test_wait_timeout(1) {
            Err(CudaBackendError::Cuda { .. }) => {}
            Err(CudaBackendError::Unavailable) => {
                assert!(
                    std::env::var_os("FASTPQ_CUDA_REQUIRE").is_none(),
                    "required CUDA timeout harness backend unavailable"
                );
                eprintln!("skipping CUDA timeout harness: backend unavailable");
            }
            Ok(()) => panic!("timeout harness unexpectedly reported success"),
            Err(err) => panic!("unexpected timeout harness error: {err}"),
        }
    }
    #[test]
    fn fastpq_bn254_fft_matches_cpu_when_backend_available() {
        let log_size = 4;
        let column_count = 2;
        let mut gpu_columns = sample_columns(log_size, column_count);
        let mut cpu_columns: Vec<Vec<Bn254Scalar>> = gpu_columns
            .iter()
            .map(|column| canonical_to_scalars(column))
            .collect();
        let twiddles = stage_twiddles_scalars(log_size).expect("twiddles");
        cpu_fft(&mut cpu_columns, log_size, &twiddles);
        let cpu_expected = scalars_to_canonical(&cpu_columns);
        let mut dense = gpu_columns.concat();
        if !cuda_test_succeeded(
            fastpq_bn254_fft(&mut dense, column_count, log_size),
            std::env::var_os("FASTPQ_CUDA_REQUIRE").is_some(),
            "BN254 CUDA FFT parity test",
        ) {
            return;
        }
        for (column, chunk) in gpu_columns
            .iter_mut()
            .zip(dense.chunks_exact(1usize << log_size << 2))
        {
            column.copy_from_slice(chunk);
        }
        assert_eq!(gpu_columns, cpu_expected);
    }
    #[test]
    fn fastpq_bn254_lde_matches_cpu_when_backend_available() {
        let trace_log = 3;
        let blowup_log = 2;
        let column_count = 2;
        let coeffs = sample_columns(trace_log, column_count);
        let coeff_scalars: Vec<Vec<Bn254Scalar>> = coeffs
            .iter()
            .map(|column| canonical_to_scalars(column))
            .collect();
        let twiddles = stage_twiddles_scalars(trace_log + blowup_log).expect("lde twiddles");
        let coset_limbs = sample_coset();
        let coset = scalar_from_canonical_limbs(&coset_limbs).expect("valid test coset");
        let cpu_eval = cpu_lde(&coeff_scalars, trace_log, blowup_log, &twiddles, coset);
        let cpu_expected = scalars_to_canonical(&cpu_eval);
        let mut out = vec![0u64; column_count * (1usize << (trace_log + blowup_log)) * BN254_LIMBS];
        if !cuda_test_succeeded(
            fastpq_bn254_lde(
                &coeffs.concat(),
                column_count,
                trace_log,
                blowup_log,
                coset_limbs,
                &mut out,
            ),
            std::env::var_os("FASTPQ_CUDA_REQUIRE").is_some(),
            "BN254 CUDA LDE parity test",
        ) {
            return;
        }
        let eval_extent = (1usize << (trace_log + blowup_log)) * BN254_LIMBS;
        let gpu_eval: Vec<Vec<u64>> = out.chunks_exact(eval_extent).map(<[u64]>::to_vec).collect();
        assert_eq!(gpu_eval, cpu_expected);
    }
    #[test]
    fn fastpq_bn254_cuda_transforms_are_repeat_deterministic_when_available() {
        let log_size = 4;
        let column_count = 2;
        let columns = sample_columns(log_size, column_count);
        let mut expected_fft: Option<Vec<u64>> = None;
        for _ in 0..3 {
            let mut dense = columns.concat();
            if !cuda_test_succeeded(
                fastpq_bn254_fft(&mut dense, column_count, log_size),
                std::env::var_os("FASTPQ_CUDA_REQUIRE").is_some(),
                "BN254 CUDA FFT repeat determinism test",
            ) {
                return;
            }
            if let Some(expected) = &expected_fft {
                assert_eq!(
                    &dense, expected,
                    "repeated BN254 CUDA FFT runs must be byte-stable"
                );
            }
            expected_fft = Some(dense);
        }
        let trace_log = 3;
        let blowup_log = 2;
        let coeffs = sample_columns(trace_log, column_count);
        let coset_limbs = sample_coset();
        let mut expected_lde: Option<Vec<u64>> = None;
        for _ in 0..3 {
            let mut out =
                vec![0u64; column_count * (1usize << (trace_log + blowup_log)) * BN254_LIMBS];
            if !cuda_test_succeeded(
                fastpq_bn254_lde(
                    &coeffs.concat(),
                    column_count,
                    trace_log,
                    blowup_log,
                    coset_limbs,
                    &mut out,
                ),
                std::env::var_os("FASTPQ_CUDA_REQUIRE").is_some(),
                "BN254 CUDA LDE repeat determinism test",
            ) {
                return;
            }
            if let Some(expected) = &expected_lde {
                assert_eq!(
                    &out, expected,
                    "repeated BN254 CUDA LDE runs must be byte-stable"
                );
            }
            expected_lde = Some(out);
        }
    }
}
