//! Batch the independent FIPS 204 polynomial equations on Apple silicon.
//! Each signature retains its own matrix, challenge and transcript. The host
//! checks every status and compares every recomputed commitment.

use std::{
    ops::Range,
    sync::{Mutex, OnceLock},
};

use objc2::{
    rc::{Retained, autoreleasepool},
    runtime::ProtocolObject,
};
use objc2_foundation::NSString;
use objc2_metal::{
    MTLBarrierScope, MTLBuffer, MTLCommandBuffer, MTLCommandBufferStatus, MTLCommandEncoder,
    MTLCommandQueue, MTLComputeCommandEncoder, MTLComputePipelineState,
    MTLCreateSystemDefaultDevice, MTLDevice, MTLDispatchType, MTLLibrary, MTLResourceOptions,
    MTLSize,
};

use zeroize::Zeroize;

use super::{MlDsaSuite, SHORT_LIMIT, SHORT_WINDOW as MAX};

const SOURCE: &str = include_str!("verify.metal");
type Object<T> = Retained<ProtocolObject<T>>;

struct Engine {
    queue: Object<dyn MTLCommandQueue>,
    pipelines: [Object<dyn MTLComputePipelineState>; 6],
    buffers: Vec<Object<dyn MTLBuffer>>,
}

// SAFETY: the retained shared buffers have no thread affinity. Only this
// engine owns their CPU mappings. The global mutex serializes access and
// each command completes before a mapping is read or reused. Unwinding
// poisons the mutex, permanently disabling reuse of that engine.
#[allow(unsafe_code)]
unsafe impl Send for Engine {}

impl Engine {
    fn new(source: &str) -> Option<Self> {
        let device = MTLCreateSystemDefaultDevice()?;
        let queue = device.newCommandQueue()?;
        let library = device
            .newLibraryWithSource_options_error(&NSString::from_str(source), None)
            .ok()?;
        let pipeline = |name, threads| {
            let function = library.newFunctionWithName(&NSString::from_str(name))?;
            let state = device
                .newComputePipelineStateWithFunction_error(&function)
                .ok()?;
            (state.maxTotalThreadsPerThreadgroup() >= threads).then_some(state)
        };
        let pipelines = [
            pipeline("mldsa_mu", 32)?,
            pipeline("mldsa_inputs", 32)?,
            pipeline("mldsa_expand_a", 32)?,
            pipeline("mldsa_ntt", 128)?,
            pipeline("mldsa_rows", 128)?,
            pipeline("mldsa_commitment", 32)?,
        ];
        // Slot order matches verify.metal. ML-DSA-87 maximizes every size.
        let sizes = [
            MlDsaSuite::MlDsa87.public_key_len() * MAX,
            MlDsaSuite::MlDsa87.signature_len() * MAX,
            8,                        // K, L
            8 * 7 * 1024 * MAX,       // A
            1024 * MAX,               // c
            (7 + 8 + 1) * 1024 * MAX, // NTT(z, 2^13 t1, c)
            1088 * MAX,               // mu || packed w1
            4 * MAX,                  // status
            8 * 256 * MAX,            // hints
            72 * MAX,                 // padded message after tr
            64 * MAX,                 // commitment hash
        ];
        let buffers = sizes
            .into_iter()
            .map(|bytes| {
                device.newBufferWithLength_options(bytes, MTLResourceOptions::StorageModeShared)
            })
            .collect::<Option<_>>()?;
        Some(Self {
            queue,
            pipelines,
            buffers,
        })
    }

    // The public entry point has checked the suite widths, nonzero encodings
    // and slice counts. Enforce the GPU geometry here too, before mapping.
    #[allow(unsafe_code)]
    fn check(
        &mut self,
        suite: MlDsaSuite,
        messages: &[&[u8]],
        sigs: &[&[u8]],
        keys: &[&[u8]],
    ) -> Option<bool> {
        let n = keys.len();
        let pk_len = suite.public_key_len();
        let sig_len = suite.signature_len();
        if !(1..=MAX).contains(&n)
            || messages.len() != n
            || messages.iter().any(|m| m.len() >= SHORT_LIMIT)
            || sigs.len() != n
            || keys.iter().any(|x| x.len() != pk_len)
            || sigs.iter().any(|x| x.len() != sig_len)
        {
            return None;
        }
        let (k, l) = match suite {
            MlDsaSuite::MlDsa44 => (4, 4),
            MlDsaSuite::MlDsa65 => (6, 5),
            MlDsaSuite::MlDsa87 => (8, 7),
        };
        let cmd = self.queue.commandBuffer()?;
        let enc = cmd.computeCommandEncoderWithDispatchType(MTLDispatchType::Concurrent)?;
        let b = &self.buffers;
        // SAFETY: these are separate shared allocations with no outstanding
        // command. The checks above bound every copy, including the two
        // domain bytes and the SHAKE suffix in each 72-byte tail.
        unsafe {
            b[2].contents()
                .cast::<[u32; 2]>()
                .as_ptr()
                .write([k as u32, l as u32]);
            b[7].contents().cast::<u32>().as_ptr().write_bytes(0, n);
            for (slot, inputs, len) in [(0, keys, pk_len), (1, sigs, sig_len)] {
                let dest = b[slot].contents().cast::<u8>().as_ptr();
                for (i, input) in inputs.iter().enumerate() {
                    dest.add(i * len)
                        .copy_from_nonoverlapping(input.as_ptr(), len);
                }
            }
            let padded = b[9].contents().cast::<[u8; 72]>().as_ptr();
            for (i, msg) in messages.iter().enumerate() {
                let mut block = [0; 72];
                block[2..2 + msg.len()].copy_from_slice(msg);
                block[2 + msg.len()] = 0x1f;
                block[71] |= 0x80;
                padded.add(i).write(block);
            }
        }
        for (i, buf) in b.iter().enumerate() {
            // SAFETY: offset zero preserves Metal allocation alignment.
            // The exact grids below fit the corresponding buffer sizes.
            unsafe {
                enc.setBuffer_offset_atIndex(Some(buf), 0, i);
            }
        }
        let size = |width| MTLSize {
            width,
            height: 1,
            depth: 1,
        };
        // The tr/mu chain, challenge and matrix are independent. Each
        // writes separate buffers, so start all three before the first
        // barrier. Each subsequent stage consumes the previous output.
        let grids = [
            (n, 32),
            (n, 32),
            (n * k * l, 32),
            (n * (l + k + 1) * 128, 128),
            (n * k * 128, 128),
            (n, 32),
        ];
        for (stage, (pipeline, (threads, width))) in self.pipelines.iter().zip(grids).enumerate() {
            if stage >= 3 {
                enc.memoryBarrierWithScope(MTLBarrierScope::Buffers);
            }
            enc.setComputePipelineState(pipeline);
            enc.dispatchThreads_threadsPerThreadgroup(size(threads), size(width));
        }
        enc.endEncoding();
        cmd.commit();

        cmd.waitUntilCompleted();
        // SAFETY: the device is finished with this initialized mapping,
        // even on command failure. Clear the staged message bytes before
        // returning this workspace to the process-wide cache.
        unsafe {
            std::slice::from_raw_parts_mut(b[9].contents().cast::<u8>().as_ptr(), n * 72).zeroize();
        }
        if cmd.status() != MTLCommandBufferStatus::Completed {
            return None;
        }

        // SAFETY: after successful completion each signature owns a status
        // word and 64 initialized digest bytes. The mutex excludes reuse.
        let (flags, hashes) = unsafe {
            (
                std::slice::from_raw_parts(b[7].contents().cast::<u32>().as_ptr(), n),
                std::slice::from_raw_parts(b[10].contents().cast::<[u8; 64]>().as_ptr(), n),
            )
        };
        // Bit 2 records a completed challenge, bit 1 requests unbounded
        // rejection sampling and bit 0 marks a malformed hint or response.
        if flags.iter().any(|&v| v & !1 != 4) {
            return None;
        }
        Some((0..n).all(|i| flags[i] == 4 && hashes[i][..8 * k] == sigs[i][..8 * k]))
    }
}

pub(super) fn verify_prefix(
    suite: MlDsaSuite,
    messages: &[&[u8]],
    signatures: &[&[u8]],
    keys: &[&[u8]],
    mut range: Range<usize>,
) -> Range<usize> {
    static ENGINE: Mutex<OnceLock<Option<Engine>>> = Mutex::new(OnceLock::new());
    let min = match suite {
        MlDsaSuite::MlDsa44 => 1024,
        MlDsaSuite::MlDsa65 => 768,
        MlDsaSuite::MlDsa87 => 512,
    };
    while range.len() >= min {
        let window = range.start..range.end.min(range.start + MAX);
        if messages[window.clone()]
            .iter()
            .any(|m| m.len() >= SHORT_LIMIT)
        {
            break;
        }
        let verified = autoreleasepool(|_| {
            let mut slot = ENGINE.try_lock().ok()?;
            slot.get_or_init(|| Engine::new(SOURCE));
            slot.get_mut()?.as_mut()?.check(
                suite,
                &messages[window.clone()],
                &signatures[window.clone()],
                &keys[window.clone()],
            )
        });
        if verified != Some(true) {
            break;
        }
        range.start = window.end;
    }
    range
}

#[cfg(test)]
mod tests {
    use super::*;
    use soranet_pq::{
        HedgedRngSeed, deterministic_chacha20_rng, generate_mldsa_keypair_from_fips_seed,
        sign_mldsa, verify_mldsa,
    };

    #[test]
    fn check_metal_directly_before_testing_cpu_retry() {
        if MTLCreateSystemDefaultDevice().is_none() {
            return;
        }
        autoreleasepool(|_| {
            let mut gpu =
                Engine::new(SOURCE).expect("compile ML-DSA kernels on the available device");
            let mut rng = deterministic_chacha20_rng(
                HedgedRngSeed::from_entropy([73; 32]),
                b"metal-equations",
            );
            let vectors: norito::json::Value = norito::json::from_slice(include_bytes!(
                "../../../soranet_pq/tests/fixtures/pq_vectors.json"
            ))
            .unwrap();
            let rows = vectors.get("mldsa").unwrap().as_array().unwrap();
            for (suite, name, k, omega) in [
                (MlDsaSuite::MlDsa44, "mldsa44", 4, 80),
                (MlDsaSuite::MlDsa65, "mldsa65", 6, 55),
                (MlDsaSuite::MlDsa87, "mldsa87", 8, 75),
            ] {
                let vector = rows
                    .iter()
                    .find(|v| v.get("suite").and_then(|x| x.as_str()) == Some(name))
                    .unwrap();
                let bytes =
                    |field| hex::decode(vector.get(field).unwrap().as_str().unwrap()).unwrap();
                assert_eq!(
                    gpu.check(
                        suite,
                        &[&bytes("message")],
                        &[&bytes("signature")],
                        &[&bytes("public_key")]
                    ),
                    Some(true)
                );
                let cases: Vec<_> = (0..SHORT_LIMIT)
                    .map(|i| {
                        let key = generate_mldsa_keypair_from_fips_seed(suite, &[i as u8 + 1; 32])
                            .unwrap();
                        let msg = vec![i as u8; i];
                        let sig = sign_mldsa(suite, key.secret_key(), &[], &msg, &mut rng).unwrap();
                        verify_mldsa(suite, key.public_key(), &[], &msg, sig.as_bytes()).unwrap();
                        (key.public_key().to_vec(), msg, sig)
                    })
                    .collect();
                let mut keys: Vec<_> = cases.iter().map(|a| a.0.as_slice()).collect();
                let mut messages: Vec<_> = cases.iter().map(|a| a.1.as_slice()).collect();
                let mut sigs: Vec<_> = cases.iter().map(|a| a.2.as_bytes()).collect();
                assert_eq!(gpu.check(suite, &messages, &sigs, &keys), Some(true));
                keys.swap(0, 69);
                assert_eq!(gpu.check(suite, &messages, &sigs, &keys), Some(false));
                keys.swap(0, 69);
                messages.swap(1, 68);
                assert_eq!(gpu.check(suite, &messages, &sigs, &keys), Some(false));
                messages.swap(1, 68);
                let old = messages[69];
                messages[69] = &[0; SHORT_LIMIT];
                assert_eq!(gpu.check(suite, &messages, &sigs, &keys), None);
                messages[69] = old;
                assert_eq!(gpu.check(suite, &messages, &sigs[..69], &keys), None);
                // Keep the decoded hint set unchanged in the three
                // noncanonical encodings. Only HintBitUnpack can reject
                // them, since they give exactly the original commitment.
                let len = suite.signature_len();
                let h = len - k - omega;
                let lane = sigs
                    .iter()
                    .position(|s| usize::from(s[len - 1]) < omega && s[len - k] >= 2)
                    .unwrap();
                for variant in 0..8 {
                    let i = if variant < 3 { lane } else { 69 };
                    let mut bad = sigs[i].to_vec();
                    match variant {
                        0 => {
                            let used = usize::from(bad[len - 1]);
                            bad[h + used] = 1;
                        }
                        1 => bad.swap(h, h + 1),
                        2 => {
                            // Insert a duplicate in the first row and move
                            // every subsequent index and endpoint with it.
                            let used = usize::from(bad[len - 1]);
                            bad.copy_within(h..h + used, h + 1);
                            for end in &mut bad[len - k..] {
                                *end += 1;
                            }
                        }
                        3 => bad[0] ^= 1,
                        4 => bad[8 * k..8 * k + 3].fill(0),
                        5 => bad[8 * k + 31] ^= 1,
                        6 => {
                            bad[h..].fill(0);
                            bad[len - k] = 1;
                        }
                        _ => bad[len - 1] = 255,
                    }
                    assert!(verify_mldsa(suite, keys[i], &[], messages[i], &bad).is_err());
                    let mut altered = sigs.clone();
                    altered[i] = &bad;
                    assert_eq!(
                        gpu.check(suite, &messages, &altered, &keys),
                        Some(false),
                        "{suite:?} {variant}"
                    );
                }
                sigs.swap(2, 42);
                assert_eq!(gpu.check(suite, &messages, &sigs, &keys), Some(false));
                sigs.swap(2, 42);
                assert_eq!(gpu.check(suite, &messages, &sigs, &keys), Some(true));

                let extend = |i: usize| i % cases.len();
                let msgs: Vec<_> = (0..MAX + 1).map(|i| messages[extend(i)]).collect();
                let pks: Vec<_> = (0..MAX + 1).map(|i| keys[extend(i)]).collect();
                let mut signatures: Vec<_> = (0..MAX + 1).map(|i| sigs[extend(i)]).collect();
                assert_eq!(
                    verify_prefix(suite, &msgs, &signatures, &pks, 0..MAX + 1),
                    MAX..MAX + 1
                );
                crate::pqc_verify_batch_deterministic(suite, &msgs, &signatures, &pks).unwrap();
                for lane in [0, MAX - 1, MAX] {
                    let original = signatures[lane];
                    signatures[lane] = sigs[(lane + 1) % cases.len()];
                    assert_eq!(
                        crate::pqc_verify_batch_deterministic(suite, &msgs, &signatures, &pks),
                        Err(crate::Error::BadSignature)
                    );
                    signatures[lane] = original;
                }
                let messages = msgs[..MAX].repeat(2);
                let keys = pks[..MAX].repeat(2);
                let mut sigs = signatures[..MAX].repeat(2);
                sigs[MAX + 1] = sigs[MAX + 2];
                assert_eq!(
                    verify_prefix(suite, &messages, &sigs, &keys, 0..2 * MAX),
                    MAX..2 * MAX
                );
                assert_eq!(
                    crate::pqc_verify_batch_deterministic(suite, &messages, &sigs, &keys),
                    Err(crate::Error::BadSignature)
                );
            }
        });
    }

    #[test]
    fn bounded_samplers_request_retry_instead_of_using_partial_polynomials() {
        if MTLCreateSystemDefaultDevice().is_none() {
            return;
        }
        let suite = MlDsaSuite::MlDsa65;
        let key = generate_mldsa_keypair_from_fips_seed(suite, &[0x3c; 32]).unwrap();
        let mut rng =
            deterministic_chacha20_rng(HedgedRngSeed::from_entropy([31; 32]), b"metal-refill");
        let sig = sign_mldsa(suite, key.secret_key(), &[], b"m", &mut rng).unwrap();
        for (from, to) in [("squeeze < 5", "squeeze < 4"), ("pos < 136", "pos < 16")] {
            autoreleasepool(|_| {
                let source = SOURCE.replace(from, to);
                assert_ne!(source, SOURCE);
                let mut gpu = Engine::new(&source).unwrap();
                assert_eq!(
                    gpu.check(suite, &[b"m"], &[sig.as_bytes()], &[key.public_key()]),
                    None
                );
                verify_mldsa(suite, key.public_key(), &[], b"m", sig.as_bytes()).unwrap();
            });
        }
    }
}
