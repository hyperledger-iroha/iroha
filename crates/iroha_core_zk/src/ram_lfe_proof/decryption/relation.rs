//! Open 128 committed records, check signed bounds and packed plaintext,
//! and advance every projected equation using the same records.
use iroha_crypto::RamLfeBgvAffineOpeningWitnessV1;
use iroha_zkp_vole::{
    field::Gf256,
    quicksilver::{ConstraintSystem, Relation},
};
use zeroize::{Zeroize, Zeroizing};

use super::{
    super::{
        Error, backend,
        batch::ROUNDS,
        circuit,
        execution::machine::{add, residue_sum},
    },
    arithmetic,
};

pub(super) const BLOCK_DOMAIN: &[u8] = b"iroha.ram_lfe.v1.decryption.block";
pub(super) const CARRY_DOMAIN: &[u8] = b"iroha.ram_lfe.v1.decryption.carry";
const PACKED_DOMAIN: &[u8] = RamLfeBgvAffineOpeningWitnessV1::PACKED_DOMAIN;
pub(super) const WIDTH: usize = 128;
pub(super) const RECORD: usize = 9;
pub(super) const BLOCK_BYTES: usize = 32 + WIDTH * RECORD;
pub(super) const EQUATIONS: usize = 6 * ROUNDS;
pub(super) const CARRY_BYTES: usize = 32 + 8 * EQUATIONS;
const BLOCK: usize = backend::PAD_BYTES;
const BLIND: usize = BLOCK + BLOCK_BYTES;
const PACKED: usize = BLIND + 32;
const PREVIOUS: usize = PACKED + 256;
const NEXT_SALT: usize = PREVIOUS + CARRY_BYTES;
const AUX: usize = (NEXT_SALT + 32) * 8;
const fn permutations(bytes: usize) -> usize {
    bytes / circuit::RATE + 1
}
const HASHES: usize = permutations(BLOCK_DOMAIN.len() + 8 + BLOCK_BYTES)
    + permutations(PACKED_DOMAIN.len() + 288)
    + 2 * permutations(CARRY_DOMAIN.len() + CARRY_BYTES);
const BINDINGS: usize = 256
    + WIDTH * (2 * (6 + 64) + 8 * 28)
    + HASHES * 12 * 1600
    + ROUNDS * (4 * arithmetic::bindings(false) + 2 * arithmetic::bindings(true));
pub(super) const WITNESS_BITS: usize = (AUX + BINDINGS).next_multiple_of(8);
pub(super) const EMITTED: usize =
    WITNESS_BITS - AUX + 1 + WIDTH * (1 + 4 + 16) + 14 * EQUATIONS + 4 * 384;

pub(super) struct Weights {
    pub(super) prime: u64,
    pub(super) constant: u64,
    pub(super) secret: [u64; WIDTH],
    pub(super) error: [u64; WIDTH],
    pub(super) phase: Option<[u64; WIDTH]>,
}

pub(super) struct Private<'a> {
    pub(super) block: &'a [u8; BLOCK_BYTES],
    pub(super) blinding: &'a [u8; 32],
    pub(super) packed: &'a [u8; 256],
    pub(super) previous: &'a [u8; CARRY_BYTES],
    pub(super) next_salt: &'a [u8; 32],
}

#[derive(Clone, Copy)]
pub(super) struct Images {
    pub(super) block: [u8; 48],
    pub(super) packed: [u8; 48],
    pub(super) previous: [u8; 48],
    pub(super) next: [u8; 48],
}

pub(super) struct Block<'a> {
    pub(super) index: usize,
    pub(super) weights: &'a [Weights],
    pub(super) error_bound: u16,
    pub(super) phase_bound: u128,
}

pub(super) struct Trace {
    pub(super) bytes: Zeroizing<Vec<u8>>,
    pub(super) images: Images,
    pub(super) carry: Zeroizing<[u8; CARRY_BYTES]>,
}

// Flipping the sign bit maps signed two's complement to unsigned order.
// Check both inclusive endpoints using the carries from two additions.
fn bounded<C: ConstraintSystem>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    bits: &[C::Value],
    bound: u128,
) {
    let mid = 1u128 << (bits.len() - 1);
    let mut biased = Zeroizing::new(bits.to_vec());
    biased[bits.len() - 1] = cs.add_bit(bits[bits.len() - 1], true);
    for (offset, expected) in [(mid + bound, true), (mid - 1 - bound, false)] {
        let word: Vec<_> = (0..bits.len())
            .map(|i| cs.bit(offset >> i & 1 != 0))
            .collect();
        let sum = add(cs, bind, &biased, &word, false);
        cs.constrain(cs.add_bit(sum[bits.len()], expected));
    }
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

struct Outputs<V: Zeroize> {
    hashes: [Zeroizing<Vec<V>>; 4],
    next: Zeroizing<Vec<V>>,
}

impl Block<'_> {
    pub(super) fn trace(&self, private: &Private<'_>) -> Result<Trace, Error> {
        let mut trace = circuit::Trace::empty(WITNESS_BITS / 8);
        let b = &mut trace.bytes;
        b[BLOCK..BLIND].copy_from_slice(private.block);
        b[BLIND..PACKED].copy_from_slice(private.blinding);
        b[PACKED..PREVIOUS].copy_from_slice(private.packed);
        b[PREVIOUS..NEXT_SALT].copy_from_slice(private.previous);
        b[NEXT_SALT..AUX / 8].copy_from_slice(private.next_salt);
        let mut cursor = AUX;
        let out = self.compute(&mut trace, |t, bit| {
            t.bytes[cursor / 8] |= u8::from(bit) << (cursor % 8);
            cursor += 1;
            bit
        });
        if cursor != AUX + BINDINGS
            || trace.constraints + BINDINGS + 4 * 384 + WITNESS_BITS - cursor != EMITTED
        {
            return Err(Error::Layout);
        }
        if trace.invalid {
            return Err(Error::Opening);
        }
        let mut carry = Zeroizing::new([0; CARRY_BYTES]);
        for (i, &bit) in out.next.iter().enumerate() {
            carry[i / 8] |= u8::from(bit) << (i % 8);
        }
        let [block, packed, previous, next] = out.hashes.each_ref().map(|bits| circuit::pack(bits));
        Ok(Trace {
            bytes: trace.bytes,
            images: Images {
                block,
                packed,
                previous,
                next,
            },
            carry,
        })
    }

    fn compute<C: ConstraintSystem<Field = Gf256>>(
        &self,
        cs: &mut C,
        mut bind: impl FnMut(&mut C, C::Value) -> C::Value,
    ) -> Outputs<C::Value> {
        let bits = |a: usize, b: usize| {
            Zeroizing::new((8 * a..8 * b).map(|i| cs.witness(i)).collect::<Vec<_>>())
        };
        let block = bits(BLOCK, BLIND);
        let packed = bits(BLIND, PREVIOUS);
        let previous = bits(PREVIOUS, NEXT_SALT);
        let mut next = Zeroizing::new(Vec::with_capacity(CARRY_BYTES * 8));
        next.extend_from_slice(&bits(NEXT_SALT, AUX / 8));
        let mut zero = cs.bit(true);
        for &v in &block[..256] {
            zero = bind(cs, cs.mul(zero, cs.add_bit(v, true)));
        }
        cs.constrain(zero);
        zero.zeroize();
        let terms = &block[256..];
        for (offset, record) in terms.chunks_exact(RECORD * 8).enumerate() {
            cs.constrain(cs.mul(record[0], record[1]));
            bounded(cs, &mut bind, &record[2..8], u128::from(self.error_bound));
            bounded(cs, &mut bind, &record[8..], self.phase_bound);
            let plain = decoded(cs, &mut bind, &record[8..]);
            let position = self.index * WIDTH + offset;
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
        // The initial image fixes zero. Every successor is reduced by the
        // circuit and zero-extended, so its opening also fixes the next input.
        for (weights, prior) in self.weights.iter().zip(previous[256..].chunks_exact(64)) {
            for &unused in &prior[50..] {
                cs.constrain(unused)
            }
            next.extend_from_slice(&arithmetic::accumulate(
                cs,
                &mut bind,
                weights,
                &prior[..50],
                terms,
            ));
            next.extend_from_slice(&[cs.bit(false); 14]);
        }
        let mut hash = |domain: &[u8], index: Option<usize>, payload: &[C::Value]| {
            let mut message = circuit::constants(cs, domain);
            message.reserve_exact(payload.len() + 64 + circuit::RATE * 8);
            if let Some(index) = index {
                message.extend_from_slice(&circuit::constants(cs, &(index as u64).to_le_bytes()));
            }
            message.extend_from_slice(payload);
            circuit::sha3_384(cs, message, &mut bind)
        };
        let hashes = [
            hash(BLOCK_DOMAIN, Some(self.index), &block),
            hash(PACKED_DOMAIN, None, &packed),
            hash(CARRY_DOMAIN, None, &previous),
            hash(CARRY_DOMAIN, None, &next),
        ];
        Outputs { hashes, next }
    }
}

impl Relation<Gf256> for Block<'_> {
    type PublicInput = Images;
    fn witness_bits(&self) -> usize {
        WITNESS_BITS
    }
    fn constraints(&self) -> usize {
        EMITTED
    }
    fn emit<C: ConstraintSystem<Field = Gf256>>(&self, public: &Images, cs: &mut C) {
        let mut cursor = AUX;
        let out = self.compute(cs, |cs, value| {
            let bit = cs.witness(cursor);
            cursor += 1;
            cs.constrain(cs.add(bit, value));
            bit
        });
        debug_assert_eq!(cursor, AUX + BINDINGS);
        for i in cursor..WITNESS_BITS {
            cs.constrain(cs.witness(i))
        }
        for (hash, expected) in out.hashes.iter().zip([
            &public.block,
            &public.packed,
            &public.previous,
            &public.next,
        ]) {
            for (i, &bit) in hash.iter().enumerate() {
                cs.constrain(cs.add_bit(bit, (expected[i / 8] >> (i % 8)) & 1 != 0));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
