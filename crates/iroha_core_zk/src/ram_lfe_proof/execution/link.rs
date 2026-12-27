//! Private partial sums for one encrypted output coefficient. Each block
//! opens 16 packed columns and the offset. A fresh hidden salt links one
//! block's canonical residue to the next. Endpoints are supplied publicly.

use iroha_zkp_vole::{
    field::Gf256,
    quicksilver::{ConstraintSystem, Relation},
};
use sha3::{Digest as _, Sha3_384};
use zeroize::Zeroizing;

use super::{Column, Error, backend, circuit, packed_hash, product};

const DOMAIN: &[u8] = b"iroha.ram_lfe.v1.affine_partial_sum";
const PREVIOUS: usize = backend::PAD_BYTES;
const NEXT: usize = PREVIOUS + 40;
const COLUMNS: usize = NEXT + 32;
const AUX: usize = (COLUMNS + 17 * 288) * 8;
const BINDINGS: usize = product::BINDINGS + (17 * 4 + 2) * 12 * 1600;
pub(super) type Carry = Zeroizing<[u8; 40]>;
pub(super) type Images = [[u8; 48]; 19];
pub(super) const PROOF_BYTES: usize = 11_691_140;

pub(super) struct Link {
    pub(super) prime: u64,
    pub(super) weights: Vec<u64>,
}

pub(super) fn endpoint(value: u64) -> [u8; 48] {
    Sha3_384::new()
        .chain_update(DOMAIN)
        .chain_update([0; 32])
        .chain_update(value.to_le_bytes())
        .finalize()
        .into()
}

fn image<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    salt: &[C::Value],
    value: &[C::Value],
) -> Zeroizing<Vec<C::Value>> {
    let mut message = circuit::constants(cs, DOMAIN);
    message.reserve_exact(8 * (40 + circuit::RATE));
    message.extend_from_slice(salt);
    message.extend_from_slice(value);
    message.resize(8 * (DOMAIN.len() + 40), cs.bit(false));
    circuit::sha3_384(cs, message, bind)
}

struct ResultBits<T: zeroize::Zeroize> {
    hashes: Vec<Zeroizing<Vec<T>>>,
    residue: Zeroizing<Vec<T>>,
}

impl Link {
    fn compute<C: ConstraintSystem<Field = Gf256>>(
        &self,
        cs: &mut C,
        mut bind: impl FnMut(&mut C, C::Value) -> C::Value,
    ) -> ResultBits<C::Value> {
        let wires = |cs: &C, start: usize, len: usize| {
            Zeroizing::new(
                (8 * start..8 * start + len)
                    .map(|i| cs.witness(i))
                    .collect::<Vec<_>>(),
            )
        };
        let previous_salt = wires(cs, PREVIOUS, 256);
        let previous = wires(cs, PREVIOUS + 32, 64);
        let next_salt = wires(cs, NEXT, 256);
        for &high in &previous[50..] {
            cs.constrain(high);
        }
        let mut hashes = Vec::with_capacity(19);
        let mut packed = Zeroizing::new(Vec::with_capacity(17 * 2048));
        for i in 0..17 {
            let column = wires(cs, COLUMNS + i * 288, 288 * 8);
            let (blind, coefficients) = column.split_at(256);
            hashes.push(packed_hash(cs, &mut bind, blind, coefficients));
            packed.extend_from_slice(coefficients);
        }
        let residue = product::accumulate(
            cs,
            &mut bind,
            self.prime,
            &self.weights,
            &packed,
            &previous[..50],
        );
        hashes.push(image(cs, &mut bind, &previous_salt, &previous));
        hashes.push(image(cs, &mut bind, &next_salt, &residue));
        ResultBits { hashes, residue }
    }

    pub(super) fn trace(
        &self,
        columns: [&Column; 17],
        previous: &Carry,
        salt: &[u8; 32],
    ) -> Result<(Zeroizing<Vec<u8>>, Images, Carry), Error> {
        let mut trace = circuit::Trace::empty(self.witness_bits() / 8);
        trace.bytes[PREVIOUS..NEXT].copy_from_slice(&previous[..]);
        trace.bytes[NEXT..COLUMNS].copy_from_slice(salt);
        for (slot, column) in trace.bytes[COLUMNS..AUX / 8]
            .chunks_exact_mut(288)
            .zip(columns)
        {
            slot.copy_from_slice(&column[..]);
        }
        let mut next = AUX;
        let result = self.compute(&mut trace, |t, bit| {
            t.bytes[next / 8] |= u8::from(bit) << (next % 8);
            next += 1;
            bit
        });
        if next != AUX + BINDINGS
            || trace.constraints != 14 + product::CONSTRAINTS
            || result.residue.len() != 50
            || result.hashes.len() != 19
        {
            return Err(Error::Layout);
        }
        if trace.invalid {
            return Err(Error::Opening);
        }
        let mut carry = Zeroizing::new([0; 40]);
        carry[..32].copy_from_slice(salt);
        for (i, &v) in result.residue.iter().enumerate() {
            carry[32 + i / 8] |= u8::from(v) << (i % 8);
        }
        let images = std::array::from_fn(|i| circuit::pack(&result.hashes[i]));
        Ok((trace.bytes, images, carry))
    }
}

impl Relation<Gf256> for Link {
    type PublicInput = Images;
    fn witness_bits(&self) -> usize {
        (AUX + BINDINGS).next_multiple_of(8)
    }
    fn constraints(&self) -> usize {
        self.witness_bits() - AUX + product::CONSTRAINTS + 14 + 19 * 384
    }
    fn emit<C: ConstraintSystem<Field = Gf256>>(&self, public: &Images, cs: &mut C) {
        let mut next = AUX;
        let result = self.compute(cs, |cs, value| {
            let v = cs.witness(next);
            next += 1;
            cs.constrain(cs.add(v, value));
            v
        });
        debug_assert_eq!(next, AUX + BINDINGS);
        for i in next..self.witness_bits() {
            cs.constrain(cs.witness(i));
        }
        for (hash, expected) in result.hashes.iter().zip(public) {
            for (i, &bit) in hash.iter().enumerate() {
                cs.constrain(cs.add_bit(bit, expected[i / 8] >> (i % 8) & 1 != 0));
            }
        }
    }
}
