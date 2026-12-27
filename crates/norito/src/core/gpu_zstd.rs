//! Optional GPU Zstd compression. Only large writes or an explicit availability
//! probe initialize a helper. Reads use the same CPU decoder on every target.

use std::{
    io,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

#[cfg(all(
    any(unix, windows),
    not(all(target_os = "macos", target_arch = "aarch64"))
))]
mod cuda;

type CompressFn = unsafe extern "C" fn(
    src: *const u8,
    src_len: usize,
    level: i32,
    dst: *mut u8,
    dst_len: *mut usize,
) -> i32;
type DecompressFn =
    unsafe extern "C" fn(src: *const u8, src_len: usize, dst: *mut u8, dst_len: *mut usize) -> i32;

#[derive(Debug, thiserror::Error)]
enum HelperError {
    #[error("{stage} rc={rc} ({}) output_len={len} cap={cap}", rc_label(*.rc))]
    Output {
        stage: &'static str,
        rc: i32,
        len: usize,
        cap: usize,
    },
    #[error("CPU decoding of the helper's single Zstd frame failed: {0}")]
    CpuDecode(super::Error),
    #[error("CPU compression failed: {0}")]
    CpuEncode(#[from] io::Error),
    #[error("{0} mismatch")]
    Mismatch(&'static str),
}

fn rc_label(rc: i32) -> &'static str {
    match rc {
        0 => "ok",
        1 => "invalid",
        2 => "no_space",
        3 => "gpu_unavailable",
        4 => "zstd_error",
        _ => "unknown",
    }
}

fn helper_output(
    stage: &'static str,
    cap: usize,
    call: impl FnOnce(&mut [u8], &mut usize) -> i32,
) -> Result<Vec<u8>, HelperError> {
    let mut out = vec![0; cap];
    let mut len = cap;
    let rc = call(&mut out, &mut len);
    if rc != 0 || len == 0 || len > cap {
        return Err(HelperError::Output {
            stage,
            rc,
            len,
            cap,
        });
    }
    out.truncate(len);
    Ok(out)
}

struct Backend {
    compress: CompressFn,
    decompress: DecompressFn,
    calls: AtomicUsize,
    disabled: AtomicBool,
    // Metal is linked directly. CUDA function pointers borrow this handle.
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    _library: Option<crate::accelerator::Library>,
}

static BACKEND: OnceLock<Option<Backend>> = OnceLock::new();
const VALIDATE_INITIAL_CALLS: usize = 4;
const VALIDATE_INTERVAL: usize = 257;

impl Backend {
    fn new(compress: CompressFn, decompress: DecompressFn) -> Self {
        Self {
            compress,
            decompress,
            calls: AtomicUsize::new(0),
            disabled: AtomicBool::new(false),
            #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
            _library: None,
        }
    }

    fn encode(&self, payload: &[u8], level: i32) -> Result<Vec<u8>, HelperError> {
        // Both plugins store incompressible blocks raw. A single Zstd bound
        // covers that case, so a helper error never needs a larger retry.
        let cap = zstd::zstd_safe::compress_bound(payload.len());
        helper_output("gpu_compress", cap, |dst, len| unsafe {
            (self.compress)(
                payload.as_ptr(),
                payload.len(),
                level,
                dst.as_mut_ptr(),
                len,
            )
        })
    }

    fn check_decode(
        &self,
        stage: &'static str,
        encoded: &[u8],
        expected: &[u8],
    ) -> Result<(), HelperError> {
        let decoded = helper_output(stage, expected.len(), |dst, len| unsafe {
            (self.decompress)(encoded.as_ptr(), encoded.len(), dst.as_mut_ptr(), len)
        })?;
        if decoded != expected {
            return Err(HelperError::Mismatch(stage));
        }
        Ok(())
    }

    fn check_sample(&self, sample: &[u8]) -> Result<(), HelperError> {
        // Verify the same helper output against both decoders, then exercise
        // the helper decoder with an independently encoded frame.
        let encoded = self.encode(sample, 1)?;
        if super::decode_zstd_exact(&encoded, sample.len()).map_err(HelperError::CpuDecode)?
            != sample
        {
            return Err(HelperError::Mismatch("cpu_decode_gpu_output"));
        }
        self.check_decode("gpu_roundtrip_decompress", &encoded, sample)?;
        self.check_decode(
            "gpu_decode_cpu_output",
            &zstd::encode_all(sample, 1)?,
            sample,
        )
    }

    fn self_test(&self) -> Result<(), HelperError> {
        self.check_sample(b"norito gpu roundtrip parity check v1")?;
        let cutoff = super::heuristics::get().min_compress_bytes_gpu;
        for len in [cutoff, cutoff.saturating_add(257)] {
            self.check_sample(&deterministic_payload(
                len,
                len as u64 ^ 0x4750_555a_5354_4421,
            ))?;
        }
        Ok(())
    }

    fn verified(self, name: &str) -> Option<Self> {
        if let Err(err) = self.self_test() {
            eprintln!(
                "[norito::gpu_zstd] {name} backend failed self-test ({err}). Falling back to CPU."
            );
            return None;
        }
        Some(self)
    }

    fn validate_sample(&self, payload: &[u8], encoded: &[u8]) -> bool {
        let call = self.calls.fetch_add(1, Ordering::Relaxed).saturating_add(1);
        if call > VALIDATE_INITIAL_CALLS && !call.is_multiple_of(VALIDATE_INTERVAL) {
            return true;
        }
        if super::decode_zstd_exact(encoded, payload.len()).is_ok_and(|decoded| decoded == payload)
        {
            return true;
        }
        self.disabled.store(true, Ordering::SeqCst);
        false
    }
}

fn deterministic_payload(len: usize, mut seed: u64) -> Vec<u8> {
    let mut out = vec![0u8; len];
    for (idx, byte) in out.iter_mut().enumerate() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        *byte = (seed as u8) ^ (idx as u8).wrapping_mul(31);
    }
    out
}

fn init_backend() -> Option<Backend> {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        Backend::new(
            gpuzstd_metal::gpu_zstd_compress,
            gpuzstd_metal::gpu_zstd_decompress,
        )
        .verified("Metal")
    }
    #[cfg(all(
        any(unix, windows),
        not(all(target_os = "macos", target_arch = "aarch64"))
    ))]
    {
        cuda::load()
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

fn backend() -> Option<&'static Backend> {
    if !super::hw::gpu_policy_allowed() {
        return None;
    }
    BACKEND
        .get_or_init(init_backend)
        .as_ref()
        .filter(|gpu| !gpu.disabled.load(Ordering::SeqCst))
}

/// Returns `true` if a supported GPU backend (CUDA or Metal) is available.
pub fn available() -> bool {
    backend().is_some()
}

/// Compress an owned payload using the selected hardware or CPU backend.
pub fn encode_all(payload: Vec<u8>, level: i32) -> io::Result<Vec<u8>> {
    encode_slice(&payload, level)
}

/// Borrow the original bytes so an adaptive caller can still emit them.
pub(super) fn encode_slice(payload: &[u8], level: i32) -> io::Result<Vec<u8>> {
    if payload.len() >= super::heuristics::get().min_compress_bytes_gpu
        && let Some(gpu) = backend()
        && let Ok(encoded) = gpu.encode(payload, level)
        && gpu.validate_sample(payload, &encoded)
    {
        return Ok(encoded);
    }
    zstd::encode_all(payload, level)
}

/// Decode one Zstd frame of the declared size without initializing a GPU.
pub fn decode_all(compressed: &[u8], uncompressed_size: u64) -> Result<Vec<u8>, super::Error> {
    super::decode_zstd_exact(compressed, super::payload_len_to_usize(uncompressed_size)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Error, hw::GpuPolicyGuard};
    use std::{io::Write, ptr, slice};

    #[test]
    fn raw_roundtrip() {
        for data in [b"hello world".as_slice(), b""] {
            let encoded = encode_all(data.to_vec(), 1).unwrap();
            assert_eq!(decode_all(&encoded, data.len() as u64).unwrap(), data);
        }
    }

    #[test]
    fn decode_all_accepts_helper_huffman_frame() {
        // Four equal weights. Bit-reversing the codes swaps symbols 1 and 2.
        let frame = [
            0x28, 0xb5, 0x2f, 0xfd, 0x20, 0x40, 0xc5, 0x00, 0x00, 0x02, 0x04, 0x05, 0x82, 0x11,
            0x10, 0x1b, 0x1b, 0x1b, 0x1b, 0x1b, 0x1b, 0x1b, 0x1b, 0x1b, 0x1b, 0x1b, 0x1b, 0x1b,
            0x1b, 0x1b, 0x1b, 0x01, 0x00,
        ];
        assert_eq!(decode_all(&frame, 64).unwrap(), [0, 1, 2, 3].repeat(16));
    }

    #[test]
    fn decode_all_checks_size_before_reading_the_frame() {
        assert!(matches!(
            decode_all(&[], u64::MAX),
            Err(Error::ArchiveLengthExceeded { .. })
        ));
        let frame = encode_all(vec![0; 128], 1).unwrap();
        for len in [0, 127, 129] {
            assert!(matches!(
                decode_all(&frame, len),
                Err(Error::LengthMismatch)
            ));
        }
    }

    #[test]
    fn decode_all_rejects_trailing_zstd_frame() {
        let data = b"trailing frame";
        let mut encoded = zstd::encode_all(data.as_slice(), 1).unwrap();
        encoded.extend(zstd::encode_all(io::empty(), 1).unwrap());
        assert!(matches!(
            decode_all(&encoded, data.len() as u64),
            Err(Error::LengthMismatch)
        ));
    }

    #[test]
    fn encode_all_small_payload_uses_cpu_path() {
        let _policy = GpuPolicyGuard::set(true);
        let data = vec![0xa5; 1024];
        let cpu = zstd::encode_all(data.as_slice(), 1).unwrap();
        assert_eq!(encode_all(data, 1).unwrap(), cpu);
    }

    #[test]
    fn required_cuda_backend_is_registered_when_requested() {
        if std::env::var_os("GPUZSTD_CUDA_REQUIRE").is_none() {
            return;
        }
        let _policy = GpuPolicyGuard::set(true);
        if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            panic!("CUDA required on a Metal target");
        }
        let gpu = backend().expect("GPUZSTD_CUDA_REQUIRE requires the CUDA zstd backend");
        gpu.check_sample(&vec![0x5a; 1024 * 1024]).unwrap();
    }

    #[test]
    fn gpu_encode_decodes_to_payload_when_available() {
        let _policy = GpuPolicyGuard::set(true);
        let Some(gpu) = backend() else {
            eprintln!("GPU backend unavailable, skipping encode parity test");
            return;
        };
        let cutoff = crate::core::heuristics::get().min_compress_bytes_gpu;
        let data = deterministic_payload(cutoff, 0xDEADBEEF);
        let expected = gpu.encode(&data, 1).expect("direct helper encode");
        let encoded = encode_slice(&data, 1).unwrap();
        assert_eq!(encoded, expected, "cutoff must take the helper path");
        assert_eq!(decode_all(&encoded, data.len() as u64).unwrap(), data);
        let cpu = zstd::encode_all(data.as_slice(), 1).unwrap();
        assert_eq!(decode_all(&cpu, data.len() as u64).unwrap(), data);
    }

    #[test]
    fn gpu_decode_matches_cpu_when_available() {
        let _policy = GpuPolicyGuard::set(true);
        let Some(gpu) = backend() else {
            eprintln!("GPU backend unavailable, skipping decode parity test");
            return;
        };
        let data = deterministic_payload(64 * 1024, 0xDEADBEEF);
        let encoded = zstd::encode_all(data.as_slice(), 3).unwrap();
        gpu.check_decode("gpu_decode_cpu_output", &encoded, &data)
            .unwrap();
        assert_eq!(zstd::decode_all(encoded.as_slice()).unwrap(), data);
    }

    unsafe fn write_stub(output: &[u8], dst: *mut u8, dst_len: *mut usize) -> i32 {
        if output.len() > unsafe { *dst_len } {
            return 2;
        }
        unsafe {
            ptr::copy_nonoverlapping(output.as_ptr(), dst, output.len());
            *dst_len = output.len();
        }
        0
    }

    unsafe extern "C" fn compress_stub(
        src: *const u8,
        src_len: usize,
        level: i32,
        dst: *mut u8,
        dst_len: *mut usize,
    ) -> i32 {
        let input = unsafe { slice::from_raw_parts(src, src_len) };
        let encoded = zstd::encode_all(input, level).unwrap();
        unsafe { write_stub(&encoded, dst, dst_len) }
    }

    unsafe extern "C" fn compress_with_trailing_empty_frame(
        src: *const u8,
        src_len: usize,
        level: i32,
        dst: *mut u8,
        dst_len: *mut usize,
    ) -> i32 {
        let input = unsafe { slice::from_raw_parts(src, src_len) };
        let mut encoded = zstd::encode_all(input, level).unwrap();
        encoded.extend(zstd::encode_all(io::empty(), level).unwrap());
        unsafe { write_stub(&encoded, dst, dst_len) }
    }

    unsafe extern "C" fn decompress_stub(
        src: *const u8,
        src_len: usize,
        dst: *mut u8,
        dst_len: *mut usize,
    ) -> i32 {
        let input = unsafe { slice::from_raw_parts(src, src_len) };
        let decoded = zstd::decode_all(input).unwrap();
        unsafe { write_stub(&decoded, dst, dst_len) }
    }

    unsafe extern "C" fn compress_corrupt(
        _: *const u8,
        _: usize,
        _: i32,
        dst: *mut u8,
        dst_len: *mut usize,
    ) -> i32 {
        unsafe { write_stub(&[0xa5; 8], dst, dst_len) }
    }

    unsafe extern "C" fn unavailable(
        _: *const u8,
        _: usize,
        _: i32,
        _: *mut u8,
        _: *mut usize,
    ) -> i32 {
        3
    }

    #[test]
    fn self_test_passes_for_cpu_stubs() {
        Backend::new(compress_stub, decompress_stub)
            .self_test()
            .unwrap();
    }

    #[test]
    fn unavailable_compressor_rejects_registration_and_reports_rc() {
        let gpu = Backend::new(unavailable, decompress_stub);
        let err = gpu.self_test().unwrap_err();
        assert!(matches!(err, HelperError::Output { rc: 3, .. }));
        assert!(err.to_string().contains("rc=3 (gpu_unavailable)"));
        assert!(gpu.verified("stub").is_none());
    }

    #[test]
    fn self_test_rejects_corruption_and_trailing_frames() {
        for compress in [
            compress_corrupt as CompressFn,
            compress_with_trailing_empty_frame,
        ] {
            let gpu = Backend::new(compress, decompress_stub);
            assert!(matches!(
                gpu.self_test(),
                Err(HelperError::CpuDecode(Error::LengthMismatch))
            ));
        }
    }

    #[test]
    fn helper_rejects_invalid_success_lengths_and_never_retries_errors() {
        for (rc, size) in [
            (0, 0),
            (0, 17),
            (1, 16),
            (2, 16),
            (3, 16),
            (4, 16),
            (99, 16),
        ] {
            let mut calls = 0;
            let result = helper_output("test", 16, |_, len| {
                calls += 1;
                *len = size;
                rc
            });
            assert!(matches!(result, Err(HelperError::Output { .. })));
            assert_eq!(calls, 1);
        }
    }

    #[test]
    fn self_test_rejects_wrong_helper_decoding() {
        let gpu = Backend::new(compress_stub, decompress_stub);
        let encoded = zstd::encode_all(b"wrong".as_slice(), 1).unwrap();
        assert!(matches!(
            gpu.check_decode("test", &encoded, b"right"),
            Err(HelperError::Mismatch("test"))
        ));
    }

    #[test]
    fn sampled_validation_rejects_trailing_empty_frame() {
        let gpu = Backend::new(compress_stub, decompress_stub);
        let payload = b"same decoded payload but trailing empty frame";
        let mut encoded = gpu.encode(payload, 1).unwrap();
        encoded.extend(zstd::encode_all(io::empty(), 1).unwrap());
        assert!(!gpu.validate_sample(payload, &encoded));
        assert!(gpu.disabled.load(Ordering::SeqCst));
    }

    #[test]
    fn sampled_validation_accepts_byte_distinct_single_frame_same_payload() {
        let gpu = Backend::new(compress_stub, decompress_stub);
        let payload = b"same decoded payload in a byte-distinct single zstd frame";
        let encoded = gpu.encode(payload, 1).unwrap();
        let mut encoder = zstd::Encoder::new(Vec::new(), 1).unwrap();
        encoder.include_checksum(true).unwrap();
        encoder.write_all(payload).unwrap();
        let checksummed = encoder.finish().unwrap();
        assert_ne!(checksummed, encoded);
        assert!(gpu.validate_sample(payload, &checksummed));
        assert!(!gpu.disabled.load(Ordering::SeqCst));
    }

    #[test]
    fn sampled_validation_checks_initial_calls_then_disables_on_interval_mismatch() {
        let gpu = Backend::new(compress_stub, decompress_stub);
        let payload = b"right";
        let wrong = gpu.encode(b"wrong", 1).unwrap();
        let valid = gpu.encode(payload, 1).unwrap();
        for call in 1..=VALIDATE_INITIAL_CALLS {
            let probe = Backend::new(compress_stub, decompress_stub);
            probe.calls.store(call - 1, Ordering::Relaxed);
            assert!(!probe.validate_sample(payload, &wrong));
            assert!(probe.disabled.load(Ordering::SeqCst));
            assert!(gpu.validate_sample(payload, &valid));
        }
        for _ in VALIDATE_INITIAL_CALLS + 1..VALIDATE_INTERVAL {
            assert!(gpu.validate_sample(payload, &wrong));
        }
        assert!(!gpu.disabled.load(Ordering::SeqCst));
        assert!(!gpu.validate_sample(payload, &wrong));
        assert!(gpu.disabled.load(Ordering::SeqCst));
    }
}
