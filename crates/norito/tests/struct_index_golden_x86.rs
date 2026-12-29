//! Golden parity tests for AVX2 Stage-1 structural index vs scalar reference (x86_64).
#![cfg(all(feature = "json", target_arch = "x86_64"))]

use norito::json::build_struct_index;

use crate::struct_index_test_common::{base_docs, crafted_docs};

#[cfg(feature = "json")]
fn build_struct_index_scalar(doc: &str) -> norito::json::StructIndex {
    norito::json::build_struct_index_scalar_test(doc)
}

#[test]
fn avx2_matches_scalar_on_examples_or_skips() {
    if !std::is_x86_feature_detected!("avx2") {
        // Skip on machines without AVX2 support
        return;
    }
    for d in base_docs() {
        let scalar = build_struct_index_scalar(d);
        let avx2 = build_struct_index(d);
        assert_eq!(scalar.offsets, avx2.offsets, "doc: {}", d);
    }

    for doc in crafted_docs(32) {
        let scalar = build_struct_index_scalar(&doc);
        let avx2 = build_struct_index(&doc);
        assert_eq!(scalar.offsets, avx2.offsets, "crafted doc: {}", doc);
    }
}
