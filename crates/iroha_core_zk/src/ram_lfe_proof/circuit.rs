//! A single derivation circuit for trace construction and both QuickSilver evaluators.
//! Two Keccak rounds give degree four. The next pair gets its entire 1,600-bit
//! input from constrained witness coordinates.

use iroha_crypto::{RAM_LFE_V1_MAX_OUTPUTS, RamLfeAffineFrameV1, RamLfeBgvAffineOpeningWitnessV1};
use iroha_parliament_ballot_proof::keccak_relation::{Scratch, bit_of, group};
use iroha_zkp_vole::{
    field::{BinaryField, Gf256},
    quicksilver::{ConstraintSystem, Relation},
};
use std::sync::OnceLock;
use zeroize::{Zeroize, Zeroizing};

use super::{Error, KEY_DOMAIN, backend, execution::frames::Layout, packing::transform};

const PACKED_DOMAIN: &[u8] = RamLfeBgvAffineOpeningWitnessV1::PACKED_DOMAIN;

pub(super) const IDENTIFIER_DOMAIN: &[u8] = b"iroha.ram_lfe.v1.identifier";
pub(super) const RATE: usize = 104;
const STATE: usize = 1600;
const DIGEST: usize = 48;
const KEY: usize = backend::PAD_BYTES * 8;
const BLINDING: usize = KEY + DIGEST * 8;
const OUTPUT: usize = BLINDING + 32 * 8;
const AUX: usize = OUTPUT + RAM_LFE_V1_MAX_OUTPUTS * 16;
const NONZERO_BITS: usize = OUTPUT - KEY;
const PERMUTATION_BITS: usize = 12 * STATE;

pub(super) struct Public {
    pub(super) function: [u8; DIGEST],
    pub(super) key_image: [u8; DIGEST],
    pub(super) output: [u8; DIGEST],
    pub(super) identifier: [u8; DIGEST],
    pub(super) packed: [u8; DIGEST],
}

/// The ordered opening uses the canonical 64-slot Norito layout.
pub(super) struct Circuit {
    output: Layout,
}

impl Circuit {
    pub(super) fn get() -> Result<&'static Self, Error> {
        static CIRCUIT: OnceLock<Option<Circuit>> = OnceLock::new();
        CIRCUIT
            .get_or_init(|| Self::build().ok())
            .as_ref()
            .ok_or(Error::Layout)
    }

    fn build() -> Result<Self, Error> {
        Ok(Self {
            output: Layout::new(RamLfeAffineFrameV1::OrderedOutput, &[32, 128])?,
        })
    }

    fn transitions(&self) -> usize {
        let blocks = |length: usize| length / RATE + 1;
        let count = blocks(KEY_DOMAIN.len() + DIGEST)
            + blocks(self.output.frame_bits() / 8)
            + blocks(PACKED_DOMAIN.len() + 32 + 128 * 2)
            + blocks(RATE + IDENTIFIER_DOMAIN.len() + DIGEST + RAM_LFE_V1_MAX_OUTPUTS * 2)
            + blocks(RATE + DIGEST);
        count * PERMUTATION_BITS + transform::BINDINGS
    }

    pub(super) fn trace(
        &self,
        function: &[u8; DIGEST],
        key: &[u8; DIGEST],
        blinding: &[u8; 32],
        slots: &[u16],
    ) -> Result<(Zeroizing<Vec<u8>>, Public), Error> {
        if slots.len() != RAM_LFE_V1_MAX_OUTPUTS {
            return Err(Error::Opening);
        }
        let mut trace = Trace::empty(self.witness_bits() / 8);
        trace.bytes[KEY / 8..BLINDING / 8].copy_from_slice(key);
        trace.bytes[BLINDING / 8..OUTPUT / 8].copy_from_slice(blinding);
        for (chunk, value) in trace.bytes[OUTPUT / 8..AUX / 8]
            .chunks_exact_mut(2)
            .zip(slots)
        {
            chunk.copy_from_slice(&value.to_le_bytes());
        }
        let [image, commitment, identifier, packed] =
            self.compute(function, &mut trace, |t, i, v| {
                t.bytes[i / 8] |= u8::from(v) << (i % 8);
                v
            });
        if trace.invalid {
            return Err(Error::Opening);
        }
        Ok((
            trace.bytes,
            Public {
                function: *function,
                key_image: pack(&image),
                output: pack(&commitment),
                identifier: pack(&identifier),
                packed: pack(&packed),
            },
        ))
    }

    fn compute<C: ConstraintSystem<Field = Gf256>>(
        &self,
        function: &[u8; DIGEST],
        cs: &mut C,
        mut bind: impl FnMut(&mut C, usize, C::Value) -> C::Value,
    ) -> [Zeroizing<Vec<C::Value>>; 4] {
        let mut next = AUX;
        let mut checkpoint = |system: &mut C, value| {
            let index = next;
            next += 1;
            bind(system, index, value)
        };
        // Each little-endian u16 lies in 0..=256. When bit 8 is set every
        // lower bit must be zero. Higher bits are always zero.
        for start in (OUTPUT..AUX).step_by(16) {
            for i in 9..16 {
                cs.constrain(cs.witness(start + i));
            }
            for i in 0..8 {
                cs.constrain(cs.mul(cs.witness(start + 8), cs.witness(start + i)));
            }
        }
        for range in [KEY..BLINDING, BLINDING..OUTPUT] {
            let mut all_zero = cs.bit(true);
            for i in range {
                let value = cs.mul(all_zero, cs.add_bit(cs.witness(i), true));
                all_zero = checkpoint(cs, value);
            }
            cs.constrain(all_zero);
            all_zero.zeroize();
        }
        // Interpolate from exactly the slot wires consumed by the output
        // commitment and HMAC. Neither the coefficients nor any upper slot
        // can be supplied independently by the prover.
        let slots = Zeroizing::new((OUTPUT..AUX).map(|i| cs.witness(i)).collect::<Vec<_>>());
        let coefficients = transform::encode(cs, &mut checkpoint, &slots);
        let mut packed = constants(cs, PACKED_DOMAIN);
        packed.extend((BLINDING..OUTPUT).map(|i| cs.witness(i)));
        packed.extend_from_slice(&coefficients);
        let blind = Zeroizing::new(
            (BLINDING..OUTPUT)
                .map(|i| cs.witness(i))
                .collect::<Vec<_>>(),
        );
        let mut image = constants(cs, KEY_DOMAIN);
        image.extend((KEY..BLINDING).map(|i| cs.witness(i)));
        let image = sha3_384(cs, image, &mut checkpoint);
        let output = self.output.digest(cs, &mut checkpoint, &[&blind, &slots]);
        // HMAC-SHA3-384. Both pads use exactly the key committed by image.
        let pad = |cs: &C, byte| {
            let mut bits = constants(cs, &[byte; RATE]);
            for (value, i) in bits.iter_mut().zip(KEY..BLINDING) {
                *value = cs.add(*value, cs.witness(i));
            }
            bits
        };
        let mut inner = pad(cs, 0x36);
        inner.extend_from_slice(&constants(cs, IDENTIFIER_DOMAIN));
        inner.extend_from_slice(&constants(cs, function));
        inner.extend((OUTPUT..AUX).map(|i| cs.witness(i)));
        let intermediate = sha3_384(cs, inner, &mut checkpoint);
        let mut outer = pad(cs, 0x5c);
        outer.extend_from_slice(&intermediate);
        let identifier = sha3_384(cs, outer, &mut checkpoint);
        let packed = sha3_384(cs, packed, &mut checkpoint);
        debug_assert_eq!(next, self.witness_bits());
        [image, output, identifier, packed]
    }
}

impl Relation<Gf256> for Circuit {
    type PublicInput = Public;
    fn witness_bits(&self) -> usize {
        AUX + NONZERO_BITS + self.transitions()
    }
    fn constraints(&self) -> usize {
        15 * RAM_LFE_V1_MAX_OUTPUTS + NONZERO_BITS + 2 + self.transitions() + 4 * DIGEST * 8
    }
    fn emit<C: ConstraintSystem<Field = Gf256>>(&self, public: &Public, cs: &mut C) {
        let digests = self.compute(&public.function, cs, |cs, index, result| {
            let wire = cs.witness(index);
            cs.constrain(cs.add(result, wire));
            wire
        });
        for (values, expected) in digests.iter().zip([
            &public.key_image,
            &public.output,
            &public.identifier,
            &public.packed,
        ]) {
            for (i, &value) in values.iter().enumerate() {
                cs.constrain(cs.add_bit(value, bit_of(expected, i)));
            }
        }
    }
}

/// FIPS 202 SHA3-384 on a byte-aligned private message, least significant
/// bit first in each byte. Each call starts with an independent zero state.
pub(super) fn sha3_384<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    mut message: Zeroizing<Vec<C::Value>>,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
) -> Zeroizing<Vec<C::Value>> {
    let length = message.len();
    let padded = (length / (8 * RATE) + 1) * (8 * RATE);
    message.resize(padded, cs.bit(false));
    message[length + 1] = cs.bit(true);
    message[length + 2] = cs.bit(true);
    message[padded - 1] = cs.bit(true);
    let mut scratch = Scratch::new(cs.bit(false));
    for block in message.chunks_exact(RATE * 8) {
        absorb_block(cs, &mut scratch, block, bind);
    }
    Zeroizing::new(scratch.state()[..DIGEST * 8].to_vec())
}

/// Absorb exactly one padded SHA3-384 block and constrain every pair of rounds.
pub(super) fn absorb_block<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    scratch: &mut Scratch<C::Value>,
    block: &[C::Value],
    checkpoint: &mut impl FnMut(&mut C, C::Value) -> C::Value,
) {
    debug_assert_eq!(block.len(), RATE * 8);
    for (state, &input) in scratch.state_mut().iter_mut().zip(block) {
        *state = cs.add(*state, input);
    }
    for pair in 1..=12 {
        group(cs, scratch, pair, STATE);
        for value in scratch.state_mut() {
            *value = checkpoint(cs, *value);
        }
    }
}

pub(super) fn constants<C: ConstraintSystem>(cs: &C, bytes: &[u8]) -> Zeroizing<Vec<C::Value>> {
    // Reserve the padded sponge blocks before populating any secret wires.
    let mut bits = Zeroizing::new(Vec::with_capacity(8 * (bytes.len() + 3 * RATE)));
    bits.extend((0..bytes.len() * 8).map(|i| cs.bit(bit_of(bytes, i))));
    bits
}

pub(super) fn pack(bits: &[bool]) -> [u8; DIGEST] {
    let mut out = [0u8; DIGEST];
    for (i, &v) in bits.iter().enumerate() {
        out[i / 8] |= u8::from(v) << (i % 8);
    }
    out
}

/// Evaluate the same Boolean operations as the relation. This circuit only
/// uses field constants zero and one.
pub(super) struct Trace {
    pub(super) bytes: Zeroizing<Vec<u8>>,
    pub(super) invalid: bool,
    pub(super) constraints: usize,
}

impl Trace {
    pub(super) fn empty(bytes: usize) -> Self {
        Self {
            bytes: Zeroizing::new(vec![0; bytes]),
            invalid: false,
            constraints: 0,
        }
    }
}

impl ConstraintSystem for Trace {
    type Field = Gf256;
    type Value = bool;

    fn witness(&self, index: usize) -> bool {
        bit_of(&self.bytes, index)
    }
    fn constant(&self, value: Gf256) -> bool {
        value == Gf256::ONE
    }
    fn add(&self, a: bool, b: bool) -> bool {
        a ^ b
    }
    fn mul(&self, a: bool, b: bool) -> bool {
        a & b
    }
    fn scale(&self, a: bool, scalar: Gf256) -> bool {
        a & self.constant(scalar)
    }
    fn constrain(&mut self, value: bool) {
        self.invalid |= value;
        self.constraints += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{RamLfeOrderedOutputV1, RamLfeOutputBlindingV1, RamLfeOutputCommitmentV1};
    use iroha_zkp_vole::quicksilver::is_satisfied;

    #[test]
    fn constrained_digests_match_native_norito_and_hmac() {
        let relation = Circuit::get().unwrap();
        let slots: [u16; 64] = std::array::from_fn(|i| (256 + 257 * 5 - i as u16 * 17) % 257);
        let function = std::array::from_fn(|i| i as u8);
        let key = [0x23; DIGEST];
        let blinding = [0x51; 32];
        let (mut witness, public) = relation.trace(&function, &key, &blinding, &slots).unwrap();
        let expected = RamLfeOutputCommitmentV1::commit(
            &RamLfeOrderedOutputV1::from_scalars(&slots).unwrap(),
            &RamLfeOutputBlindingV1::from_bytes(blinding).unwrap(),
        )
        .unwrap();
        assert_eq!(expected.as_bytes(), &public.output);
        assert_eq!(
            super::super::IdentifierKey(Zeroizing::new(key)).image(),
            public.key_image
        );
        // Independent vector from Python's hmac.digest(key, message, "sha3_384").
        assert_eq!(
            hex::encode(public.identifier),
            "a504173a2d9b489b6667a6a577c0d1f88e7ea119825f04b6832abe05409b54716d92de4ce8c834a0303f5860b0a35f2b"
        );
        assert!(is_satisfied(relation, &public, &witness).unwrap());
        for index in [
            KEY,
            BLINDING,
            OUTPUT,
            AUX - 1,
            AUX,
            AUX + NONZERO_BITS,
            relation.witness_bits() - 1,
        ] {
            witness[index / 8] ^= 1 << (index % 8);
            assert!(!is_satisfied(relation, &public, &witness).unwrap());
            witness[index / 8] ^= 1 << (index % 8);
        }
        let (_, rebound) = relation.trace(&function, &key, &[8; 32], &slots).unwrap();
        assert_eq!(rebound.identifier, public.identifier);
        assert_ne!(rebound.output, public.output);
        assert_ne!(rebound.packed, public.packed);
    }

    #[test]
    fn rejects_invalid_private_inputs_and_frame_layout() {
        let relation = Circuit::get().unwrap();
        let mut slots = [0; 64];
        let trace = |key, blind, slots: &[u16]| {
            relation.trace(&[1; DIGEST], &[key; DIGEST], &[blind; 32], slots)
        };
        assert!(trace(1, 1, &slots[..63]).is_err());
        assert!(trace(0, 1, &slots).is_err());
        assert!(trace(1, 0, &slots).is_err());
        for bad in [257, 512, u16::MAX] {
            slots[63] = bad;
            assert!(trace(1, 1, &slots).is_err());
        }
        assert!(Layout::new(RamLfeAffineFrameV1::OrderedOutput, &[32, 126]).is_err());
    }
}
