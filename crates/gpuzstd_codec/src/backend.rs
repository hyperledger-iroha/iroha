//! Safe host operations shared by the Metal and CUDA plugins.
//!
//! Each plugin owns its device calls and C exports. Only the two match-finding
//! passes require a device. Both operate on the same fixed-size chunks.

use crate::{
    GpuZstdSequence,
    zstd_frame::{self, ZstdDecodeError},
};

/// Successful plugin operation.
pub const RC_OK: i32 = 0;
/// Invalid argument to a native function.
pub const RC_INVALID: i32 = 1;
/// The supplied output buffer is too small.
pub const RC_NO_SPACE: i32 = 2;
/// The requested device backend is unavailable.
pub const RC_GPU_UNAVAILABLE: i32 = 3;
/// Invalid sequence data or frame coding failure.
pub const RC_ZSTD: i32 = 4;

/// Input bytes scanned by one device worker.
pub const CHUNK_SIZE: u32 = 32 * 1024;
/// Shortest match emitted by either kernel.
pub const MIN_MATCH: u32 = 3;
/// Longest match considered by the device hash table.
pub const MAX_MATCH: u32 = 64;

/// Count matches on the device, allocate disjoint sequence ranges, then ask
/// the device to fill them. A device failure is returned to Norito unchanged.
pub fn compress(
    input: &[u8],
    count: impl FnOnce(&mut [u32]) -> i32,
    write: impl FnOnce(&[u32], &mut [GpuZstdSequence]) -> i32,
) -> Result<Vec<u8>, i32> {
    if input.is_empty() {
        return zstd_frame::encode_frame(input, CHUNK_SIZE as usize, &[], &[], &[], false)
            .map_err(|_| RC_ZSTD);
    }

    // The device ABI uses 32-bit positions. The exclusive end of the last
    // full-sized chunk must be representable even for a partial final chunk.
    let chunks = input.chunks(CHUNK_SIZE as usize);
    if chunks.len() > (u32::MAX / CHUNK_SIZE) as usize {
        return Err(RC_INVALID);
    }
    let mut counts = vec![0; chunks.len()];
    let rc = count(&mut counts);
    if rc != RC_OK {
        return Err(rc);
    }
    let mut offsets = Vec::with_capacity(counts.len());
    let mut total = 0u32;
    for (chunk, &n) in chunks.zip(&counts) {
        // A match consumes at least MIN_MATCH bytes and each chunk ends with
        // exactly one tail. Bound device counts before allocating the output.
        if n == 0 || n as usize > chunk.len() / MIN_MATCH as usize + 1 {
            return Err(RC_ZSTD);
        }
        offsets.push(total);
        total = total.checked_add(n).ok_or(RC_ZSTD)?;
    }
    let mut sequences = vec![GpuZstdSequence::default(); total as usize];
    let rc = write(&offsets, &mut sequences);
    if rc != RC_OK {
        return Err(rc);
    }
    zstd_frame::encode_frame(
        input,
        CHUNK_SIZE as usize,
        &counts,
        &offsets,
        &sequences,
        false,
    )
    .map_err(|_| RC_ZSTD)
}

/// Decode one standard frame without publishing partial output to the plugin caller.
pub fn decompress(input: &[u8], capacity: usize) -> Result<Vec<u8>, i32> {
    zstd_frame::decode_frame_with_limit(input, capacity).map_err(|err| match err {
        ZstdDecodeError::Capacity => RC_NO_SPACE,
        _ => RC_ZSTD,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_passes_agree_on_chunk_offsets_and_the_partial_tail() {
        let mut input = vec![0x55; CHUNK_SIZE as usize];
        input.extend_from_slice(b"abcabc!");
        let encoded = compress(
            &input,
            |counts| {
                counts.copy_from_slice(&[1, 2]);
                RC_OK
            },
            |offsets, seqs| {
                assert_eq!(offsets, [0, 1]);
                assert_eq!(seqs.len(), 3);
                seqs[0].lit_len = CHUNK_SIZE;
                seqs[1] = GpuZstdSequence {
                    lit_len: 3,
                    match_len: 3,
                    offset: 3,
                    reserved: 0,
                };
                seqs[2].lit_len = 1;
                RC_OK
            },
        )
        .unwrap();
        assert_eq!(decompress(&encoded, input.len()).unwrap(), input);
        assert_eq!(decompress(&encoded, input.len() - 1), Err(RC_NO_SPACE));
        assert_eq!(decompress(&encoded[..8], input.len()), Err(RC_ZSTD));
    }

    #[test]
    fn empty_input_needs_no_device_buffers() {
        let encoded = compress(&[], |_| unreachable!(), |_, _| unreachable!()).unwrap();
        assert!(decompress(&encoded, 0).unwrap().is_empty());
    }

    #[test]
    fn bad_counts_and_native_errors_stop_the_pipeline() {
        for n in [0, 3, u32::MAX] {
            let result = compress(
                b"abcd",
                |counts| {
                    counts[0] = n;
                    RC_OK
                },
                |_, _| unreachable!(),
            );
            assert_eq!(result, Err(RC_ZSTD));
        }
        assert_eq!(
            compress(b"a", |_| RC_GPU_UNAVAILABLE, |_, _| unreachable!()),
            Err(RC_GPU_UNAVAILABLE)
        );
        for rc in [RC_NO_SPACE, RC_GPU_UNAVAILABLE, RC_OK] {
            // Even a successful return must account for every input byte.
            let result = compress(
                b"a",
                |counts| {
                    counts[0] = 1;
                    RC_OK
                },
                |_, _| rc,
            );
            assert_eq!(result, Err(if rc == RC_OK { RC_ZSTD } else { rc }));
        }
    }
}
