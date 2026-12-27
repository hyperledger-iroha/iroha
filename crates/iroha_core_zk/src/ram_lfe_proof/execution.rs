//! Private proof of a symbolic projection of the committed affine program.
//!
//! At a fixed request, the 64 output rows each have one offset and 64 input
//! coefficients. Column 0 evaluates the offset against the derived state.
//! Columns 1 through 64 evaluate basis directions with all offsets zeroed.
//! The same hidden tape, key, receipt and initialized memory bind each proof.
//! Neither prover nor verifier needs to know the client's plaintext.
//!
//! The encrypted relation checks products of the committed packed columns
//! with the public input broadcasts. Only a complete stream verifies.

use iroha_crypto::{
    HiddenRamFheProgram, RAM_LFE_V1_MAX_INSTRUCTIONS as ROWS, RAM_LFE_V1_NORMAL_LANE_COLUMN,
    RamLfeAffineFrameV1 as Frame, RamLfeClassV1, RamLfeInitialMemoryV1,
    RamLfeInitializedMemoryCommitmentV1, RamLfeOrderedOutputV1, RamLfePolicyV1, RamLfeProgramKeyV1,
    ram_lfe_reference_normalize_v1,
};
use iroha_data_model::ram_lfe::{RamLfeReceiptV1, RamLfeRequestV1};
use iroha_zkp_vole::{
    field::Gf256,
    quicksilver::{ConstraintSystem, Relation},
};
use rand::{rand_core::TryRng as _, rngs::SysRng};
use zeroize::{Zeroize, Zeroizing};

use super::{Error, backend, circuit, packing::transform, relation_id};
#[cfg(test)]
pub(super) use encrypted::check_real_execution;
pub use encrypted::{ExecutionMaterial, ExecutionPart};
use iroha_fhe::bgv::{BgvProfile, SlotEncoding};
use sha3::{Digest as _, Sha3_384};
mod encrypted;
mod link;
pub(super) const PRODUCT_PROOF_BYTES: usize = link::PROOF_BYTES;
mod product;

const COLUMN_DOMAIN: &[u8] = b"iroha.ram_lfe.v1.affine_packed_column";
type Column = Zeroizing<[u8; 288]>;

fn pack_column(
    profile: &BgvProfile,
    blind: &[u8; 32],
    values: &RamLfeOrderedOutputV1,
) -> Result<Column, Error> {
    let mut slots = Zeroizing::new([0; 128]);
    for (dst, &v) in slots.iter_mut().zip(values.scalars()) {
        *dst = u64::from(v);
    }
    let encoding =
        SlotEncoding::new(profile, profile.master_plaintext()).map_err(|_| Error::Layout)?;
    let plain = encoding
        .encode(profile, &slots[..])
        .map_err(|_| Error::Layout)?;
    let mut column = Zeroizing::new([0; 288]);
    column[..32].copy_from_slice(blind);
    for (dst, &v) in column[32..]
        .chunks_exact_mut(2)
        .zip(plain.coefficients().iter().step_by(encoding.stride()))
    {
        dst.copy_from_slice(&(v as u16).to_le_bytes());
    }
    Ok(column)
}

fn commitment(column: &Column) -> [u8; 48] {
    Sha3_384::new()
        .chain_update(COLUMN_DOMAIN)
        .chain_update(&column[..])
        .finalize()
        .into()
}

fn packed_hash<C: ConstraintSystem<Field = Gf256>>(
    cs: &mut C,
    bind: &mut impl FnMut(&mut C, C::Value) -> C::Value,
    blind: &[C::Value],
    values: &[C::Value],
) -> Zeroizing<Vec<C::Value>> {
    let mut message = circuit::constants(cs, COLUMN_DOMAIN);
    message.reserve_exact(8 * (288 + circuit::RATE));
    message.extend_from_slice(blind);
    message.extend_from_slice(values);
    circuit::sha3_384(cs, message, bind)
}
use frames::{Layout, Tape};

pub(super) mod frames;
mod initialize;
pub(super) mod machine;

const KEY: usize = backend::PAD_BYTES * 8;
const BLIND: usize = KEY + 256;
const TAPE: usize = BLIND + 256;
const AUX: usize = TAPE + machine::ROW * ROWS;
pub(super) const PROJECTION_WITNESS_BITS: usize = 3_226_448;
pub(super) const PROJECTION_EMITTED: usize = 3_237_204;
pub(super) const PROJECTION_PROOF_BYTES: usize = 13_321_406;

/// A hiding commitment and proof for one specific column of the affine map.
/// The verifier supplies the column index and receipt independently.
#[derive(Debug)]
pub struct ProjectionProof {
    /// Blinded SHA3-384 image of 128 packed coefficients in stride order.
    pub output: [u8; 48],
    /// Proof under the separate affine-execution transcript domain.
    pub proof: Vec<u8>,
}

/// Authoritative inputs for the evaluator's proof. This does not confer any
/// opening right or mark a replay nonce consumed.
#[derive(Debug, Clone, Copy)]
pub struct ExecutionContext<'a> {
    /// Registered function, key commitments, profile and relation.
    pub policy: &'a RamLfePolicyV1,
    /// Request submitted by the client.
    pub request: &'a RamLfeRequestV1,
    /// Claimed result, including the initialized memory and both ciphertexts.
    pub receipt: &'a RamLfeReceiptV1,
    /// Ledger time in milliseconds for the exclusive expiry check.
    pub now_ms: u64,
}

impl ExecutionContext<'_> {
    fn check(&self, column: u8) -> Result<Projection, Error> {
        if column > 64
            || self.policy.relation != relation_id()?
            || self.policy.function.class != RamLfeClassV1::Affine
        {
            return Err(Error::Policy);
        }
        self.receipt
            .verify_request(self.policy, self.request, self.now_ms)?;
        let function = self.policy.function.id()?;
        let ad = self.receipt.associated_data;
        let context = self.request.context.id()?;
        let relation = Projection {
            column,
            tape: Tape::get()?,
            initializer: Layout::new(Frame::Initializer(self.policy.function.function), &[32])?,
            state: Layout::new(Frame::State(function, ad), &[32])?,
            blinding: Layout::new(Frame::Blinding(function, ad, context), &[32])?,
            memory: Layout::new(Frame::Memory(function, ad), &[48, 64])?,
        };
        if relation.witness_bits() != PROJECTION_WITNESS_BITS
            || relation.constraints() != PROJECTION_EMITTED
        {
            return Err(Error::Layout);
        }
        Ok(relation)
    }

    fn public(&self, column: u8, output: [u8; 48]) -> Result<Public, Error> {
        let mut role = [0u8; 48];
        role[0] = column;
        Ok(Public {
            receipt: *self.receipt.commitment()?.as_hash(),
            function: *self.policy.function.function.as_bytes(),
            initializer: *self.policy.function.initializer.as_bytes(),
            memory: *self.receipt.initialized_memory.as_bytes(),
            output,
            role,
        })
    }

    /// Prove the offset (0) or a specific input coefficient (1 through 64).
    /// The program owner supplies the original private program key and tape.
    /// A fresh blinding hides the entire output column, including padding.
    ///
    /// # Errors
    /// Rejects invalid tapes, wrong commitments, invalid requests, local
    /// entropy failures and any disagreement with the native normalizer.
    fn prove_projection(
        &self,
        profile: &BgvProfile,
        column: u8,
        key: &[u8; 32],
        program: &HiddenRamFheProgram,
    ) -> Result<(ProjectionProof, Column), Error> {
        let relation = self.check(column)?;
        let owner = RamLfeProgramKeyV1::from_bytes(*key)?;
        self.policy.function.verify_opening(&owner, program)?;
        let function = self.policy.function.id()?;
        let ad = self.receipt.associated_data;
        let lanes = RamLfeInitialMemoryV1::derive(&owner, function, ad)?;
        let expected = RamLfeInitializedMemoryCommitmentV1::commit(
            &owner,
            function,
            ad,
            self.request.context.id()?,
            &lanes,
        )?;
        if self.receipt.initialized_memory != expected {
            return Err(Error::Opening);
        }
        let coefficients = project(program, column, &lanes)?;
        let mut bytes = Zeroizing::new([0; 32]);
        SysRng
            .try_fill_bytes(&mut bytes[..])
            .map_err(|_| Error::Construction)?;
        let packed = pack_column(profile, &bytes, &coefficients)?;
        let output = commitment(&packed);
        let public = self.public(column, output)?;
        let witness = relation.trace(&public, key, &bytes, program)?;
        let proof = backend::prove_execution(&relation, &public.statement(), &public, &witness)
            .map_err(|_| Error::Construction)?;
        if proof.len() != PROJECTION_PROOF_BYTES {
            return Err(Error::Layout);
        }
        Ok((ProjectionProof { output, proof }, packed))
    }

    /// Verify one projection under the authoritative context and column.
    /// This validates the tape, initializer, memory and affine transitions.
    ///
    /// # Errors
    /// Rejects a different receipt, policy, column, output or malformed proof.
    fn verify_projection(&self, column: u8, evidence: &ProjectionProof) -> Result<(), Error> {
        let relation = self.check(column)?;
        if evidence.proof.len() != PROJECTION_PROOF_BYTES {
            return Err(Error::Rejected);
        }
        let public = self.public(column, evidence.output)?;
        backend::verify_execution(&relation, &public.statement(), &public, &evidence.proof)
            .map_err(|_| Error::Rejected)
    }
}

fn project(
    program: &HiddenRamFheProgram,
    column: u8,
    initial: &RamLfeInitialMemoryV1,
) -> Result<RamLfeOrderedOutputV1, Error> {
    let normal = ram_lfe_reference_normalize_v1(RamLfeClassV1::Affine, program)?;
    let mut values = Zeroizing::new([0u16; 64]);
    for (row, value) in values.iter_mut().enumerate().take(normal.output_count()) {
        let form = normal.output_form(row).ok_or(Error::Layout)?;
        *value = if column == 0 {
            let offset = form[RAM_LFE_V1_NORMAL_LANE_COLUMN..]
                .iter()
                .zip(initial.lanes())
                .fold(u32::from(form[0]), |acc, (&weight, &lane)| {
                    acc + u32::from(weight) * u32::from(lane)
                });
            (offset % 257) as u16
        } else {
            form[usize::from(column)]
        };
    }
    Ok(RamLfeOrderedOutputV1::from_scalars(&values[..])?)
}

// The caller supplies a fresh zeroed trace, including the inactive suffix.
fn write_tape(t: &mut circuit::Trace, program: &HiddenRamFheProgram) {
    for (i, instruction) in program.instructions().enumerate() {
        let words = Zeroizing::new(instruction.tape_words());
        let mut bit = TAPE + i * machine::ROW;
        t.bytes[bit / 8] |= 1 << (bit % 8);
        bit += 1;
        for (&word, width) in words.iter().zip([4, 5, 9, 9]) {
            for j in 0..width {
                t.bytes[bit / 8] |= (((word >> j) & 1) as u8) << (bit % 8);
                bit += 1;
            }
        }
    }
}

struct Public {
    receipt: [u8; 48],
    function: [u8; 48],
    initializer: [u8; 48],
    memory: [u8; 48],
    output: [u8; 48],
    role: [u8; 48],
}

impl Public {
    fn statement(&self) -> Vec<u8> {
        [
            self.receipt,
            self.function,
            self.initializer,
            self.memory,
            self.output,
            self.role,
        ]
        .concat()
    }
}

struct Projection {
    column: u8,
    tape: &'static Tape,
    initializer: Layout,
    state: Layout,
    blinding: Layout,
    memory: Layout,
}

impl Projection {
    fn trace(
        &self,
        public: &Public,
        key: &[u8; 32],
        blinding: &[u8; 32],
        program: &HiddenRamFheProgram,
    ) -> Result<Zeroizing<Vec<u8>>, Error> {
        let mut t = circuit::Trace::empty(self.witness_bits() / 8);
        t.bytes[KEY / 8..BLIND / 8].copy_from_slice(key);
        t.bytes[BLIND / 8..TAPE / 8].copy_from_slice(blinding);
        write_tape(&mut t, program);
        let mut at = AUX;
        self.compute(public, &mut t, |trace, v| {
            trace.bytes[at / 8] |= u8::from(v) << (at % 8);
            at += 1;
            v
        });
        if at != self.witness_bits() || t.constraints + at - AUX != self.constraints() {
            return Err(Error::Layout);
        }
        if t.invalid {
            return Err(Error::Opening);
        }
        Ok(t.bytes)
    }

    fn compute<C: ConstraintSystem<Field = Gf256>>(
        &self,
        public: &Public,
        cs: &mut C,
        mut bind: impl FnMut(&mut C, C::Value) -> C::Value,
    ) {
        let key = Zeroizing::new((KEY..BLIND).map(|i| cs.witness(i)).collect::<Vec<_>>());
        let blind = Zeroizing::new((BLIND..TAPE).map(|i| cs.witness(i)).collect::<Vec<_>>());
        for secret in [&key, &blind] {
            let mut zero = cs.bit(true);
            for &bit in secret.iter() {
                zero = bind(cs, cs.mul(zero, cs.add_bit(bit, true)));
            }
            cs.constrain(zero);
            zero.zeroize();
        }
        let initializer = self.initializer.digest(cs, &mut bind, &[&key]);
        let state = self.state.materialize(cs, &[&key]);
        let lanes = initialize::lanes(cs, &mut bind, &state);
        let mut padded = Zeroizing::new(vec![cs.bit(false); 32 * 16]);
        for (word, lane) in padded.chunks_exact_mut(16).zip(lanes.chunks_exact(9)) {
            word[..9].copy_from_slice(lane);
        }
        let salt = self.blinding.digest(cs, &mut bind, &[&key]);
        let memory = self.memory.digest(cs, &mut bind, &[&salt, &padded]);
        let run = machine::execute(cs, &mut bind, &lanes, self.column);
        let function = self.tape.digest(cs, &mut bind, &key, &run.tape, &run.last);
        let packed = transform::encode(cs, &mut bind, &run.output);
        let output = packed_hash(cs, &mut bind, &blind, &packed);
        for (actual, expected) in [
            (&function, &public.function),
            (&initializer, &public.initializer),
            (&memory, &public.memory),
            (&output, &public.output),
        ] {
            for (i, &v) in actual.iter().enumerate() {
                cs.constrain(cs.add_bit(v, expected[i / 8] >> (i % 8) & 1 != 0));
            }
        }
    }
}

impl Relation<Gf256> for Projection {
    type PublicInput = Public;

    fn witness_bits(&self) -> usize {
        // 512 nonzero checks, the BLAKE3 compression and reduction, fixed
        // transition wires, 12 pairs of Keccak rounds per block, and one
        // degree reset per bit of the variable-length padded tape message.
        let tape_blocks = self.tape.blocks();
        let blocks = tape_blocks
            + [&self.initializer, &self.blinding, &self.memory]
                .iter()
                .map(|frame| frame.frame_bits() / (8 * circuit::RATE) + 1)
                .sum::<usize>();
        AUX + 512
            + initialize::bind_count(self.state.frame_bits())
            + machine::BINDINGS
            + (blocks + (COLUMN_DOMAIN.len() + 288) / circuit::RATE + 1) * 12 * 1600
            + transform::BINDINGS
            + tape_blocks * 8 * circuit::RATE
    }
    fn constraints(&self) -> usize {
        self.witness_bits() - AUX + machine::CONSTRAINTS + 2 + 4 * 384
    }
    fn emit<C: ConstraintSystem<Field = Gf256>>(&self, public: &Public, cs: &mut C) {
        let mut index = AUX;
        self.compute(public, cs, |cs, value| {
            let bit = cs.witness(index);
            index += 1;
            cs.constrain(cs.add(bit, value));
            bit
        });
        debug_assert_eq!(index, self.witness_bits());
    }
}

#[cfg(test)]
mod tests;
