//! Bit constraints for the single-chunk BLAKE3 derive-key XOF and the V1
//! initializer's 32 big-endian residues. Only the context string is public
//! input to the native BLAKE3 implementation.

use iroha_zkp_vole::{field::Gf256, quicksilver::ConstraintSystem};
use zeroize::{Zeroize, Zeroizing};

const CONTEXT: &str = "iroha.ram_lfe.v1.initial_state";
const BLOCK_BITS: usize = 64 * 8;
const XOF_BLOCKS: usize = 16;
const LANE_BITS: usize = 9;
const SUM_BITS: usize = 14;
const CHUNK_START: u32 = 1;
const CHUNK_END: u32 = 1 << 1;
const ROOT: u32 = 1 << 3;
const DERIVE_KEY_MATERIAL: u32 = 1 << 6;

const fn blocks(frame_bits: usize) -> usize {
    // This size is fixed by the circuit's canonical frame builder.
    assert!(frame_bits != 0 && frame_bits <= 1024 * 8 && frame_bits.is_multiple_of(8));
    frame_bits.div_ceil(BLOCK_BITS)
}

/// Each G has six 32-bit additions. Each residue uses 32 additions of
/// width 14 and two of width 9. An addition binds every internal carry.
pub(super) const fn bind_count(frame_bits: usize) -> usize {
    let compressions = blocks(frame_bits) - 1 + XOF_BLOCKS;
    let reduction = 32 * (SUM_BITS - 1) + 2 * (LANE_BITS - 1);
    compressions * (7 * 8 * 6 * 31) + 2 * XOF_BLOCKS * reduction
}

/// Add modulo 2^width, least significant bit first. For bits x, y, c,
/// carry-out = (x XOR c)(y XOR c) XOR c. Binding that quadratic leaves
/// the next carry and every sum bit affine.
fn add<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    lhs: &mut [C::Value],
    rhs: &[C::Value],
    mut carry: C::Value,
) {
    let width = lhs.len();
    for (i, (x, &y)) in lhs.iter_mut().zip(rhs).enumerate() {
        let xc = cs.add(*x, carry);
        *x = cs.add(xc, y);
        if i + 1 < width {
            let next = cs.mul_add(xc, cs.add(y, carry), carry);
            carry = bind(cs, next);
        }
    }
    carry.zeroize();
}

fn xor_rotate<C: ConstraintSystem<Field = Gf256>>(
    cs: &C,
    state: &mut [C::Value],
    scratch: &mut [C::Value],
    dst: usize,
    src: usize,
    shift: usize,
) {
    for (bit, value) in scratch.iter_mut().enumerate() {
        let from = (bit + shift) % 32;
        *value = cs.add(state[dst * 32 + from], state[src * 32 + from]);
    }
    state[dst * 32..][..32].copy_from_slice(scratch);
}

/// Write both halves of the BLAKE3 compression output into the first
/// 512 bits of the shared work buffer, followed by one scratch word.
fn compress<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    work: &mut [C::Value],
    cv: &[C::Value],
    block: &[C::Value],
    control: [u32; 4],
) {
    const IV: [u32; 4] = [0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a];
    const PERMUTE: [usize; 16] = [2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8];
    const MIXES: [[usize; 4]; 8] = [
        [0, 4, 8, 12],
        [1, 5, 9, 13],
        [2, 6, 10, 14],
        [3, 7, 11, 15],
        [0, 5, 10, 15],
        [1, 6, 11, 12],
        [2, 7, 8, 13],
        [3, 4, 9, 14],
    ];
    let (state, scratch) = work.split_at_mut(BLOCK_BITS);
    state[..256].copy_from_slice(cv);
    let (header, _) = state[256..].as_chunks_mut::<32>();
    for (dst, word) in header.iter_mut().zip(IV.into_iter().chain(control)) {
        for (i, bit) in dst.iter_mut().enumerate() {
            *bit = cs.bit(word >> i & 1 != 0);
        }
    }
    let zero = cs.bit(false);
    let mut schedule: [usize; 16] = std::array::from_fn(|i| i);
    for _ in 0..7 {
        for (i, [a, b, c, d]) in MIXES.into_iter().enumerate() {
            // Each G mixes two successive message words into its column or diagonal.
            for (j, rot_d, rot_b) in [(0, 16, 12), (1, 8, 7)] {
                let message = &block[schedule[2 * i + j] * 32..][..32];
                let (lo, hi) = state.split_at_mut(b * 32);
                let a_word = &mut lo[a * 32..][..32];
                add(cs, bind, a_word, &hi[..32], zero);
                add(cs, bind, a_word, message, zero);
                xor_rotate(cs, state, scratch, d, a, rot_d);
                let (lo, hi) = state.split_at_mut(d * 32);
                add(cs, bind, &mut lo[c * 32..][..32], &hi[..32], zero);
                xor_rotate(cs, state, scratch, b, c, rot_b);
            }
        }
        schedule = PERMUTE.map(|i| schedule[i]);
    }
    for i in 0..256 {
        state[i] = cs.add(state[i], state[i + 256]);
        state[i + 256] = cs.add(state[i + 256], cv[i]);
    }
}

/// Reduce 32 big-endian bytes. Since 256 = -1 mod 257, the even-indexed
/// bytes have negative weight. Complementing each and adding 32 offsets
/// the sum by 16 * 255 + 32 = 16 * 257. The maximum sum, 8192, needs 14 bits.
fn reduce<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    input: &[C::Value],
    scratch: &mut [C::Value],
    lane: &mut [C::Value],
) {
    let (sum, rest) = scratch.split_at_mut(SUM_BITS);
    let term = &mut rest[..SUM_BITS];
    let zero = cs.bit(false);
    let one = cs.bit(true);
    sum.fill(zero);
    sum[5] = one;
    term.fill(zero);
    for (i, byte) in input.as_chunks::<8>().0.iter().enumerate() {
        for bit in 0..8 {
            term[bit] = cs.add_bit(byte[bit], i % 2 == 0);
        }
        add(cs, bind, sum, term, zero);
    }

    // Low byte minus high part is in -32..=255. Subtract by adding the
    // nine-bit complement and a carry-in. Bit 8 is then exactly the sign.
    lane[..8].copy_from_slice(&sum[..8]);
    lane[8] = zero;
    let term = &mut term[..LANE_BITS];
    term.fill(one);
    for (dst, &bit) in term.iter_mut().zip(&sum[8..]) {
        *dst = cs.add(bit, one);
    }
    add(cs, bind, lane, term, one);

    // Add 257 iff negative. Clearing the sign adds 256 modulo 512,
    // then adding the old sign supplies the remaining unit.
    term.fill(zero);
    term[0] = lane[8];
    lane[8] = zero;
    add(cs, bind, lane, term, zero);
}

/// Consume the canonical V1 initializer frame as affine bits, least
/// significant first per byte, and return 32 consecutive nine-bit lanes.
/// The caller supplies a nonempty, byte-aligned frame of at most one chunk
/// and binds each intermediate carry to a fresh degree-one witness bit.
pub(super) fn lanes<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    frame: &[C::Value],
) -> Zeroizing<Vec<C::Value>> {
    let (prefix, tail) = frame.split_at((blocks(frame.len()) - 1) * BLOCK_BITS);
    let context_key = blake3::hazmat::hash_derive_key_context(CONTEXT);
    let mut cv = Zeroizing::new(vec![cs.bit(false); 256]);
    for (i, bit) in cv.iter_mut().enumerate() {
        *bit = cs.bit(context_key[i / 8] >> (i % 8) & 1 != 0);
    }
    let mut work = Zeroizing::new(vec![cs.bit(false); BLOCK_BITS + 32]);
    let mut flags = DERIVE_KEY_MATERIAL | CHUNK_START;
    for block in prefix.as_chunks::<BLOCK_BITS>().0 {
        compress(cs, bind, &mut work, &cv, block, [0, 0, 64, flags]);
        cv.copy_from_slice(&work[..256]);
        flags = DERIVE_KEY_MATERIAL;
    }

    // Keep the last block uncompressed until root output. The XOF changes
    // only the counter between compressions, even for a full final block.
    flags |= CHUNK_END | ROOT;
    let mut last = Zeroizing::new(vec![cs.bit(false); BLOCK_BITS]);
    last[..tail.len()].copy_from_slice(tail);
    let mut output = Zeroizing::new(vec![cs.bit(false); XOF_BLOCKS * 2 * LANE_BITS]);
    let (pairs, _) = output.as_chunks_mut::<{ 2 * LANE_BITS }>();
    for (counter, pair) in pairs.iter_mut().enumerate() {
        let control = [counter as u32, 0, (tail.len() / 8) as u32, flags];
        compress(cs, bind, &mut work, &cv, &last, control);
        let (bytes, scratch) = work.split_at_mut(BLOCK_BITS);
        let (halves, _) = bytes.as_chunks::<256>();
        for (input, lane) in halves.iter().zip(pair.as_chunks_mut::<LANE_BITS>().0) {
            reduce(cs, bind, input, scratch, lane);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::super::super::circuit::Trace;
    use super::*;

    fn bits(bytes: &[u8]) -> Vec<bool> {
        bytes
            .iter()
            .flat_map(|byte| (0..8).map(move |i| byte >> i & 1 != 0))
            .collect()
    }

    fn unpack(lane: &[bool]) -> u16 {
        lane.iter().rev().fold(0, |n, &bit| 2 * n + u16::from(bit))
    }

    #[test]
    fn lanes_match_native_derive_key_across_block_boundaries() {
        for size in [1, 63, 64, 65, 128, 197, 1024] {
            let frame: Vec<u8> = (0..size).map(|i| (i * 113 + i / 7 + 41) as u8).collect();
            let mut hasher = blake3::Hasher::new_derive_key("iroha.ram_lfe.v1.initial_state");
            hasher.update(&frame);
            let mut stream = [0_u8; 1024];
            hasher.finalize_xof().fill(&mut stream);
            let result = lanes(&mut Trace::empty(0), &mut |_, v| v, &bits(&frame));
            assert_eq!(result.len(), 32 * 9);
            for (i, bytes) in stream.as_chunks::<32>().0.iter().enumerate() {
                let expected = bytes
                    .iter()
                    .fold(0_u32, |acc, &b| (acc * 256 + u32::from(b)) % 257);
                assert_eq!(
                    unpack(&result[9 * i..][..9]),
                    expected as u16,
                    "size {size}, lane {i}"
                );
            }
        }
    }

    #[test]
    fn bind_count_matches_every_carry() {
        for size in [1, 64, 65, 1024] {
            let mut count = 0;
            let _lanes = lanes(
                &mut Trace::empty(0),
                &mut |_, v| {
                    count += 1;
                    v
                },
                &vec![true; 8 * size],
            );
            assert_eq!(count, bind_count(8 * size));
            assert!(count <= 600_000);
        }
    }

    #[test]
    fn reduction_covers_every_residue_and_both_sum_extremes() {
        let mut scratch = [false; 32];
        let mut lane = [false; 9];
        let mut check = |bytes: [u8; 32], expected| {
            reduce(
                &mut Trace::empty(0),
                &mut |_, v| v,
                &bits(&bytes),
                &mut scratch,
                &mut lane,
            );
            assert_eq!(unpack(&lane), expected);
        };
        for residue in 0..=256_u16 {
            let mut bytes = [0; 32];
            bytes[30..].copy_from_slice(&residue.to_be_bytes());
            check(bytes, residue);
        }
        check(
            std::array::from_fn(|i| if i % 2 == 0 { 255 } else { 0 }),
            32,
        );
        check(
            std::array::from_fn(|i| if i % 2 == 0 { 0 } else { 255 }),
            225,
        );
    }
}
