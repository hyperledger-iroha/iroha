//! Randomized/adversarial corpus comparing AVX2 Stage-1 to scalar reference (x86_64).
#![cfg(all(feature = "json", target_arch = "x86_64"))]

use norito::json::{build_struct_index, build_struct_index_scalar_test};

use crate::struct_index_test_common::random_doc as make_mix;

#[test]
fn random_avx2_parity_or_skip() {
    if !std::is_x86_feature_detected!("avx2") {
        return;
    }
    for kib in [32usize, 128, 512] {
        for seed in [1u64, 0xDEADBEEF, 0xCAFEBABE, 0xA5A5A5A5A5A5A5A5] {
            let doc = make_mix(seed, kib);
            let scalar = build_struct_index_scalar_test(&doc);
            let fast = build_struct_index(&doc);
            assert_eq!(scalar.offsets, fast.offsets, "seed={}, kib={}", seed, kib);
        }
    }
}
