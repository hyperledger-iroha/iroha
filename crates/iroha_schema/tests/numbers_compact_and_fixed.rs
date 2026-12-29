//! Schema metadata test verifying compact vs fixed integer encodings.

use iroha_schema::prelude::*;
use norito::{Decode, Encode};

#[derive(IntoSchema, Encode, Decode)]
struct Foo {
    #[codec(compact)]
    u8_compact: u8,
    u8_fixed: u8,
    #[codec(compact)]
    u16_compact: u16,
    u16_fixed: u16,
    #[codec(compact)]
    u32_compact: u32,
    u32_fixed: u32,
    #[codec(compact)]
    u64_compact: u64,
    u64_fixed: u64,
    #[codec(compact)]
    u128_compact: u128,
    u128_fixed: u128,
}

#[test]
fn compact() {
    crate::schema_json::assert_full_schema("compact_and_fixed", Foo::schema());
}
