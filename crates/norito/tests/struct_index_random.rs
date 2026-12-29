//! Randomized/adversarial corpus comparing NEON/fast path to scalar reference.
#![cfg(feature = "json")]

use norito::json::{build_struct_index, build_struct_index_scalar_test};

use crate::struct_index_test_common::random_doc as make_mix;

#[test]
fn random_adversarial_parity() {
    for kib in [32usize, 128, 512] {
        for seed in [1u64, 0xDEADBEEF, 0xCAFEBABE, 0xA5A5A5A5A5A5A5A5] {
            let doc = make_mix(seed, kib);
            let scalar = build_struct_index_scalar_test(&doc);
            let fast = build_struct_index(&doc);
            assert_eq!(scalar.offsets, fast.offsets, "seed={seed}, kib={kib}");
        }
    }
}
