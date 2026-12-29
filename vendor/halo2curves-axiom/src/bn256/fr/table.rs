//! Precomputed Montgomery-form BN256 scalar field elements.
//!
//! The generated binary keeps the 65,536-entry lookup table out of Rust's
//! parser while preserving the same in-memory `[Fr]` representation.

use super::Fr;

const TABLE_LEN: usize = 1 << 16;
const LIMBS_PER_ELEMENT: usize = 4;
const BYTES_PER_LIMB: usize = size_of::<u64>();
const BYTES_PER_ELEMENT: usize = LIMBS_PER_ELEMENT * BYTES_PER_LIMB;
const TABLE_BYTES: usize = TABLE_LEN * BYTES_PER_ELEMENT;
const _: () = assert!(size_of::<Fr>() == BYTES_PER_ELEMENT);

#[cfg(target_endian = "big")]
const fn read_u64_le(bytes: &[u8; TABLE_BYTES], offset: usize) -> u64 {
    u64::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
        bytes[offset + 4],
        bytes[offset + 5],
        bytes[offset + 6],
        bytes[offset + 7],
    ])
}

#[cfg(target_endian = "big")]
const fn decode_table(bytes: &[u8; TABLE_BYTES]) -> [Fr; TABLE_LEN] {
    let mut table = [Fr([0; LIMBS_PER_ELEMENT]); TABLE_LEN];
    let mut element = 0;
    while element < TABLE_LEN {
        let offset = element * BYTES_PER_ELEMENT;
        table[element] = Fr([
            read_u64_le(bytes, offset),
            read_u64_le(bytes, offset + BYTES_PER_LIMB),
            read_u64_le(bytes, offset + 2 * BYTES_PER_LIMB),
            read_u64_le(bytes, offset + 3 * BYTES_PER_LIMB),
        ]);
        element += 1;
    }
    table
}

#[cfg(target_endian = "little")]
#[repr(C, align(8))]
struct AlignedTableBytes([u8; TABLE_BYTES]);
#[cfg(target_endian = "little")]
const _: () = assert!(align_of::<Fr>() <= align_of::<AlignedTableBytes>());

#[cfg(target_endian = "little")]
static FR_TABLE_BYTES: AlignedTableBytes = AlignedTableBytes(*include_bytes!("table_le.bin"));

#[cfg(target_endian = "little")]
static FR_TABLE_STORAGE: &[Fr] = {
    // SAFETY: `Fr` has the transparent `[u64; 4]` layout, the wrapper gives
    // the included bytes `u64` alignment, the byte count is exact, and the
    // generated limbs use the target's little-endian representation.
    unsafe { core::slice::from_raw_parts(FR_TABLE_BYTES.0.as_ptr().cast::<Fr>(), TABLE_LEN) }
};

#[cfg(target_endian = "big")]
static FR_TABLE_STORAGE: [Fr; TABLE_LEN] = decode_table(include_bytes!("table_le.bin"));

/// Montgomery-form encodings of every `u16` value as a BN256 scalar.
#[cfg(target_endian = "little")]
pub const FR_TABLE: &[Fr] = FR_TABLE_STORAGE;
/// Montgomery-form encodings of every `u16` value as a BN256 scalar.
#[cfg(target_endian = "big")]
pub const FR_TABLE: &[Fr] = &FR_TABLE_STORAGE;
