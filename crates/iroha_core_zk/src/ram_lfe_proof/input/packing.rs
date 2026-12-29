//! Check a private length-prefixed byte string and pack its 64 slots into F257.

use iroha_zkp_vole::{field::Gf256, quicksilver::ConstraintSystem};
use zeroize::{Zeroize, Zeroizing};

use crate::ram_lfe_proof::packing::transform;

const SLOTS: usize = 64;
const LENGTH_BITS: usize = 6;
const INPUT_BITS: usize = SLOTS * 8;

/// The padding tests use no extra witness wires.
pub(super) const BINDINGS: usize = transform::BINDINGS;
/// Two unused length bits and all eight bits of each possible padding byte.
pub(super) const CONSTRAINTS: usize = (8 - LENGTH_BITS) + (SLOTS - 1) * 8;

/// Check the 64 private bytes, then encode the zero-extended scalar slots.
/// All inputs are Boolean witness coordinates in little-endian bit order.
pub(super) fn encode<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    bytes: &[C::Value],
) -> Zeroizing<Vec<C::Value>> {
    if bytes.len() != INPUT_BITS {
        cs.constrain(cs.bit(true));
        return Zeroizing::new(vec![cs.bit(false); 128 * 16]);
    }
    let (length, payload) = bytes.split_at(8);
    for &high in &length[LENGTH_BITS..] {
        cs.constrain(high);
    }

    // At most one equality selector is true. The running XOR turns on
    // at the first padding byte and stays zero for a full payload.
    // Each selector has degree six and each padding constraint degree seven.
    let mut padding = cs.bit(false);
    for (offset, byte) in payload.chunks_exact(8).enumerate() {
        let mut end = cs.bit(true);
        for (i, &bit) in length[..LENGTH_BITS].iter().enumerate() {
            end = cs.mul(end, cs.add_bit(bit, offset & (1 << i) == 0));
        }
        padding = cs.add(padding, end);
        end.zeroize();
        for &bit in byte {
            cs.constrain(cs.mul(padding, bit));
        }
    }
    padding.zeroize();

    let mut slots = Zeroizing::new(vec![cs.bit(false); SLOTS * 16]);
    for (slot, byte) in slots.chunks_exact_mut(16).zip(bytes.chunks_exact(8)) {
        slot[..8].copy_from_slice(byte);
    }
    transform::encode(cs, bind, &slots)
}

#[cfg(test)]
mod tests {
    use iroha_crypto::RamLfeReferenceInputV1;
    use iroha_fhe::bgv::{BgvCandidate, BgvProfile, SlotEncoding};

    use super::*;
    use crate::ram_lfe_proof::circuit::Trace;

    fn evaluate(frame: &[u8; SLOTS]) -> (bool, Zeroizing<Vec<bool>>) {
        let bits: [bool; INPUT_BITS] = std::array::from_fn(|i| frame[i / 8] & (1 << (i % 8)) != 0);
        let mut trace = Trace::empty(0);
        let mut bindings = 0;
        let output = encode(
            &mut trace,
            &mut |_, bit| {
                bindings += 1;
                bit
            },
            &bits,
        );
        assert_eq!(bindings, BINDINGS);
        assert_eq!(trace.constraints, CONSTRAINTS);
        assert_eq!(output.len(), 128 * 16);
        (trace.invalid, output)
    }

    #[test]
    fn every_length_matches_native_zero_extended_encoding() {
        let profile =
            BgvProfile::new(BgvCandidate::AffineF257.review_parameters().unwrap()).unwrap();
        let encoding = SlotEncoding::new(&profile, profile.master_plaintext()).unwrap();
        let payload: [u8; 63] = std::array::from_fn(|i| [255, 0, 128, 1][i % 4]);
        for len in 0..=payload.len() {
            let input = RamLfeReferenceInputV1::from_bytes(&payload[..len]).unwrap();
            let mut slots = [0_u64; 128];
            for (slot, &value) in slots.iter_mut().zip(input.slots()) {
                *slot = u64::from(value);
            }
            let native = encoding.encode(&profile, &slots).unwrap();
            let mut frame = [0; SLOTS];
            frame[0] = u8::try_from(len).unwrap();
            frame[1..=len].copy_from_slice(&payload[..len]);
            let (invalid, output) = evaluate(&frame);
            assert!(!invalid, "length {len}");
            for (i, word) in output.chunks_exact(16).enumerate() {
                let value = word
                    .iter()
                    .rev()
                    .fold(0_u64, |v, &bit| 2 * v + u64::from(bit));
                assert_eq!(value, native.coefficients()[i * encoding.stride()]);
            }
        }
    }

    #[test]
    fn rejects_length_overflow_and_nonzero_padding() {
        for length in [64, 128, 255] {
            let mut frame = [0; SLOTS];
            frame[0] = length;
            assert!(evaluate(&frame).0);
        }
        for offset in 0..63 {
            let mut frame = [0; SLOTS];
            frame[0] = u8::try_from(offset).unwrap();
            frame[1 + offset] = 1 << (offset % 8);
            assert!(evaluate(&frame).0, "first padding byte {offset}");
        }
        let mut frame = [0; SLOTS];
        frame[0] = 1;
        frame[63] = 128;
        assert!(evaluate(&frame).0);
    }

    #[test]
    fn malformed_wire_counts_fail_before_packing() {
        for count in [0, INPUT_BITS - 1, INPUT_BITS + 1] {
            let mut trace = Trace::empty(0);
            let output = encode(&mut trace, &mut |_, _| unreachable!(), &vec![false; count]);
            assert!(trace.invalid);
            assert_eq!(trace.constraints, 1);
            assert_eq!(output.len(), 128 * 16);
            assert!(output.iter().all(|&bit| !bit));
        }
    }
}
