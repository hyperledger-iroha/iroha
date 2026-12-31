//! Bind the private client message and 256 sampled encryption records to
//! the projected BGV equations for one stride of the packed plaintext.

use iroha_zkp_vole::{field::Gf256, quicksilver::ConstraintSystem};
use zeroize::{Zeroize, Zeroizing};

use super::{
    super::transition::{EQUATIONS, Equation, bounded},
    arithmetic, packing,
};

const RECORDS: usize = 256;
const RECORD_BITS: usize = 16;

pub(super) struct Weights {
    pub(super) prime: u64,
    pub(super) constant: u64,
    pub(super) mask: [u64; RECORDS],
    pub(super) error0: [u64; RECORDS],
    pub(super) error1: [u64; RECORDS],
    pub(super) plaintext: u64,
}

impl Equation for Weights {
    type Bounds = u16;
    const ROWS: usize = EQUATIONS;
    const RESIDUE_BITS: usize = 50;
    const BLOCK_DOMAIN: &'static [u8] = b"iroha.ram_lfe.v1.input.block";
    const MESSAGE_DOMAIN: &'static [u8] = b"iroha.ram_lfe.v1.input.message";
    const CARRY_DOMAIN: &'static [u8] = b"iroha.ram_lfe.v1.input.carry";
    const BLOCK_BYTES: usize = 32 + RECORDS * RECORD_BITS / 8;
    const MESSAGE_BYTES: usize = 64;
    const BLOCKS: usize = 128;
    const RECORD_BINDINGS: usize =
        256 + RECORDS * 24 + packing::BINDINGS + EQUATIONS * arithmetic::BINDINGS;
    const RECORD_CHECKS: usize = 1 + RECORDS * 7 + packing::CONSTRAINTS;

    fn check_records<C: ConstraintSystem<Field = Gf256>>(
        cs: &mut C,
        bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
        index: usize,
        bound: Self::Bounds,
        terms: &[C::Value],
        message: &[C::Value],
    ) -> Zeroizing<Vec<C::Value>> {
        if index >= Self::BLOCKS
            || bound > 31
            || terms.len() != RECORDS * RECORD_BITS
            || message.len() != 256 + 8 * Self::MESSAGE_BYTES
        {
            cs.constrain(cs.bit(true));
            return Zeroizing::new(vec![cs.bit(false); 16]);
        }
        let (blinding, bytes) = message.split_at(256);
        let mut zero = cs.bit(true);
        for &bit in blinding {
            zero = bind(cs, cs.mul(zero, cs.add_bit(bit, true)));
        }
        cs.constrain(zero);
        zero.zeroize();

        // A record has two mutually exclusive ternary indicators, two
        // signed six-bit errors and two reserved bits fixed to zero.
        for record in terms.chunks_exact(RECORD_BITS) {
            cs.constrain(cs.mul(record[0], record[1]));
            cs.constrain(record[14]);
            cs.constrain(record[15]);
            bounded(cs, bind, &record[2..8], u128::from(bound));
            bounded(cs, bind, &record[8..14], u128::from(bound));
        }
        // Block k starts at coefficient 256*k. The other 255 coefficients
        // of the message in this block are zero by the scalar embedding.
        let words = packing::encode(cs, bind, bytes);
        Zeroizing::new(words[index * 16..(index + 1) * 16].to_vec())
    }

    fn accumulate<C: ConstraintSystem<Field = Gf256>>(
        &self,
        cs: &mut C,
        bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
        prior: &[C::Value],
        terms: &[C::Value],
        extra: &[C::Value],
    ) -> Zeroizing<Vec<C::Value>> {
        arithmetic::accumulate(cs, bind, self, prior, terms, extra)
    }
}

#[cfg(test)]
mod tests {
    use iroha_zkp_vole::quicksilver::Relation;

    use super::*;
    use crate::ram_lfe_proof::{
        circuit::Trace,
        transition::{Block, CARRY_BYTES, Private, commitment, endpoint},
    };

    #[test]
    fn projected_block_includes_the_packed_word_and_both_errors() {
        // The slots [1, 255, 0, ...] have constant coefficient
        // (1 + 255) * 128^-1 = 2 modulo 257.
        let mut message = [0; Weights::MESSAGE_BYTES];
        message[..2].copy_from_slice(&[1, 255]);
        let mut records = [0; Weights::BLOCK_BYTES];
        records[31] = 128;
        records[32] = 1 | (43 << 2); // mask +1, first error -21
        records[33] = 21;
        let weights: Vec<_> = (0..EQUATIONS)
            .map(|_| Weights {
                prime: 562_949_954_142_209,
                constant: 16,
                mask: [3; RECORDS],
                error0: [2; RECORDS],
                error1: [1; RECORDS],
                plaintext: 1,
            })
            .collect();
        let block = Block {
            index: 0,
            weights: &weights,
            bounds: 21,
        };
        let private = Private {
            block: &records,
            blinding: &[1; 32],
            message: &message,
            previous: &[0; CARRY_BYTES],
            next_salt: &[0; 32],
        };
        let trace = block.trace(&private).unwrap();
        assert_eq!(block.witness_bits(), 1_850_712);
        assert_eq!(block.constraints(), 1_846_860);
        assert_eq!(trace.images.block, commitment::<Weights>(0, &records));
        assert_eq!(trace.images.previous, endpoint::<Weights>());
        // 16 + 3 - 42 + 21 + 2 = 0 in every projected equation.
        assert_eq!(trace.images.next, endpoint::<Weights>());
        assert_eq!(*trace.carry, [0; CARRY_BYTES]);
        let mut check = Trace::empty(0);
        check.bytes = trace.bytes;
        block.emit(&trace.images, &mut check);
        assert!(!check.invalid);
        assert_eq!(check.constraints, block.constraints());
        let mut changed = trace.images;
        changed.message[47] ^= 1;
        block.emit(&changed, &mut check);
        assert!(check.invalid);
    }

    #[test]
    fn checks_every_record_and_the_shared_blinding() {
        let mut terms = [false; RECORDS * RECORD_BITS];
        let mut message = [false; 256 + 8 * Weights::MESSAGE_BYTES];
        let check = |terms: &[bool], message: &[bool]| {
            let mut trace = Trace::empty(0);
            let mut bindings = 0;
            let word = Weights::check_records(
                &mut trace,
                &mut |_, bit| {
                    bindings += 1;
                    bit
                },
                Weights::BLOCKS - 1,
                21,
                terms,
                message,
            );
            assert_eq!(word.len(), 16);
            if !trace.invalid {
                // With slots [1, 0, ...] the final coefficient is
                // 128^-1 * 3^-127 = 6 in F257.
                let expected = if message[256] { 6 } else { 0 };
                for (i, &bit) in word.iter().enumerate() {
                    assert_eq!(bit, expected & (1 << i) != 0);
                }
            }
            assert_eq!(trace.constraints, Weights::RECORD_CHECKS);
            assert_eq!(
                bindings + EQUATIONS * arithmetic::BINDINGS,
                Weights::RECORD_BINDINGS
            );
            trace.invalid
        };
        assert!(check(&terms, &message));
        message[255] = true;
        assert!(!check(&terms, &message));
        // Cover both endpoints and the first excluded values of each error.
        let start = (RECORDS - 1) * RECORD_BITS;
        for (record, invalid) in [
            (1_u16, false),
            (2, false),
            (3, true),
            (1 << 14, true),
            (1 << 15, true),
            (21 << 2, false),
            (22 << 2, true),
            (43 << 2, false),
            (42 << 2, true),
            (21 << 8, false),
            (22 << 8, true),
            (43 << 8, false),
            (42 << 8, true),
        ] {
            for (i, bit) in terms[start..].iter_mut().enumerate() {
                *bit = record & (1_u16 << i) != 0;
            }
            assert_eq!(check(&terms, &message), invalid);
        }
        terms.fill(false);
        message[256 + 8] = true;
        assert!(check(&terms, &message));
        message[256 + 8] = false;
        message[256] = true;
        assert!(!check(&terms, &message));
    }

    #[test]
    fn malformed_public_geometry_rejects_before_reading_the_witness() {
        let records = RECORDS * RECORD_BITS;
        let words = 256 + 8 * Weights::MESSAGE_BYTES;
        for (index, bound, count, len) in [
            (Weights::BLOCKS, 21, records, words),
            (0, 32, records, words),
            (0, 21, records - 1, words),
            (0, 21, records + 1, words),
            (0, 21, records, words - 1),
            (0, 21, records, words + 1),
        ] {
            let mut trace = Trace::empty(0);
            let _ = Weights::check_records(
                &mut trace,
                &mut |_, _| unreachable!(),
                index,
                bound,
                &vec![false; count],
                &vec![false; len],
            );
            assert!(trace.invalid);
            assert_eq!(trace.constraints, 1);
        }
    }
}
