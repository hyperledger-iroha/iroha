//! Dense trace commitment on Apple silicon. One coset at a time bounds shared staging memory.
//! The host retains the canonical extensions for the quotient and subsequent proof openings.

use crate::{
    field::Fp,
    hash::{Digest, leaf_header},
    ntt::CosetTransforms,
};
use objc2::{
    rc::{Retained, autoreleasepool},
    runtime::ProtocolObject,
};
use objc2_foundation::NSString;
use objc2_metal::{
    MTLBuffer, MTLCommandBuffer, MTLCommandBufferStatus, MTLCommandEncoder, MTLCommandQueue,
    MTLComputeCommandEncoder, MTLComputePipelineState, MTLCreateSystemDefaultDevice, MTLDevice,
    MTLLibrary, MTLResourceOptions, MTLSize,
};
use rayon::prelude::*;
use std::{ffi::c_void, ptr::NonNull, sync::OnceLock};

type Object<T> = Retained<ProtocolObject<T>>;
type Matrix = (Vec<Vec<Fp>>, Vec<Digest>);

struct Engine {
    device: Object<dyn MTLDevice>,
    queue: Object<dyn MTLCommandQueue>,
    extend: Object<dyn MTLComputePipelineState>,
    leaves: Object<dyn MTLComputePipelineState>,
}

impl Engine {
    fn new() -> Option<Self> {
        let device = MTLCreateSystemDefaultDevice()?;
        let queue = device.newCommandQueue()?;
        let source = NSString::from_str(include_str!("stock_commit.metal"));
        let library = device
            .newLibraryWithSource_options_error(&source, None)
            .ok()?;
        let pipeline = |name| {
            let function = library.newFunctionWithName(&NSString::from_str(name))?;
            device
                .newComputePipelineStateWithFunction_error(&function)
                .ok()
        };
        let extend = pipeline("stock_extend")?;
        let leaves = pipeline("stock_leaves")?;
        Some(Self {
            device,
            queue,
            extend,
            leaves,
        })
    }

    fn buffer(&self, bytes: usize) -> Option<Object<dyn MTLBuffer>> {
        if bytes == 0 || bytes > self.device.maxBufferLength() {
            return None;
        }
        self.device
            .newBufferWithLength_options(bytes, MTLResourceOptions::StorageModeShared)
    }

    fn upload<T: Copy>(&self, values: &[T]) -> Option<Object<dyn MTLBuffer>> {
        if values.is_empty() || size_of_val(values) > self.device.maxBufferLength() {
            return None;
        }
        // SAFETY: Metal copies these initialized integer words before the slice borrow ends.
        #[allow(unsafe_code)]
        unsafe {
            self.device.newBufferWithBytes_length_options(
                NonNull::new(values.as_ptr().cast_mut().cast::<c_void>())?,
                size_of_val(values),
                MTLResourceOptions::StorageModeShared,
            )
        }
    }

    #[allow(
        unsafe_code,
        reason = "bounds and shared buffer lifetimes are checked at each dispatch"
    )]
    fn evaluate(
        &self,
        coeffs: &[&[Fp]],
        indices: &[usize],
        n: usize,
        plan: &CosetTransforms,
    ) -> Option<Matrix> {
        let cols = coeffs.len();
        let blowup = plan.blowup();
        // These bounds also cover every conversion and address calculation in the shaders.
        let words = cols.checked_mul(n)?;
        if n != plan.column_size()
            || !(2..=8192).contains(&n)
            || !n.is_power_of_two()
            || words > u32::MAX as usize
            || cols == 0
            || indices.is_empty()
            || indices.iter().any(|&i| i >= cols)
            || coeffs.iter().any(|col| col.len() != n)
        {
            return None;
        }
        let total = n.checked_mul(blowup)?;
        let bytes = words.checked_mul(size_of::<Fp>())?;
        let scratch = n / 2 * size_of::<Fp>();
        if scratch > self.device.maxThreadgroupMemoryLength()
            || self.extend.maxTotalThreadsPerThreadgroup() < 128
        {
            return None;
        }
        let coefficients = self.buffer(bytes)?;
        let evaluations = self.buffer(bytes)?;
        let hashes = self.buffer(n * size_of::<Digest>())?;
        let twiddles = self.upload(&plan.metal_twiddles())?;
        let indices32 = indices
            .iter()
            .map(|&i| u32::try_from(i))
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        let logical = self.upload(&indices32)?;
        let header = self.upload(&leaf_header(indices.len().checked_mul(8)?))?;
        let log_n = n.trailing_zeros();
        let shape = [u32::try_from(n).ok()?, u32::try_from(indices.len()).ok()?];
        let log_size = self.upload(&[log_n])?;
        let dimensions = self.upload(&shape)?;
        let size = |width| MTLSize {
            width,
            height: 1,
            depth: 1,
        };
        // SAFETY: each canonical Fp is transparent over u64. The allocated shared buffer
        // contains exactly cols*n aligned words and no command has been submitted yet.
        for (i, column) in coeffs.iter().enumerate() {
            unsafe {
                coefficients
                    .contents()
                    .cast::<Fp>()
                    .add(i * n)
                    .as_ptr()
                    .copy_from_nonoverlapping(column.as_ptr(), n);
            }
        }
        let mut lde: Vec<_> = (0..cols).map(|_| vec![Fp::ZERO; total]).collect();
        let mut digests = vec![[0; crate::hash::DIGEST_BYTES]; total];
        for coset in 0..blowup {
            let cmd = self.queue.commandBuffer()?;
            let enc = cmd.computeCommandEncoder()?;
            enc.setComputePipelineState(&self.extend);
            // SAFETY: the input and output bind disjoint allocations sized for this
            // coset. Each group gets a half-column of threadgroup memory.
            unsafe {
                enc.setBuffer_offset_atIndex(Some(&coefficients), 0, 0);
                enc.setBuffer_offset_atIndex(Some(&twiddles), coset * n * 8, 1);
                enc.setBuffer_offset_atIndex(Some(&evaluations), 0, 2);
                enc.setBuffer_offset_atIndex(Some(&log_size), 0, 3);
                enc.setThreadgroupMemoryLength_atIndex(scratch, 0);
            }
            enc.dispatchThreadgroups_threadsPerThreadgroup(size(2 * cols), size(128));
            enc.endEncoding();

            let enc = cmd.computeCommandEncoder()?;
            enc.setComputePipelineState(&self.leaves);
            // SAFETY: every index denotes a physical column, every column has n words,
            // the header has eight words, and hashes has one complete digest per row.
            unsafe {
                enc.setBuffer_offset_atIndex(Some(&evaluations), 0, 0);
                enc.setBuffer_offset_atIndex(Some(&logical), 0, 1);
                enc.setBuffer_offset_atIndex(Some(&header), 0, 2);
                enc.setBuffer_offset_atIndex(Some(&hashes), 0, 3);
                enc.setBuffer_offset_atIndex(Some(&dimensions), 0, 4);
            }
            let threads = 64.min(self.leaves.maxTotalThreadsPerThreadgroup());
            enc.dispatchThreadgroups_threadsPerThreadgroup(
                size(n.div_ceil(threads)),
                size(threads),
            );
            enc.endEncoding();
            cmd.commit();
            cmd.waitUntilCompleted();
            if cmd.status() != MTLCommandBufferStatus::Completed {
                return None;
            }
            // SAFETY: the completed command initialized both shared output buffers. The
            // shader writes canonical little-endian words. CPU readers finish before reuse.
            let values = unsafe {
                std::slice::from_raw_parts(evaluations.contents().cast::<Fp>().as_ptr(), cols * n)
            };
            let leaves = unsafe {
                std::slice::from_raw_parts(hashes.contents().cast::<Digest>().as_ptr(), n)
            };
            lde.par_iter_mut()
                .zip(values.par_chunks_exact(n))
                .for_each(|(dst, source)| {
                    dst[coset * n..(coset + 1) * n].copy_from_slice(source);
                });
            for (out, leaf) in digests.chunks_exact_mut(blowup).zip(leaves) {
                out[coset] = *leaf;
            }
        }
        Some((lde, digests))
    }
}

fn engine() -> Option<&'static Engine> {
    static ENGINE: OnceLock<Option<Engine>> = OnceLock::new();
    ENGINE.get_or_init(Engine::new).as_ref()
}

pub(super) fn eligible(n: usize, distinct: usize, logical: usize) -> bool {
    (1024..=8192).contains(&n) && distinct >= 512 && distinct >= logical.div_ceil(2)
}

/// Initialize the pipeline concurrently with main-column interpolation.
pub(super) fn prepare() {
    autoreleasepool(|_| {
        let _ = engine();
    });
}

pub(super) fn commit(
    coeffs: &[&[Fp]],
    indices: &[usize],
    n: usize,
    cosets: &CosetTransforms,
) -> Option<Matrix> {
    // Small and highly repetitive matrices benefit from the CPU's sparse extension.
    if !eligible(n, coeffs.len(), indices.len()) {
        return None;
    }
    autoreleasepool(|_| engine()?.evaluate(coeffs, indices, n, cosets))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{field::MODULUS, merkle::hash_leaf, ntt::Domain};

    #[test]
    fn metal_coset_extensions_and_leaf_order_match_cpu() {
        autoreleasepool(|_| {
            if MTLCreateSystemDefaultDevice().is_none() {
                assert!(
                    std::env::var_os("IROHA_STARK_REQUIRE_METAL").is_none(),
                    "hardware qualification requires a Metal device"
                );
                return;
            }
            let engine = Engine::new().expect("compile both production Metal pipelines");
            // Widths 8 and 24 end on a full BLAKE2b block after the 64-byte leaf header.
            for (log_n, blowup, width) in [
                (5, 2_usize, 7_usize),
                (5, 4, 8),
                (5, 4, 9),
                (7, 8, 23),
                (10, 4, 24),
                (13, 2, 25),
            ] {
                let n = 1_usize << log_n;
                let domain = Domain::new(log_n);
                let shift = Fp::new(19);
                let plan = CosetTransforms::new(&domain, blowup, shift);

                let mut seed = 0x6993_4512_cf6a_7b03_u64;
                let dense: Vec<_> = (0..n)
                    .map(|_| {
                        seed ^= seed << 13;
                        seed ^= seed >> 7;
                        seed ^= seed << 17;
                        Fp::new(seed)
                    })
                    .collect();
                let mut constant = vec![Fp::ZERO; n];
                constant[0] = Fp::new(MODULUS - 1);
                let mut monomial = vec![Fp::ZERO; n];
                monomial[n - 1] = Fp::new(MODULUS - 2);
                let zero = vec![Fp::ZERO; n];
                let coeffs = [dense.as_slice(), &constant, &monomial, &zero];
                let indices: Vec<_> = (0..width).map(|i| [2, 0, 3, 0, 1][i % 5]).collect();
                let (actual, leaves) = engine
                    .evaluate(&coeffs, &indices, n, &plan)
                    .expect("execute Metal extension and leaf hashing");
                assert_eq!(actual.len(), coeffs.len());
                assert_eq!(leaves.len(), n * blowup);

                // Independent natural-order transform. Metal receives a table of twisted
                // butterfly factors, whereas this reference scales coefficients by x^i.
                let root = Fp::two_adic_generator(log_n + blowup.trailing_zeros());
                let mut coset_shift = shift;
                let mut bytes = Vec::with_capacity(width * size_of::<u64>());
                for coset in 0..blowup {
                    let expected = coeffs.map(|column| {
                        let mut values = column.to_vec();
                        domain.forward_on_coset(&mut values, coset_shift);
                        values
                    });
                    for (gpu, reference) in actual.iter().zip(&expected) {
                        assert_eq!(gpu.len(), n * blowup);
                        assert_eq!(&gpu[coset * n..(coset + 1) * n], reference.as_slice());
                    }
                    for row in 0..n {
                        bytes.clear();
                        for &index in &indices {
                            bytes.extend_from_slice(&expected[index][row].to_le_bytes());
                        }
                        assert_eq!(
                            leaves[row * blowup + coset],
                            hash_leaf(&bytes),
                            "n={n}, width={width}, row={row}, coset={coset}"
                        );
                    }
                    coset_shift *= root;
                }
            }
        });
    }
}
