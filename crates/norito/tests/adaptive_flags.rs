//! Tests for adaptive layout flags in `to_bytes_auto`.
//!
//! We validate that adaptive helpers keep the default compact sequential layout.

use norito::{core::header_flags, to_bytes_auto};

fn header_flags(bytes: &[u8]) -> u8 {
    // Header layout: 4 magic + 1 major + 1 minor + 16 schema + 1 compression + 8 len + 8 cksum + 1 flags
    // Flags at index 39
    bytes[39]
}

fn assert_default_compact_flags(element_count: u32) {
    let value: Vec<u32> = (0..element_count).collect();
    let flags = header_flags(&to_bytes_auto(&value).expect("encode"));
    assert_eq!(
        flags & header_flags::COMPACT_LEN,
        header_flags::COMPACT_LEN,
        "adaptive layout should preserve compact length prefixes"
    );
    assert_eq!(
        flags & (header_flags::PACKED_SEQ | header_flags::PACKED_STRUCT),
        0,
        "adaptive layout must remain sequential"
    );
}

#[test]
fn adaptive_small_keeps_default_compact_flags() {
    // Small-ish packed sequence payload
    assert_default_compact_flags(256);
}

#[test]
fn adaptive_large_keeps_default_compact_flags() {
    // Large payload: vector of 1M u32 (4 MiB data)
    assert_default_compact_flags(1_000_000);
}
