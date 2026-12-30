//! Check signed bounds and packed plaintext across 128 opening records.

use super::{
    super::{
        circuit,
        execution::machine::residue_sum,
        key_generation,
        transition::{Equation, bounded},
    },
    arithmetic,
};
use iroha_crypto::RamLfeBgvAffineOpeningWitnessV1;
use iroha_zkp_vole::{field::Gf256, quicksilver::ConstraintSystem};
use zeroize::Zeroizing;

pub(super) const WIDTH: usize = 128;
pub(super) const RECORD: usize = 8;
pub(super) const BLOCK_BYTES: usize = 32 + 64 + WIDTH * RECORD;
pub(super) struct Weights {
    pub(super) prime: u64,
    pub(super) constant: u64,
    pub(super) secret: [u64; WIDTH],
    pub(super) phase: [u64; WIDTH],
}

fn decoded<C: ConstraintSystem>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    phase: &[C::Value],
) -> Zeroizing<Vec<C::Value>> {
    // 256 = -1 in F257. Complement each odd byte and add two
    // per complemented byte. Flip the top byte's sign bit first to
    // bias its signed value by 128, then add that bias back.
    let mut sum = Zeroizing::new(
        (0..9)
            .map(|i| cs.bit(136 & (1 << i) != 0))
            .collect::<Vec<_>>(),
    );
    let mut term = Zeroizing::new([cs.bit(false); 9]);
    for (i, byte) in phase.chunks_exact(8).enumerate() {
        for (j, &bit) in byte.iter().enumerate() {
            term[j] = cs.add_bit(bit, i % 2 == 1 && !(i == 7 && j == 7));
        }
        sum = residue_sum(cs, bind, &sum, &term[..]);
    }
    sum
}

impl Equation for Weights {
    type Bounds = ([u8; 48], u128);
    const ROWS: usize = super::EQUATIONS;
    const RESIDUE_BITS: usize = 50;
    const BLOCK_DOMAIN: &'static [u8] = b"iroha.ram_lfe.v1.decryption.block";
    const MESSAGE_DOMAIN: &'static [u8] = RamLfeBgvAffineOpeningWitnessV1::PACKED_DOMAIN;
    const CARRY_DOMAIN: &'static [u8] = b"iroha.ram_lfe.v1.decryption.carry";
    const BLOCK_BYTES: usize = BLOCK_BYTES;
    const MESSAGE_BYTES: usize = 256;
    // The registered salt and 128 trits fit in a single SHA3 block.
    const RECORD_BINDINGS: usize =
        WIDTH * (2 * 64 + 8 * 28) + 12 * 1600 + Self::ROWS * arithmetic::BINDINGS;
    const RECORD_CHECKS: usize = WIDTH * (1 + 2 + 16) + 384;
    const BLOCKS: usize = super::BLOCKS;

    fn check_records<C: ConstraintSystem<Field = Gf256>>(
        cs: &mut C,
        bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
        index: usize,
        (registered, phase_bound): Self::Bounds,
        terms: &[C::Value],
        packed: &[C::Value],
    ) -> Zeroizing<Vec<C::Value>> {
        let (secret, phases) = terms.split_at(512);
        let mut preimage = circuit::constants(cs, key_generation::SECRET_DOMAIN);
        preimage.extend_from_slice(secret);
        let digest = circuit::sha3_384(cs, preimage, bind);
        for (i, &bit) in digest.iter().enumerate() {
            cs.constrain(cs.add_bit(bit, registered[i / 8] >> (i % 8) & 1 != 0));
        }
        let mut joined = Zeroizing::new(Vec::with_capacity(WIDTH * 66));
        for (offset, record) in phases.chunks_exact(RECORD * 8).enumerate() {
            let start = 256 + offset * 2;
            let indicators = &secret[start..start + 2];
            cs.constrain(cs.mul(indicators[0], indicators[1]));
            joined.extend_from_slice(indicators);
            joined.extend_from_slice(record);
            bounded(cs, bind, record, phase_bound);
            let plain = decoded(cs, bind, record);
            let position = index * WIDTH + offset;
            for i in 0..16 {
                let expected = if position.is_multiple_of(super::N / 128) {
                    packed[256 + 16 * (position / (super::N / 128)) + i]
                } else {
                    cs.bit(false)
                };
                cs.constrain(cs.add(
                    expected,
                    plain.get(i).copied().unwrap_or_else(|| cs.bit(false)),
                ));
            }
        }
        joined
    }
    fn accumulate<C: ConstraintSystem<Field = Gf256>>(
        &self,
        cs: &mut C,
        bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
        prior: &[C::Value],
        _terms: &[C::Value],
        joined: &[C::Value],
    ) -> Zeroizing<Vec<C::Value>> {
        arithmetic::accumulate(cs, bind, self, prior, joined)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ram_lfe_proof::circuit;

    #[test]
    fn signed_byte_reduction_matches_integer_arithmetic() {
        let input = [
            i64::MIN,
            i64::MAX,
            -4_666_572_550_426_329_344,
            4_666_572_550_426_329_344,
            -257,
            -1,
            0,
            1,
            257,
        ];
        let shifted = (0..8).flat_map(|i| (0..=255).map(move |b| i64::from(b) << (8 * i)));
        for value in input.into_iter().chain(shifted) {
            let bits: [bool; 64] = std::array::from_fn(|i| value >> i & 1 != 0);
            let mut cs = circuit::Trace::empty(0);
            let mut count = 0;
            let reduced = decoded(
                &mut cs,
                &mut |_, bit| {
                    count += 1;
                    bit
                },
                &bits,
            );
            assert_eq!(count, 8 * 28);
            let residue = reduced
                .iter()
                .rev()
                .fold(0i64, |v, &bit| v * 2 + i64::from(bit));
            assert_eq!(residue, value.rem_euclid(257));
        }
    }
}
