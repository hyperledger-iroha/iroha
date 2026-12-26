//! GPU-assisted zstd helper for Norito (Metal/shared backend).
//!
//! C ABI:
//! - gpu_zstd_compress(src_ptr, src_len, level, dst_ptr, dst_len)
//! - gpu_zstd_decompress(src_ptr, src_len, dst_ptr, dst_len)
use gpuzstd_codec::backend::{self, RC_INVALID, RC_NO_SPACE, RC_OK};
pub use gpuzstd_codec::{GpuZstdSequence, bitstream, fse, huffman, zstd_frame};
use std::{ptr, slice};

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
unsafe extern "C" {
    fn gpuzstd_metal_count_sequences(
        input: *const u8,
        input_len: usize,
        chunk_size: u32,
        min_match: u32,
        max_match: u32,
        out_counts: *mut u32,
        counts_len: u32,
    ) -> i32;
    fn gpuzstd_metal_write_sequences(
        input: *const u8,
        input_len: usize,
        chunk_size: u32,
        min_match: u32,
        max_match: u32,
        offsets: *const u32,
        offsets_len: u32,
        out_seqs: *mut GpuZstdSequence,
        seq_capacity: u32,
    ) -> i32;
    #[cfg(test)]
    fn gpuzstd_metal_huff_encode(
        input: *const u8,
        input_len: usize,
        out_bytes: *mut u8,
        out_capacity: usize,
        out_len: *mut usize,
        out_lengths: *mut u8,
        lengths_len: usize,
    ) -> i32;
    #[cfg(test)]
    fn gpuzstd_metal_huff_decode(
        encoded: *const u8,
        encoded_len: usize,
        lengths: *const u8,
        lengths_len: usize,
        out_bytes: *mut u8,
        out_len: usize,
    ) -> i32;
    #[cfg(test)]
    fn gpuzstd_metal_fse_encode(
        symbols: *const u16,
        symbols_len: usize,
        normalized: *const i16,
        normalized_len: usize,
        max_symbol: u32,
        table_log: u32,
        out_bytes: *mut u8,
        out_capacity: usize,
        out_len: *mut usize,
    ) -> i32;
    #[cfg(test)]
    fn gpuzstd_metal_fse_decode(
        encoded: *const u8,
        encoded_len: usize,
        normalized: *const i16,
        normalized_len: usize,
        max_symbol: u32,
        table_log: u32,
        out_symbols: *mut u16,
        out_len: usize,
    ) -> i32;
}
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn compress(input: &[u8]) -> Result<Vec<u8>, i32> {
    use backend::{CHUNK_SIZE, MAX_MATCH, MIN_MATCH};

    // The host supplies disjoint buffers with lengths validated for the device ABI.
    backend::compress(
        input,
        |counts| unsafe {
            gpuzstd_metal_count_sequences(
                input.as_ptr(),
                input.len(),
                CHUNK_SIZE,
                MIN_MATCH,
                MAX_MATCH,
                counts.as_mut_ptr(),
                counts.len() as u32,
            )
        },
        |offsets, seqs| unsafe {
            gpuzstd_metal_write_sequences(
                input.as_ptr(),
                input.len(),
                CHUNK_SIZE,
                MIN_MATCH,
                MAX_MATCH,
                offsets.as_ptr(),
                offsets.len() as u32,
                seqs.as_mut_ptr(),
                seqs.len() as u32,
            )
        },
    )
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn compress(_input: &[u8]) -> Result<Vec<u8>, i32> {
    Err(backend::RC_GPU_UNAVAILABLE)
}

// Keep raw pointers in the plugin. On any error leave both output arguments untouched.
unsafe fn run_ffi(
    src: *const u8,
    src_len: usize,
    dst: *mut u8,
    dst_len: *mut usize,
    operation: impl FnOnce(&[u8], usize) -> Result<Vec<u8>, i32>,
) -> i32 {
    if src.is_null() || dst.is_null() || dst_len.is_null() || src_len > isize::MAX as usize {
        return RC_INVALID;
    }
    let capacity = unsafe { *dst_len };
    if capacity == 0 {
        return RC_NO_SPACE;
    }
    let input = unsafe { slice::from_raw_parts(src, src_len) };
    let output = match operation(input, capacity) {
        Ok(bytes) if bytes.len() <= capacity => bytes,
        Ok(_) => return RC_NO_SPACE,
        Err(rc) => return rc,
    };
    unsafe {
        ptr::copy_nonoverlapping(output.as_ptr(), dst, output.len());
        *dst_len = output.len();
    }
    RC_OK
}

/// Compress `src` into `dst` using the shared helper path.
///
/// # Safety
/// `src` must point to `src_len` readable bytes. `dst` must point to a writable buffer whose
/// capacity is provided via `*dst_len`. `dst_len` must be non-null and writable.
pub unsafe fn compress_ffi(
    src: *const u8,
    src_len: usize,
    _level: i32,
    dst: *mut u8,
    dst_len: *mut usize,
) -> i32 {
    unsafe { run_ffi(src, src_len, dst, dst_len, |input, _| compress(input)) }
}
#[cfg(feature = "c-abi")]
#[unsafe(no_mangle)]
/// Compress `src` into `dst` using the Metal/shared helper path.
///
/// # Safety
/// `src` must point to `src_len` readable bytes. `dst` must point to a writable buffer whose
/// capacity is provided via `*dst_len`. `dst_len` must be non-null and writable.
pub unsafe extern "C" fn gpu_zstd_compress(
    src: *const u8,
    src_len: usize,
    level: i32,
    dst: *mut u8,
    dst_len: *mut usize,
) -> i32 {
    unsafe { compress_ffi(src, src_len, level, dst, dst_len) }
}
/// Decompress `src` into `dst` using the shared helper path.
///
/// # Safety
/// `src` must point to `src_len` readable bytes. `dst` must point to a writable buffer whose
/// capacity is provided via `*dst_len`. `dst_len` must be non-null and writable.
pub unsafe fn decompress_ffi(
    src: *const u8,
    src_len: usize,
    dst: *mut u8,
    dst_len: *mut usize,
) -> i32 {
    unsafe { run_ffi(src, src_len, dst, dst_len, backend::decompress) }
}
#[cfg(feature = "c-abi")]
#[unsafe(no_mangle)]
/// Decompress `src` into `dst` using the Metal/shared helper path.
///
/// # Safety
/// `src` must point to `src_len` readable bytes. `dst` must point to a writable buffer whose
/// capacity is provided via `*dst_len`. `dst_len` must be non-null and writable.
pub unsafe extern "C" fn gpu_zstd_decompress(
    src: *const u8,
    src_len: usize,
    dst: *mut u8,
    dst_len: *mut usize,
) -> i32 {
    unsafe { decompress_ffi(src, src_len, dst, dst_len) }
}
#[cfg(test)]
mod tests {
    use super::*;
    use backend::{RC_GPU_UNAVAILABLE, RC_ZSTD};
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    use gpuzstd_codec::test_support;
    use std::{io::Cursor, time::Instant};
    fn lcg_payload(len: usize, mut seed: u64) -> Vec<u8> {
        let mut out = vec![0u8; len];
        for byte in &mut out {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            *byte = (seed >> 32) as u8;
        }
        out
    }
    fn compress_if_available(payload: &[u8]) -> Option<Vec<u8>> {
        let mut out = vec![0u8; payload.len().saturating_mul(4).saturating_add(512)];
        let mut out_len = out.len();
        let rc = unsafe {
            compress_ffi(
                payload.as_ptr(),
                payload.len(),
                1,
                out.as_mut_ptr(),
                &mut out_len,
            )
        };
        if skip_if_unavailable(rc) {
            return None;
        }
        assert_eq!(rc, RC_OK);
        out.truncate(out_len);
        Some(out)
    }
    fn decompress_exact(payload: &[u8], expected_len: usize) -> Vec<u8> {
        let mut out = vec![0u8; expected_len.max(1)];
        let mut out_len = out.len();
        let rc = unsafe {
            decompress_ffi(
                payload.as_ptr(),
                payload.len(),
                out.as_mut_ptr(),
                &mut out_len,
            )
        };
        assert_eq!(rc, RC_OK);
        assert_eq!(out_len, expected_len);
        out.truncate(out_len);
        out
    }
    fn skip_if_unavailable(rc: i32) -> bool {
        if rc == RC_GPU_UNAVAILABLE {
            eprintln!("gpuzstd_metal unavailable; skipping test");
            true
        } else {
            false
        }
    }
    #[test]
    fn gpu_roundtrip_matches_cpu() {
        let payload = b"gpuzstd metal roundtrip";
        let Some(compressed) = compress_if_available(payload) else {
            return;
        };
        let decoded = decompress_exact(&compressed, payload.len());
        assert_eq!(decoded, payload);
    }
    #[test]
    fn gpu_decode_handles_cpu_zstd() {
        let payload = b"gpuzstd metal cpu decode";
        let cpu_encoded = zstd::encode_all(Cursor::new(payload), 1).expect("cpu encode");
        let decoded = decompress_exact(&cpu_encoded, payload.len());
        assert_eq!(decoded, payload);
    }
    #[test]
    fn gpu_encode_matches_cpu_zstd() {
        let payload = b"gpuzstd metal encode";
        let Some(compressed) = compress_if_available(payload) else {
            return;
        };
        let decoded = zstd::decode_all(Cursor::new(&compressed)).expect("cpu decode");
        assert_eq!(decoded, payload);
    }
    #[test]
    fn gpu_determinism_corpus_roundtrip() {
        let low_alphabet: Vec<_> = lcg_payload(32769, 32).iter().map(|b| b % 17).collect();
        let mixed_chunks = [
            low_alphabet.as_slice(),
            &lcg_payload(32768, 91),
            &[0x55; 32769],
        ]
        .concat();
        let corpus = [
            low_alphabet.as_slice(),
            mixed_chunks.as_slice(),
            b"gpuzstd verification corpus".as_slice(),
            &[0u8; 1][..],
            &[0x5a; 64][..],
            &[0xa5; 1023][..],
            &[0x33; 1024][..],
        ];
        let random_1 = lcg_payload(257, 0x1234_5678_9abc_def0);
        let random_2 = lcg_payload(4096, 0xfeed_beef_cafe_f00d);
        for payload in corpus
            .into_iter()
            .chain([random_1.as_slice(), random_2.as_slice()])
        {
            let Some(compressed_a) = compress_if_available(payload) else {
                return;
            };
            let Some(compressed_b) = compress_if_available(payload) else {
                return;
            };
            assert_eq!(compressed_a, compressed_b);
            let decoded_cpu = zstd::decode_all(Cursor::new(&compressed_a)).expect("cpu decode");
            assert_eq!(decoded_cpu, payload);
            let decoded_gpu = decompress_exact(&compressed_a, payload.len());
            assert_eq!(decoded_gpu, payload);
        }
    }
    #[test]
    fn concurrent_encodes_use_independent_buffers() {
        let input = lcg_payload(backend::CHUNK_SIZE as usize + 1, 71);
        let Some(expected) = compress_if_available(&input) else {
            return;
        };
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    let encoded = compress_if_available(&input).expect("Metal dispatch");
                    assert_eq!(encoded, expected);
                    assert_eq!(decompress_exact(&encoded, input.len()), input);
                });
            }
        });
    }

    #[test]
    #[ignore]
    fn gpu_vs_cpu_benchmark() {
        let sizes = [4 * 1024, 32 * 1024, 128 * 1024, 1024 * 1024];
        let iterations = [10usize, 6, 4, 2];
        for (&size, &iters) in sizes.iter().zip(iterations.iter()) {
            let payload = lcg_payload(size, 0x1234_5678_9abc_def0 ^ size as u64);
            let cpu_start = Instant::now();
            for _ in 0..iters {
                let _ = zstd::encode_all(Cursor::new(&payload), 1).expect("cpu encode");
            }
            let cpu_elapsed = cpu_start.elapsed();
            let gpu_start = Instant::now();
            let mut last = None;
            for _ in 0..iters {
                let Some(compressed) = compress_if_available(&payload) else {
                    return;
                };
                last = Some(compressed);
            }
            let gpu_elapsed = gpu_start.elapsed();
            if let Some(compressed) = last {
                let decoded = zstd::decode_all(Cursor::new(&compressed)).expect("cpu decode");
                assert_eq!(decoded, payload);
            }
            let cpu_avg = cpu_elapsed.as_secs_f64() * 1e6 / iters as f64;
            let gpu_avg = gpu_elapsed.as_secs_f64() * 1e6 / iters as f64;
            println!(
                "size={} bytes iters={} cpu_avg_us={:.1} gpu_avg_us={:.1}",
                size, iters, cpu_avg, gpu_avg
            );
        }
    }
    #[test]
    fn gpu_decode_rejects_invalid_frames() {
        let invalid = [0u8, 1, 2, 3, 4, 5];
        let mut out = [0u8; 64];
        let mut out_len = out.len();
        let rc = unsafe {
            decompress_ffi(
                invalid.as_ptr(),
                invalid.len(),
                out.as_mut_ptr(),
                &mut out_len,
            )
        };
        assert_eq!(rc, RC_ZSTD);
    }
    #[test]
    fn gpu_compress_reports_unavailable_when_metal_path_is_unavailable() {
        let payload = b"gpuzstd availability fallback";
        let mut out = vec![0u8; payload.len().saturating_mul(4).saturating_add(512)];
        let mut out_len = out.len();
        let rc = unsafe {
            compress_ffi(
                payload.as_ptr(),
                payload.len(),
                1,
                out.as_mut_ptr(),
                &mut out_len,
            )
        };
        if rc == RC_GPU_UNAVAILABLE {
            eprintln!("gpuzstd_metal unavailable; skipping Metal availability assertion");
            return;
        }
        if cfg!(not(all(target_os = "macos", target_arch = "aarch64"))) {
            assert_eq!(rc, RC_GPU_UNAVAILABLE);
        } else {
            assert_eq!(rc, RC_OK);
        }
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    #[test]
    fn gpu_huffman_parity() {
        let alphabet: Vec<u8> = (0..=255).collect();
        for payload in [
            b"gpuzstd metal huffman parity payload".as_slice(),
            b"gpuzstd metal huffman decode roundtrip",
            b"abccdd",
            b"",
            &[0x55; 32],
            &[0, 1, 2, 3],
            &alphabet,
        ] {
            let (encoded, lengths) = test_support::huffman_encode(payload).unwrap();
            let mut compressed = vec![0u8; encoded.len()];
            let mut written = compressed.len();
            let mut actual_lengths = [0xff; 256];
            let rc = unsafe {
                gpuzstd_metal_huff_encode(
                    payload.as_ptr(),
                    payload.len(),
                    compressed.as_mut_ptr(),
                    compressed.len(),
                    &mut written,
                    actual_lengths.as_mut_ptr(),
                    actual_lengths.len(),
                )
            };
            if skip_if_unavailable(rc) {
                return;
            }
            assert_eq!(rc, RC_OK);
            assert_eq!(written, encoded.len());
            assert_eq!(actual_lengths, lengths);
            assert_eq!(compressed, encoded);
            let mut decoded = vec![0u8; payload.len()];
            let rc = unsafe {
                gpuzstd_metal_huff_decode(
                    encoded.as_ptr(),
                    encoded.len(),
                    lengths.as_ptr(),
                    lengths.len(),
                    decoded.as_mut_ptr(),
                    decoded.len(),
                )
            };
            assert_eq!(rc, RC_OK);
            assert_eq!(decoded, payload);
        }
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    #[test]
    fn metal_rejects_overlapping_or_out_of_bounds_ranges() {
        let input = [1u8; 12];
        let mut output = [GpuZstdSequence::default(); 3];
        for (offsets, expected) in [
            ([0u32, 1, 1], RC_INVALID),
            ([0, 2, 1], RC_INVALID),
            ([1, 2, 3], RC_INVALID),
            ([0, 1, 3], RC_NO_SPACE),
        ] {
            let rc = unsafe {
                gpuzstd_metal_write_sequences(
                    input.as_ptr(),
                    input.len(),
                    4,
                    3,
                    64,
                    offsets.as_ptr(),
                    offsets.len() as u32,
                    output.as_mut_ptr(),
                    output.len() as u32,
                )
            };
            if skip_if_unavailable(rc) {
                return;
            }
            assert_eq!(rc, expected);
        }
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    #[test]
    fn metal_preserves_output_on_a_count_write_disagreement() {
        // One match followed by one tail. A smaller or larger range is invalid.
        let input = b"abcabcabc";
        for (capacity, expected) in [(1, RC_NO_SPACE), (3, RC_INVALID)] {
            let mut output = [GpuZstdSequence {
                reserved: 99,
                ..Default::default()
            }; 3];
            let rc = unsafe {
                gpuzstd_metal_write_sequences(
                    input.as_ptr(),
                    input.len(),
                    backend::CHUNK_SIZE,
                    backend::MIN_MATCH,
                    backend::MAX_MATCH,
                    [0].as_ptr(),
                    1,
                    output.as_mut_ptr(),
                    capacity,
                )
            };
            if skip_if_unavailable(rc) {
                return;
            }
            assert_eq!(rc, expected);
            assert!(output.iter().all(|seq| seq.reserved == 99));
        }
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    #[test]
    fn gpu_fse_parity() {
        let symbols: Vec<u16> = vec![0, 1, 2, 3, 2, 1, 0, 3, 3, 2, 1];
        let mut counts = vec![0u32; 4];
        for &sym in &symbols {
            counts[sym as usize] += 1;
        }
        let norm = test_support::fse_normalize(&counts, 5).expect("normalize");
        let cpu_encoded = test_support::fse_encode(&symbols, &norm, 3, 5).expect("cpu encode");
        let mut gpu_out = vec![0u8; cpu_encoded.len().saturating_mul(2).saturating_add(16)];
        let mut gpu_len = gpu_out.len();
        let rc = unsafe {
            gpuzstd_metal_fse_encode(
                symbols.as_ptr(),
                symbols.len(),
                norm.as_ptr(),
                norm.len(),
                3,
                5,
                gpu_out.as_mut_ptr(),
                gpu_out.len(),
                &mut gpu_len,
            )
        };
        if rc == RC_GPU_UNAVAILABLE {
            eprintln!("gpuzstd_metal unavailable; skipping test");
            return;
        }
        assert_eq!(rc, RC_OK);
        gpu_out.truncate(gpu_len);
        assert_eq!(gpu_out, cpu_encoded);
        let mut gpu_symbols = vec![0u16; symbols.len()];
        let rc = unsafe {
            gpuzstd_metal_fse_decode(
                gpu_out.as_ptr(),
                gpu_out.len(),
                norm.as_ptr(),
                norm.len(),
                3,
                5,
                gpu_symbols.as_mut_ptr(),
                gpu_symbols.len(),
            )
        };
        assert_eq!(rc, RC_OK);
        assert_eq!(gpu_symbols, symbols);
        let cpu_decoded =
            test_support::fse_decode(&cpu_encoded, symbols.len(), &norm, 3, 5).expect("decode");
        assert_eq!(cpu_decoded, symbols);
    }
}
