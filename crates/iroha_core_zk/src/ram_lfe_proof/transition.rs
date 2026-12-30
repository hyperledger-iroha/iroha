//! Fixed-length commitment chains for registration, encryption and opening.
//! Each link opens a record block, a shared blinded message and the prior
//! residues. All new residues and the next salt stay private.

use super::{Error, backend, batch::ROUNDS, circuit, execution::machine::add};
use iroha_zkp_vole::{
    field::Gf256,
    quicksilver::{ConstraintSystem, Relation},
};
use rand::{rand_core::TryRng as _, rngs::SysRng};
use sha3::{Digest as _, Sha3_384};
use zeroize::{Zeroize, Zeroizing};

pub(super) const EQUATIONS: usize = 6 * ROUNDS;
pub(super) const CARRY_BYTES: usize = 32 + 8 * EQUATIONS;
const BLOCK: usize = backend::PAD_BYTES;

pub(super) trait Equation: Sized {
    type Bounds: Copy;
    const ROWS: usize;
    const RESIDUE_BITS: usize;
    const CARRY: usize = 32 + 8 * Self::ROWS;
    const BLOCK_DOMAIN: &'static [u8];
    const MESSAGE_DOMAIN: &'static [u8];
    const CARRY_DOMAIN: &'static [u8];
    const BLOCK_BYTES: usize;
    const MESSAGE_BYTES: usize;
    const RECORD_BINDINGS: usize;
    const RECORD_CHECKS: usize;
    const BLOCKS: usize;

    // Return the private wires shared by all rows in this block.
    fn check_records<C: ConstraintSystem<Field = Gf256>>(
        cs: &mut C,
        bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
        index: usize,
        bounds: Self::Bounds,
        terms: &[C::Value],
        message: &[C::Value],
    ) -> Zeroizing<Vec<C::Value>>;

    fn accumulate<C: ConstraintSystem<Field = Gf256>>(
        &self,
        cs: &mut C,
        bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
        prior: &[C::Value],
        terms: &[C::Value],
        extra: &[C::Value],
    ) -> Zeroizing<Vec<C::Value>>;
}

pub(super) struct Block<'a, W: Equation> {
    pub(super) index: usize,
    pub(super) weights: &'a [W],
    pub(super) bounds: W::Bounds,
}

pub(super) fn commitment<W: Equation>(index: usize, bytes: &[u8]) -> [u8; 48] {
    Sha3_384::new()
        .chain_update(W::BLOCK_DOMAIN)
        .chain_update((index as u64).to_le_bytes())
        .chain_update(bytes)
        .finalize()
        .into()
}

pub(super) fn endpoint<W: Equation>() -> [u8; 48] {
    Sha3_384::new()
        .chain_update(W::CARRY_DOMAIN)
        .chain_update(vec![0; W::CARRY])
        .finalize()
        .into()
}

pub(super) fn random_bytes() -> Result<Zeroizing<[u8; 32]>, Error> {
    let mut bytes = Zeroizing::new([0; 32]);
    SysRng
        .try_fill_bytes(&mut bytes[..])
        .map_err(|_| Error::Construction)?;
    if *bytes == [0; 32] {
        return Err(Error::Construction);
    }
    Ok(bytes)
}

pub(super) struct Private<'a> {
    pub(super) block: &'a [u8],
    pub(super) blinding: &'a [u8; 32],
    pub(super) message: &'a [u8],
    pub(super) previous: &'a [u8],
    pub(super) next_salt: &'a [u8; 32],
}

#[derive(Clone, Copy)]
pub(super) struct Images {
    pub(super) block: [u8; 48],
    pub(super) message: [u8; 48],
    pub(super) previous: [u8; 48],
    pub(super) next: [u8; 48],
}

pub(super) struct Trace {
    pub(super) bytes: Zeroizing<Vec<u8>>,
    pub(super) images: Images,
    pub(super) carry: Zeroizing<Vec<u8>>,
}

// Flipping the sign bit maps signed two's complement to unsigned order.
// Check both inclusive endpoints using the carries from two additions.
pub(super) fn bounded<C: ConstraintSystem>(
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

impl Images {
    pub(super) fn statement(&self, digest: [u8; 48], index: usize) -> Vec<u8> {
        let mut address = [0; 48];
        address[..8].copy_from_slice(&(index as u64).to_le_bytes());
        [
            digest,
            address,
            self.block,
            self.message,
            self.previous,
            self.next,
        ]
        .concat()
    }
}
struct Outputs<V: Zeroize> {
    hashes: [Zeroizing<Vec<V>>; 4],
    next: Zeroizing<Vec<V>>,
}

const fn permutations(bytes: usize) -> usize {
    bytes / circuit::RATE + 1
}
impl<W: Equation> Block<'_, W> {
    const BLIND: usize = BLOCK + W::BLOCK_BYTES;
    const PACKED: usize = Self::BLIND + 32;
    const PREVIOUS: usize = Self::PACKED + W::MESSAGE_BYTES;
    const NEXT_SALT: usize = Self::PREVIOUS + W::CARRY;
    const AUX: usize = (Self::NEXT_SALT + 32) * 8;
    const HASHES: usize = permutations(W::BLOCK_DOMAIN.len() + 8 + W::BLOCK_BYTES)
        + permutations(W::MESSAGE_DOMAIN.len() + 32 + W::MESSAGE_BYTES)
        + 2 * permutations(W::CARRY_DOMAIN.len() + W::CARRY);
    const BINDINGS: usize = 256 + W::RECORD_BINDINGS + Self::HASHES * 12 * 1600;
    pub(super) const WITNESS_BITS: usize = (Self::AUX + Self::BINDINGS).next_multiple_of(8);
    pub(super) const EMITTED: usize = Self::WITNESS_BITS - Self::AUX
        + 1
        + W::RECORD_CHECKS
        + (64 - W::RESIDUE_BITS) * W::ROWS
        + 4 * 384;
    pub(super) fn trace(&self, private: &Private<'_>) -> Result<Trace, Error> {
        if private.block.len() != W::BLOCK_BYTES
            || private.message.len() != W::MESSAGE_BYTES
            || self.index >= W::BLOCKS
            || self.weights.len() != W::ROWS
            || private.previous.len() != W::CARRY
        {
            return Err(Error::Layout);
        }
        let mut trace = circuit::Trace::empty(Self::WITNESS_BITS / 8);
        let b = &mut trace.bytes;
        b[BLOCK..Self::BLIND].copy_from_slice(private.block);
        b[Self::BLIND..Self::PACKED].copy_from_slice(private.blinding);
        b[Self::PACKED..Self::PREVIOUS].copy_from_slice(private.message);
        b[Self::PREVIOUS..Self::NEXT_SALT].copy_from_slice(private.previous);
        b[Self::NEXT_SALT..Self::AUX / 8].copy_from_slice(private.next_salt);
        let mut cursor = Self::AUX;
        let out = self.compute(&mut trace, |t, bit| {
            t.bytes[cursor / 8] |= u8::from(bit) << (cursor % 8);
            cursor += 1;
            bit
        });
        if cursor != Self::AUX + Self::BINDINGS
            || trace.constraints + Self::BINDINGS + 4 * 384 + Self::WITNESS_BITS - cursor
                != Self::EMITTED
        {
            return Err(Error::Layout);
        }
        if trace.invalid {
            return Err(Error::Opening);
        }
        let mut carry = Zeroizing::new(vec![0; W::CARRY]);
        for (i, &bit) in out.next.iter().enumerate() {
            carry[i / 8] |= u8::from(bit) << (i % 8);
        }
        let [block, message, previous, next] =
            out.hashes.each_ref().map(|bits| circuit::pack(bits));
        Ok(Trace {
            bytes: trace.bytes,
            images: Images {
                block,
                message,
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
        let block = bits(BLOCK, Self::BLIND);
        let packed = bits(Self::BLIND, Self::PREVIOUS);
        let previous = bits(Self::PREVIOUS, Self::NEXT_SALT);
        let mut next = Zeroizing::new(Vec::with_capacity(W::CARRY * 8));
        next.extend_from_slice(&bits(Self::NEXT_SALT, Self::AUX / 8));
        let mut zero = cs.bit(true);
        for &v in &block[..256] {
            zero = bind(cs, cs.mul(zero, cs.add_bit(v, true)));
        }
        cs.constrain(zero);
        zero.zeroize();
        let terms = &block[256..];
        let extra = W::check_records(cs, &mut bind, self.index, self.bounds, terms, &packed);
        // The initial image fixes zero. Every successor is reduced by the
        // circuit and zero-extended, so its opening also fixes the next input.
        for (weights, prior) in self.weights.iter().zip(previous[256..].chunks_exact(64)) {
            for &unused in &prior[W::RESIDUE_BITS..] {
                cs.constrain(unused)
            }
            next.extend_from_slice(&weights.accumulate(
                cs,
                &mut bind,
                &prior[..W::RESIDUE_BITS],
                terms,
                &extra,
            ));
            next.extend(std::iter::repeat_n(cs.bit(false), 64 - W::RESIDUE_BITS));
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
            hash(W::BLOCK_DOMAIN, Some(self.index), &block),
            hash(W::MESSAGE_DOMAIN, None, &packed),
            hash(W::CARRY_DOMAIN, None, &previous),
            hash(W::CARRY_DOMAIN, None, &next),
        ];
        Outputs { hashes, next }
    }
}

impl<W: Equation> Relation<Gf256> for Block<'_, W> {
    type PublicInput = Images;
    fn witness_bits(&self) -> usize {
        Self::WITNESS_BITS
    }
    fn constraints(&self) -> usize {
        Self::EMITTED
    }
    fn emit<C: ConstraintSystem<Field = Gf256>>(&self, public: &Images, cs: &mut C) {
        let mut cursor = Self::AUX;
        let out = self.compute(cs, |cs, value| {
            let bit = cs.witness(cursor);
            cursor += 1;
            cs.constrain(cs.add(bit, value));
            bit
        });
        debug_assert_eq!(cursor, Self::AUX + Self::BINDINGS);
        for i in cursor..Self::WITNESS_BITS {
            cs.constrain(cs.witness(i))
        }
        for (hash, expected) in out.hashes.iter().zip([
            &public.block,
            &public.message,
            &public.previous,
            &public.next,
        ]) {
            for (i, &bit) in hash.iter().enumerate() {
                cs.constrain(cs.add_bit(bit, (expected[i / 8] >> (i % 8)) & 1 != 0));
            }
        }
    }
}
