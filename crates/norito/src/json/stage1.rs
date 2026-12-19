//! Stage-1 JSON indexing. All backends produce byte offsets for the same
//! quotes and structural punctuation, even across vector and chunk boundaries.

#[cfg(any(feature = "metal-stage1", feature = "cuda-stage1"))]
mod gpu;
#[cfg(feature = "parallel-stage1")]
mod parallel;
#[cfg(any(
    target_arch = "x86_64",
    all(feature = "simd-accel", target_arch = "aarch64")
))]
mod simd;

#[cfg(all(feature = "parallel-stage1", feature = "bench-internal"))]
pub use parallel::{build_struct_index_parallel_bench, build_struct_index_parallel_with_chunks};

/// Structural index of a JSON document.
pub struct StructIndex {
    /// Byte offsets of unescaped quotes and structural punctuation outside strings.
    pub offsets: Vec<u32>,
}

/// Build JSON structural offsets using the first applicable parallel,
/// SIMD or GPU implementation, falling back to the scalar scanner.
pub fn build_struct_index(input: &str) -> StructIndex {
    if input.len() < 4096 {
        return build_struct_index_scalar(input);
    }
    #[cfg(feature = "parallel-stage1")]
    if input.len() >= parallel::min_bytes()
        && let Some(tape) = parallel::build(input)
    {
        debug_stage1_backend("parallel");
        return tape;
    }
    // A SIMD instruction set enabled at compile time takes priority over
    // GPU dispatch. Runtime-detected SIMD follows the optional GPU helpers.
    #[cfg(any(feature = "metal-stage1", feature = "cuda-stage1"))]
    if !cfg!(any(
        all(
            target_arch = "aarch64",
            feature = "simd-accel",
            target_feature = "neon"
        ),
        all(target_arch = "x86_64", target_feature = "avx2")
    )) && input.len() >= *gpu::MIN_BYTES
    {
        #[cfg(feature = "metal-stage1")]
        if let Some(tape) = gpu::METAL.build(input) {
            return validate_accel("metal", input, tape);
        }
        #[cfg(feature = "cuda-stage1")]
        if let Some(tape) = gpu::CUDA.build(input) {
            return validate_accel("cuda", input, tape);
        }
    }
    #[cfg(any(
        target_arch = "x86_64",
        all(feature = "simd-accel", target_arch = "aarch64")
    ))]
    if let Some((tag, tape)) = simd::try_build(input) {
        return validate_accel(tag, input, tape);
    }
    debug_stage1_backend("scalar");
    build_struct_index_scalar(input)
}

/// Release loaded Stage-1 GPU helpers and clear cached discovery failures.
/// The next eligible request retries discovery.
pub fn reset_stage1_backends() {
    #[cfg(feature = "metal-stage1")]
    gpu::METAL.reset();
    #[cfg(feature = "cuda-stage1")]
    gpu::CUDA.reset();
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum QuoteState {
    Outside,
    Inside,
    Escaped,
}

// Only these three states can cross an arbitrary byte boundary. A backslash
// inside a string escapes exactly the next byte, including another backslash.
fn extend_struct_index_scalar(
    input: &[u8],
    base: usize,
    offsets: &mut Vec<u32>,
    mut state: QuoteState,
) -> QuoteState {
    use QuoteState::*;
    for (idx, &byte) in input.iter().enumerate() {
        match (state, byte) {
            (Outside, b'"') => state = Inside,
            (Inside, b'"') => state = Outside,
            (Outside, b'{' | b'}' | b'[' | b']' | b':' | b',') => {}
            (Inside, b'\\') => {
                state = Escaped;
                continue;
            }
            (Escaped, _) => {
                state = Inside;
                continue;
            }
            _ => continue,
        }
        offsets.push((base + idx) as u32);
    }
    state
}

fn build_struct_index_scalar(input: &str) -> StructIndex {
    let mut offsets = Vec::new();
    extend_struct_index_scalar(input.as_bytes(), 0, &mut offsets, QuoteState::Outside);
    StructIndex { offsets }
}

/// Helper to access the scalar reference builder for parity tests.
///
/// Exposed under the `json` feature for integration tests comparing
/// optimized builders to the scalar reference.
pub fn build_struct_index_scalar_test(input: &str) -> StructIndex {
    build_struct_index_scalar(input)
}
#[cfg(feature = "bench-internal")]
/// Build a scalar reference index for benchmarks.
pub fn build_struct_index_scalar_bench(input: &str) -> StructIndex {
    build_struct_index_scalar(input)
}

#[cfg(any(feature = "metal-stage1", feature = "cuda-stage1", test))]
type Stage1HelperFn = unsafe extern "C" fn(
    in_ptr: *const u8,
    len: usize,
    out_offsets: *mut u32,
    out_capacity: usize,
    out_len: *mut usize,
) -> i32;
#[cfg(any(feature = "metal-stage1", feature = "cuda-stage1", test))]
fn stage1_helper_offsets(len: usize) -> Option<Vec<u32>> {
    // Each input byte can contribute at most one offset. Check the
    // helper ABI before reserving space for a potentially large tape.
    u32::try_from(len).ok()?;
    let mut offsets = Vec::new();
    offsets.try_reserve_exact(len).ok()?;
    Some(offsets)
}
#[cfg(any(feature = "metal-stage1", feature = "cuda-stage1", test))]
fn try_build_struct_index_with_helper(input: &str, func: Stage1HelperFn) -> Option<StructIndex> {
    let bytes = input.as_bytes();
    let mut offsets = stage1_helper_offsets(bytes.len())?;
    let mut out_len: usize = 0;
    // SAFETY: The input stays live throughout the call and the output
    // has room for one u32 per byte. Only a successful call initializes it.
    let rc = unsafe {
        func(
            bytes.as_ptr(),
            bytes.len(),
            offsets.as_mut_ptr(),
            bytes.len(),
            &mut out_len,
        )
    };
    if rc != 0 || out_len > bytes.len() {
        return None;
    }
    // SAFETY: The ABI guarantees that a successful helper initialized
    // the reported prefix and we checked that it fits the allocation.
    unsafe {
        offsets.set_len(out_len);
    }
    Some(StructIndex { offsets })
}
#[inline]
fn accel_tape_is_sane(input: &str, acc: &StructIndex) -> bool {
    let bytes = input.as_bytes();
    let mut prev: Option<usize> = None;
    for &off in &acc.offsets {
        let off = off as usize;
        if off >= bytes.len() {
            return false;
        }
        if let Some(prev) = prev
            && off <= prev
        {
            return false;
        }
        match bytes[off] {
            b'"' | b'{' | b'}' | b'[' | b']' | b':' | b',' => {}
            _ => return false,
        }
        prev = Some(off);
    }
    true
}
#[cfg(any(feature = "metal-stage1", feature = "cuda-stage1", test))]
fn stage1_helper_self_test(func: Stage1HelperFn) -> bool {
    const CASES: &[&str] = &[
        r#"{"a":1}"#,
        r#"{"nested":[{"quote":"a\\\"b"},2,3],"tail":true}"#,
        r#"[{"k":"v"}, {"esc":"\\\\"}, [1,2,{"z":0}]]"#,
        // Even malformed input must reach the parser with the same offsets.
        r#"[\"a",2,3]"#,
    ];
    CASES.iter().all(|input| {
        try_build_struct_index_with_helper(input, func)
            .is_some_and(|acc| acc.offsets == build_struct_index_scalar(input).offsets)
    })
}
#[inline(always)]
fn debug_stage1_backend(tag: &str) {
    #[cfg(debug_assertions)]
    {
        if crate::debug_trace_enabled() {
            eprintln!("norito/json: stage1 backend = {tag}");
        }
    }
    let _ = tag;
}
#[inline]
#[allow(dead_code)]
fn validate_accel(tag: &str, input: &str, acc: StructIndex) -> StructIndex {
    debug_stage1_backend(tag);
    #[cfg(all(debug_assertions, feature = "stage1-validate"))]
    {
        static BANNER: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        BANNER.get_or_init(|| {
            if crate::debug_trace_enabled() {
                eprintln!("norito/json: stage1-validate enabled (debug), validating accelerated tapes against scalar for inputs ≤256KiB");
            }
        });
    }
    if !accel_tape_is_sane(input, &acc) {
        if crate::debug_trace_enabled() {
            eprintln!(
                "norito/json: stage1 {} returned malformed offsets; falling back to scalar",
                tag
            );
        }
        return build_struct_index_scalar(input);
    }
    #[cfg(all(debug_assertions, feature = "stage1-validate"))]
    if input.len() <= 256 * 1024 {
        let scalar = build_struct_index_scalar(input);
        if scalar.offsets != acc.offsets {
            if crate::debug_trace_enabled() {
                eprintln!(
                    "norito/json: stage1 {} mismatch; falling back to scalar (acc={} vs scalar={})",
                    tag,
                    acc.offsets.len(),
                    scalar.offsets.len()
                );
            }
            return scalar;
        }
    }
    acc
}

#[cfg(test)]
mod accel_tape_validation_tests {
    #[cfg(feature = "parallel-stage1")]
    use super::parallel;
    use super::{
        StructIndex, build_struct_index_scalar, extend_struct_index_scalar,
        stage1_helper_self_test, try_build_struct_index_with_helper, validate_accel,
    };
    use std::{ptr, slice};
    #[test]
    fn validate_accel_rejects_out_of_bounds_offsets() {
        let input = "{\"a\":1}";
        let got = validate_accel("test", input, StructIndex { offsets: vec![999] });
        assert_eq!(got.offsets, build_struct_index_scalar(input).offsets);
    }
    #[test]
    fn validate_accel_rejects_non_structural_offsets() {
        let input = "{\"a\":1}";
        let got = validate_accel("test", input, StructIndex { offsets: vec![2] });
        assert_eq!(got.offsets, build_struct_index_scalar(input).offsets);
    }
    #[cfg(all(debug_assertions, feature = "stage1-validate"))]
    #[test]
    fn validate_accel_recovers_missing_structural_offsets() {
        let got = validate_accel("test", "[]", StructIndex { offsets: vec![0] });
        assert_eq!(got.offsets, [0, 1]);
    }
    unsafe extern "C" fn stage1_helper_match(
        in_ptr: *const u8,
        len: usize,
        out_offsets: *mut u32,
        out_capacity: usize,
        out_len: *mut usize,
    ) -> i32 {
        let input = unsafe { std::str::from_utf8_unchecked(slice::from_raw_parts(in_ptr, len)) };
        let tape = build_struct_index_scalar(input);
        unsafe {
            *out_len = tape.offsets.len();
        }
        if tape.offsets.len() > out_capacity {
            return 2;
        }
        unsafe {
            ptr::copy_nonoverlapping(tape.offsets.as_ptr(), out_offsets, tape.offsets.len());
        }
        0
    }
    unsafe extern "C" fn stage1_helper_mismatch(
        in_ptr: *const u8,
        len: usize,
        out_offsets: *mut u32,
        out_capacity: usize,
        out_len: *mut usize,
    ) -> i32 {
        // Omit an otherwise valid offset to exercise the full comparison.
        let rc = unsafe { stage1_helper_match(in_ptr, len, out_offsets, out_capacity, out_len) };
        if rc == 0 {
            unsafe { *out_len = (*out_len).saturating_sub(1) };
        }
        rc
    }
    unsafe extern "C" fn stage1_helper_error(
        _in_ptr: *const u8,
        _len: usize,
        _out_offsets: *mut u32,
        _out_capacity: usize,
        _out_len: *mut usize,
    ) -> i32 {
        7
    }
    unsafe extern "C" fn stage1_helper_invalid_len(
        _in_ptr: *const u8,
        _len: usize,
        _out_offsets: *mut u32,
        out_capacity: usize,
        out_len: *mut usize,
    ) -> i32 {
        unsafe {
            *out_len = out_capacity.saturating_add(1);
        }
        0
    }
    #[test]
    fn stage1_helper_self_test_accepts_matching_offsets() {
        assert!(stage1_helper_self_test(stage1_helper_match));
    }
    #[test]
    fn stage1_helper_self_test_rejects_mismatched_offsets() {
        assert!(!stage1_helper_self_test(stage1_helper_mismatch));
    }
    #[test]
    fn stage1_helper_self_test_rejects_helper_errors() {
        assert!(!stage1_helper_self_test(stage1_helper_error));
    }
    #[test]
    fn stage1_helper_offsets_respect_abi_bounds() {
        #[cfg(target_pointer_width = "64")]
        assert!(super::stage1_helper_offsets(u32::MAX as usize + 1).is_none());
        for input in ["", "[[]]"] {
            let got = try_build_struct_index_with_helper(input, stage1_helper_match).unwrap();
            assert_eq!(got.offsets, build_struct_index_scalar(input).offsets);
        }
    }
    #[test]
    fn helper_builder_rejects_invalid_reported_length() {
        let input = "{\"a\":1}";
        assert!(try_build_struct_index_with_helper(input, stage1_helper_invalid_len).is_none());
    }
    #[cfg(feature = "cuda-stage1")]
    #[test]
    fn cuda_stage1_backend_matches_scalar_when_required_or_available() {
        let mut input = String::from("{\"rows\":[");
        for idx in 0..2048 {
            if idx != 0 {
                input.push(',');
            }
            input.push_str("{\"id\":");
            input.push_str(&idx.to_string());
            input.push_str(",\"name\":\"row\\\\\\\"");
            input.push_str(&(idx % 17).to_string());
            input.push_str("\",\"values\":[1,2,3]}");
        }
        input.push_str("]}");
        let got = super::gpu::CUDA.build(&input);
        let Some(got) = got else {
            if std::env::var_os("JSONSTAGE1_CUDA_REQUIRE").is_some() {
                panic!("JSONSTAGE1_CUDA_REQUIRE requires Norito to load the CUDA Stage-1 helper");
            }
            eprintln!("jsonstage1_cuda unavailable; skipping Norito CUDA Stage-1 assertion");
            return;
        };
        assert_eq!(got.offsets, build_struct_index_scalar(&input).offsets);
    }
    #[test]
    fn scalar_resume_matches_full_scan_across_mid_string_split() {
        let input = r#"{"s":"abc\\\"def\\\\ghi"}"#;
        let split = input.find("\\\"").expect("escape in input") + 1;
        let mut resumed = Vec::new();
        let state = extend_struct_index_scalar(
            &input.as_bytes()[..split],
            0,
            &mut resumed,
            super::QuoteState::Outside,
        );
        let state =
            extend_struct_index_scalar(&input.as_bytes()[split..], split, &mut resumed, state);
        let full = build_struct_index_scalar(input);
        assert_eq!(resumed, full.offsets);
        assert_eq!(state, super::QuoteState::Outside);
    }
    #[cfg(feature = "parallel-stage1")]
    #[test]
    fn parallel_stage1_matches_scalar_when_chunk_starts_inside_string() {
        let mut input = String::from("{\"s\":\"");
        input.push_str(&"a".repeat(300 * 1024));
        input.push_str("\",\"x\":1,\"tail\":[true,false,null]}");
        let scalar = build_struct_index_scalar(&input);
        let parallel = parallel::build(&input).expect("parallel stage1 should plan chunks");
        assert_eq!(parallel.offsets, scalar.offsets);
    }
    #[cfg(feature = "parallel-stage1")]
    #[test]
    fn parallel_stage1_matches_scalar_when_chunk_splits_escaped_quote() {
        let chunk_goal = 256usize * 1024;
        let mut input = String::from("{\"s\":\"");
        let filler = chunk_goal
            .checked_sub(input.len() + 1)
            .expect("test prefix shorter than first chunk");
        input.push_str(&"a".repeat(filler));
        input.push('\\');
        input.push('"');
        input.push_str("still in string\",\"x\":1}");
        let scalar = build_struct_index_scalar(&input);
        let parallel = parallel::build(&input).expect("parallel stage1 should plan chunks");
        assert_eq!(parallel.offsets, scalar.offsets);
    }
}
