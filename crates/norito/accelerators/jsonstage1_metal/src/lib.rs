//! jsonstage1_metal: cdylib exporting JSON Stage-1 structural tape builder via Metal.
//!
//! C ABI: `json_stage1_build_tape(input_ptr, input_len, out_offsets, out_capacity, out_len)`
//! Returns 0 on success, 3 when Metal is unavailable, and non-zero on failure.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
unsafe extern "C" {
    fn json_stage1_build_tape_metal_impl(
        input_ptr: *const u8,
        input_len: usize,
        out_offsets: *mut u32,
        out_capacity: usize,
        out_len: *mut usize,
    ) -> i32;
    fn norito_crc64_metal_impl(input_ptr: *const u8, input_len: usize, out_crc: *mut u64) -> i32;
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct NoritoSequenceSpan {
    start: usize,
    end: usize,
}
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
unsafe extern "C" {
    fn norito_sequence_plan_metal_impl(
        input_ptr: *const u8,
        input_len: usize,
        flags: u8,
        out_spans: *mut NoritoSequenceSpan,
        out_capacity: usize,
        out_count: *mut usize,
        out_used: *mut usize,
    ) -> i32;
}
#[allow(dead_code)]
const RC_OK: i32 = 0;
const RC_INVALID: i32 = 1;
#[allow(dead_code)]
const RC_NO_SPACE: i32 = 2;
#[allow(dead_code)]
const RC_UNAVAILABLE: i32 = 3;
#[allow(dead_code)]
const RC_BACKEND_ERROR: i32 = 4;
const FLAG_COMPACT_LEN: u8 = 0x02;
/// Build a structural tape (offsets) for the given JSON input.
///
/// This entry point reports Metal availability directly. Scalar fallback is owned by the Norito
/// caller so helper registration cannot confuse CPU work with an accelerated backend.
///
/// # Safety
/// The caller must ensure all pointers are valid for the given lengths and
/// refer to writable/readable memory ranges as appropriate.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn json_stage1_build_tape(
    input_ptr: *const u8,
    input_len: usize,
    out_offsets: *mut u32,
    out_capacity: usize,
    out_len: *mut usize,
) -> i32 {
    if input_ptr.is_null() || out_offsets.is_null() || out_len.is_null() {
        return RC_INVALID;
    }
    if input_len > u32::MAX as usize {
        return RC_INVALID;
    }
    if input_len == 0 {
        unsafe {
            *out_len = 0;
        }
        return RC_OK;
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        unsafe {
            json_stage1_build_tape_metal_impl(
                input_ptr,
                input_len,
                out_offsets,
                out_capacity,
                out_len,
            )
        }
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    {
        let _ = (input_len, out_capacity);
        RC_UNAVAILABLE
    }
}
#[cfg(test)]
fn crc64_raw(bytes: &[u8], init: u64) -> u64 {
    const POLY: u64 = 0xC96C_5795_D787_0F42;
    let mut crc = init;
    for &b in bytes {
        crc ^= b as u64;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ POLY;
            } else {
                crc >>= 1;
            }
        }
    }
    crc
}
#[cfg(test)]
fn crc64_cpu(bytes: &[u8]) -> u64 {
    const INIT: u64 = 0xFFFF_FFFF_FFFF_FFFF;
    const XOR_OUT: u64 = 0xFFFF_FFFF_FFFF_FFFF;
    let crc = crc64_raw(bytes, INIT);
    crc ^ XOR_OUT
}
/// Compute CRC64-XZ for the provided buffer using Metal.
///
/// This helper reports backend unavailability or failure directly. The Norito
/// caller owns deterministic SIMD/CPU fallback.
///
/// # Safety
/// The caller must ensure the pointers are valid for the supplied lengths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn norito_crc64_metal(
    input_ptr: *const u8,
    input_len: usize,
    out_crc: *mut u64,
) -> i32 {
    if input_ptr.is_null() || out_crc.is_null() {
        return RC_INVALID;
    }
    if input_len == 0 {
        unsafe {
            *out_crc = 0;
        }
        return RC_OK;
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        unsafe { norito_crc64_metal_impl(input_ptr, input_len, out_crc) }
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    {
        let _ = input_len;
        RC_UNAVAILABLE
    }
}
/// Plan the element spans of a length-prefixed Norito binary sequence.
///
/// The input is `[u64 count][len][payload]...`, where each element length is a
/// fixed-width `u64` or, when `flags` carries `COMPACT_LEN` (`0x02`), a
/// canonical varint. Any other flag bit is rejected as invalid input.
///
/// Returns 0 on success, 1 for invalid input, 2 when `out_capacity` is too
/// small, 3 when no helper backend is available, and 4 for backend failure.
///
/// # Safety
/// The caller must ensure the input and output pointers are valid for the supplied lengths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn norito_length_prefixed_sequence_plan(
    input_ptr: *const u8,
    input_len: usize,
    flags: u8,
    out_spans: *mut NoritoSequenceSpan,
    out_capacity: usize,
    out_count: *mut usize,
    out_used: *mut usize,
) -> i32 {
    if input_ptr.is_null() || out_count.is_null() || out_used.is_null() {
        return RC_INVALID;
    }
    if out_capacity > 0 && out_spans.is_null() {
        return RC_INVALID;
    }
    if flags & !FLAG_COMPACT_LEN != 0 {
        return RC_INVALID;
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        unsafe {
            norito_sequence_plan_metal_impl(
                input_ptr,
                input_len,
                flags,
                out_spans,
                out_capacity,
                out_count,
                out_used,
            )
        }
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    {
        let _ = (input_len, out_spans, out_capacity);
        unsafe {
            *out_count = 0;
            *out_used = 0;
        }
        RC_UNAVAILABLE
    }
}
#[cfg(test)]
mod tests {
    use super::{
        NoritoSequenceSpan, crc64_cpu, crc64_raw, json_stage1_build_tape, norito_crc64_metal,
        norito_length_prefixed_sequence_plan,
    };
    const CRC64_INIT: u64 = 0xFFFF_FFFF_FFFF_FFFF;
    const CRC64_XOR_OUT: u64 = 0xFFFF_FFFF_FFFF_FFFF;
    fn skip_if_unavailable(rc: i32, helper: &str) -> bool {
        if rc == super::RC_UNAVAILABLE {
            eprintln!("{helper} unavailable; skipping Metal-only assertion");
            true
        } else {
            false
        }
    }
    fn reference_offsets(bytes: &[u8]) -> Vec<u32> {
        let mut offsets = Vec::new();
        let mut in_str = false;
        let mut backslash_run = 0usize;
        for (idx, &byte) in bytes.iter().enumerate() {
            if in_str {
                match byte {
                    b'\\' => {
                        backslash_run = backslash_run.saturating_add(1);
                    }
                    b'"' => {
                        if backslash_run & 1 == 0 {
                            in_str = false;
                            offsets.push(idx as u32);
                        }
                        backslash_run = 0;
                    }
                    _ => {
                        backslash_run = 0;
                    }
                }
            } else {
                match byte {
                    b'"' => {
                        in_str = true;
                        backslash_run = 0;
                        offsets.push(idx as u32);
                    }
                    b'{' | b'}' | b'[' | b']' | b':' | b',' => offsets.push(idx as u32),
                    _ => {}
                }
            }
        }
        offsets
    }
    fn check_offsets(s: &[u8]) {
        let mut out = vec![0u32; s.len()];
        let mut len = 0usize;
        let rc = unsafe {
            json_stage1_build_tape(s.as_ptr(), s.len(), out.as_mut_ptr(), out.len(), &mut len)
        };
        if skip_if_unavailable(rc, "jsonstage1_metal") {
            return;
        }
        assert_eq!(rc, super::RC_OK);
        out.truncate(len);
        assert_eq!(out, reference_offsets(s));
    }
    #[test]
    fn basic_offsets() {
        check_offsets(br#"{"a":1}"#);
    }
    #[test]
    fn stage1_carries_escapes_between_masks_only_inside_strings() {
        for text in [
            format!(r#"["{}\":,"]"#, "a".repeat(29)),
            format!(r#"["{}\\",0]"#, "a".repeat(28)),
            format!(r#"["{}\":,"]"#, "a".repeat(61)),
            // Malformed input still needs the same offsets as the scalar parser.
            r#"[\"a:b",0]"#.to_owned(),
        ] {
            check_offsets(text.as_bytes());
        }
    }
    #[test]
    fn concurrent_kernels_keep_inputs_and_outputs_independent() {
        std::thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(stage1_carries_escapes_between_masks_only_inside_strings);
                scope.spawn(crc64_large_matches_cpu);
                scope.spawn(binary_sequence_plan_length_prefixed_compact);
            }
        });
    }
    #[test]
    fn stage1_capacity_reports_required_len_when_available() {
        let s = br#"{"capacity":[1,2,3],"quoted":"a\"b"}"#;
        let expected = reference_offsets(s);
        let mut out = [0u32; 2];
        let mut len = 0usize;
        let rc = unsafe {
            json_stage1_build_tape(s.as_ptr(), s.len(), out.as_mut_ptr(), out.len(), &mut len)
        };
        if skip_if_unavailable(rc, "jsonstage1_metal") {
            return;
        }
        assert_eq!(rc, super::RC_NO_SPACE);
        assert_eq!(len, expected.len());
    }
    #[test]
    fn crc64_round_trip() {
        let data = b"123456789";
        let mut out = 0u64;
        let rc = unsafe { norito_crc64_metal(data.as_ptr(), data.len(), &mut out) };
        if skip_if_unavailable(rc, "jsonstage1_metal CRC64") {
            return;
        }
        assert_eq!(rc, super::RC_OK);
        assert_eq!(out, 0x995D_C9BB_DF19_39FA);
    }
    #[test]
    fn crc64_large_matches_cpu() {
        let data = vec![0xAAu8; 48 * 1024];
        let mut out = 0u64;
        let rc = unsafe { norito_crc64_metal(data.as_ptr(), data.len(), &mut out) };
        if skip_if_unavailable(rc, "jsonstage1_metal CRC64") {
            return;
        }
        assert_eq!(rc, super::RC_OK);
        assert_eq!(out, crc64_cpu(&data));
    }
    #[test]
    fn public_ffi_rejects_null_pointers() {
        let s = b"{\"a\":1}";
        let mut out = [0u32; 8];
        let mut len = 0usize;
        let mut crc = 0u64;
        let rc = unsafe {
            json_stage1_build_tape(
                std::ptr::null(),
                s.len(),
                out.as_mut_ptr(),
                out.len(),
                &mut len,
            )
        };
        assert_eq!(rc, super::RC_INVALID);
        let rc = unsafe {
            json_stage1_build_tape(s.as_ptr(), s.len(), std::ptr::null_mut(), 0, &mut len)
        };
        assert_eq!(rc, super::RC_INVALID);
        let rc = unsafe {
            json_stage1_build_tape(
                s.as_ptr(),
                s.len(),
                out.as_mut_ptr(),
                out.len(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(rc, super::RC_INVALID);
        let rc = unsafe { norito_crc64_metal(std::ptr::null(), s.len(), &mut crc) };
        assert_eq!(rc, super::RC_INVALID);
        let rc = unsafe { norito_crc64_metal(s.as_ptr(), s.len(), std::ptr::null_mut()) };
        assert_eq!(rc, super::RC_INVALID);
        let sequence = 0u64.to_le_bytes();
        let mut spans = [NoritoSequenceSpan { start: 0, end: 0 }; 1];
        let mut count = 0usize;
        let mut used = 0usize;
        let rc = unsafe {
            norito_length_prefixed_sequence_plan(
                std::ptr::null(),
                sequence.len(),
                0,
                spans.as_mut_ptr(),
                spans.len(),
                &mut count,
                &mut used,
            )
        };
        assert_eq!(rc, super::RC_INVALID);
        let rc = unsafe {
            norito_length_prefixed_sequence_plan(
                sequence.as_ptr(),
                sequence.len(),
                0,
                std::ptr::null_mut(),
                spans.len(),
                &mut count,
                &mut used,
            )
        };
        assert_eq!(rc, super::RC_INVALID);
        let rc = unsafe {
            norito_length_prefixed_sequence_plan(
                sequence.as_ptr(),
                sequence.len(),
                0,
                spans.as_mut_ptr(),
                spans.len(),
                std::ptr::null_mut(),
                &mut used,
            )
        };
        assert_eq!(rc, super::RC_INVALID);
        let rc = unsafe {
            norito_length_prefixed_sequence_plan(
                sequence.as_ptr(),
                sequence.len(),
                0,
                spans.as_mut_ptr(),
                spans.len(),
                &mut count,
                std::ptr::null_mut(),
            )
        };
        assert_eq!(rc, super::RC_INVALID);
    }
    #[test]
    fn public_ffi_handles_empty_inputs_without_device_work() {
        let input: &[u8] = b"";
        let mut offsets = [123u32; 1];
        let mut len = usize::MAX;
        let rc = unsafe {
            json_stage1_build_tape(
                input.as_ptr(),
                input.len(),
                offsets.as_mut_ptr(),
                offsets.len(),
                &mut len,
            )
        };
        assert_eq!(rc, super::RC_OK);
        assert_eq!(len, 0);
        let mut crc = u64::MAX;
        let rc = unsafe { norito_crc64_metal(input.as_ptr(), input.len(), &mut crc) };
        assert_eq!(rc, super::RC_OK);
        assert_eq!(crc, 0);
    }
    #[test]
    fn public_stage1_rejects_lengths_outside_offset_abi() {
        let input = [0u8; 1];
        let mut offsets = [0u32; 1];
        let mut len = 0usize;
        let rc = unsafe {
            json_stage1_build_tape(
                input.as_ptr(),
                u32::MAX as usize + 1,
                offsets.as_mut_ptr(),
                offsets.len(),
                &mut len,
            )
        };
        assert_eq!(rc, super::RC_INVALID);
    }
    #[test]
    fn binary_sequence_plan_length_prefixed_compact() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&2u64.to_le_bytes());
        bytes.push(1);
        bytes.push(b'a');
        bytes.extend_from_slice(&[0x82, 0x01]);
        bytes.extend(std::iter::repeat_n(0x55, 130));
        let mut spans = vec![NoritoSequenceSpan { start: 0, end: 0 }; 2];
        let mut count = 0usize;
        let mut used = 0usize;
        let rc = unsafe {
            norito_length_prefixed_sequence_plan(
                bytes.as_ptr(),
                bytes.len(),
                super::FLAG_COMPACT_LEN,
                spans.as_mut_ptr(),
                spans.len(),
                &mut count,
                &mut used,
            )
        };
        if skip_if_unavailable(rc, "jsonstage1_metal sequence planner") {
            return;
        }
        assert_eq!(rc, super::RC_OK);
        spans.truncate(count);
        assert_eq!(spans[0].start, 9);
        assert_eq!(spans[0].end, 10);
        assert_eq!(spans[1].start, 12);
        assert_eq!(spans[1].end, 142);
        assert_eq!(used, bytes.len());
    }
    #[test]
    fn binary_sequence_plan_length_prefixed_fixed_width() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&2u64.to_le_bytes());
        bytes.extend_from_slice(&1u64.to_le_bytes());
        bytes.push(b'a');
        bytes.extend_from_slice(&3u64.to_le_bytes());
        bytes.extend_from_slice(b"bcd");
        let mut spans = vec![NoritoSequenceSpan { start: 0, end: 0 }; 2];
        let mut count = 0usize;
        let mut used = 0usize;
        let rc = unsafe {
            norito_length_prefixed_sequence_plan(
                bytes.as_ptr(),
                bytes.len(),
                0,
                spans.as_mut_ptr(),
                spans.len(),
                &mut count,
                &mut used,
            )
        };
        if skip_if_unavailable(rc, "jsonstage1_metal sequence planner") {
            return;
        }
        assert_eq!(rc, super::RC_OK);
        assert_eq!(count, 2);
        assert_eq!((spans[0].start, spans[0].end), (16, 17));
        assert_eq!((spans[1].start, spans[1].end), (25, 28));
        assert_eq!(used, bytes.len());
    }
    #[test]
    fn binary_sequence_plan_empty_sequence_uses_only_count() {
        let bytes = 0u64.to_le_bytes();
        for flags in [0, super::FLAG_COMPACT_LEN] {
            let mut count = usize::MAX;
            let mut used = usize::MAX;
            let rc = unsafe {
                norito_length_prefixed_sequence_plan(
                    bytes.as_ptr(),
                    bytes.len(),
                    flags,
                    std::ptr::null_mut(),
                    0,
                    &mut count,
                    &mut used,
                )
            };
            if skip_if_unavailable(rc, "jsonstage1_metal sequence planner") {
                return;
            }
            assert_eq!(rc, super::RC_OK);
            assert_eq!(count, 0);
            assert_eq!(used, bytes.len());
        }
    }
    #[test]
    fn binary_sequence_plan_rejects_non_length_prefix_flags() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&1u64.to_le_bytes());
        bytes.extend_from_slice(&[1, b'a']);
        for flags in (0..=u8::MAX).filter(|flags| *flags & !super::FLAG_COMPACT_LEN != 0) {
            let mut spans = [NoritoSequenceSpan { start: 0, end: 0 }; 1];
            let mut count = usize::MAX;
            let mut used = usize::MAX;
            let rc = unsafe {
                norito_length_prefixed_sequence_plan(
                    bytes.as_ptr(),
                    bytes.len(),
                    flags,
                    spans.as_mut_ptr(),
                    spans.len(),
                    &mut count,
                    &mut used,
                )
            };
            assert_eq!(rc, super::RC_INVALID, "flags {flags:#04x} must be rejected");
            assert_eq!((count, used), (usize::MAX, usize::MAX));
        }
    }
    #[test]
    fn crc64_chunked_matches_full_crc() {
        let data = vec![0x7Bu8; 64 * 1024 + 17];
        let mut combined = CRC64_INIT;
        for chunk in data.chunks(16 * 1024) {
            let part = crc64_raw(chunk, 0);
            combined = crc64_combine_raw(combined, part, chunk.len());
        }
        assert_eq!(combined ^ CRC64_XOR_OUT, crc64_cpu(&data));
    }
    fn crc64_combine_raw(crc1: u64, crc2: u64, len2: usize) -> u64 {
        let shifted = crc64_shift(crc1, len2);
        shifted ^ crc2
    }
    fn crc64_shift(mut crc1: u64, len2: usize) -> u64 {
        const POLY: u64 = 0xC96C_5795_D787_0F42;
        if len2 == 0 {
            return crc1;
        }
        let mut mat = [0u64; 64];
        let mut square = [0u64; 64];
        let mut row = 1u64;
        mat[0] = POLY;
        for slot in mat.iter_mut().skip(1) {
            *slot = row;
            row <<= 1;
        }
        fn gf2_matrix_times(mat: &[u64; 64], mut vec: u64) -> u64 {
            let mut sum = 0;
            let mut idx = 0;
            while vec != 0 {
                if vec & 1 == 1 {
                    sum ^= mat[idx];
                }
                vec >>= 1;
                idx += 1;
            }
            sum
        }
        fn gf2_matrix_square(square: &mut [u64; 64], mat: &[u64; 64]) {
            for n in 0..64 {
                square[n] = gf2_matrix_times(mat, mat[n]);
            }
        }
        let mut len_bits = len2 as u64 * 8;
        while len_bits != 0 {
            if len_bits & 1 != 0 {
                crc1 = gf2_matrix_times(&mat, crc1);
            }
            gf2_matrix_square(&mut square, &mat);
            mat = square;
            len_bits >>= 1;
        }
        crc1
    }
}
