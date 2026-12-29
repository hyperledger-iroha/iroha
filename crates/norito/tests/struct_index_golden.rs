//! Golden parity tests for NEON Stage-1 structural index vs scalar reference.
#![cfg(all(feature = "json", feature = "simd-accel", target_arch = "aarch64"))]

use norito::json::{build_struct_index, build_struct_index_scalar_test};

use crate::struct_index_test_common::{base_docs, crafted_docs};

#[test]
fn neon_matches_scalar_on_corpus() {
    let mut docs: Vec<String> = base_docs().into_iter().map(str::to_owned).collect();
    docs.extend(crafted_docs(16));

    for doc in docs {
        let scalar = build_struct_index_scalar_test(&doc);
        let neon = build_struct_index(&doc);
        assert_eq!(scalar.offsets, neon.offsets, "doc: {}", doc);
    }
}
