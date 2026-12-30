//! Bounded SHA3 continuation jobs with paired CPU execution and exact work counts.
//!
//! The canonical framing owner lends both prefix and body. This module never
//! replaces complete context with a digest or chooses a protocol suffix.
use crate::{Error, Result};
use fastpq_isi::keccak256::Sha3_256V1;
#[cfg(any(test, feature = "fastpq-gpu", feature = "simd"))]
use fastpq_isi::keccak256::Sha3Digest256V1;
#[cfg(any(test, feature = "fastpq-gpu", feature = "simd"))]
use rayon::prelude::*;
/// Largest physical SHA3 submission. A full q77 row stripe spans eight such
/// submissions; each has 256 SIMD groups on the 32-wide Metal pipeline.
pub const MAX_JOBS: usize = 8192;
/// Bound for CPU batches and transcript-selected openings.
pub const CPU_MAX_JOBS: usize = 1024;
pub const MAX_BODY_BYTES: usize = 8192;
pub const RATE: usize = 136;
/// A Metal continuation retains one Keccak-f[1600] state in its transposed scratch region.
pub(super) const METAL_STATE_WORDS: usize = 25;
/// A borrowed complete canonical SHA3 continuation; caller owns private bytes.
#[cfg_attr(
    not(any(test, feature = "fastpq-gpu", feature = "simd")),
    expect(
        dead_code,
        reason = "scalar-only builds charge this exact borrowed-job layout without creating jobs"
    )
)]
#[derive(Clone, Copy)]
pub struct Job<'a> {
    prefix: &'a Sha3_256V1,
    body: &'a [u8],
}
#[cfg(any(test, feature = "fastpq-gpu", feature = "simd"))]
impl<'a> Job<'a> {
    pub fn new(prefix: &'a Sha3_256V1, body: &'a [u8]) -> Self {
        Self { prefix, body }
    }
    pub fn prefix(&self) -> &'a Sha3_256V1 {
        self.prefix
    }
    pub fn body(&self) -> &'a [u8] {
        self.body
    }
    pub fn scalar(&self) -> Sha3Digest256V1 {
        let mut hash = self.prefix.clone();
        hash.update(self.body);
        hash.finalize()
    }
    /// Each full absorbed rate plus one final padded permutation. Cached prefix
    /// work is charged once by its context owner, never once per continuation.
    #[cfg(test)]
    pub fn permutations(&self) -> Result<usize> {
        self.prefix.with_absorbed_state_v1(|_, position| {
            position
                .checked_add(self.body.len())
                .map(|n| n / RATE + 1)
                .ok_or_else(|| invalid("Keccak continuation work overflow"))
        })
    }
}
#[cfg(any(test, feature = "fastpq-gpu"))]
pub fn validate(jobs: &[Job<'_>], output_count: usize) -> Result<usize> {
    validate_up_to(jobs, output_count, MAX_JOBS)
}
#[cfg(any(test, feature = "fastpq-gpu", feature = "simd"))]
fn validate_up_to(jobs: &[Job<'_>], output_count: usize, capacity: usize) -> Result<usize> {
    if jobs.is_empty() || jobs.len() > capacity || output_count != jobs.len() {
        return Err(invalid(
            "Keccak batch requires its exact bounded cardinality",
        ));
    }
    jobs.iter().try_fold(0usize, |bytes, job| {
        if job.body.len() > MAX_BODY_BYTES {
            return Err(invalid("Keccak body exceeds its fixed ceiling"));
        }
        bytes
            .checked_add(job.body.len())
            .ok_or_else(|| invalid("Keccak payload overflow"))
    })
}
/// Ordered output, no reduction and no fallback after a required-device error.
/// At most two live states and their bounded scratch exist in each CPU worker.
#[cfg(any(test, feature = "fastpq-gpu", feature = "simd"))]
pub fn hash_cpu(jobs: &[Job<'_>], output: &mut [[u8; 32]]) -> Result<()> {
    validate_up_to(jobs, output.len(), CPU_MAX_JOBS)?;
    output
        .par_chunks_mut(2)
        .zip(jobs.par_chunks(2))
        .for_each(|(out, pair)| hash_pair_or_scalar(pair, out));
    Ok(())
}
/// The same ordered output as [`hash_cpu`], computed on the calling thread.
///
/// A caller that already runs one job per worker uses this inside its job, so
/// consecutive continuations still share the paired kernel.
#[cfg(any(test, feature = "simd"))]
pub fn hash_cpu_in_order(jobs: &[Job<'_>], output: &mut [[u8; 32]]) -> Result<()> {
    validate_up_to(jobs, output.len(), CPU_MAX_JOBS)?;
    for (out, pair) in output.chunks_mut(2).zip(jobs.chunks(2)) {
        hash_pair_or_scalar(pair, out);
    }
    Ok(())
}
/// Hash at most two consecutive jobs: together when the paired kernel is
/// available and both share a body length and prefix position, otherwise each
/// through the scalar owner.
#[cfg(any(test, feature = "fastpq-gpu", feature = "simd"))]
fn hash_pair_or_scalar(pair: &[Job<'_>], out: &mut [[u8; 32]]) {
    #[cfg(all(feature = "simd", any(target_arch = "aarch64", target_arch = "x86_64")))]
    if simd::available()
        && pair.len() == 2
        && pair[0].body().len() == pair[1].body().len()
        && pair[0].prefix().with_absorbed_state_v1(|_, p| p)
            == pair[1].prefix().with_absorbed_state_v1(|_, p| p)
    {
        let values = simd::hash_pair(pair[0], pair[1]);
        out.copy_from_slice(&values);
        return;
    }
    for (out, job) in out.iter_mut().zip(pair) {
        *out = job.scalar().into_bytes();
    }
}
/// Conservative live Metal backing bound. Rounding each of the five regions
/// to a 16 KiB page separately covers packing them with 256-byte alignment
/// and rounding the complete arena to a page. The pool admits exact capacities.
/// The enclosing prover separately charges the complete idle global pool.
/// Public KAT storage finishes before private staging; retain the greater peak.
pub fn device_payload_bytes(count: usize, body_bytes: usize) -> Result<usize> {
    if count == 0 || count > MAX_JOBS || body_bytes > count * MAX_BODY_BYTES {
        return Err(invalid(
            "Keccak device payload geometry exceeds fixed bounds",
        ));
    }
    let page = crate::gpu_memory::METAL_PAGE_BYTES;
    let mut total = 0usize;
    for bytes in [
        26 * count * 8,
        2 * count * 8,
        body_bytes.max(1),
        4 * count * 8,
        METAL_STATE_WORDS * count * size_of::<u64>(),
    ] {
        total = total
            .checked_add(bytes.div_ceil(page) * page)
            .ok_or_else(|| invalid("Keccak shared page charge overflow"))?;
    }
    Ok(total.max(5 * page) + 24 * 1024)
}

fn invalid(details: &'static str) -> Error {
    Error::NativeDigestExecution {
        details: details.into(),
    }
}
#[cfg(all(feature = "simd", any(target_arch = "aarch64", target_arch = "x86_64")))]
#[path = "keccak_simd.rs"]
mod simd;
#[cfg(test)]
#[path = "keccak_batch_tests.rs"]
mod tests;

/// Permute two complete Keccak-f1600 states without allocation or framing.
#[inline]
pub fn permute_pair_v1(states: &mut [[u64; 25]; 2]) {
    #[cfg(feature = "simd")]
    {
        use keccak::{Backend, BackendClosure, Keccak, ParState1600};

        struct Pair<'a>(&'a mut [[u64; 25]; 2]);
        impl BackendClosure for Pair<'_> {
            fn call_once<B: Backend>(self) {
                let (parallel, tail) = ParState1600::<B>::slice_as_chunks_mut(self.0);
                parallel.iter_mut().for_each(B::get_par_f1600());
                tail.iter_mut().for_each(B::get_f1600());
            }
        }
        Keccak::new().with_backend(Pair(states));
    }
    #[cfg(not(feature = "simd"))]
    {
        keccak::Keccak::new().with_f1600(|permute| states.iter_mut().for_each(permute));
    }
}

#[cfg(test)]
mod paired_permutation_tests {
    use super::*;
    use zeroize::Zeroizing;

    #[test]
    fn paired_permutation_matches_software_and_original_scalar_backends() {
        for seed in [0_u64, 1, 17, u64::MAX] {
            let mut actual = Zeroizing::new([[0_u64; 25]; 2]);
            for (index, word) in actual.iter_mut().flatten().enumerate() {
                *word = seed.wrapping_add((index as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
            }
            let mut scalar = Zeroizing::new(*actual);
            keccak::Keccak::new().with_f1600(|permute| scalar.iter_mut().for_each(permute));
            permute_pair_v1(&mut actual);
            assert_eq!(*actual, *scalar);
            // The existing FASTPQ software owner supplies an independent
            // permutation oracle after one exact136-byte absorbed block.
            let mut actual = Zeroizing::new([[0_u64; 25]; 2]);
            let mut software = Zeroizing::new([[0_u64; 25]; 2]);
            for lane in 0..2 {
                let input = Zeroizing::new(core::array::from_fn::<_, 136, _>(|index| {
                    seed.wrapping_add((index * 31 + lane * 47) as u64)
                        .to_le_bytes()[0]
                }));
                for (word, bytes) in actual[lane].iter_mut().zip(input.as_chunks::<8>().0) {
                    *word = u64::from_le_bytes(*bytes);
                }
                let mut original = Sha3_256V1::new();
                original.update(&*input);
                original.with_absorbed_state_v1(|state, position| {
                    assert_eq!(position, 0);
                    software[lane].copy_from_slice(state);
                });
            }
            permute_pair_v1(&mut actual);
            assert_eq!(*actual, *software);
        }
    }
}
