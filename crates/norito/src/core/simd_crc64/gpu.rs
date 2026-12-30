//! Optional CRC64 helpers. Check a library once, then keep it only while
//! its sampled checksums agree with the portable implementation.

use std::{
    ffi::{CStr, c_void},
    path::PathBuf,
    sync::{LazyLock, Mutex},
};

use super::crc64_fallback;
use crate::accelerator::{
    Library,
    helpers::{self, DEFAULT_MIN_BYTES},
};

type GpuFn = unsafe extern "C" fn(*const u8, usize, *mut u64) -> i32;

struct Helper {
    _library: Library,
    compute: GpuFn,
    calls: usize,
}

static MIN_BYTES: LazyLock<usize> =
    LazyLock::new(|| helpers::min_bytes("NORITO_GPU_CRC64_MIN_BYTES"));

// A miss or a failed parity check is final for this process. A rejected
// helper must never be reloaded on a later, unsampled request.
static BACKEND: LazyLock<Mutex<Option<Helper>>> = LazyLock::new(|| {
    #[cfg(any(test, debug_assertions))]
    let path = std::env::var_os("NORITO_CRC64_GPU_LIB").map(PathBuf::from);
    #[cfg(not(any(test, debug_assertions)))]
    let path = None;
    Mutex::new(load_backend(path))
});

pub(super) fn try_crc64(data: &[u8]) -> Option<u64> {
    if data.len() < *MIN_BYTES {
        return None;
    }
    compute_checked(&mut BACKEND.lock().expect("CRC64 helper cache"), data)
}

fn compute_checked(backend: &mut Option<Helper>, data: &[u8]) -> Option<u64> {
    let helper = backend.as_mut()?;
    let crc = compute(helper.compute, data).ok()?;
    helper.calls = helper.calls.saturating_add(1);
    if (helper.calls <= 4 || helper.calls.is_multiple_of(257)) && crc != crc64_fallback(data) {
        *backend = None;
        return None;
    }
    Some(crc)
}

fn load_backend(path: Option<PathBuf>) -> Option<Helper> {
    if let Some(path) = path
        && let Some(helper) = load(
            [path],
            &[
                c"norito_crc64_gpu",
                c"norito_crc64_metal",
                c"norito_crc64_cuda",
            ],
        )
    {
        return Some(helper);
    }
    #[cfg(feature = "metal-crc64")]
    if let Some(helper) = load(
        helpers::paths(&[
            #[cfg(target_os = "macos")]
            "libnorito_crc64_metal.dylib",
            #[cfg(target_os = "macos")]
            "libjsonstage1_metal.dylib",
        ]),
        &[c"norito_crc64_gpu", c"norito_crc64_metal"],
    ) {
        return Some(helper);
    }
    #[cfg(feature = "cuda-crc64")]
    {
        load_cuda()
    }
    #[cfg(not(feature = "cuda-crc64"))]
    {
        None
    }
}

#[cfg(feature = "cuda-crc64")]
fn load_cuda() -> Option<Helper> {
    let paths = helpers::paths(&[
        #[cfg(target_os = "macos")]
        "libnorito_crc64_cuda.dylib",
        #[cfg(unix)]
        "libnorito_crc64_cuda.so",
        #[cfg(target_os = "macos")]
        "libjsonstage1_cuda.dylib",
        #[cfg(unix)]
        "libjsonstage1_cuda.so",
        #[cfg(windows)]
        "norito_crc64_cuda.dll",
        #[cfg(windows)]
        "jsonstage1_cuda.dll",
    ]);
    load(paths, &[c"norito_crc64_gpu", c"norito_crc64_cuda"])
}

fn load(paths: impl IntoIterator<Item = PathBuf>, symbols: &[&CStr]) -> Option<Helper> {
    for path in paths {
        let Some(library) = Library::open(&path) else {
            continue;
        };
        let Some(symbol) = symbols.iter().find_map(|name| library.symbol(name)) else {
            continue;
        };
        // SAFETY: CRC64 exports share this C ABI. Helper owns the live
        // library and the cache lock spans every call, including rejection.
        let compute = unsafe { std::mem::transmute::<*mut c_void, GpuFn>(symbol) };
        gpu_crc64_self_test(compute).ok()?;
        return Some(Helper {
            _library: library,
            compute,
            calls: 0,
        });
    }
    None
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum GpuSelfTestFailure {
    HelperError(i32),
    Mismatch { expected: u64, actual: u64 },
}

fn compute(func: GpuFn, data: &[u8]) -> Result<u64, GpuSelfTestFailure> {
    let mut out = 0;
    // SAFETY: The slice and the writable result remain live for the entire call.
    let rc = unsafe { func(data.as_ptr(), data.len(), &mut out) };
    if rc != 0 {
        return Err(GpuSelfTestFailure::HelperError(rc));
    }
    Ok(out)
}

fn check_gpu_crc_sample(func: GpuFn, sample: &[u8]) -> Result<(), GpuSelfTestFailure> {
    let expected = crc64_fallback(sample);
    let actual = compute(func, sample)?;
    if actual != expected {
        return Err(GpuSelfTestFailure::Mismatch { expected, actual });
    }
    Ok(())
}

fn gpu_crc64_self_test(func: GpuFn) -> Result<(), GpuSelfTestFailure> {
    const SAMPLE_A: &[u8] = b"norito-crc64-gpu-self-test";
    const SAMPLE_B: &[u8] = &[
        0x00, 0xFF, 0x10, 0x20, 0x7E, 0x33, 0x44, 0x99, 0xAB, 0xCD, 0xEF, 0x01, 0x12, 0x23, 0x34,
        0x45, 0x56,
    ];
    const SAMPLE_C: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
    const SAMPLES: &[&[u8]] = &[SAMPLE_A, SAMPLE_B, SAMPLE_C];
    for sample in SAMPLES {
        check_gpu_crc_sample(func, sample)?;
    }
    for &len in &[
        16 * 1024 - 1,
        16 * 1024,
        16 * 1024 + 1,
        DEFAULT_MIN_BYTES,
        DEFAULT_MIN_BYTES + 17,
        512 * 1024 + 31,
    ] {
        let sample = gpu_crc_self_test_payload(len, len as u64 ^ 0x4e4f_5249_544f_4750);
        check_gpu_crc_sample(func, &sample)?;
    }
    Ok(())
}

fn gpu_crc_self_test_payload(len: usize, mut seed: u64) -> Vec<u8> {
    let mut out = vec![0u8; len];
    for byte in &mut out {
        seed ^= seed << 7;
        seed ^= seed >> 9;
        seed ^= seed << 8;
        *byte = seed as u8;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::Path, process::Command};

    #[test]
    fn gpu_crc_matches_when_available() {
        let payload = vec![0; DEFAULT_MIN_BYTES];
        if let Some(gpu) = try_crc64(&payload) {
            assert_eq!(gpu, crc64_fallback(&payload));
        }
    }

    #[cfg(feature = "cuda-crc64")]
    #[test]
    fn cuda_crc64_loads_required_helper_when_requested() {
        if std::env::var_os("NORITO_CRC64_CUDA_REQUIRE").is_none() {
            return;
        }
        let mut backend = load_cuda();
        let data = b"required norito cuda crc64 helper";
        assert_eq!(
            compute_checked(&mut backend, data),
            Some(crc64_fallback(data))
        );
    }

    unsafe extern "C" fn crc64_good_stub(data: *const u8, len: usize, out: *mut u64) -> i32 {
        if data.is_null() || out.is_null() {
            return -1;
        }
        let bytes = unsafe { std::slice::from_raw_parts(data, len) };
        let crc = crc64_fallback(bytes);
        unsafe { *out = crc };
        0
    }

    unsafe extern "C" fn crc64_bad_stub(_data: *const u8, _len: usize, out: *mut u64) -> i32 {
        if out.is_null() {
            return -1;
        }
        unsafe { *out = 0 };
        0
    }

    unsafe extern "C" fn crc64_large_bad_stub(data: *const u8, len: usize, out: *mut u64) -> i32 {
        if data.is_null() || out.is_null() {
            return -1;
        }
        let bytes = unsafe { std::slice::from_raw_parts(data, len) };
        let mut crc = crc64_fallback(bytes);
        if len >= DEFAULT_MIN_BYTES {
            crc ^= 1;
        }
        unsafe { *out = crc };
        0
    }

    unsafe extern "C" fn crc64_error_stub(_data: *const u8, _len: usize, _out: *mut u64) -> i32 {
        7
    }

    #[test]
    fn gpu_crc64_self_test_accepts_matching_helper() {
        assert_eq!(gpu_crc64_self_test(crc64_good_stub), Ok(()));
    }

    #[test]
    fn gpu_crc64_self_test_rejects_mismatched_helper_output() {
        let err = gpu_crc64_self_test(crc64_bad_stub)
            .expect_err("crc64 helper with mismatched output must fail self-test");
        assert!(matches!(err, GpuSelfTestFailure::Mismatch { .. }));
    }

    #[test]
    fn gpu_crc64_self_test_rejects_large_only_mismatch() {
        let err = gpu_crc64_self_test(crc64_large_bad_stub)
            .expect_err("crc64 helper with large-payload mismatch must fail self-test");
        assert!(matches!(err, GpuSelfTestFailure::Mismatch { .. }));
    }

    #[test]
    fn gpu_crc64_self_test_rejects_helper_errors() {
        let err = gpu_crc64_self_test(crc64_error_stub)
            .expect_err("crc64 helper with non-zero return code must fail self-test");
        assert_eq!(err, GpuSelfTestFailure::HelperError(7));
    }

    fn build_crc64_stub(dir: &Path) -> PathBuf {
        const SRC: &str = r#"
        const POLY_REV: u64 = 0xC96C_5795_D787_0F42;

        #[no_mangle]
        pub unsafe extern "C" fn norito_crc64_gpu(
            data: *const u8,
            len: usize,
            out: *mut u64,
        ) -> i32 {
            if data.is_null() || out.is_null() {
                return -1;
            }
            let bytes = std::slice::from_raw_parts(data, len);
            if bytes == b"unavailable" {
                return 7;
            }
            let mut crc = !0u64;
            for &b in bytes {
                crc ^= b as u64;
                for _ in 0..8 {
                    if (crc & 1) != 0 {
                        crc = (crc >> 1) ^ POLY_REV;
                    } else {
                        crc >>= 1;
                    }
                }
            }
            unsafe { *out = !crc ^ u64::from(bytes == b"payload") };
            0
        }
        "#;
        fs::create_dir(dir).expect("create private stub directory");
        let src_path = dir.join("crc64_stub.rs");
        fs::write(&src_path, SRC).expect("write stub source");
        let lib_path = dir.join(
            std::env::consts::DLL_PREFIX.to_owned() + "crc64_stub" + std::env::consts::DLL_SUFFIX,
        );
        let status = Command::new("rustc")
            .args(["--crate-type", "cdylib"])
            .arg(src_path)
            .arg("-o")
            .arg(&lib_path)
            .status()
            .expect("invoke rustc for CRC64 stub");
        assert!(status.success(), "stub rustc failed: {status}");
        lib_path
    }

    #[test]
    fn gpu_crc_sample_mismatch_falls_back_and_disables_backend() {
        // Exercise actual discovery and caching in a fresh process, without
        // changing the environment or global backend of other tests.
        const CHILD: &str = "NORITO_CRC64_TEST_GOOD_CALLS";
        if let Ok(n) = std::env::var(CHILD) {
            assert_eq!(try_crc64(b"unavailable"), None);
            for _ in 0..n.parse::<usize>().unwrap() {
                assert_eq!(try_crc64(b"good"), Some(crc64_fallback(b"good")));
            }
            // The stub passes registration but corrupts this one input. A
            // reload used to let bad results through after the initial checks.
            for _ in 0..8 {
                assert_eq!(
                    super::super::hardware_crc64(b"payload"),
                    crc64_fallback(b"payload")
                );
                assert!(BACKEND.lock().unwrap().is_none());
            }
            return;
        }
        let dir = std::env::temp_dir().join(format!("norito_crc64_stub_{}", std::process::id()));
        let path = build_crc64_stub(&dir);
        // The first four successful calls and every 257th are checked.
        for good_calls in ["1", "3", "256"] {
            let output = Command::new(std::env::current_exe().unwrap())
                .arg("gpu_crc_sample_mismatch_falls_back_and_disables_backend")
                .env(CHILD, good_calls)
                .env("NORITO_CRC64_GPU_LIB", &path)
                .env("NORITO_GPU_CRC64_MIN_BYTES", "1")
                .output()
                .expect("run isolated CRC64 test");
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed"),
                "after {good_calls} good calls: {stdout}{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
