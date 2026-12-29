//! Golden parity tests for 16-byte lane edges on x86_64 (AVX2 path).
#![cfg(all(feature = "json", target_arch = "x86_64"))]

use norito::json::{build_struct_index, build_struct_index_scalar_test};

use crate::struct_index_test_common::{base_docs, crafted_docs};

#[test]
fn avx2_16byte_lane_parity_or_skip() {
    if !std::is_x86_feature_detected!("avx2") {
        // Skip when AVX2 is unavailable
        return;
    }
    for doc in base_docs() {
        let scalar = build_struct_index_scalar_test(doc);
        let avx2 = build_struct_index(doc);
        assert_eq!(scalar.offsets, avx2.offsets, "doc: {}", doc);
    }

    for doc in crafted_docs(16) {
        let scalar = build_struct_index_scalar_test(&doc);
        let avx2 = build_struct_index(&doc);
        assert_eq!(scalar.offsets, avx2.offsets, "crafted doc: {}", doc);
    }
}
