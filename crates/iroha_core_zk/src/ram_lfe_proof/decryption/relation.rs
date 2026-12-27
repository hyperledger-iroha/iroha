//! One coefficient of the public-key or ciphertext equation at one prime.
//! All rows commit to the same ternary secret. Rows of a coefficient also
//! bind its signed error and centered phase, independently of the RNS limb.

use iroha_crypto::RamLfeBgvAffineOpeningWitnessV1;
use iroha_zkp_vole::{
    field::Gf256,
    quicksilver::{ConstraintSystem, Relation},
};
use zeroize::{Zeroize, Zeroizing};

use super::{
    super::{
        Error, backend, circuit,
        execution::machine::{add, residue_sum},
    },
    arithmetic,
};

const SECRET_DOMAIN: &[u8] = b"iroha.ram_lfe.v1.decryption.ternary";
const COEFFICIENT_DOMAIN: &[u8] = b"iroha.ram_lfe.v1.decryption.coefficient";
const PACKED_DOMAIN: &[u8] = RamLfeBgvAffineOpeningWitnessV1::PACKED_DOMAIN;
const PHASE_BITS: usize = 320;

// The first 32 bytes are the backend's private labels. Salt is independent of
// the opening blinding, which can later be disclosed to the beneficiary.
const SALT: usize = backend::PAD_BYTES;
const BLIND: usize = SALT + 32;
const PACKED: usize = BLIND + 32;
const SIGNS: usize = PACKED + 256;
const ERROR: usize = SIGNS + 1;
const PHASE: usize = ERROR + 2;
const SECRET: usize = PHASE + PHASE_BITS / 8;
const FIXED_BINDINGS: usize = 256 + 2 * (16 + PHASE_BITS) + 24 + 28 * PHASE_BITS;
const FIXED_CONSTRAINTS: usize = 1 + 4 + 6 + 16 + 3 * 384;

pub(super) struct Private<'a> {
    pub(super) salt: &'a [u8; 32],
    pub(super) blinding: &'a [u8; 32],
    pub(super) packed: &'a [u8; 256],
    pub(super) secret: &'a [i64],
    pub(super) error: i64,
    pub(super) negative: u8,
    pub(super) magnitude: &'a [u64],
}

#[derive(Clone, Copy)]
pub(super) struct Images {
    pub(super) secret: [u8; 48],
    pub(super) coefficient: [u8; 48],
    pub(super) packed: [u8; 48],
}

pub(super) struct Row<'a> {
    pub(super) n: usize,
    pub(super) index: usize,
    pub(super) key: bool,
    pub(super) prime: u64,
    pub(super) mask: &'a [u64],
    pub(super) constant: u64,
    pub(super) error_bound: u16,
    pub(super) phase_bound: &'a [u64],
}

// Carry out of bound + !x + 1 is the unsigned comparison x <= bound.
// Both representations of signed zero cannot be used as distinct witnesses.
fn bounded<C: ConstraintSystem>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    bits: &[C::Value],
    negative: C::Value,
    bound: &[u64],
) {
    let mut carry = cs.bit(true);
    let mut zero = cs.bit(true);
    for (i, &x) in bits.iter().enumerate() {
        let b = cs.bit((bound.get(i / 64).copied().unwrap_or(0) >> (i % 64)) & 1 != 0);
        let inv = cs.add_bit(x, true);
        zero = bind(cs, cs.mul(zero, inv));
        carry = bind(cs, cs.mul_add(cs.add(inv, carry), cs.add(b, carry), carry));
    }
    cs.constrain(cs.add_bit(carry, true));
    cs.constrain(cs.mul(negative, zero));
    zero.zeroize();
    carry.zeroize();
}

// Signed reduction using only public powers of two and the common F257 adder.
fn decoded<C: ConstraintSystem>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    magnitude: &[C::Value],
    negative: C::Value,
) -> Zeroizing<Vec<C::Value>> {
    let mut weight = 1u16;
    let mut sum = Zeroizing::new(vec![cs.bit(false); 9]);
    let mut term = Zeroizing::new(vec![cs.bit(false); 9]);
    for &bit in magnitude {
        for (i, dst) in term.iter_mut().enumerate() {
            let plus = weight & (1 << i) != 0;
            let minus = (257 - weight) & (1 << i) != 0;
            let selected = cs.mul_add(negative, cs.bit(plus != minus), cs.bit(plus));
            *dst = cs.mul(bit, selected);
        }
        sum = residue_sum(cs, bind, &sum, &term);
        weight = weight * 2 % 257;
    }
    sum
}

impl Row<'_> {
    fn start(&self) -> usize {
        SECRET * 8 + self.n * 2
    }

    fn bindings(&self) -> usize {
        let blocks = |len: usize| len / circuit::RATE + 1;
        let permutations = blocks(SECRET_DOMAIN.len() + 32 + self.n / 4)
            + blocks(COEFFICIENT_DOMAIN.len() + 32 + 8 + SECRET - SIGNS)
            + blocks(PACKED_DOMAIN.len() + 32 + 256);
        FIXED_BINDINGS + permutations * 12 * 1600 + arithmetic::bindings(self.n, PHASE_BITS)
    }

    pub(super) fn trace(
        &self,
        private: &Private<'_>,
    ) -> Result<(Zeroizing<Vec<u8>>, Images), Error> {
        if private.secret.len() != self.n || private.magnitude.len() > 6 || private.negative > 1 {
            return Err(Error::Layout);
        }
        let mut trace = circuit::Trace::empty(self.witness_bits() / 8);
        let b = &mut trace.bytes;
        b[SALT..BLIND].copy_from_slice(private.salt);
        b[BLIND..PACKED].copy_from_slice(private.blinding);
        b[PACKED..SIGNS].copy_from_slice(private.packed);
        b[SIGNS] = u8::from(private.error < 0) | private.negative << 1;
        b[ERROR..PHASE].copy_from_slice(
            &u16::try_from(private.error.unsigned_abs())
                .map_err(|_| Error::Opening)?
                .to_le_bytes(),
        );
        if private.magnitude.get(5).copied().unwrap_or(0) != 0 {
            return Err(Error::Opening);
        }
        for (dst, word) in b[PHASE..SECRET].chunks_exact_mut(8).zip(private.magnitude) {
            dst.copy_from_slice(&word.to_le_bytes());
        }
        let mut bad = 0u8;
        for (i, &value) in private.secret.iter().enumerate() {
            bad |= u8::from(value.unsigned_abs() > 1);
            let bits = u8::from(value == 1) | u8::from(value == -1) << 1;
            b[SECRET + i / 4] |= bits << (2 * (i % 4));
        }
        if bad != 0 {
            return Err(Error::Opening);
        }
        let mut next = self.start();
        let hashes = self.compute(&mut trace, |t, bit| {
            t.bytes[next / 8] |= u8::from(bit) << (next % 8);
            next += 1;
            bit
        });
        if next != self.start() + self.bindings()
            || trace.constraints + self.bindings() + 3 * 384 + self.witness_bits() - next
                != self.constraints()
        {
            return Err(Error::Layout);
        }
        if trace.invalid {
            return Err(Error::Opening);
        }
        Ok((
            trace.bytes,
            Images {
                secret: circuit::pack(&hashes[0]),
                coefficient: circuit::pack(&hashes[1]),
                packed: circuit::pack(&hashes[2]),
            },
        ))
    }

    fn compute<C: ConstraintSystem<Field = Gf256>>(
        &self,
        cs: &mut C,
        mut bind: impl FnMut(&mut C, C::Value) -> C::Value,
    ) -> [Zeroizing<Vec<C::Value>>; 3] {
        let bits = |cs: &C, a: usize, b: usize| {
            Zeroizing::new((8 * a..8 * b).map(|i| cs.witness(i)).collect::<Vec<_>>())
        };
        let salt = bits(cs, SALT, BLIND);
        let mut zero = cs.bit(true);
        for &v in salt.iter() {
            zero = bind(cs, cs.mul(zero, cs.add_bit(v, true)));
        }
        cs.constrain(zero);
        zero.zeroize();
        let secret = bits(cs, SECRET, SECRET + self.n / 4);
        for pair in secret.chunks_exact(2) {
            cs.constrain(cs.mul(pair[0], pair[1]));
        }
        let mut key = circuit::constants(cs, SECRET_DOMAIN);
        key.reserve_exact(8 * (32 + self.n / 4 + circuit::RATE));
        key.extend_from_slice(&salt);
        key.extend_from_slice(&secret);
        let key_hash = circuit::sha3_384(cs, key, &mut bind);

        let mut coefficient = circuit::constants(cs, COEFFICIENT_DOMAIN);
        coefficient.reserve_exact(8 * (32 + 8 + SECRET - SIGNS + circuit::RATE));
        coefficient.extend_from_slice(&salt);
        coefficient.extend_from_slice(&circuit::constants(cs, &(self.index as u64).to_le_bytes()));
        coefficient.extend_from_slice(&bits(cs, SIGNS, SECRET));
        let coefficient_hash = circuit::sha3_384(cs, coefficient, &mut bind);

        let mut packed = circuit::constants(cs, PACKED_DOMAIN);
        packed.reserve_exact(8 * (32 + 256 + circuit::RATE));
        packed.extend_from_slice(&bits(cs, BLIND, SIGNS));
        let packed_hash = circuit::sha3_384(cs, packed, &mut bind);
        for i in 2..8 {
            cs.constrain(cs.witness(8 * SIGNS + i));
        }
        let sign_e = cs.witness(8 * SIGNS);
        let sign_p = cs.witness(8 * SIGNS + 1);
        let error = bits(cs, ERROR, PHASE);
        let phase = bits(cs, PHASE, SECRET);
        bounded(
            cs,
            &mut bind,
            &error,
            sign_e,
            &[u64::from(self.error_bound)],
        );
        bounded(cs, &mut bind, &phase, sign_p, self.phase_bound);

        // Each packed scalar occupies one stride. The whole remaining ring is zero.
        let plain = decoded(cs, &mut bind, &phase, sign_p);
        let stride = self.n / 128;
        for i in 0..16 {
            let expected = if self.index.is_multiple_of(stride) {
                cs.witness(PACKED * 8 + 16 * (self.index / stride) + i)
            } else {
                cs.bit(false)
            };
            cs.constrain(cs.add(
                expected,
                plain.get(i).copied().unwrap_or_else(|| cs.bit(false)),
            ));
        }
        // The public-key equation has target 257*e. Its 16-bit magnitude
        // times 257 fits in 25 bits. The ciphertext equation targets the phase.
        let mut lo = Zeroizing::new(vec![cs.bit(false); 24]);
        let mut hi = lo.clone();
        lo[..16].copy_from_slice(&error);
        hi[8..].copy_from_slice(&error);
        let short = add(cs, &mut bind, &lo, &hi, false);
        let mut scaled = Zeroizing::new(vec![cs.bit(false); PHASE_BITS]);
        scaled[..short.len()].copy_from_slice(&short);
        let (sign, target) = if self.key {
            (sign_e, &scaled)
        } else {
            (sign_p, &phase)
        };
        arithmetic::check(
            cs,
            &mut bind,
            self.prime,
            self.constant,
            self.mask,
            self.index,
            &secret,
            sign,
            target,
        );
        [key_hash, coefficient_hash, packed_hash]
    }
}

impl Relation<Gf256> for Row<'_> {
    type PublicInput = Images;
    fn witness_bits(&self) -> usize {
        (self.start() + self.bindings()).next_multiple_of(8)
    }
    fn constraints(&self) -> usize {
        self.witness_bits() - self.start()
            + self.n
            + FIXED_CONSTRAINTS
            + arithmetic::constraints(self.n, PHASE_BITS)
    }
    fn emit<C: ConstraintSystem<Field = Gf256>>(&self, public: &Images, cs: &mut C) {
        let mut next = self.start();
        let hashes = self.compute(cs, |cs, value| {
            let bit = cs.witness(next);
            next += 1;
            cs.constrain(cs.add(bit, value));
            bit
        });
        debug_assert_eq!(next, self.start() + self.bindings());
        for i in next..self.witness_bits() {
            cs.constrain(cs.witness(i));
        }
        for (hash, expected) in
            hashes
                .iter()
                .zip([&public.secret, &public.coefficient, &public.packed])
        {
            for (i, &bit) in hash.iter().enumerate() {
                cs.constrain(cs.add_bit(bit, (expected[i / 8] >> (i % 8)) & 1 != 0));
            }
        }
    }
}
