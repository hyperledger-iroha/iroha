//! Heuristics and adaptive selection for Norito fast paths.
//!
//! This module exposes the canonical heuristics profile used by Norito for compression and adaptive
//! layout selection. Thresholds are fixed at compile time; overriding them requires rebuilding
//! Norito with a different profile. Payload size and hardware select the compression backend.
//! The measured byte counts decide whether to keep the compressed body.
use super::{Compression, hw};
/// Adaptive compression plan produced by the selector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompressionPlan {
    None,
    CpuZstd { level: i32 },
    GpuZstd { level: i32 },
}
/// Tunable thresholds and levels used by the selector.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Heuristics {
    /// Minimum payload size (bytes) to attempt CPU zstd.
    pub min_compress_bytes_cpu: usize,
    /// Minimum payload size (bytes) to attempt GPU zstd when available.
    pub min_compress_bytes_gpu: usize,
    /// zstd level for medium-size payloads.
    pub zstd_level_small: i32,
    /// zstd level for large payloads.
    pub zstd_level_large: i32,
    /// GPU zstd level (kept conservative to reduce latency).
    pub zstd_level_gpu: i32,
    /// Size threshold distinguishing small vs large for CPU zstd level.
    pub large_threshold: usize,
    /// Small-N threshold for AoS vs NCB adaptive selection in `columnar` helpers.
    ///
    /// For row counts `<= aos_ncb_small_n`, adaptive encoders will do a two-pass
    /// size probe (encode both AoS and NCB and pick the smaller). For row counts
    /// `> aos_ncb_small_n`, encoders will choose NCB directly (subject to minor
    /// content heuristics for deltas/dictionaries inside NCB). Defaults to 64.
    pub aos_ncb_small_n: usize,
    /// Columnar 4-column combos (u64, &str/bytes, u32, bool):
    /// If the number of rows is less than or equal to this threshold and there exists
    /// an empty string/byte element in the column, delta encoding for the corresponding
    /// column is disabled to keep small-N overheads and goldens stable.
    ///
    /// Default: 2 (only disable deltas for 1–2 rows with an empty element present).
    pub combo_no_delta_small_n_if_empty: usize,
    /// Minimum rows to consider ID delta encoding for 4-column combos. Default: 2
    pub combo_id_delta_min_rows: usize,
    /// Minimum rows to consider u32 delta encoding for 4-column combos. Default: 2
    pub combo_u32_delta_min_rows: usize,
    /// Enable/disable ID delta encoding in 4-column combos. Default: true
    pub combo_enable_id_delta: bool,
    /// Enable/disable u32 delta encoding in (u64, &str, u32, bool) combos. Default: true
    pub combo_enable_u32_delta_names: bool,
    /// Enable/disable u32 delta encoding in (u64, &[u8], u32, bool) combos. Default: true
    pub combo_enable_u32_delta_bytes: bool,
    /// Enable/disable name dictionary in (u64, &str, u32, bool) combos. Default: true
    pub combo_enable_name_dict: bool,
    /// Maximum distinct/name-count ratio for the three-column string encoder. Default: 0.40
    pub combo_dict_ratio_max: f64,
    /// Minimum average string length for that three-column dictionary. Default: 8.0
    pub combo_dict_avg_len_min: f64,
    /// Maximum number of distinct strings to include in a combo dictionary.
    /// A value of `0` disables the cap (allow unbounded dictionary growth).
    /// Defaults to 1024 to cap memory growth while preserving compression wins.
    pub combo_dict_max_entries: usize,
}
impl Heuristics {
    /// Canonical heuristics baked into this Norito release.
    pub const fn canonical() -> Self {
        // Defaults derived from profiling across typical Iroha payloads:
        // - Compress payloads >=256 B (covers genesis instructions) with CPU zstd level 1
        // - Prefer GPU only above the current CUDA validation window. On the
        //   2026-04-25 RTX 3080 Laptop/WSL run, CUDA zstd was slower than CPU
        //   from 1 MiB through 8 MiB, so keep automatic offload above that range
        //   until a broader benchmark justifies lowering it.
        // - Switch CPU to zstd level 3 for payloads >=32 KiB (e.g., SignedBlock bodies)
        Self {
            // Based on profiling of genesis instructions (439–6.3 KiB) where even
            // sub-1 KiB payloads compress to ~45% with zstd level 1.
            min_compress_bytes_cpu: 256,
            min_compress_bytes_gpu: 16 * 1024 * 1024,
            zstd_level_small: 1,
            zstd_level_large: 3,
            zstd_level_gpu: 1,
            // Switch to the higher CPU level for 32 KiB+ payloads (blocks), where
            // level 3 trimmed genesis SignedBlock size by ~15% over level 1.
            large_threshold: 32 * 1024,
            // Adaptive AoS/NCB selection threshold
            aos_ncb_small_n: 64,
            // Columnar combo heuristics: disable deltas for tiny inputs with empties
            combo_no_delta_small_n_if_empty: 2,
            combo_id_delta_min_rows: 2,
            combo_u32_delta_min_rows: 2,
            combo_enable_id_delta: true,
            combo_enable_u32_delta_names: true,
            combo_enable_u32_delta_bytes: true,
            combo_enable_name_dict: true,
            combo_dict_ratio_max: 0.40,
            combo_dict_avg_len_min: 8.0,
            combo_dict_max_entries: 1024,
        }
    }
}
impl Default for Heuristics {
    fn default() -> Self {
        Self::canonical()
    }
}
/// Canonical heuristics baked into this build of Norito.
const CANONICAL_HEURISTICS: Heuristics = Heuristics::canonical();
/// Get the global heuristics (initialize with defaults on first use).
#[inline]
pub fn get() -> Heuristics {
    CANONICAL_HEURISTICS
}
/// Select a compression plan for a given payload length.
#[inline]
pub fn select_compression_for_len(len: usize) -> CompressionPlan {
    let h = get();
    if len < h.min_compress_bytes_cpu {
        return CompressionPlan::None;
    }
    if len >= h.min_compress_bytes_gpu && hw::has_gpu_compression() {
        return CompressionPlan::GpuZstd {
            level: h.zstd_level_gpu,
        };
    }
    let level = if len >= h.large_threshold {
        h.zstd_level_large
    } else {
        h.zstd_level_small
    };
    CompressionPlan::CpuZstd { level }
}
/// Try the selected compression plan and keep the shorter body, preferring plain bytes on ties.
pub fn compress_auto(payload: Vec<u8>) -> std::io::Result<(Compression, Vec<u8>)> {
    compress_auto_with_padding(payload, 0)
}

pub(super) fn compress_for_storage(
    payload: Vec<u8>,
    plain_padding: usize,
) -> std::io::Result<(Compression, Vec<u8>)> {
    debug_assert_eq!(plain_padding, 0, "dense records have no alignment padding");
    // Leave tiny records directly readable.
    #[cfg(feature = "compression")]
    if payload.len() >= 32 {
        const STORAGE_LEVEL: i32 = 6;
        let compressed = if payload.len() <= zstd::zstd_safe::BLOCKSIZE_MAX as usize {
            let mut compressor = zstd::bulk::Compressor::new(STORAGE_LEVEL)?;
            compressor.include_contentsize(false)?;
            compressor.compress(&payload)?
        } else {
            // Bound the temporary output reservation for multi-block records.
            zstd::encode_all(payload.as_slice(), STORAGE_LEVEL)?
        };
        if compressed.len() < payload.len() {
            return Ok((Compression::Zstd, compressed));
        }
    }
    Ok((Compression::None, payload))
}

#[cfg(feature = "compression")]
fn compress_cpu(payload: &[u8], level: i32) -> std::io::Result<Vec<u8>> {
    use zstd::zstd_safe::{BLOCKSIZE_MAX, CParameter, Strategy};

    // One-shot zstd sizes its workspace for the actual input. Bound its
    // worst-case output reservation to one zstd block. Larger archives stream.
    if payload.len() > BLOCKSIZE_MAX as usize {
        return zstd::encode_all(payload, level);
    }
    let mut compressor = zstd::bulk::Compressor::new(level)?;
    // The outer Norito frame already carries the exact uncompressed length.
    compressor.include_contentsize(false)?;
    if payload.len() <= 1024 {
        // Sub-kilobyte signed records mix entropy-dense keys and signatures
        // with repeated framing. Prefer longer matches in zstd's double-fast parser.
        compressor.set_parameter(CParameter::Strategy(Strategy::ZSTD_dfast))?;
        compressor.set_parameter(CParameter::MinMatch(6))?;
    } else if payload.len() < get().large_threshold {
        // 4,096 four-byte hash slots keep the level-one match table at 16 KiB.
        compressor.set_parameter(CParameter::HashLog(12))?;
    } else {
        // Four-byte matches also capture short recurring fields in a block.
        compressor.set_parameter(CParameter::MinMatch(4))?;
    }
    compressor.compress(payload)
}

/// Compare the complete frame costs. Only a plain frame pays alignment padding.
pub(super) fn compress_auto_with_padding(
    payload: Vec<u8>,
    plain_padding: usize,
) -> std::io::Result<(Compression, Vec<u8>)> {
    #[cfg(feature = "compression")]
    {
        let compressed = match select_compression_for_len(payload.len()) {
            CompressionPlan::None => return Ok((Compression::None, payload)),
            CompressionPlan::CpuZstd { level } => compress_cpu(&payload, level)?,
            #[cfg(feature = "gpu-compression")]
            CompressionPlan::GpuZstd { level } => super::gpu_zstd::encode_slice(&payload, level)?,
            #[cfg(not(feature = "gpu-compression"))]
            CompressionPlan::GpuZstd { .. } => compress_cpu(&payload, get().zstd_level_large)?,
        };
        if compressed.len() < payload.len().saturating_add(plain_padding) {
            return Ok((Compression::Zstd, compressed));
        }
    }
    #[cfg(not(feature = "compression"))]
    let _ = plain_padding;
    Ok((Compression::None, payload))
}
#[cfg(test)]
mod tests {
    use super::*;
    struct GpuPolicyGuard(bool);
    impl GpuPolicyGuard {
        fn set(allowed: bool) -> Self {
            let previous = hw::gpu_policy_allowed();
            hw::set_gpu_compression_allowed(allowed);
            Self(previous)
        }
    }
    impl Drop for GpuPolicyGuard {
        fn drop(&mut self) {
            hw::set_gpu_compression_allowed(self.0);
        }
    }
    #[cfg(feature = "compression")]
    #[test]
    fn cpu_archive_roundtrips_at_parser_and_block_boundaries() {
        use zstd::zstd_safe::{BLOCKSIZE_MAX, find_frame_compressed_size};

        let block = BLOCKSIZE_MAX as usize;
        let large = get().large_threshold;
        for size in [
            0,
            256,
            1023,
            1024,
            1025,
            large - 1,
            large,
            block - 1,
            block,
            block + 1,
        ] {
            let payload: Vec<_> = (0..size).map(|index| (index % 251) as u8).collect();
            let level = if size < large {
                get().zstd_level_small
            } else {
                get().zstd_level_large
            };
            let encoded = compress_cpu(&payload, level).unwrap();
            assert_eq!(find_frame_compressed_size(&encoded).unwrap(), encoded.len());
            assert_eq!(zstd::decode_all(encoded.as_slice()).unwrap(), payload);
        }
    }
    #[cfg(feature = "compression")]
    #[test]
    fn adaptive_compression_counts_plain_padding_and_prefers_plain_on_ties() {
        use rand::{RngExt, SeedableRng, rngs::StdRng};

        let mut data = vec![0; 1024];
        StdRng::seed_from_u64(123).fill(data.as_mut_slice());
        let compressed = compress_cpu(&data, get().zstd_level_small).unwrap();
        let overhead = compressed.len().checked_sub(data.len()).unwrap();
        assert!(overhead > 0);
        assert_eq!(
            compress_auto(data.clone()).unwrap(),
            (Compression::None, data.clone())
        );
        assert_eq!(
            compress_auto_with_padding(data.clone(), overhead).unwrap(),
            (Compression::None, data.clone())
        );
        assert_eq!(
            compress_auto_with_padding(data, overhead + 1).unwrap(),
            (Compression::Zstd, compressed)
        );
    }
    #[cfg(feature = "compression")]
    #[test]
    fn equal_complete_frame_sizes_keep_the_original_allocation() {
        let payload: Vec<u8> = (0..=255).collect();
        let compressed = compress_cpu(&payload, get().zstd_level_small).unwrap();
        let padding = compressed.len().checked_sub(payload.len()).unwrap();
        let original = payload.as_ptr();
        let (algorithm, body) = compress_auto_with_padding(payload, padding).unwrap();
        assert_eq!(algorithm, Compression::None);
        assert_eq!(body.as_ptr(), original);
    }

    #[test]
    fn canonical_gpu_cutoff_stays_above_measured_cuda_window() {
        let h = get();
        assert_eq!(h.min_compress_bytes_gpu, 16 * 1024 * 1024);
        assert!(
            h.min_compress_bytes_gpu > 8 * 1024 * 1024,
            "automatic CUDA zstd offload should stay above the measured slow range"
        );
    }
    #[test]
    fn compression_selector_uses_cpu_thresholds_when_gpu_policy_is_disabled() {
        let _guard = GpuPolicyGuard::set(false);
        let h = get();
        assert_eq!(
            select_compression_for_len(h.min_compress_bytes_cpu.saturating_sub(1)),
            CompressionPlan::None
        );
        assert_eq!(
            select_compression_for_len(h.min_compress_bytes_cpu),
            CompressionPlan::CpuZstd {
                level: h.zstd_level_small,
            }
        );
        assert_eq!(
            select_compression_for_len(h.large_threshold),
            CompressionPlan::CpuZstd {
                level: h.zstd_level_large,
            }
        );
        assert_eq!(
            select_compression_for_len(h.min_compress_bytes_gpu),
            CompressionPlan::CpuZstd {
                level: h.zstd_level_large,
            },
            "GPU policy disable should force CPU selection even at the GPU cutoff"
        );
    }
    #[test]
    fn compression_selector_keeps_below_gpu_cutoff_on_cpu() {
        let _guard = GpuPolicyGuard::set(true);
        let h = get();
        let below_gpu_cutoff = h.min_compress_bytes_gpu.saturating_sub(1);
        assert_eq!(
            select_compression_for_len(below_gpu_cutoff),
            CompressionPlan::CpuZstd {
                level: h.zstd_level_large,
            },
            "GPU availability must not affect payloads below the canonical GPU cutoff"
        );
    }
}
